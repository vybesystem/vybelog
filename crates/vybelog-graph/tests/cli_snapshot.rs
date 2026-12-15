//! Writes the help of every `vybelog` command to `docs/generated/cli.json`.
//!
//! The documentation's reference for the CLI is drawn from this file. The
//! coordination commands parse their own flags (`Forwarded` in the binary), so no
//! single clap tree holds every command: running the binary, as a person at a
//! terminal does, is the one way to see them all.

use std::process::Command;

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_vybelog");

fn help(args: &[&str]) -> String {
    let out = Command::new(BIN)
        .args(args)
        .arg("--help")
        // An `[env: ...]` note shows the variable's value, which would put this
        // machine's settings into the file.
        .env_clear()
        .output()
        .expect("run vybelog");
    assert!(
        out.status.success(),
        "vybelog {} --help failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("help is UTF-8")
        .trim_end()
        .to_owned()
}

/// The subcommands a help text lists under `Commands:`, leaving out `help`.
fn subcommands(help: &str) -> Vec<String> {
    help.lines()
        .skip_while(|line| line.trim_end() != "Commands:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect()
}

fn walk(path: Vec<String>, out: &mut Vec<Value>) {
    let args: Vec<&str> = path.iter().map(String::as_str).collect();
    let text = help(&args);
    let command = std::iter::once("vybelog")
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ");
    let below = subcommands(&text);
    out.push(json!({ "command": command, "help": text }));
    for sub in below {
        let mut next = path.clone();
        next.push(sub);
        walk(next, out);
    }
}

#[test]
fn every_command_is_written_to_docs() {
    let mut commands = Vec::new();
    walk(Vec::new(), &mut commands);

    for expected in [
        "vybelog seed",
        "vybelog lock run",
        "vybelog owed list",
        "vybelog route outcome",
        "vybelog running start",
    ] {
        assert!(
            commands.iter().any(|c| c["command"] == expected),
            "no help for {expected}"
        );
    }

    let doc = json!({
        "generated": "by `cargo test -p vybelog-graph --features cli --test cli_snapshot`; do not edit",
        "commands": commands,
    });
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/generated/cli.json");
    std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap() + "\n")
        .expect("write cli.json");
}
