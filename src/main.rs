use clap::Parser;
use queuey::cli::{self, Cli, Failure};

fn main() {
    let args = Cli::parse();
    let result = match args.command {
        None => queuey::tui::run().map_err(|e| Failure::new(1, e.to_string())),
        Some(command) => cli::run(command),
    };
    if let Err(failure) = result {
        eprintln!("queuey: {}", failure.message);
        std::process::exit(failure.code);
    }
}
