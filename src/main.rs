use clap::Parser;
use quey::cli::{self, Cli, Failure};

fn main() {
    let args = Cli::parse();
    let result = match args.command {
        None => quey::tui::run().map_err(|e| Failure::new(1, e.to_string())),
        Some(command) => cli::run(command),
    };
    if let Err(failure) = result {
        eprintln!("quey: {}", failure.message);
        std::process::exit(failure.code);
    }
}
