use std::path::PathBuf;

use rhai::{Dynamic, Engine, Module, Scope};

use crate::engine::{self, ModuleBuilder};
use crate::{cli, directives, ColorChoice, LogSink, Result};

pub(crate) type CommandCallback =
    Box<dyn Fn(&str, &mut Scope<'_>) -> std::result::Result<(), String> + Send + Sync>;
pub(crate) type PromptCallback = Box<dyn Fn(&Scope<'_>, bool) -> String + Send + Sync>;
pub(crate) type CompletionCallback =
    Box<dyn Fn(&str, usize, usize) -> Vec<(String, String)> + Send + Sync>;
pub(crate) type ResultFormatter =
    Box<dyn Fn(&Dynamic) -> std::result::Result<String, String> + Send + Sync>;

pub(crate) struct Command {
    pub name: String,
    pub description: String,
    pub callback: CommandCallback,
}

#[derive(Default)]
pub(crate) struct ReplOptions {
    pub color: ColorChoice,
    pub logs: Option<LogSink>,
    pub history: Option<PathBuf>,
    pub history_save_interval: Option<usize>,
    pub history_max_entries: Option<usize>,
    pub commands: Vec<Command>,
    pub prompt: Option<PromptCallback>,
    pub completion: Option<CompletionCallback>,
    pub result_formatter: Option<ResultFormatter>,
}

/// Builder for an embedded Rhai console.
///
/// Register modules against your application state, then [`run`](Console::run) the REPL or a
/// script. `S` is your state type; it is cloned into each module so functions can reach it.
pub struct Console<S>
where
    S: Clone + Send + Sync + 'static,
{
    state: S,
    engine: Engine,
    builders: Vec<(&'static str, ModuleBuilder<S>)>,
    intro: Option<String>,
    repl: ReplOptions,
}

impl<S> Console<S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Start a console backed by `state` with an [`Engine::new`] engine.
    ///
    /// The console sets no additional engine limits; use [`Console::new_with_engine`]
    /// to configure them.
    pub fn new(state: S) -> Self {
        Self::new_with_engine(state, Engine::new())
    }

    /// Start a console backed by `state` using the supplied engine.
    ///
    /// Configure operation, expression-depth, and call-depth limits on the engine before
    /// passing it in. The console sets no additional limits because Rhai's `unchecked` feature
    /// makes the limit APIs unavailable.
    ///
    /// The console registers its modules and `help()` function on the supplied engine.
    /// Existing engine registrations are not included in generated help or tab completions.
    pub fn new_with_engine(state: S, engine: Engine) -> Self {
        Self {
            state,
            engine,
            builders: Vec::new(),
            intro: None,
            repl: ReplOptions::default(),
        }
    }

    /// Register a module under `name`; `builder` populates it from your state. Its functions
    /// are then callable as `name::fn(...)` in the REPL and scripts.
    pub fn module<F>(mut self, name: &'static str, builder: F) -> Self
    where
        F: FnOnce(&mut Module, S) + Send + 'static,
    {
        self.builders.push((name, Box::new(builder)));
        self
    }

    /// Set a banner shown at REPL startup and atop the `:help` listing.
    pub fn intro(mut self, intro: impl Into<String>) -> Self {
        self.intro = Some(intro.into());
        self
    }

    /// Override color output. Defaults to [`ColorChoice::Auto`].
    pub fn color(mut self, color: ColorChoice) -> Self {
        self.repl.color = color;
        self
    }

    /// Render your application's logs in the console.
    ///
    /// Pass the same [`LogSink`] you gave your logging setup as a writer. The console renders
    /// whatever your subscriber formats, printing above the prompt so log lines never disturb
    /// what you are typing, and enables the `:log` directive. See [`crate::log`].
    pub fn logs(mut self, sink: LogSink) -> Self {
        self.repl.logs = Some(sink);
        self
    }

    /// Persist interactive history at `path`. History is not saved by default.
    ///
    /// Input may contain secrets. The caller is responsible for selecting a private location.
    /// Entries are saved periodically and when the REPL exits. Missing files are created
    /// when needed; other load and save errors are returned.
    pub fn history_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.repl.history = Some(path.into());
        self
    }

    /// Save history after this many new entries. Defaults to 10; zero saves only on exit.
    pub fn history_save_interval(mut self, entries: usize) -> Self {
        self.repl.history_save_interval = Some(entries);
        self
    }

    /// Keep at most this many history entries. Defaults to 100; zero disables history.
    pub fn history_max_entries(mut self, entries: usize) -> Self {
        self.repl.history_max_entries = Some(entries);
        self
    }

    /// Register a `:name` command. The callback receives its arguments and the current scope.
    ///
    /// Names must be nonempty ASCII letters, digits, `_` or `-`, and must not collide with
    /// built-in names, aliases, or previously registered commands. Invalid names panic.
    /// Callback errors are displayed and leave the REPL running.
    pub fn command<F>(
        mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        callback: F,
    ) -> Self
    where
        F: Fn(&str, &mut Scope<'_>) -> std::result::Result<(), String> + Send + Sync + 'static,
    {
        let name = name.into();
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                && !directives::ALL.iter().any(|d| d.matches(&name))
                && !self.repl.commands.iter().any(|c| c.name == name),
            "invalid or duplicate command name: {name}"
        );
        self.repl.commands.push(Command {
            name,
            description: description.into(),
            callback: Box::new(callback),
        });
        self
    }

    /// Set a prompt callback. The boolean is true for continuation lines.
    pub fn prompt<F>(mut self, callback: F) -> Self
    where
        F: Fn(&Scope<'_>, bool) -> String + Send + Sync + 'static,
    {
        self.repl.prompt = Some(Box::new(callback));
        self
    }

    /// Format non-unit REPL results. Errors are displayed without exiting the REPL.
    ///
    /// By default results are rendered as pretty JSON. This does not affect script output
    /// or the `:vars` directive.
    pub fn result_formatter<F>(mut self, callback: F) -> Self
    where
        F: Fn(&Dynamic) -> std::result::Result<String, String> + Send + Sync + 'static,
    {
        self.repl.result_formatter = Some(Box::new(callback));
        self
    }

    /// Add completion candidates to the built-in candidates.
    ///
    /// The callback receives the full line, cursor byte offset, and the byte offset where
    /// replacement starts. Each result is `(display, replacement)`; replacements cover
    /// `line[start..cursor]`. Both offsets are UTF-8 boundaries.
    pub fn completions<F>(mut self, callback: F) -> Self
    where
        F: Fn(&str, usize, usize) -> Vec<(String, String)> + Send + Sync + 'static,
    {
        self.repl.completion = Some(Box::new(callback));
        self
    }

    /// Dispatch on `std::env::args()`: no arguments starts the REPL, otherwise the first
    /// argument is run as a script path and the rest are passed to it as `args`.
    pub fn run(self) -> Result<()> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        self.run_with_args(args)
    }

    /// Like [`run`](Console::run), but with explicit arguments (the program name is not included).
    pub fn run_with_args(self, args: Vec<String>) -> Result<()> {
        let (engine, help, completions) = engine::build(
            self.engine,
            self.state,
            self.builders,
            self.intro.as_deref(),
            self.repl.color,
            &self.repl.commands,
        )?;
        cli::dispatch(
            &engine,
            self.intro.as_deref(),
            &help,
            &completions,
            &self.repl,
            args,
        )
    }
}
