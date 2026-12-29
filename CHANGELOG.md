Changes on `engine-config` since commit `041f457`.

# Engine configuration

- Added `Console::new_with_engine(state, engine)` to use an application-configured
  Rhai `Engine` for both the REPL and script runner. `Console::new(state)` still
  creates a new engine. ([src/console.rs](src/console.rs), [src/engine.rs](src/engine.rs))
- The console no longer imposes engine limits. Applications can configure limits
  themselves when those Rhai APIs are available.
- Modules registered through the console and `help()` are added to the supplied
  engine. Existing engine registrations are not included in generated help or
  completion lists.

# REPL customization

- Added `Console::result_formatter(callback)` to customize non-unit REPL result
  rendering without changing script output or `:vars`. Formatter errors are
  displayed and leave the REPL running.
  ([src/console.rs](src/console.rs), [src/repl.rs](src/repl.rs))
- Added `Console::command(name, description, callback)` to register a custom
  `:name` directive. The callback receives the argument string and a mutable Rhai
  `Scope`, and returns `Result<(), String>`; an error is displayed without
  exiting. Names may contain ASCII letters, digits, `_`, or `-` and must not
  collide with another command or built-in directive. Invalid names panic.
  Custom commands appear in help and tab completion.
  ([src/console.rs](src/console.rs), [src/repl.rs](src/repl.rs),
  [src/engine.rs](src/engine.rs))
- Added `Console::prompt(callback)`. The callback receives the current scope
  and a boolean indicating a continuation line, and returns the prompt string.
  ([src/console.rs](src/console.rs), [src/repl.rs](src/repl.rs))
- Added `Console::completions(callback)` to supplement built-in completions.
  The callback receives the input line, cursor byte offset, and replacement-start
  byte offset, and returns `(display, replacement)` string pairs. Both offsets
  are UTF-8 boundaries, and the replacement covers `line[start..cursor]`.
  ([src/console.rs](src/console.rs), [src/repl.rs](src/repl.rs))
- Added `:vars` to display variables and constants in the current scope and
  `:clear_vars` to clear it. ([src/directives.rs](src/directives.rs),
  [src/repl.rs](src/repl.rs))
- `:quit` and its aliases now return from the REPL instead of terminating the
  host process, allowing normal cleanup. ([src/repl.rs](src/repl.rs))
- Added `Console::history_file(path)` for optional history persistence. History
  is in-memory only unless configured; the parent directory must exist. Missing
  files are created when needed, and other load and save errors are returned.
  Callers should choose a private location because entries may contain secrets.
  ([src/console.rs](src/console.rs), [src/repl.rs](src/repl.rs))

# History changes

- Added `:history` and `:clear_history` to show and clear history, including
  the configured history file. REPL directives are no longer recorded.
  ([src/directives.rs](src/directives.rs), [src/repl.rs](src/repl.rs))
- Added `Console::history_max_entries(entries)` and
  `Console::history_save_interval(entries)`. Defaults are 100 entries and a
  save every 10 new entries, respectively. A zero maximum disables history; a
  zero interval saves only on exit. ([src/console.rs](src/console.rs),
  [src/repl.rs](src/repl.rs))
- Pending history is also saved on REPL exit. Abrupt termination can lose
  entries added since the last save.

# Help and completion

- **Signature formatting** ([src/signature.rs](src/signature.rs)):
  - Maps Rhai `INT` and `FLOAT`, and their configured underlying Rust types, to
    `int` and `float`; maps `&str` to `string` and removes the `rhai::` prefix.
    Type replacements do not rename functions or parameter names.
  - Displays Rhai `Array` and `Map` as `array` and `map`, except where a module
    registers custom types named `Array` or `Map`.
  - Displays the success type of `Result<T, E>` and `RhaiResultOf<T>`, including
    nested types; omits `()` and `Dynamic` return types. For example,
    `find(id: i64) -> Result<String, Error>` becomes
    `find(id: int) -> String`.
  - Removes `&mut` from the first parameter's displayed type. For dot-method
    completion, the receiver parameter itself is omitted from the displayed
    signature. Other reference parameters are retained.
- **Module help** ([src/signature.rs](src/signature.rs),
  [src/engine.rs](src/engine.rs)): lists each public, callable function name
  once per module, instead of listing every overload, and marks registered
  custom types with `type`. Property accessors, indexers, operators, and
  global methods with a custom mutable receiver are omitted from the qualified
  function list. Function overloads remain visible in completion signatures.
- **Module and function completion** ([src/repl.rs](src/repl.rs),
  [src/signature.rs](src/signature.rs)): completes module names with `::` and
  accepts either `module:` or `module::` when completing functions. Candidates
  display their signatures; selection inserts the qualified name and `(`.
  Inside an open call, completion can display matching overload signatures
  without inserting them.
- **Member completion** ([src/repl.rs](src/repl.rs),
  [src/signature.rs](src/signature.rs)): after `.`, suggests registered public
  global property getters/setters and methods with custom mutable receivers.
  Candidates are sorted by receiver type and display it as a prefix (`?` when
  unavailable). Properties insert their names; methods display their signatures
  without the receiver and insert the method name and `(`. Candidates are
  collected across registered modules and are not filtered by the expression's
  runtime type.
- Function and method candidates must look like ASCII identifiers and compile
  as calls, excluding operators and reserved names; application-supplied
  completion candidates are unaffected. ([src/signature.rs](src/signature.rs))
- **Other completion behavior** ([src/repl.rs](src/repl.rs)): supports custom
  directives, including hyphenated names; completes scope variables and the
  built-in `help()` function; and uses UTF-8-safe byte offsets. An empty prefix
  offers modules and variables but not global functions. Application-supplied
  candidates are added through `Console::completions`.
- Switched prompt styling to rustyline's highlighter, avoiding embedded control
  codes in the prompt passed to the line editor. ([src/repl.rs](src/repl.rs))
- Separate successive commands with a blank line, without separating continuation
  lines. ([src/repl.rs](src/repl.rs))
- Error tracebacks no longer include a redundant heading. ([src/trace.rs](src/trace.rs))
- Metadata generation and parsing errors are now returned to the caller.
  ([src/engine.rs](src/engine.rs), [src/error.rs](src/error.rs))
