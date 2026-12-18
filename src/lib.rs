//! quey: a per-project Q&A queue between agents and a human.
//!
//! Agents post questions with the CLI, the human answers them in the TUI,
//! agents read the answers back with the CLI. Each question is one JSON file
//! under `./.quey/questions/`.

pub mod cli;
pub mod model;
pub mod sessions;
pub mod store;
pub mod tui;
