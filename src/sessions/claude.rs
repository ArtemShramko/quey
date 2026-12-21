//! Claude Code sessions, from the per-process files it keeps in
//! `<config dir>/sessions/<pid>.json`.
//!
//! The file is not a documented interface, so only `pid` and `cwd` are
//! required and an unknown `status` is passed through as written.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Agent, Proc, Session, State, canonical, in_folder, usage};

const SESSIONS_DIR: &str = "sessions";
/// Claude writes `startedAt` a few seconds after its process starts. A
/// process that started later than this after it has reused the pid.
const START_SLACK_SECS: u64 = 5;

/// Every `sessions` directory a running Claude could be using: quey's own
/// config dir, the default one, and any `CLAUDE_CONFIG_DIR` a live process
/// carries. Two config dirs that share one directory count once.
pub(crate) fn session_dirs(
    own_config: Option<PathBuf>,
    home: Option<&Path>,
    procs: &[Proc],
) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    own_config
        .into_iter()
        .chain(home.map(|h| h.join(".claude")))
        .chain(procs.iter().filter_map(|p| p.claude_config_dir.clone()))
        .map(|config| canonical(&config.join(SESSIONS_DIR)))
        .filter(|dir| seen.insert(dir.clone()))
        .collect()
}

/// Live sessions whose folder is `root` or below it, oldest first.
pub(crate) fn sessions(
    session_dirs: &[PathBuf],
    procs: &[Proc],
    root: &Path,
    usage_dir: Option<&Path>,
    now: u64,
) -> Vec<Session> {
    let mut found: Vec<(u64, Session)> = Vec::new();
    for dir in session_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Some((started_at, session)) = load(&path, procs, root, usage_dir, now) else {
                continue;
            };
            if !found.iter().any(|(_, s)| s.pid == session.pid) {
                found.push((started_at, session));
            }
        }
    }
    found.sort_by_key(|(started_at, session)| (*started_at, session.pid));
    found.into_iter().map(|(_, session)| session).collect()
}

fn load(
    path: &Path,
    procs: &[Proc],
    root: &Path,
    usage_dir: Option<&Path>,
    now: u64,
) -> Option<(u64, Session)> {
    let value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let pid = u32::try_from(value.get("pid")?.as_u64()?).ok()?;
    let cwd = value.get("cwd")?.as_str()?;
    if !in_folder(root, Path::new(cwd)) {
        return None;
    }
    let process = procs.iter().find(|p| p.pid == pid)?;
    // Milliseconds since the epoch.
    let started_at = value.get("startedAt").and_then(Value::as_u64);
    if started_at.is_some_and(|ms| process.start_time > ms / 1000 + START_SLACK_SECS) {
        return None;
    }
    if started_at.is_none() {
        let modified = path
            .metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        if process.start_time > modified + START_SLACK_SECS {
            return None;
        }
    }
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let state = match text("status") {
        Some("busy") => State::Working,
        Some("idle") => State::Idle,
        Some("waiting") => State::Waiting,
        Some(other) => State::Other(other.to_string()),
        None => State::Other(String::new()),
    };
    let session_id = text("sessionId");
    let name = match (text("name"), session_id) {
        (Some(name), _) => name.to_string(),
        (None, Some(id)) => id.chars().take(8).collect(),
        (None, None) => String::new(),
    };
    let usage = match (usage_dir, session_id) {
        (Some(dir), Some(id)) => usage::read(dir, id, now),
        _ => Vec::new(),
    };
    let session = Session {
        agent: Agent::Claude,
        pid,
        name,
        state,
        usage,
    };
    Some((started_at.unwrap_or(0), session))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        config: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = canonical(tmp.path());
        let root = base.join("project");
        let config = base.join("claude");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(config.join(SESSIONS_DIR)).unwrap();
        Fixture {
            _tmp: tmp,
            root,
            config,
        }
    }

    impl Fixture {
        fn write(&self, pid: u32, cwd: &Path, extra: &str) {
            let body = format!(
                r#"{{"pid":{pid},"cwd":{},"startedAt":1000000{extra}}}"#,
                serde_json::to_string(cwd.to_str().unwrap()).unwrap()
            );
            fs::write(
                self.config.join(SESSIONS_DIR).join(format!("{pid}.json")),
                body,
            )
            .unwrap();
        }

        fn scan(&self, procs: &[Proc]) -> Vec<Session> {
            let dirs = session_dirs(Some(self.config.clone()), None, procs);
            sessions(&dirs, procs, &self.root, None, 0)
        }
    }

    fn live(pid: u32) -> Proc {
        Proc {
            pid,
            name: "claude".into(),
            start_time: 999,
            ..Proc::default()
        }
    }

    #[test]
    fn status_maps_to_state_and_unknown_is_kept() {
        let f = fixture();
        f.write(1, &f.root, r#","status":"busy","name":"one""#);
        f.write(2, &f.root, r#","status":"idle","name":"two""#);
        f.write(
            3,
            &f.root,
            r#","status":"waiting","waitingFor":"input needed""#,
        );
        f.write(
            4,
            &f.root,
            r#","status":"napping","sessionId":"abcdef0123456789""#,
        );
        f.write(5, &f.root, "");
        let rows = f.scan(&[live(1), live(2), live(3), live(4), live(5)]);
        let states: Vec<_> = rows.iter().map(|s| (s.pid, s.state.clone())).collect();
        assert_eq!(
            states,
            vec![
                (1, State::Working),
                (2, State::Idle),
                (3, State::Waiting),
                (4, State::Other("napping".into())),
                (5, State::Other(String::new())),
            ]
        );
        assert_eq!(rows[0].name, "one");
        assert_eq!(rows[3].name, "abcdef01");
        assert_eq!(rows[4].name, "");
        assert!(rows.iter().all(|s| s.agent == Agent::Claude));
    }

    #[test]
    fn only_sessions_in_the_folder_are_listed() {
        let f = fixture();
        f.write(1, &f.root.join("src"), r#","status":"busy""#);
        f.write(2, f.root.parent().unwrap(), r#","status":"busy""#);
        let pids: Vec<_> = f.scan(&[live(1), live(2)]).iter().map(|s| s.pid).collect();
        assert_eq!(pids, vec![1]);
    }

    #[test]
    fn dead_and_reused_pids_are_dropped() {
        let f = fixture();
        f.write(1, &f.root, r#","status":"busy""#);
        f.write(2, &f.root, r#","status":"busy""#);
        f.write(3, &f.root, r#","status":"busy""#);
        // 1 has no process, 2's process started long after the session did.
        let reused = Proc {
            start_time: 5000,
            ..live(2)
        };
        let pids: Vec<_> = f.scan(&[reused, live(3)]).iter().map(|s| s.pid).collect();
        assert_eq!(pids, vec![3]);
    }

    #[test]
    fn a_legacy_record_cannot_follow_a_reused_pid() {
        let f = fixture();
        let path = f.config.join(SESSIONS_DIR).join("1.json");
        fs::write(&path, serde_json::json!({"pid":1,"cwd":f.root}).to_string()).unwrap();
        assert_eq!(f.scan(&[live(1)]).len(), 1);
        fs::File::open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        assert!(f.scan(&[live(1)]).is_empty());
    }

    #[test]
    fn unreadable_files_are_skipped() {
        let f = fixture();
        let dir = f.config.join(SESSIONS_DIR);
        fs::write(dir.join("1.json"), "{ not json").unwrap();
        fs::write(dir.join("2.json"), r#"{"pid":"two","cwd":"/"}"#).unwrap();
        fs::write(dir.join("3.key"), "secret").unwrap();
        f.write(4, &f.root, r#","status":"idle""#);
        let pids: Vec<_> = f
            .scan(&[live(1), live(2), live(3), live(4)])
            .iter()
            .map(|s| s.pid)
            .collect();
        assert_eq!(pids, vec![4]);
    }

    #[cfg(unix)]
    #[test]
    fn config_dirs_sharing_one_sessions_dir_list_a_session_once() {
        let f = fixture();
        f.write(1, &f.root, r#","status":"busy""#);
        let second = f.config.parent().unwrap().join("claude2");
        fs::create_dir(&second).unwrap();
        std::os::unix::fs::symlink(f.config.join(SESSIONS_DIR), second.join(SESSIONS_DIR)).unwrap();
        let proc = Proc {
            claude_config_dir: Some(second),
            ..live(1)
        };
        let dirs = session_dirs(Some(f.config.clone()), None, std::slice::from_ref(&proc));
        assert_eq!(dirs.len(), 1);
        assert_eq!(sessions(&dirs, &[proc], &f.root, None, 0).len(), 1);
    }

    #[test]
    fn usage_comes_from_the_capture_for_the_session_id() {
        let f = fixture();
        let usage_dir = f.config.join("usage");
        let input = br#"{"session_id":"sid-1","rate_limits":{"five_hour":{"used_percentage":42,"resets_at":9000}}}"#;
        usage::capture(input, &usage_dir).unwrap();
        f.write(1, &f.root, r#","status":"busy","sessionId":"sid-1""#);
        let dirs = session_dirs(Some(f.config.clone()), None, &[]);
        let rows = sessions(&dirs, &[live(1)], &f.root, Some(&usage_dir), 100);
        assert_eq!(rows[0].usage.len(), 1);
        assert_eq!(rows[0].usage[0].label, "5h");
        assert_eq!(rows[0].usage[0].used_percent, 42.0);
    }
}
