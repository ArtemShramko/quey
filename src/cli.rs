//! The agent-facing commands (ask, list, get, wait, drop, instructions) and
//! the status line hook for Claude Code and Antigravity CLI.

use std::fmt::Display;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};

use crate::model::{NewQuestion, Question, Status};
use crate::sessions::usage;
use crate::store::{Store, StoreError};

/// How often `quey wait` rereads the questions.
const WAIT_POLL: Duration = Duration::from_millis(250);

/// The read-only guide printed by `quey instructions`.
pub const AGENT_INSTRUCTIONS: &str = include_str!("../AGENTS.md");

#[derive(Parser)]
#[command(
    name = "quey",
    version,
    about = "Q&A queue between agents and a human. Run without a subcommand to open the TUI."
)]
pub struct Cli {
    /// Project directory containing .quey/ (overrides QUEY_DIR and upward search).
    #[arg(short = 'C', long = "dir", global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,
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
    /// Wait until one or more questions are answered and print them as JSON.
    Wait {
        /// Question id(s) to wait for.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Return as soon as any listed question is answered.
        #[arg(long)]
        any: bool,
        /// Stop after SECONDS with exit code 3 if still unanswered.
        #[arg(long, value_name = "SECONDS")]
        timeout: Option<u64>,
    },
    /// Remove an unanswered question. Refuses if already answered.
    Drop { id: String },
    /// Print the instructions for agents.
    Instructions,
    /// Status line command for Claude Code and Antigravity CLI: saves state/usage for the TUI.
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

pub fn run(command: Command, dir: Option<&Path>) -> Result<(), Failure> {
    match command {
        Command::Ask { file } => ask(file, dir),
        Command::List { status } => list(status, dir),
        Command::Get { id } => get(&id, dir),
        Command::Wait { ids, any, timeout } => wait(&ids, any, timeout, dir),
        Command::Drop { id } => drop_question(&id, dir),
        Command::Instructions => out(AGENT_INSTRUCTIONS.trim_end()),
        Command::Statusline { command } => {
            let code = usage::statusline(&command);
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
}

fn ask(file: Option<PathBuf>, dir: Option<&Path>) -> Result<(), Failure> {
    let input = match file {
        Some(path) => fs::read_to_string(&path)
            .map_err(|e| Failure::new(1, format!("cannot read {}: {e}", path.display())))?,
        None => {
            let mut buffer = String::new();
            io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|e| Failure::new(1, format!("cannot read stdin: {e}")))?;
            buffer
        }
    };
    let new: NewQuestion = serde_json::from_str(&input)
        .map_err(|e| Failure::new(2, format!("invalid question JSON: {e}")))?;
    let question = Store::resolve(dir)?.create(new).map_err(|e| match e {
        StoreError::Invalid(message) => Failure::new(2, format!("invalid question: {message}")),
        other => Failure::new(1, other.to_string()),
    })?;
    out(serde_json::json!({ "id": question.id, "status": question.status }))
}

fn list(status: Option<Status>, dir: Option<&Path>) -> Result<(), Failure> {
    let mut questions = Vec::new();
    for item in Store::resolve(dir)?.list()? {
        match item {
            Ok(q) if status.is_none_or(|s| s == q.status) => questions.push(q),
            Ok(_) => {}
            Err(e) => eprintln!("quey: skipping {}: {}", e.path.display(), e.message),
        }
    }
    out(serde_json::to_string_pretty(&questions)?)
}

fn get(id: &str, dir: Option<&Path>) -> Result<(), Failure> {
    match Store::resolve(dir)?.get(id) {
        Ok(question) => out(serde_json::to_string_pretty(&question)?),
        Err(e) => Err(Failure::new(1, e.to_string())),
    }
}

fn wait(
    ids: &[String],
    any: bool,
    timeout: Option<u64>,
    dir: Option<&Path>,
) -> Result<(), Failure> {
    let store = Store::resolve(dir)?;
    let started = Instant::now();
    let timeout = timeout.map(Duration::from_secs);
    loop {
        let questions = ids
            .iter()
            .map(|id| store.get(id))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| Failure::new(1, e.to_string()))?;
        if any {
            if let Some(question) = questions.iter().find(|q| q.is_answered()) {
                return out(serde_json::to_string_pretty(question)?);
            }
        } else if questions.iter().all(Question::is_answered) {
            return match questions.as_slice() {
                [question] => out(serde_json::to_string_pretty(question)?),
                all => out(serde_json::to_string_pretty(all)?),
            };
        }
        let left = timeout.map(|limit| limit.saturating_sub(started.elapsed()));
        if left == Some(Duration::ZERO) {
            let pending: Vec<&str> = questions
                .iter()
                .filter(|q| !q.is_answered())
                .map(|q| q.id.as_str())
                .collect();
            return Err(Failure::new(
                3,
                format!("timed out waiting for {}", pending.join(", ")),
            ));
        }
        thread::sleep(left.map_or(WAIT_POLL, |left| left.min(WAIT_POLL)));
    }
}

fn drop_question(id: &str, dir: Option<&Path>) -> Result<(), Failure> {
    match Store::resolve(dir)?.drop_posed(id) {
        Ok(()) => out(serde_json::json!({ "id": id, "status": "dropped" })),
        Err(e) => Err(Failure::new(1, e.to_string())),
    }
}

/// Writes `text` and a newline to stdout. A reader that has gone away, as with
/// `quey list | head`, ends the command quietly instead of with a panic.
fn out(text: impl Display) -> Result<(), Failure> {
    let mut stdout = io::stdout().lock();
    match writeln!(stdout, "{text}").and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => Err(Failure::new(1, format!("cannot write output: {e}"))),
    }
}
