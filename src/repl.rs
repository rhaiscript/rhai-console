use std::borrow::Cow;

use rhai::{Engine, EvalAltResult, ParseErrorType};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::history::{History, SearchDirection};
use rustyline::{ColorMode, CompletionType, Config, Context, Editor, Helper, Hinter, Validator};

use crate::color::{ColorChoice, Stream, Style};
use crate::console::{CompletionCallback, ReplOptions};
use crate::directives::{self, CLEAR_HISTORY, CLEAR_VARS, HELP, HISTORY, LOG, QUIT, VARS};
use crate::engine::Completions;
use crate::print;
use crate::signature::Member;
use crate::trace;
use crate::{Error, LogSink, Result};

#[derive(Helper, Hinter, Validator)]
struct ReplHelper<'a> {
    modules: Vec<(String, Vec<String>)>,
    globals: Vec<String>,
    members: Vec<Member>,
    vars: Vec<String>,
    style: Style,
    commands: Vec<String>,
    completion: Option<&'a CompletionCallback>,
}

impl Highlighter for ReplHelper<'_> {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(
        &'s self,
        prompt: &'p str,
        _default: bool,
    ) -> Cow<'b, str> {
        Cow::Owned(self.style.prompt(prompt))
    }

    fn highlight_candidate<'c>(
        &self,
        candidate: &'c str,
        _completion: CompletionType,
    ) -> Cow<'c, str> {
        Cow::Owned(self.style.signature(candidate))
    }
}

impl ReplHelper<'_> {
    fn candidates(&self, line: &str, pos: usize) -> (usize, Vec<(String, String)>) {
        let head = &line[..pos];
        let directive = head.trim_start();
        let start = if directive.starts_with(':')
            && directive[1..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            head.len() - directive.len()
        } else {
            head.char_indices()
                .rev()
                .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == ':'))
                .map_or(0, |(i, c)| i + c.len_utf8())
        };
        let mut cands = self.builtin_candidates(line, pos, start);
        if let Some(callback) = self.completion {
            cands.extend(callback(line, pos, start));
        }
        (start, cands)
    }

    fn builtin_candidates(&self, line: &str, pos: usize, start: usize) -> Vec<(String, String)> {
        let word = &line[start..pos];

        if let Some(rest) = word.strip_prefix(':') {
            return directives::ALL
                .iter()
                .map(|d| d.name)
                .chain(self.commands.iter().map(String::as_str))
                .filter(|name| name.starts_with(rest))
                .map(|name| {
                    let full = format!(":{name}");
                    (full.clone(), full)
                })
                .collect();
        }

        if line[..start].trim_end().ends_with('.') {
            return self
                .members
                .iter()
                .filter(|member| fn_name(&member.signature).starts_with(word))
                .map(|member| {
                    let name = fn_name(&member.signature);
                    let replacement = if member.signature.contains('(') {
                        format!("{name}(")
                    } else {
                        name.to_string()
                    };
                    let display = format!(
                        "{}.{}",
                        member.receiver.as_deref().unwrap_or("?"),
                        member.signature
                    );
                    (display, replacement)
                })
                .collect();
        }

        if let Some(colon) = word.find(':') {
            let ns = &word[..colon];
            let fn_prefix = word[colon..].trim_start_matches(':');
            let cands = self
                .modules
                .iter()
                .find(|(name, _)| name == ns)
                .map(|(_, sigs)| {
                    sigs.iter()
                        .filter(|sig| fn_name(sig).starts_with(fn_prefix))
                        .map(|sig| {
                            let display = format!("{ns}::{sig}");
                            let replacement = format!("{ns}::{}(", fn_name(sig));
                            (display, replacement)
                        })
                        .collect()
                })
                .unwrap_or_default();
            return cands;
        }

        if word.is_empty() {
            if let Some(open) = unmatched_open_paren(&line[..start]) {
                let token = trailing_ident(&line[..open]);
                return self.signatures_for(token);
            }
        }

        let mut cands = Vec::new();
        for (ns, _) in &self.modules {
            if ns.starts_with(word) {
                let r = format!("{ns}::");
                cands.push((r.clone(), r));
            }
        }
        for g in &self.globals {
            if !word.is_empty() && fn_name(g).starts_with(word) {
                cands.push((g.clone(), g.clone()));
            }
        }
        for v in &self.vars {
            if v.starts_with(word) {
                cands.push((v.clone(), v.clone()));
            }
        }
        cands
    }
}

impl ReplHelper<'_> {
    fn signatures_for(&self, token: &str) -> Vec<(String, String)> {
        if let Some(idx) = token.rfind("::") {
            let ns = &token[..idx];
            let name = &token[idx + 2..];
            self.modules
                .iter()
                .find(|(n, _)| n == ns)
                .map(|(_, sigs)| {
                    sigs.iter()
                        .filter(|sig| fn_name(sig) == name)
                        .map(|sig| (format!("{ns}::{sig}"), String::new()))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            self.globals
                .iter()
                .filter(|g| fn_name(g) == token)
                .map(|g| (g.clone(), String::new()))
                .collect()
        }
    }
}

fn fn_name(sig: &str) -> &str {
    sig.split('(').next().unwrap_or(sig).trim()
}

fn unmatched_open_paren(head: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in head.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth == 0 => return Some(i),
            '(' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn trailing_ident(s: &str) -> &str {
    let start = s
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == ':'))
        .map_or(0, |(i, c)| i + c.len_utf8());
    &s[start..]
}

impl Completer for ReplHelper<'_> {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, cands) = self.candidates(line, pos);
        let pairs = cands
            .into_iter()
            .map(|(display, replacement)| Pair {
                display,
                replacement,
            })
            .collect();
        Ok((start, pairs))
    }
}

pub(crate) fn run(
    engine: &Engine,
    intro: Option<&str>,
    help: &str,
    completions: &Completions,
    options: &ReplOptions,
) -> Result<()> {
    let color = options.color;
    let logs = options.logs.as_ref();
    let out_style = color.style_for(Stream::Stdout);
    let err_style = color.style_for(Stream::Stderr);

    if let Some(s) = intro {
        println!("{s}");
        if !s.ends_with('\n') {
            println!();
        }
    }
    println!(
        "{}",
        out_style.dim(&format!(
            "Type `:{}` for commands, `:{}` to exit.\n",
            HELP.name, QUIT.name
        ))
    );

    let helper = ReplHelper {
        modules: completions
            .modules
            .iter()
            .map(|(ns, fns)| (ns.to_string(), fns.clone()))
            .collect(),
        globals: completions.globals.clone(),
        members: completions.members.clone(),
        vars: Vec::new(),
        style: out_style,
        commands: options.commands.iter().map(|c| c.name.clone()).collect(),
        completion: options.completion.as_ref(),
    };
    let color_mode = match color {
        ColorChoice::Always => ColorMode::Forced,
        ColorChoice::Never => ColorMode::Disabled,
        ColorChoice::Auto => ColorMode::Enabled,
    };
    let config = Config::builder()
        .completion_type(CompletionType::List)
        .color_mode(color_mode)
        .max_history_size(options.history_max_entries.unwrap_or(100))
        .map_err(|e| Error::Readline(e.to_string()))?
        .build();
    let mut rl: Editor<ReplHelper<'_>, _> =
        Editor::with_config(config).map_err(|e| Error::Readline(e.to_string()))?;
    rl.set_helper(Some(helper));

    if let Some(path) = &options.history {
        match rl.load_history(path) {
            Ok(()) => {}
            Err(ReadlineError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Error::Readline(format!(
                    "loading history {}: {e}",
                    path.display()
                )))
            }
        }
    }

    if let Some(sink) = logs {
        if let Ok(printer) = rl.create_external_printer() {
            sink.attach(Box::new(printer));
        }
    }

    let mut scope = rhai::Scope::new();
    let mut buffer = String::new();
    let mut separate = false;
    let mut pending = 0usize;
    let interval = options.history_save_interval.unwrap_or(10);

    let result = 'repl: loop {
        let continuation = !buffer.is_empty();
        if separate && !continuation {
            println!();
            separate = false;
        }
        let prompt_text = match &options.prompt {
            Some(callback) => callback(&scope, continuation),
            None if continuation => "  ... ".to_string(),
            None => "rhai> ".to_string(),
        };
        match rl.readline(&prompt_text) {
            Ok(line) => {
                let trimmed = line.trim();
                if buffer.is_empty() && trimmed.is_empty() {
                    continue;
                }
                if buffer.is_empty() {
                    separate = true;
                    if let Some(rest) = trimmed.strip_prefix(':') {
                        let (name, _) = split_directive(rest.trim());
                        if HISTORY.matches(name) {
                            let history = rl.history();
                            for index in 0..history.len() {
                                match history.get(index, SearchDirection::Forward) {
                                    Ok(Some(entry)) => println!("{}  {}", index + 1, entry.entry),
                                    Ok(None) => {}
                                    Err(e) => break 'repl Err(Error::Readline(e.to_string())),
                                }
                            }
                            continue;
                        }
                        if CLEAR_HISTORY.matches(name) {
                            if let Some(path) = &options.history {
                                match std::fs::remove_file(path) {
                                    Ok(()) => {}
                                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                                    Err(e) => {
                                        eprintln!(
                                            "{}: clearing history {}: {e}",
                                            err_style.error("error"),
                                            path.display()
                                        );
                                        continue;
                                    }
                                }
                            }
                            if let Err(e) = rl.clear_history() {
                                break Err(Error::Readline(e.to_string()));
                            }
                            pending = 0;
                            println!("History cleared.");
                            continue;
                        }
                        let quit = handle_directive(
                            rest, help, logs, out_style, err_style, &mut scope, options,
                        );
                        if let Some(h) = rl.helper_mut() {
                            h.vars = scope.iter().map(|(name, _, _)| name.to_string()).collect();
                        }
                        if quit {
                            break Ok(());
                        }
                        continue;
                    }
                }
                match rl.add_history_entry(&line) {
                    Ok(true) if options.history.is_some() && interval > 0 => pending += 1,
                    Ok(_) => {}
                    Err(e) => break Err(Error::Readline(e.to_string())),
                }
                if pending >= interval && interval > 0 {
                    if let Some(path) = &options.history {
                        if let Err(e) = rl.append_history(path) {
                            break Err(Error::Readline(format!(
                                "saving history {}: {e}",
                                path.display()
                            )));
                        }
                    }
                    pending = 0;
                }
                buffer.push_str(&line);
                buffer.push('\n');

                match engine.eval_with_scope::<rhai::Dynamic>(&mut scope, &buffer) {
                    Ok(value) => {
                        if let Some(format) = &options.result_formatter {
                            if !value.is_unit() {
                                match format(&value) {
                                    Ok(text) => println!("{}", out_style.value(&text)),
                                    Err(err) => eprintln!(
                                        "{}",
                                        err_style.error(&format!("error formatting result: {err}"))
                                    ),
                                }
                            }
                        } else {
                            print::pretty_styled(&value, out_style);
                        }
                        buffer.clear();
                    }
                    Err(e) if is_incomplete(&e) => {}
                    Err(e) => {
                        trace::repl_error_styled(&e, &buffer, err_style);
                        buffer.clear();
                    }
                }
                if let Some(h) = rl.helper_mut() {
                    h.vars = scope.iter().map(|(name, _, _)| name.to_string()).collect();
                }
            }
            Err(ReadlineError::Interrupted) => {
                buffer.clear();
                println!("^C");
            }
            Err(ReadlineError::Eof) => {
                println!();
                break Ok(());
            }
            Err(e) => {
                break Err(Error::Readline(e.to_string()));
            }
        }
    };

    if let Some(sink) = logs {
        sink.detach();
    }
    if let Some(path) = &options.history {
        if let Err(e) = rl.append_history(path) {
            let save_error = format!("saving history {}: {e}", path.display());
            return Err(Error::Readline(match result {
                Ok(()) => save_error,
                Err(original) => format!("{original}; {save_error}"),
            }));
        }
    }
    result
}

fn is_incomplete(e: &EvalAltResult) -> bool {
    matches!(
        e,
        EvalAltResult::ErrorParsing(ParseErrorType::UnexpectedEOF, _)
    )
}

fn handle_directive(
    s: &str,
    help: &str,
    logs: Option<&LogSink>,
    out_style: Style,
    err_style: Style,
    scope: &mut rhai::Scope<'_>,
    options: &ReplOptions,
) -> bool {
    let trimmed = s.trim();
    let (name, arg) = split_directive(trimmed);

    if HELP.matches(name) {
        println!("{help}");
    } else if LOG.matches(name) {
        match logs {
            Some(sink) => match sink.directive(arg) {
                Ok(msg) => println!("{}", out_style.dim(&msg)),
                Err(msg) => eprintln!("{}: {msg}", err_style.error("error")),
            },
            None => eprintln!(
                "{}: this console has no log sink (see Console::logs)",
                err_style.error("error")
            ),
        }
    } else if VARS.matches(name) {
        for (name, constant, value) in scope.iter() {
            let value = print::format(&value).unwrap_or_else(|| "()".to_string());
            println!(
                "{}{} = {}",
                if constant { "const " } else { "" },
                name,
                value
            );
        }
    } else if CLEAR_VARS.matches(name) {
        scope.clear();
    } else if QUIT.matches(name) {
        return true;
    } else if let Some(command) = options.commands.iter().find(|c| c.name == name) {
        if let Err(msg) = (command.callback)(arg, scope) {
            eprintln!("{}: {msg}", err_style.error("error"));
        }
    } else {
        eprintln!("unknown directive: :{name}  (try :{})", HELP.name);
    }
    false
}

/// Split `log debug` into its directive name and argument.
fn split_directive(input: &str) -> (&str, &str) {
    match input.split_once(char::is_whitespace) {
        Some((name, arg)) => (name, arg.trim()),
        None => (input, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::{ParseErrorType, Position};

    fn helper() -> ReplHelper<'static> {
        ReplHelper {
            modules: vec![
                (
                    "demo".to_string(),
                    vec!["get(id: i64)".to_string(), "list()".to_string()],
                ),
                ("orders".to_string(), vec!["find(sku: String)".to_string()]),
                (
                    "math".to_string(),
                    vec![
                        "abs(n: i64)".to_string(),
                        "add(a: f64, b: f64)".to_string(),
                        "add(a: i64, b: i64)".to_string(),
                    ],
                ),
            ],
            globals: vec!["help()".to_string()],
            members: vec![
                Member {
                    receiver: None,
                    signature: "value".to_string(),
                },
                Member {
                    receiver: Some("Widget".to_string()),
                    signature: "refresh(amount: int)".to_string(),
                },
            ],
            vars: vec!["total".to_string(), "tax".to_string()],
            style: Style::none(),
            commands: Vec::new(),
            completion: None,
        }
    }

    fn complete(line: &str) -> Vec<String> {
        let (_, cands) = helper().candidates(line, line.len());
        cands.into_iter().map(|(_, r)| r).collect()
    }

    fn display(line: &str) -> Vec<String> {
        let (_, cands) = helper().candidates(line, line.len());
        cands.into_iter().map(|(d, _)| d).collect()
    }

    #[test]
    fn completes_module_namespaces_with_trailing_separator() {
        assert_eq!(complete("de"), vec!["demo::"]);
    }

    #[test]
    fn completes_functions_inserting_call_and_showing_params() {
        assert_eq!(complete("demo::"), vec!["demo::get(", "demo::list("]);
        assert_eq!(complete("demo::l"), vec!["demo::list("]);
        assert_eq!(
            display("demo::"),
            vec!["demo::get(id: i64)", "demo::list()"]
        );
    }

    #[test]
    fn single_colon_completes_namespace_functions() {
        assert_eq!(complete("demo:"), complete("demo::"));
        assert_eq!(complete("demo:"), vec!["demo::get(", "demo::list("]);
        assert_eq!(display("demo:l"), vec!["demo::list()"]);
    }

    #[test]
    fn shared_prefix_lists_every_matching_function() {
        assert_eq!(
            display("math::a"),
            vec![
                "math::abs(n: i64)",
                "math::add(a: f64, b: f64)",
                "math::add(a: i64, b: i64)",
            ]
        );
        assert_eq!(
            display("math::ad"),
            vec!["math::add(a: f64, b: f64)", "math::add(a: i64, b: i64)"]
        );
    }

    #[test]
    fn blank_line_offers_modules_and_variables_without_globals() {
        assert_eq!(
            complete(""),
            vec!["demo::", "orders::", "math::", "total", "tax"]
        );
    }

    #[test]
    fn open_bracket_shows_matching_signatures() {
        assert_eq!(
            display("math::add("),
            vec!["math::add(a: f64, b: f64)", "math::add(a: i64, b: i64)"]
        );
        assert_eq!(complete("math::add("), vec!["", ""]);
        assert_eq!(
            display("math::add(1, "),
            vec!["math::add(a: f64, b: f64)", "math::add(a: i64, b: i64)"]
        );
        assert_eq!(display("help("), vec!["help()"]);
    }

    #[test]
    fn open_bracket_of_unknown_or_grouping_offers_nothing() {
        assert!(complete("nope::foo(").is_empty());
        assert!(complete("(").is_empty());
        assert!(complete("(1 + ").is_empty());
    }

    #[test]
    fn non_empty_word_inside_a_call_still_completes() {
        assert_eq!(complete("demo::get(t"), vec!["total", "tax"]);
        assert_eq!(complete("demo::get(de"), vec!["demo::"]);
    }

    #[test]
    fn unknown_namespace_yields_no_function_candidates() {
        assert!(complete("nope::").is_empty());
        assert!(complete("nope:").is_empty());
    }

    #[test]
    fn highlight_candidate_colors_name_and_params() {
        let mut h = helper();
        h.style = Style::new(true);
        let out = h.highlight_candidate("math::add(a: i64)", CompletionType::List);
        assert_eq!(out, "\x1b[36mmath::add\x1b[0m\x1b[2m(a: i64)\x1b[0m");
    }

    #[test]
    fn highlight_prompt_applies_prompt_color() {
        let mut h = helper();
        h.style = Style::new(true);
        assert_eq!(h.highlight_prompt("rhai> ", false), "\x1b[36mrhai> \x1b[0m");
    }

    #[test]
    fn completes_scope_variables_and_globals_as_callable() {
        assert_eq!(complete("t"), vec!["total", "tax"]);
        assert_eq!(complete("he"), vec!["help()"]);
        assert_eq!(complete("let x = he"), vec!["help()"]);
        assert!(!complete("let x = ").contains(&"help()".to_string()));
        assert_eq!(complete("model."), vec!["value", "refresh("]);
        assert_eq!(complete("model.va"), vec!["value"]);
        assert_eq!(display("model.re"), vec!["Widget.refresh(amount: int)"]);
        assert_eq!(display("model.va"), vec!["?.value"]);
    }

    #[test]
    fn completes_directives_after_leading_colon() {
        assert_eq!(complete(":h"), vec![":help", ":history"]);
        assert_eq!(complete(":q"), vec![":quit"]);
    }

    #[test]
    fn completion_replaces_only_the_trailing_word() {
        let h = helper();
        let line = "let x = demo::g";
        let (start, cands) = h.candidates(line, line.len());
        assert_eq!(&line[start..], "demo::g");
        assert_eq!(
            cands,
            vec![("demo::get(id: i64)".to_string(), "demo::get(".to_string())]
        );
    }

    #[test]
    fn custom_completion_extends_builtins_and_uses_utf8_offsets() {
        let callback: CompletionCallback = Box::new(|line, pos, start| {
            assert_eq!(&line[start..pos], "ta");
            vec![("field: tax".into(), "tax_rate".into())]
        });
        let mut h = helper();
        h.completion = Some(&callback);
        let line = "😀ta";
        let (start, cands) = h.candidates(line, line.len());
        assert_eq!(start, "😀".len());
        assert_eq!(
            cands,
            vec![
                ("tax".into(), "tax".into()),
                ("field: tax".into(), "tax_rate".into())
            ]
        );
    }

    #[test]
    fn custom_commands_complete_with_hyphens() {
        let mut h = helper();
        h.commands.push("my-command".into());
        let (start, cands) = h.candidates("  :my-c", 7);
        assert_eq!(start, 2);
        assert_eq!(cands, vec![(":my-command".into(), ":my-command".into())]);
    }

    #[test]
    fn is_incomplete_detects_unexpected_eof() {
        let err = EvalAltResult::ErrorParsing(ParseErrorType::UnexpectedEOF, Position::NONE);
        assert!(is_incomplete(&err));
    }

    #[test]
    fn is_incomplete_rejects_runtime_errors() {
        let err = EvalAltResult::ErrorRuntime("boom".into(), Position::NONE);
        assert!(!is_incomplete(&err));
    }

    #[test]
    fn is_incomplete_rejects_other_parse_errors() {
        let err = EvalAltResult::ErrorParsing(
            ParseErrorType::BadInput(rhai::LexError::UnterminatedString),
            Position::new(1, 1),
        );
        assert!(!is_incomplete(&err));
    }
}
