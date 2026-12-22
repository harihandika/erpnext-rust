//! `erpnext-server`: lihat [`erpnext_server::USAGE`].

use std::process::ExitCode;

fn main() -> ExitCode {
    frappe_core::logging::init();
    let args = match erpnext_server::Args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", erpnext_server::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{}", erpnext_server::USAGE);
            return ExitCode::from(2);
        }
    };
    match erpnext_server::run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "server berhenti karena error");
            ExitCode::FAILURE
        }
    }
}
