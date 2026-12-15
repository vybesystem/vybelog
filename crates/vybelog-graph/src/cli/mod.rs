//! The `vybelog` subcommands of docs/06, one module per part.
//!
//! The binary's subcommand enum is shared. Each coordination subcommand there
//! takes its remaining arguments verbatim and hands them to its module's
//! `main`, so a module defines and parses its own flags (with its own
//! `clap::Parser` and `try_parse_from`) without editing the enum.

use serde_json::Value;

pub mod lock;
pub mod owed;
pub mod pushes;
pub mod route;
pub mod running;
pub mod tracks;

/// The words after a subcommand, verbatim, flags and all.
pub type Args = Vec<String>;

/// `SubagentStop`: every part that ties something to an agent lets it go.
///
/// Called by `vybelog hook subagent-stop` with the hook's JSON. Never fails and
/// never blocks: a hook that prints nothing leaves the session as it was.
pub fn on_subagent_stop(input: &Value) {
    lock::on_subagent_stop(input);
    running::on_subagent_stop(input);
    crate::routing::on_subagent_stop(input);
}
