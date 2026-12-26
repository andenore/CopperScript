//! The `copper` command line.
//!
//! Behaviour a command does not implement exits with
//! [`commands::NOT_IMPLEMENTED_EXIT`] and says "not implemented" on stderr.

mod agent_guide;
mod assembly;
mod audit_footprints;
mod benchmark_routing;
mod build;
mod check;
mod check_footprint;
mod commands;
mod compare_cam;
mod compile;
mod compile_macro;
mod completions;
mod coupling;
mod drc;
mod edit_mechanical;
mod editor_overlay;
mod emi_check;
mod emi_current;
mod emi_extract;
mod emi_fullwave;
mod emi_section;
mod explain;
mod export_kicad;
mod export_kicad_pcb;
mod export_manufacturing;
mod fill;
mod help;
mod init;
mod issues;
mod library;
mod lock;
mod lsp;
mod models;
mod obligations;
mod option_parser;
mod panelize;
mod place;
mod plan_layout;
mod plot;
mod power_check;
mod pypath;
mod query;
mod render;
mod replay_critical;
mod replay_unified;
mod route_board;
mod route_global;
mod si_check;
mod sim;
mod sim_layout;
mod sim_watch;
mod source_build;
mod state;
mod summarize;
mod synthesize_antenna;
mod view;

use std::io::{self, Write};
use std::process::ExitCode;

/// Stack for the thread that runs the command. The routing pipeline's
/// unoptimized frames alone exceed Windows' 1 MiB main-thread stack (Linux
/// gives 8 MiB), so a debug `route-board` overflowed there. The reservation
/// is virtual; pages are committed only as they are touched.
const COMMAND_STACK_BYTES: usize = 64 * 1024 * 1024;

fn main() -> ExitCode {
    let command = std::thread::Builder::new()
        .name("main".to_owned())
        .stack_size(COMMAND_STACK_BYTES)
        .spawn(run_command)
        .expect("the command thread starts");
    match command.join() {
        Ok(code) => code,
        // The panic hook has already reported it; keep the panic exit status.
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn run_command() -> ExitCode {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(arg) => args.push(arg),
            Err(arg) => {
                eprintln!("copper: error: argument is not valid UTF-8: {arg:?}");
                return ExitCode::from(2);
            }
        }
    }
    if args.first().is_some_and(|command| command == "lsp") {
        // The language server's diagnostics thread writes stdout too: no held lock.
        return ExitCode::from(commands::run(&args, &mut io::stdout(), &mut io::stderr()));
    }
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let code = commands::run(&args, &mut stdout, &mut stderr);
    // A closed pipe is not an error worth reporting (Python would raise).
    let _ = stdout.flush();
    ExitCode::from(code)
}
