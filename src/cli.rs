//! The agent-facing commands (ask, list, get, wait, drop, instructions) and
//! the status line hook for Claude Code and Antigravity CLI.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};

use crate::model::{NewQuestion, Question, Status};
use crate::sessions::usage;
use crate::store::{FileStamp, Store, StoreError};

/// How often `quey wait` checks file metadata for changes.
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
    /// Delete an unanswered question. Refuses if already answered.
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
    println!(
        "{}",
        serde_json::json!({ "id": question.id, "status": question.status })
    );
    Ok(())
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
    println!("{}", serde_json::to_string_pretty(&questions)?);
    Ok(())
}

fn get(id: &str, dir: Option<&Path>) -> Result<(), Failure> {
    match Store::resolve(dir)?.get(id) {
        Ok(question) => {
            println!("{}", serde_json::to_string_pretty(&question)?);
            Ok(())
        }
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
    let deadline = timeout.map(|secs| Instant::now() + Duration::from_secs(secs));
    let mut watched: Vec<(String, FileStamp, Question)> = Vec::with_capacity(ids.len());
    for id in ids {
        let stamp = store
            .stamp(id)
            .map_err(|e| Failure::new(1, e.to_string()))?;
        let question = store.get(id).map_err(|e| Failure::new(1, e.to_string()))?;
        watched.push((id.clone(), stamp, question));
    }

    loop {
        if any {
            if let Some((_, _, question)) = watched.iter().find(|(_, _, q)| q.is_answered()) {
                println!("{}", serde_json::to_string_pretty(question)?);
                return Ok(());
            }
        } else if watched.iter().all(|(_, _, q)| q.is_answered()) {
            if watched.len() == 1 {
                println!("{}", serde_json::to_string_pretty(&watched[0].2)?);
            } else {
                let answers: Vec<&Question> = watched.iter().map(|(_, _, q)| q).collect();
                println!("{}", serde_json::to_string_pretty(&answers)?);
            }
            return Ok(());
        }

        let sleep_for = match deadline {
            Some(at) => {
                let now = Instant::now();
                if now >= at {
                    let pending: Vec<&str> = watched
                        .iter()
                        .filter(|(_, _, q)| !q.is_answered())
                        .map(|(id, _, _)| id.as_str())
                        .collect();
                    return Err(Failure::new(
                        3,
                        format!("timed out waiting for {}", pending.join(", ")),
                    ));
                }
                (at - now).min(WAIT_POLL)
            }
            None => WAIT_POLL,
        };
        thread::sleep(sleep_for);

        for (id, stamp, question) in &mut watched {
            if question.is_answered() {
                continue;
            }
            let current = store
                .stamp(id)
                .map_err(|e| Failure::new(1, e.to_string()))?;
            if current != *stamp {
                *question = store.get(id).map_err(|e| Failure::new(1, e.to_string()))?;
                *stamp = current;
            }
        }
    }
}

fn drop_question(id: &str, dir: Option<&Path>) -> Result<(), Failure> {
    match Store::resolve(dir)?.drop_posed(id) {
        Ok(()) => {
            println!("{}", serde_json::json!({ "id": id, "status": "dropped" }));
            Ok(())
        }
        Err(e) => Err(Failure::new(1, e.to_string())),
    }
}
