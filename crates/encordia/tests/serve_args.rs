//! `encordia serve --max-parallel-items` (ticket #173, spec #138), through
//! the real binary: a bad value is refused by the command line before
//! anything starts.

use std::process::{Command, Output};

fn serve(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_encordia"))
        .env("ENCORDIA_NO_UPDATE_CHECK", "1")
        .arg("serve")
        .args(args)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn a_limit_below_one_or_that_is_not_an_integer_is_refused_at_startup() {
    for value in ["0", "-1", "two", "1.5", ""] {
        let output = serve(&[&format!("--max-parallel-items={value}")]);

        assert!(!output.status.success(), "{value:?}");
        let message = stderr(&output);
        assert!(
            message.contains(&format!(
                "invalid value '{value}' for '--max-parallel-items"
            )),
            "{value:?}: {message}"
        );
    }
}

#[test]
fn the_limit_defaults_to_three() {
    let output = Command::new(env!("CARGO_BIN_EXE_encordia"))
        .args(["serve", "--help"])
        .output()
        .unwrap();

    let help = String::from_utf8(output.stdout).unwrap();
    let option = help.split("--max-parallel-items").nth(1).unwrap();
    assert!(option.contains("[default: 3]"), "{help}");
}
