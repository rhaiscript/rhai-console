use std::io::Write;
use std::process::{Command, Output, Stdio};

use rhai_console::{ColorChoice, Console};

#[test]
fn repl_child() {
    let Some(history) = std::env::var_os("RHAI_CONSOLE_TEST_HISTORY") else {
        return;
    };

    let mut repl = Console::new(())
        .color(ColorChoice::Never)
        .history_file(history)
        .command("seed-value", "set a variable", |arg, scope| {
            let value: i64 = arg.parse().map_err(|_| "expected a number".to_string())?;
            scope.push("seed", value);
            Ok(())
        })
        .prompt(|scope, continuation| {
            println!("PROMPT {} {continuation}", scope.len());
            "test> ".to_string()
        });
    if std::env::var_os("RHAI_CONSOLE_TEST_FORMAT").is_some() {
        repl = repl.result_formatter(|value| {
            if value.as_int().ok() == Some(99) {
                Err("formatter failed".to_owned())
            } else {
                Ok(format!("formatted: {value:?}"))
            }
        });
    }
    repl.run_with_args(vec![]).unwrap();
    println!("RETURNED");
}

fn run_repl(history: &std::path::Path, input: &str) -> Output {
    run_repl_with_formatter(history, input, false)
}

fn run_repl_with_formatter(history: &std::path::Path, input: &str, formatter: bool) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "repl_child", "--nocapture"])
        .env("RHAI_CONSOLE_TEST_HISTORY", history);
    if formatter {
        command.env("RHAI_CONSOLE_TEST_FORMAT", "1");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn custom_result_formatter_skips_unit_and_reports_errors() {
    let dir = tempfile::tempdir().unwrap();
    let output =
        run_repl_with_formatter(&dir.path().join("history"), "42\n()\n99\n7\n:quit\n", true);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains("formatted: 42"), "{stdout}");
    assert!(stdout.contains("formatted: 7"), "{stdout}");
    assert!(!stdout.contains("formatted: ()"), "{stdout}");
    assert!(
        stderr.contains("error formatting result: formatter failed"),
        "{stderr}"
    );
}

#[test]
fn commands_scope_prompts_and_history_survive_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history");
    let first = run_repl(
        &path,
        ":help\n:seed-value 42\nconst answer = 7;\n:vars\n:clear_vars\n:vars\n:seed-value nope\nlet sum = (\n1 + 1\n);\n:quit\n",
    );
    assert!(first.status.success(), "{first:?}");
    let stdout = String::from_utf8(first.stdout).unwrap();
    let stderr = String::from_utf8(first.stderr).unwrap();
    assert!(
        stdout.contains(":seed-value") && stdout.contains("set a variable"),
        "{stdout}"
    );
    assert!(stdout.contains("seed = 42"), "{stdout}");
    assert!(stdout.contains("const answer = 7"), "{stdout}");
    assert!(
        stdout.contains("PROMPT 1 false") && stdout.contains("PROMPT 0 false"),
        "{stdout}"
    );
    assert!(stdout.contains("PROMPT 0 true"), "{stdout}");
    assert!(stdout.contains("RETURNED"), "{stdout}");
    assert!(stderr.contains("expected a number"), "{stderr}");
    let history = std::fs::read_to_string(&path).unwrap();
    assert!(
        history.contains("const answer = 7;") && !history.contains(":quit"),
        "{history}"
    );

    let second = run_repl(&path, "let other = 7\n:quit\n");
    assert!(second.status.success(), "{second:?}");
    let history = std::fs::read_to_string(&path).unwrap();
    assert!(
        history.contains("const answer = 7;") && history.contains("let other = 7"),
        "{history}"
    );
}

#[test]
fn history_errors_are_not_silenced() {
    let dir = tempfile::tempdir().unwrap();
    let output = run_repl(&dir.path().join("missing/history"), "1 + 1\n:quit\n");
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("saving history"), "{stderr}");

    let output = run_repl(dir.path(), ":quit\n");
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("loading history"), "{stderr}");
}

#[test]
#[should_panic(expected = "invalid or duplicate command name")]
fn built_in_aliases_cannot_be_overridden() {
    let _ = Console::new(()).command("q", "invalid", |_, _| Ok(()));
}
