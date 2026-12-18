//! The agent-facing commands (ask, list, get, instructions) and the status
//! line hook for Claude Code.

use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::model::{NewQuestion, Status};
use crate::sessions::usage;
use crate::store::{Store, StoreError};

/// The read-only guide printed by `quey instructions`.
pub const AGENT_INSTRUCTIONS: &str = include_str!("../AGENTS.md");

#[derive(Parser)]
#[command(
    name = "quey",
    version,
    about = "Q&A queue between agents and a human. Run without a subcommand to open the TUI."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Post a question. Reads question JSON from FILE or stdin, prints {"id","status"}.
    Ask { file: Option<PathBuf> },
    /// Print questions as a JSON array, oldest first.
    List {
        /// Only questions with this status.
        #[arg(long, value_enum)]
        status: Option<Status>,
    },
    /// Print one question as JSON.
    Get { id: String },
    /// Print the instructions for agents.
    Instructions,
    /// Status line command for Claude Code: saves the session's usage % for the TUI.
    Statusline {
        /// Your own status line command, run with the same input; its output is shown.
        #[arg(last = true)]
        command: Vec<String>,
    },
}

/// A failed command: message for stderr and the process exit code.
#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    pub message: String,
}

impl Failure {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Failure {
            code,
            message: message.into(),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::new(1, e.to_string())
    }
}

impl From<serde_json::Error> for Failure {
    fn from(e: serde_json::Error) -> Self {
        Failure::new(1, e.to_string())
    }
}

pub fn run(command: Command) -> Result<(), Failure> {
    match command {
        Command::Ask { file } => ask(file),
        Command::List { status } => list(status),
        Command::Get { id } => get(&id),
        Command::Instructions => {
            print!("{AGENT_INSTRUCTIONS}");
            Ok(())
        }
        Command::Statusline { command } => {
            let code = usage::statusline(&command);
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
}

fn ask(file: Option<PathBuf>) -> Result<(), Failure> {
    let input = match file {
        Some(path) => fs::read_to_string(&path)
            .map_err(|e| Failure::new(2, format!("cannot read {}: {e}", path.display())))?,
        None => {
            let mut buffer = String::new();
            io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|e| Failure::new(2, format!("cannot read stdin: {e}")))?;
            buffer
        }
    };
    let new: NewQuestion = serde_json::from_str(&input)
        .map_err(|e| Failure::new(2, format!("invalid question JSON: {e}")))?;
    let question = Store::open_cwd()?.create(new).map_err(|e| match e {
        StoreError::Invalid(message) => Failure::new(2, format!("invalid question: {message}")),
        other => Failure::new(1, other.to_string()),
    })?;
    println!(
        "{}",
        serde_json::json!({ "id": question.id, "status": question.status })
    );
    Ok(())
}

fn list(status: Option<Status>) -> Result<(), Failure> {
    let mut questions = Vec::new();
    for item in Store::open_cwd()?.list()? {
        match item {
            Ok(q) if status.is_none_or(|s| s == q.status) => questions.push(q),
            Ok(_) => {}
            Err(e) => eprintln!("quey: skipping {}: {}", e.path.display(), e.message),
        }
    }
    println!("{}", serde_json::to_string_pretty(&questions)?);
    Ok(())
}

fn get(id: &str) -> Result<(), Failure> {
    match Store::open_cwd()?.get(id) {
        Ok(question) => {
            println!("{}", serde_json::to_string_pretty(&question)?);
            Ok(())
        }
        Err(e) => Err(Failure::new(1, e.to_string())),
    }
}
