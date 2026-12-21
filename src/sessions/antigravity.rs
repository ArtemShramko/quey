//! Antigravity CLI (`agy`) sessions.
//!
//! The process table says which sessions run in the folder. What a session is
//! doing and how much quota is left come from the payload `agy` passes to its
//! status line command, which `quey statusline` saves as
//! `~/.quey/usage/agy-<pid>.json`. Without that setup a row has no state.

use std::fs;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::{Agent, Proc, Session, State, Window, in_folder, usage};

/// Subcommands that manage the CLI instead of running a session.
const NOT_SESSIONS: [&str; 18] = [
    "acp",
    "agent",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "login",
    "logout",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "server",
    "update",
    "usage",
];
/// Flags that take a following argument, so their value is not mistaken for a
/// subcommand.
const VALUE_FLAGS: [&str; 18] = [
    "--add-dir",
    "--agent",
    "--conversation",
    "-r",
    "--resume",
    "--effort",
    "--hub-port",
    "--input-format",
    "--json-schema",
    "--log-file",
    "--mode",
    "--model",
    "--output-format",
    "--print-timeout",
    "--project",
    "--prompt-interactive",
    "-i",
    "--settings",
];
/// File times have coarser resolution than process start times.
const MTIME_SLACK_SECS: u64 = 2;
/// A status line command runs under `agy`, at most a shell or two below it.
const MAX_HOPS: usize = 6;

/// Live sessions whose folder is `root` or below it, oldest first.
pub(crate) fn sessions(
    procs: &[Proc],
    root: &Path,
    usage_dir: Option<&Path>,
    now: u64,
) -> Vec<Session> {
    let mut live: Vec<&Proc> = procs
        .iter()
        .filter(|p| is_session(p, procs, root))
        .collect();
    live.sort_by_key(|p| (p.start_time, p.pid));
    live.into_iter()
        .map(|process| {
            let report = usage_dir.and_then(|dir| read(dir, process));
            let text = |key: &str| {
                report
                    .as_ref()
                    .and_then(|r| r.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let waiting = report
                .as_ref()
                .and_then(|r| r.get("tool_confirmation_pending"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Session {
                agent: Agent::Antigravity,
                pid: process.pid,
                name: text("conversation_title"),
                state: if waiting {
                    State::Waiting
                } else {
                    state(&text("agent_state"))
                },
                usage: report
                    .as_ref()
                    .and_then(|r| r.get("quota"))
                    .map(|quota| windows(quota, now))
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// `agent_state` as the pane shows it. Known Antigravity states map to
/// Working / Idle / Waiting; any other word is shown as `agy` wrote it.
fn state(agent_state: &str) -> State {
    match agent_state.to_ascii_lowercase().as_str() {
        "idle" => State::Idle,
        "working" | "running" | "busy" | "tool_use" | "reviewing" => State::Working,
        "waiting" | "waiting_for_user" | "tool_confirmation_pending" => State::Waiting,
        _ => State::Other(agent_state.to_string()),
    }
}

fn is_agy(name: &str) -> bool {
    name == "agy" || name == "agy.exe"
}

fn is_session(process: &Proc, procs: &[Proc], root: &Path) -> bool {
    if !is_agy(&process.name) {
        return false;
    }
    if super::subcommand(&process.args, &VALUE_FLAGS).is_some_and(|arg| NOT_SESSIONS.contains(&arg))
    {
        return false;
    }
    let child_of_agy = process
        .parent
        .and_then(|parent| procs.iter().find(|p| p.pid == parent))
        .is_some_and(|parent| is_agy(&parent.name));
    if child_of_agy {
        return false;
    }
    process
        .cwd
        .as_deref()
        .is_some_and(|cwd| in_folder(root, cwd))
}

/// The capture for `process`, unless it predates the process: a file left by
/// an earlier process that had the same pid.
fn read(dir: &Path, process: &Proc) -> Option<Value> {
    let path = dir.join(format!("{}.json", file_name(process.pid)));
    let report: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    if report.get("pid")?.as_u64()? != u64::from(process.pid) {
        return None;
    }
    if let Some(started) = report.get("started_at") {
        return (started.as_u64()? == process.start_time).then_some(report);
    }
    // Older captures have no start time.
    let modified = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    if modified + MTIME_SLACK_SECS < process.start_time {
        return None;
    }
    Some(report)
}

/// One window per quota bucket that is in use and has not reset, in bucket
/// order. A bucket nothing has used yet, such as third-party models nobody
/// picked, says nothing. Workspace plans have no reset times, so use is told
/// by the fraction left, not by a reset time.
fn windows(quota: &Value, now: u64) -> Vec<Window> {
    let Some(buckets) = quota.as_object() else {
        return Vec::new();
    };
    let live: Vec<(&String, f64)> = buckets
        .iter()
        .filter_map(|(id, bucket)| {
            let remaining = bucket.get("remaining_fraction")?.as_f64()?;
            let reset = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
                .map(|time| time.timestamp());
            if remaining >= 1.0 || reset.is_some_and(|at| at <= now as i64) {
                return None;
            }
            Some((id, (1.0 - remaining).clamp(0.0, 1.0) * 100.0))
        })
        .collect();
    let group = |id: &str| {
        id.rsplit_once('-')
            .map_or("", |(group, _)| group)
            .to_string()
    };
    let groups: std::collections::HashSet<String> = live.iter().map(|(id, _)| group(id)).collect();
    let several = groups.len() > 1;
    live.into_iter()
        .map(|(id, used_percent)| Window {
            label: bucket_label(id, several),
            used_percent,
        })
        .collect()
}

/// `gemini-weekly` is `7d`, or `gemini 7d` when buckets of several groups
/// are shown.
fn bucket_label(id: &str, with_group: bool) -> String {
    let (group, period) = id.rsplit_once('-').unwrap_or(("", id));
    let period = match period {
        "hourly" => "1h",
        "daily" => "1d",
        "weekly" => "7d",
        "monthly" => "30d",
        other => other,
    };
    if with_group && !group.is_empty() {
        format!("{group} {period}")
    } else {
        period.to_string()
    }
}

fn file_name(pid: u32) -> String {
    format!("agy-{pid}")
}

/// True for the payload `agy` passes to its status line command.
pub(crate) fn is_payload(value: &Value) -> bool {
    value.get("product").and_then(Value::as_str) == Some("antigravity")
}

/// Saves the state, title and quota of one status line payload for the `agy`
/// process `pid`. The payload also carries the account's email address, which
/// is left out. Omitted `agent_state`, `conversation_title`, and `quota`
/// fields are preserved from the previous capture of the same process; an
/// omitted `tool_confirmation_pending` clears the pending flag.
pub(crate) fn capture(
    value: &Value,
    dir: &Path,
    pid: u32,
    start_time: Option<u64>,
) -> io::Result<bool> {
    let name = file_name(pid);
    let _lock = usage::lock(dir)?;
    let existing = fs::read(dir.join(format!("{name}.json")))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|old| {
            old.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
                && old.get("started_at").and_then(Value::as_u64) == start_time
        });
    let mut report = json!({ "product": "antigravity", "pid": pid });
    if let Some(started_at) = start_time {
        report["started_at"] = json!(started_at);
    }
    for key in ["agent_state", "conversation_title", "quota"] {
        if let Some(field) = value.get(key).filter(|v| !v.is_null()) {
            report[key] = field.clone();
        } else if let Some(field) = existing
            .as_ref()
            .and_then(|old| old.get(key))
            .filter(|v| !v.is_null())
        {
            report[key] = field.clone();
        }
    }
    if let Some(field) = value
        .get("tool_confirmation_pending")
        .filter(|v| !v.is_null())
    {
        report["tool_confirmation_pending"] = field.clone();
    }
    usage::write_if_changed(dir, &name, report)
}

/// The `agy` process this status line command runs under: `(pid, start_time)`.
pub(crate) fn owner() -> Option<(u32, u64)> {
    let mut system = System::new().ok()?;
    let pid = nearest_agy(std::process::id(), |pid| {
        let pid = Pid::from_u32(pid);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing(),
        );
        let process = system.process(pid)?;
        Some((
            process.name().to_string_lossy().into_owned(),
            process.parent().map(Pid::as_u32),
        ))
    })?;
    let start_time = system.process(Pid::from_u32(pid))?.start_time();
    Some((pid, start_time))
}

/// Walks up from `start` to the first process named `agy`. `lookup` gives a
/// process's name and parent.
fn nearest_agy(
    start: u32,
    mut lookup: impl FnMut(u32) -> Option<(String, Option<u32>)>,
) -> Option<u32> {
    let mut pid = start;
    for _ in 0..MAX_HOPS {
        let (name, parent) = lookup(pid)?;
        if is_agy(&name) {
            return Some(pid);
        }
        pid = parent?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::canonical;
    use std::path::PathBuf;
    use std::time::SystemTime;

    const FAR: &str = "2099-01-01T00:00:00Z";

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        usage: PathBuf,
        now: u64,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = canonical(tmp.path());
        let root = base.join("project");
        fs::create_dir_all(&root).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Fixture {
            _tmp: tmp,
            usage: base.join("usage"),
            root,
            now,
        }
    }

    impl Fixture {
        fn process(&self, pid: u32) -> Proc {
            Proc {
                pid,
                name: "agy".into(),
                cwd: Some(self.root.clone()),
                args: vec!["agy".into()],
                start_time: self.now - 60,
                ..Proc::default()
            }
        }

        fn report(&self, pid: u32, payload: Value) {
            assert!(is_payload(&payload));
            capture(&payload, &self.usage, pid, Some(self.now - 60)).unwrap();
        }

        fn scan(&self, procs: &[Proc]) -> Vec<Session> {
            sessions(procs, &self.root, Some(&self.usage), self.now)
        }
    }

    fn payload(agent_state: &str, extra: Value) -> Value {
        let mut value = json!({
            "product": "antigravity",
            "cwd": "/p",
            "email": "someone@example.com",
            "agent_state": agent_state,
            "quota": { "gemini-weekly": { "remaining_fraction": 0.75, "reset_time": FAR } },
        });
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    }

    #[test]
    fn state_title_and_quota_come_from_the_capture() {
        let f = fixture();
        f.report(
            1,
            payload(
                "initializing",
                json!({ "conversation_title": "Look around" }),
            ),
        );
        f.report(2, payload("working", json!({})));
        f.report(
            3,
            payload("working", json!({ "tool_confirmation_pending": true })),
        );
        f.report(4, payload("idle", json!({})));
        f.report(6, payload("tool_use", json!({})));
        f.report(7, payload("tool_confirmation_pending", json!({})));
        let rows = f.scan(&[
            f.process(1),
            f.process(2),
            f.process(3),
            f.process(4),
            f.process(5),
            f.process(6),
            f.process(7),
        ]);
        let states: Vec<_> = rows.iter().map(|s| (s.pid, s.state.clone())).collect();
        assert_eq!(
            states,
            vec![
                (1, State::Other("initializing".into())),
                (2, State::Working),
                (3, State::Waiting),
                (4, State::Idle),
                (5, State::Other(String::new())),
                (6, State::Working),
                (7, State::Waiting),
            ]
        );
        assert_eq!(rows[0].name, "Look around");
        assert_eq!(rows[0].agent, Agent::Antigravity);
        assert_eq!(rows[0].agent.label(), "agy");
        assert_eq!(
            rows[0].usage,
            vec![Window {
                label: "7d".into(),
                used_percent: 25.0
            }]
        );
        assert!(rows[4].usage.is_empty());
    }

    #[test]
    fn the_capture_leaves_out_the_email_address() {
        let f = fixture();
        let st = Some(f.now - 60);
        f.report(7, payload("idle", json!({})));
        let saved = fs::read_to_string(f.usage.join("agy-7.json")).unwrap();
        assert!(!saved.contains("example.com"), "{saved}");
        assert!(saved.contains("agent_state"));
        // The same report again writes nothing; a new state does.
        assert!(!capture(&payload("idle", json!({})), &f.usage, 7, st).unwrap());
        assert!(capture(&payload("working", json!({})), &f.usage, 7, st).unwrap());
    }

    #[test]
    fn partial_payload_preserves_prior_fields_only_for_same_process() {
        let f = fixture();
        let st1 = Some(f.now - 60);
        capture(
            &payload(
                "working",
                json!({
                    "conversation_title": "Keep me",
                    "tool_confirmation_pending": true
                }),
            ),
            &f.usage,
            9,
            st1,
        )
        .unwrap();
        // Partial update for same process: omits quota, title, and pending flag.
        capture(
            &json!({ "product": "antigravity", "agent_state": "idle" }),
            &f.usage,
            9,
            st1,
        )
        .unwrap();
        let row = &f.scan(&[f.process(9)])[0];
        assert_eq!(row.state, State::Idle);
        assert_eq!(row.name, "Keep me");
        assert_eq!(row.usage.len(), 1);

        // New process reusing pid 9 with a different start_time starts clean.
        let st2 = Some(f.now - 10);
        capture(
            &json!({ "product": "antigravity", "agent_state": "working" }),
            &f.usage,
            9,
            st2,
        )
        .unwrap();
        let newer = Proc {
            start_time: f.now - 10,
            ..f.process(9)
        };
        let row = &f.scan(&[newer])[0];
        assert_eq!(row.state, State::Working);
        assert_eq!(row.name, "");
        assert!(row.usage.is_empty());
    }

    #[test]
    fn buckets_past_their_reset_are_dropped_and_several_are_told_apart() {
        let f = fixture();
        let quota = json!({ "quota": {
            "claude-weekly": { "remaining_fraction": 0.5, "reset_time": FAR },
            "gemini-daily": { "remaining_fraction": 0.9, "reset_time": FAR },
            "gemini-weekly": { "remaining_fraction": 0.1, "reset_time": "2020-01-01T00:00:00Z" },
            "broken": { "reset_time": FAR },
        }});
        f.report(1, payload("idle", quota));
        let labels: Vec<_> = f.scan(&[f.process(1)])[0]
            .usage
            .iter()
            .map(|w| (w.label.clone(), w.used_percent.round() as u32))
            .collect();
        assert_eq!(
            labels,
            vec![("claude 7d".to_string(), 50), ("gemini 1d".to_string(), 10)]
        );
    }

    #[test]
    fn unused_buckets_are_left_out_and_one_group_needs_no_name() {
        let f = fixture();
        let quota = json!({ "quota": {
            "3p-5h": { "remaining_fraction": 1 },
            "3p-weekly": { "remaining_fraction": 1 },
            "gemini-5h": { "remaining_fraction": 0.4740386, "reset_time": FAR },
            "gemini-weekly": { "remaining_fraction": 0.57313865, "reset_time": FAR },
        }});
        f.report(1, payload("idle", quota));
        // Workspace plans have no reset times; a used bucket still shows.
        let workspace = json!({ "quota": {
            "teams-daily": { "remaining_fraction": 0.8 },
            "3p-daily": { "remaining_fraction": 1 },
        }});
        f.report(2, payload("idle", workspace));
        let rows = f.scan(&[f.process(1), f.process(2)]);
        let shown = |row: &Session| {
            let windows = row.usage.iter();
            windows
                .map(|w| format!("{} {:.0}%", w.label, w.used_percent))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&rows[0]), ["5h 53%", "7d 43%"]);
        assert_eq!(shown(&rows[1]), ["1d 20%"]);
    }

    #[test]
    fn a_fresh_capture_from_a_previous_owner_of_the_pid_is_ignored() {
        let f = fixture();
        f.report(1, payload("working", json!({})));
        let mut reused = f.process(1);
        reused.start_time = f.now - 1;
        let row = &f.scan(&[reused])[0];
        assert_eq!(row.state, State::Other(String::new()));
        assert!(row.usage.is_empty());
    }

    #[test]
    fn a_capture_older_than_the_process_is_ignored() {
        let f = fixture();
        f.report(1, payload("working", json!({})));
        let started_later = Proc {
            start_time: f.now + 600,
            ..f.process(1)
        };
        let rows = f.scan(&[started_later]);
        assert_eq!(rows[0].state, State::Other(String::new()));
        assert!(rows[0].usage.is_empty());
    }

    #[test]
    fn only_interactive_sessions_in_the_folder_are_listed() {
        let f = fixture();
        let with_args = |pid: u32, args: &[&str]| Proc {
            args: args.iter().map(|a| a.to_string()).collect(),
            ..f.process(pid)
        };
        let procs = [
            with_args(1, &["agy", "server", "run"]),
            with_args(2, &["agy", "--json", "usage"]),
            with_args(3, &["agy", "--model", "fast", "-c"]),
            Proc {
                parent: Some(3),
                ..f.process(4)
            },
            Proc {
                cwd: Some(f.root.parent().unwrap().to_path_buf()),
                ..f.process(5)
            },
            Proc {
                name: "node".into(),
                ..f.process(6)
            },
            f.process(7),
            with_args(8, &["agy", "--settings", "foo.json", "server", "run"]),
            with_args(9, &["agy", "--model", "usage", "-c"]),
            with_args(10, &["agy", "--model=usage", "server"]),
            with_args(11, &["agy", "-i", "update the docs"]),
            with_args(12, &["agy", "--", "help"]),
        ];
        let pids: Vec<_> = f.scan(&procs).iter().map(|s| s.pid).collect();
        assert_eq!(pids, vec![3, 7, 9, 11, 12]);
    }

    #[test]
    fn the_owner_is_the_nearest_agy_above_the_status_line_command() {
        let chain = |pid: u32| match pid {
            10 => Some(("quey".to_string(), Some(9))),
            9 => Some(("sh".to_string(), Some(8))),
            8 => Some(("agy".to_string(), Some(7))),
            7 => Some(("zsh".to_string(), Some(1))),
            1 => Some(("launchd".to_string(), None)),
            _ => None,
        };
        assert_eq!(nearest_agy(10, chain), Some(8));
        assert_eq!(nearest_agy(8, chain), Some(8));
        assert_eq!(nearest_agy(7, chain), None);
        assert_eq!(nearest_agy(99, chain), None);
    }
}
