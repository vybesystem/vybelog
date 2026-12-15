//! A holder process on its own: `vybelog-holder __hold '<json spec>'`.
//!
//! The server re-executes itself as its holder (`vybelog-mcp __hold ...`); this
//! binary is the same body without the server, for tests and for anything that
//! wants a holder without one. It is not installed.

fn main() {
    let mut args = std::env::args().skip(1);
    let code = match (args.next().as_deref(), args.next()) {
        (Some(vybelog_lock::hold::HOLDER_SUBCOMMAND), Some(spec)) => {
            vybelog_lock::hold::run_holder(&spec)
        }
        _ => {
            eprintln!("usage: vybelog-holder __hold '<json spec>'");
            2
        }
    };
    std::process::exit(code);
}
