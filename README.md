# rhai-console

Operational REPL and script runner for embedding Rhai in Rust applications.

Heavily inspired by the Rails Console and Django Shell; all you need to configure is your application state and a few module registrations, and you get back a CLI with an interactive REPL and script runner all of which run within your applications context.

You can find an example here [rhai-ops](https://github.com/careyi3/rhai-ops): a Rocket + Diesel + React app that exposes the same service layer over HTTP and through a Rhai REPL.

You can find the [crates.io listing here](https://crates.io/crates/rhai-console).

![CI](https://github.com/rhaiscript/rhai-console/actions/workflows/test.yml/badge.svg)
[![Crates.io](https://img.shields.io/crates/v/rhai-console.svg)](https://crates.io/crates/rhai-console)
[![Crates.io](https://img.shields.io/crates/d/rhai-console.svg)](https://crates.io/crates/rhai-console)

![The rhai-console REPL calling registered module functions](docs/screenshots/repl.png)

## Features

- Interactive REPL with multi-line input and history
- Tab completion for module namespaces, registered functions and members, and in-scope variables
- Optional persistent history, scope commands, and custom REPL commands, prompts, and completions
- Run `.rhai` scripts from disk with positional args injected as an `args` array
- Back traces pointing into the source for runtime error
- Renders your application's logs in the console, above the prompt, using your own logging setup and format
- Colored output that auto-detects the terminal and honors `NO_COLOR`
- Available-modules listing generated automatically from your registrations
- Simple function registration using the `reg!` macro that wraps each call with position capture, error mapping, and serde result conversion

## Setup

Add the crate:

```bash
$ cargo add rhai-console
 
```

A minimal `main.rs`:

```rust
use rhai_console::Console;

mod modules;

fn main() -> anyhow::Result<()> {
    let services = bootstrap()?;

    Console::new(services)
        .intro("my-app REPL")
        .module("products", modules::products::register)
        .module("orders",   modules::orders::register)
        .run()?;

    Ok(())
}
```

A module-builder fn:

```rust
use rhai_console::prelude::*;

pub fn register(m: &mut Module, svc: Services) {
    reg!(m, svc, "list",        |s|                       s.products().list());
    reg!(m, svc, "find",        |s, id: i64|              s.products().find(id.try_into()?));
    reg!(m, svc, "find_by_sku", |s, sku: ImmutableString| s.products().find_by_sku(&sku));
}
```

## Engine configuration

Use `Console::new_with_engine` to supply a customized engine for the REPL and script runner:

```rust
let mut engine = rhai_console::rhai::Engine::new();
engine.register_fn("answer", || 42_i64);

Console::new_with_engine(services, engine)
    .module("products", modules::products::register)
    .run()?;
```

`Console::new` creates an engine with `Engine::new`. The console does not set additional limits;
configure them on a custom engine before passing it to `Console::new_with_engine`. For example,
when Rhai's `unchecked` feature is **not** enabled:

```rust
engine.set_max_expr_depths(64, 32);
engine.set_max_call_levels(64);
engine.set_max_operations(1_000_000);
```

These limit APIs are unavailable with Rhai's `unchecked` feature, so the console cannot apply
them unconditionally. The console registers its modules and `help()` function even on a supplied
engine. Functions and modules registered directly on the engine are not included in generated
help or tab completion; use `module` for registrations that should appear there.

## Running

Without arguments, you get an interactive REPL:

```bash
$ my-app-repl
 
```

Tab completes module namespaces, functions (with their signatures), and variables in scope:

![Tab completion listing the functions in the math module with their signatures](docs/screenshots/completion.png)

After `.`, completion also lists registered global properties and methods with custom mutable
receivers. Candidates are grouped by receiver type, for example `Widget.refresh()`; `?` denotes
an unknown type. Selecting a candidate inserts only the member name (and `(` for a method).
Suggestions are not filtered by the expression's runtime type.

Global functions such as `help()` are suggested after you begin typing their names.
Completion signatures omit `&mut` from the first parameter, show the success type of fallible
functions, map `INT`, `FLOAT`, their configured Rust types, and `&str` to `int`, `float`, and
`string`, and omit unit returns. Rhai `Array` and `Map` types are displayed as `array` and `map`
unless the module registers a custom type with the same name.

The available-modules listing in `:help` and `help()` shows each registered function name
once, plus custom type names marked with `type`. Property accessors, indexers and operators
are omitted, as are globally exposed methods with a custom `&mut` receiver when parameter type
metadata is available. Internal functions and functions without type metadata remain listed.
Tab completion still shows function signatures.

Pass a path to run a script instead:

```bash
$ my-app-repl scripts/seed.rhai
 
```

Note: extra positional args go into the script as an `args` array of strings.

```bash
$ my-app-repl scripts/place_order.rhai ANV-001 5
 
```

The script sees `args[0] == "ANV-001"` and `args[1] == "5"`.

By convention, commit `.rhai` files to a `scripts/` dir in your repo. They will have access to the same modules as the REPL.

When a script fails, the error comes with a traceback through each function call, pointing at the source line:

![A script run that fails with a traceback through validate() and checkout()](docs/screenshots/traceback.png)

## REPL customization

`:vars` lists variables and constants in scope; `:clear_vars` removes them all. `:history` shows
the current history and `:clear_history` clears it, including the configured file. `:quit`
(or Ctrl-D) returns from the REPL. Directives are included in `:help` and tab completion.

```rust
Console::new(services)
    .history_file("/path/to/private/history")
    .command("seed", "set a variable", |arg, scope| {
        let value: i64 = arg.parse().map_err(|_| "expected a number".to_string())?;
        scope.push("seed", value);
        Ok(())
    })
    .prompt(|scope, continuation| {
        if continuation {
            "  ... ".to_string()
        } else {
            format!("rhai[{}]> ", scope.len())
        }
    })
    .completions(|line, cursor, start| {
        let prefix = &line[start..cursor];
        ["name", "email"].into_iter()
            .filter(|field| field.starts_with(prefix))
            .map(|field| (field.to_string(), field.to_string()))
            .collect()
    })
    .run()?;
```

History is in-memory only unless a file is configured. It contains input lines, not `:`
directives, and may contain secrets; choose a private location and manage its permissions.
By default, history retains 100 entries and saves after every 10 new entries and on exit.
Use `history_max_entries` and `history_save_interval` to change these limits. An interval
of zero saves only on exit; a maximum of zero disables history. Abrupt termination can lose
unsaved entries. The parent directory must exist; load/save errors are returned to the caller.

Command callbacks receive the arguments and mutable scope; returning an error displays it
without exiting. Prompt callbacks receive the scope and whether input is being continued.
Completion callbacks add to built-in candidates and receive the input line, cursor byte offset,
and replacement-start byte offset. Return `(display, replacement)` pairs; each replacement
replaces the input between those offsets. The callbacks apply to the interactive REPL only.

`result_formatter` optionally converts each non-unit REPL result into a string. Return an error
to display it without exiting. The default is pretty JSON; script output and `:vars` are unaffected.

## Logs

You keep your own logging setup, format, and filtering; rhai-console only renders the lines. `LogSink` is a plain `std::io::Write` handle. Point your subscriber at it and give the same sink to the console:

```rust
let sink = LogSink::new();

tracing_subscriber::fmt()
    .with_writer({
        let sink = sink.clone();
        move || sink.clone()
    })
    .init();

Console::new(services)
    .logs(sink)
    .run()?;
```

This adds no dependency to rhai-console, so anything that writes to an `io::Write` works the same way. In the REPL, lines print above the prompt, so logs arriving mid-command never disturb what you are typing; during script runs they go to stderr.

![Application logs printed above the prompt, then switched to debug level with :log debug](docs/screenshots/logs.png)

| Command        | What it does                                                        |
| -------------- | ------------------------------------------------------------------- |
| `:log`         | show whether logs are rendering, and at what level                   |
| `:log off`     | mute this console only, `:log on` resumes; other layers are unaffected |
| `:log <level>` | ask the application to switch level, e.g. `:log debug`               |

Filtering belongs to your application, so `:log <level>` is forwarded to a callback you supply, usually driving a [`reload::Handle`](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/reload/). Return `Err` to reject a level; without a hook, `:log on|off` still work.

```rust
let (filter, handle) = reload::Layer::new(LevelFilter::INFO);

let sink = LogSink::new().on_level(move |level| {
    let parsed: LevelFilter = level.parse().map_err(|_| format!("unknown level: {level}"))?;
    handle.reload(parsed).map_err(|e| format!("could not apply level: {e}"))
});
```

Note that `rustyline` logs its own internals through the `log` crate, so if you bridge `log` into `tracing`, `:log debug` will include its chatter. Filter it out by target, as [`examples/demo.rs`](examples/demo.rs) does.

## Color

Output (prompt, result values, errors, and tracebacks) is colored by default, with sensible auto-detection:

- color is enabled only when the relevant stream is a terminal, so piping or redirecting produces clean, plain text;
- the [`NO_COLOR`](https://no-color.org/) standard is honored: set `NO_COLOR=1` to disable color, or `CLICOLOR_FORCE=1` to force it on for a non-terminal.

The embedding application can override this explicitly, which takes precedence over the environment. Wire it up to your own flags or config:

```rust
use rhai_console::{Console, ColorChoice};

Console::new(services)
    .color(ColorChoice::Never) // Auto (default) | Always | Never
    .run()?;
```

## Development

This repo uses [`just`](https://github.com/casey/just) as a task runner. Run `just` with no arguments to list the available recipes:

```bash
$ just
```

Common recipes:

| Recipe       | What it does                                  |
| ------------ | --------------------------------------------- |
| `just build` | Build the library and examples                |
| `just lint`  | Format code, then run clippy (warnings denied) |
| `just test`  | Run the test suite (`cargo test`)             |
| `just demo`  | Run the interactive demo REPL                 |
| `just screenshots` | Regenerate the README screenshots (needs [`vhs`](https://github.com/charmbracelet/vhs)) |

You don't need `just` installed; every recipe is a thin wrapper over a `cargo` command you can run directly.

### Trying it out locally

A runnable example lives in [`examples/demo.rs`](examples/demo.rs): a tiny app exposing a handful of trivial functions across a few modules, with `tracing` wired up the way a real consumer would. It's the quickest way to play with the REPL, history, tab completion, and log rendering. Try `app::ping()`, then `:log off`, `:log on`, and `:log debug`:

```bash
$ just demo
# or:
$ cargo run --example demo
```

To try the script runner, there's a small script in [`examples/scripts/checkout.rhai`](examples/scripts/checkout.rhai). Pass it a negative quantity to see a traceback:

```bash
$ cargo run --example demo -- examples/scripts/checkout.rhai 3
$ cargo run --example demo -- examples/scripts/checkout.rhai -2
```

### Screenshots

The README screenshots are generated from the demo with [VHS](https://github.com/charmbracelet/vhs). Each one has a `.tape` script in [`docs/screenshots/`](docs/screenshots/). After changing the console's output, regenerate them all with `just screenshots`.

Examples are dev-only: they are never compiled into the published crate or into downstream consumers' builds.
