//! Claude, Codex and Antigravity CLI sessions running in the project folder.
//!
//! `Watcher` reads the OS process table and the agents' own files. The
//! per-agent modules take plain `Proc` data, so their tests need no live
//! processes.

mod antigravity;
mod claude;
mod codex;
mod focus;
pub mod usage;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Antigravity,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Antigravity => "agy",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Working,
    Idle,
    /// Blocked on the human: a permission prompt or a question.
    Waiting,
    /// A status this version does not know, shown as the agent wrote it.
    Other(String),
}

impl State {
    pub fn label(&self) -> &str {
        match self {
            State::Working => "working",
            State::Idle => "idle",
            State::Waiting => "waiting",
            State::Other(status) => status,
        }
    }
}

/// One subscription limit window, e.g. `5h` at 42 %.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub label: String,
    pub used_percent: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub agent: Agent,
    pub pid: u32,
    pub name: String,
    pub state: State,
    pub usage: Vec<Window>,
}

/// What the agent modules need to know about a live process.
#[derive(Debug, Clone, Default)]
pub(crate) struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    pub name: String,
    pub cwd: Option<PathBuf>,
    pub args: Vec<String>,
    /// Seconds since the epoch.
    pub start_time: u64,
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
}

pub struct Watcher {
    root: PathBuf,
    home: Option<PathBuf>,
    system: System,
    codex: codex::Cache,
}

impl Watcher {
    /// Watches sessions whose working folder is `root` or below it. Fails
    /// when this platform gives no access to the process table.
    pub fn new(root: &Path) -> Result<Watcher, String> {
        Ok(Watcher {
            root: canonical(root),
            home: std::env::home_dir(),
            system: System::new().map_err(|e| e.to_string())?,
            codex: codex::Cache::default(),
        })
    }

    /// Removes usage files no live session can still be reporting.
    pub fn prune_usage(&self) {
        if let Some(home) = &self.home {
            usage::prune(&usage::dir(home), |pid| {
                self.system.process(Pid::from_u32(pid)).is_some()
            });
        }
    }

    /// Claude, Codex, then Antigravity sessions, each oldest first.
    pub fn scan(&mut self) -> Vec<Session> {
        let procs = self.refresh();
        let now = now();
        let own_config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        let session_dirs = claude::session_dirs(own_config, self.home.as_deref(), &procs);
        let usage_dir = self.home.as_deref().map(usage::dir);
        let mut sessions =
            claude::sessions(&session_dirs, &procs, &self.root, usage_dir.as_deref(), now);
        sessions.extend(codex::sessions(
            &procs,
            &self.root,
            self.home.as_deref(),
            &mut self.codex,
            now,
        ));
        sessions.extend(antigravity::sessions(
            &procs,
            &self.root,
            usage_dir.as_deref(),
            now,
        ));
        sessions
    }

    /// Brings the terminal that hosts session `pid` to the front.
    pub fn focus(&mut self, pid: u32) -> Result<(), String> {
        let target = Pid::from_u32(pid);
        let started = self.system.process(target).map(|p| p.start_time());
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        let Some(process) = self
            .system
            .process(target)
            .filter(|p| Some(p.start_time()) == started)
        else {
            return Err(format!("session {pid} is no longer running"));
        };
        let env: Vec<(String, String)> = process
            .environ()
            .iter()
            .filter_map(|var| {
                let (key, value) = var.to_str()?.split_once('=')?;
                Some((key.to_string(), value.to_string()))
            })
            .collect();
        let custom = std::env::var("QUEY_FOCUS").ok();
        if let Some(command) = focus::command(&env, custom.as_deref()) {
            return focus::run(&command, &env, pid);
        }
        match self.app_bundle(pid) {
            // Raising the app quey is already in would do nothing.
            Some(bundle) if Some(&bundle) != self.app_bundle(std::process::id()).as_ref() => {
                focus::activate_app(&bundle)
            }
            _ => Err(focus::NO_TARGET.to_string()),
        }
    }

    /// The macOS app that hosts process `pid`, found through its ancestors.
    fn app_bundle(&self, pid: u32) -> Option<PathBuf> {
        let mut exes = Vec::new();
        let mut next = Some(pid);
        for _ in 0..64 {
            let Some(current) = next else {
                break;
            };
            let process = self.system.process(Pid::from_u32(current));
            exes.extend(process.and_then(|p| p.exe()).map(Path::to_path_buf));
            // Terminals start the shell through `login`, which runs as root;
            // the process table does not give the parent of a root process.
            next = process
                .and_then(|p| p.parent())
                .map(Pid::as_u32)
                .or_else(|| focus::parent_pid(current));
        }
        focus::app_bundle(&exes)
    }

    fn refresh(&mut self) -> Vec<Proc> {
        let kind = ProcessRefreshKind::nothing()
            .with_cwd(UpdateKind::OnlyIfNotSet)
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_environ(UpdateKind::OnlyIfNotSet)
            .without_tasks();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        self.system
            .processes()
            .iter()
            .map(|(pid, process)| {
                let var = |key: &str| {
                    process.environ().iter().find_map(|entry| {
                        let (name, value) = entry.to_str()?.split_once('=')?;
                        if name != key || value.is_empty() {
                            return None;
                        }
                        let path = Path::new(value);
                        if path.is_absolute() {
                            Some(path.to_path_buf())
                        } else {
                            Some(process.cwd()?.join(path))
                        }
                    })
                };
                Proc {
                    pid: pid.as_u32(),
                    parent: process.parent().map(Pid::as_u32),
                    name: process.name().to_string_lossy().into_owned(),
                    cwd: process.cwd().map(Path::to_path_buf),
                    args: process
                        .cmd()
                        .iter()
                        .map(|arg| arg.to_string_lossy().into_owned())
                        .collect(),
                    start_time: process.start_time(),
                    claude_config_dir: var("CLAUDE_CONFIG_DIR"),
                    codex_home: var("CODEX_HOME"),
                }
            })
            .collect()
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) use crate::store::canonical;

/// First positional argument, ignoring option values and literal prompts after `--`.
fn subcommand<'a>(args: &'a [String], value_flags: &[&str]) -> Option<&'a str> {
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--" {
            return None;
        }
        if !arg.starts_with('-') {
            return Some(arg);
        }
        if value_flags.contains(&arg.as_str()) {
            args.next();
        }
    }
    None
}

/// True when `path` is `root` or below it. `root` must be canonical.
pub(crate) fn in_folder(root: &Path, path: &Path) -> bool {
    canonical(path).starts_with(root)
}

/// `5h`, `7d` and the like for a limit window of `minutes`.
pub(crate) fn window_label(minutes: u64) -> String {
    if minutes == 0 {
        String::new()
    } else if minutes.is_multiple_of(1440) {
        format!("{}d", minutes / 1440)
    } else if minutes.is_multiple_of(60) {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_labels_use_the_largest_whole_unit() {
        assert_eq!(window_label(300), "5h");
        assert_eq!(window_label(10080), "7d");
        assert_eq!(window_label(90), "90m");
        assert_eq!(window_label(0), "");
    }

    #[test]
    fn in_folder_accepts_the_root_and_its_children_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path());
        std::fs::create_dir(root.join("src")).unwrap();
        assert!(in_folder(&root, &root));
        assert!(in_folder(&root, &root.join("src")));
        assert!(!in_folder(&root, root.parent().unwrap()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_hosting_app_is_found_past_a_root_owned_parent() {
        // `launchd` (pid 1, root) is an ancestor of every process, so the walk
        // from here ends there only if it gets past root-owned parents.
        let mut watcher = Watcher::new(Path::new(".")).unwrap();
        watcher.refresh();
        let mut chain = vec![std::process::id()];
        while let Some(parent) = watcher
            .system
            .process(Pid::from_u32(*chain.last().unwrap()))
            .and_then(|p| p.parent())
            .map(Pid::as_u32)
            .or_else(|| focus::parent_pid(*chain.last().unwrap()))
        {
            chain.push(parent);
            assert!(chain.len() < 64, "{chain:?}");
        }
        assert_eq!(chain.last(), Some(&1), "{chain:?}");
    }

    #[test]
    #[cfg(unix)]
    fn a_process_that_exited_since_the_scan_cannot_be_focused() {
        let mut child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut watcher = Watcher::new(Path::new(".")).unwrap();
        let pid = child.id();
        let scanned = watcher.refresh();
        child.wait().unwrap();
        assert!(scanned.iter().any(|p| p.pid == pid));
        assert_eq!(
            watcher.focus(pid),
            Err(format!("session {pid} is no longer running"))
        );
    }

    #[test]
    fn the_watcher_sees_its_own_process() {
        let mut watcher = Watcher::new(Path::new(".")).unwrap();
        let procs = watcher.refresh();
        let me = procs
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("own pid in the process table");
        assert!(me.start_time > 0);
        assert!(me.cwd.is_some());
    }
}
