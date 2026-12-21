//! What agents report through their status line command.
//!
//! Claude Code keeps no usage figures on disk, and Antigravity keeps neither
//! its state nor its quota in a readable place. Both pass them to the status
//! line command on stdin, so `quey statusline` saves them under
//! `~/.quey/usage/` and the TUI reads them back.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::{Window, antigravity};
use crate::store::{QUEUE_DIR, now};

const USAGE_DIR: &str = "usage";
/// Claude's longest limit window is seven days.
const MAX_AGE: Duration = Duration::from_secs(8 * 24 * 60 * 60);
/// Status line keys and the labels the pane shows for them.
const WINDOWS: [(&str, &str); 2] = [("five_hour", "5h"), ("seven_day", "7d")];

pub fn dir(home: &Path) -> PathBuf {
    home.join(QUEUE_DIR).join(USAGE_DIR)
}

/// `quey statusline`: saves the usage from stdin, then runs `command`, if
/// any, as the visible status line. Returns the process exit code. Its own
/// failures are silent, because a failing status line disturbs the session.
pub fn statusline(command: &[String]) -> i32 {
    let mut input = Vec::new();
    let _ = io::stdin().read_to_end(&mut input);
    if let Some(home) = std::env::home_dir() {
        let _ = capture(&input, &dir(&home));
    }
    let Some((program, args)) = command.split_first() else {
        return 0;
    };
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
    else {
        return 0;
    };
    if let Some(mut stdin) = child.stdin.take() {
        // The command may exit without reading its input.
        let _ = stdin.write_all(&input);
    }
    child.wait().ok().and_then(|s| s.code()).unwrap_or(0)
}

/// Saves what one status line input reports. Returns whether a file was
/// written; input that reports nothing leaves the last capture in place.
pub fn capture(input: &[u8], dir: &Path) -> io::Result<bool> {
    let Ok(value) = serde_json::from_slice::<Value>(input) else {
        return Ok(false);
    };
    if antigravity::is_payload(&value) {
        return match antigravity::owner() {
            Some((pid, start_time)) => antigravity::capture(&value, dir, pid, Some(start_time)),
            None => Ok(false),
        };
    }
    let Some(session_id) = value.get("session_id").and_then(Value::as_str) else {
        return Ok(false);
    };
    let Some(limits) = value.get("rate_limits").filter(|v| v.is_object()) else {
        return Ok(false);
    };
    if !is_safe_id(session_id)
        || !WINDOWS
            .iter()
            .any(|(key, _)| limits[key]["used_percentage"].is_number())
    {
        return Ok(false);
    }
    let _lock = lock(dir)?;
    let stored = json!({ "session_id": session_id, "rate_limits": limits });
    write_if_changed(dir, session_id, stored)
}

/// Serialize partial updates with one another and with startup cleanup.
pub(crate) fn lock(dir: &Path) -> io::Result<File> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    let lock = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join(".lock"))?;
    lock.lock()?;
    Ok(lock)
}

/// Writes `report` as `<name>.json` with the time added, unless the file
/// already says the same. The status line runs on every update, so most
/// calls change nothing.
pub(crate) fn write_if_changed(dir: &Path, name: &str, mut report: Value) -> io::Result<bool> {
    let final_path = dir.join(format!("{name}.json"));
    let unchanged = fs::read(&final_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|mut old| {
            if let Some(fields) = old.as_object_mut() {
                fields.remove("captured_at");
            }
            old == report
        });
    if unchanged {
        return Ok(false);
    }
    report["captured_at"] = json!(now());
    let mut bytes = serde_json::to_vec_pretty(&report)?;
    bytes.push(b'\n');
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&bytes)?;
    tmp.persist(final_path).map_err(|e| e.error)?;
    Ok(true)
}

/// The windows session `session_id` last reported, minus any that have reset.
pub fn read(dir: &Path, session_id: &str, now: u64) -> Vec<Window> {
    if !is_safe_id(session_id) {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(dir.join(format!("{session_id}.json"))) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    WINDOWS
        .iter()
        .filter_map(|(key, label)| {
            let window = value.get("rate_limits")?.get(key)?;
            let used_percent = window.get("used_percentage")?.as_f64()?;
            let reset = window.get("resets_at").and_then(Value::as_u64);
            if reset.is_some_and(|at| at <= now) {
                return None;
            }
            Some(Window {
                label: label.to_string(),
                used_percent,
            })
        })
        .collect()
}

/// Expire only Quey reports. Live Antigravity sessions can keep their
/// last state and quota for longer than the Claude limit window.
pub(crate) fn prune(dir: &Path, live: impl Fn(u32) -> bool) {
    if !dir.is_dir() || dir.is_symlink() {
        return;
    }
    let Ok(_lock) = lock(dir) else { return };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json")
            || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > MAX_AGE);
        if !old {
            continue;
        }
        let Some(name) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| is_safe_id(s))
        else {
            continue;
        };
        let Some(report) = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        if !report["captured_at"].is_string() {
            continue;
        }
        let expired = if antigravity::is_payload(&report) {
            report["pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .is_some_and(|pid| name == format!("agy-{pid}") && !live(pid))
        } else {
            report["session_id"] == name && report["rate_limits"].is_object()
        };
        if expired {
            let _ = fs::remove_file(path);
        }
    }
}

/// The id becomes a file name, so it must not be able to leave the directory.
fn is_safe_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = r#"{"session_id":"abc-123","cwd":"/p","rate_limits":{"five_hour":{"used_percentage":42.4,"resets_at":2000},"seven_day":{"used_percentage":18,"resets_at":9000}}}"#;

    #[test]
    fn capture_then_read_returns_both_windows() {
        let dir = tempfile::tempdir().unwrap();
        assert!(capture(INPUT.as_bytes(), dir.path()).unwrap());
        let windows = read(dir.path(), "abc-123", 1000);
        assert_eq!(
            windows,
            vec![
                Window {
                    label: "5h".into(),
                    used_percent: 42.4
                },
                Window {
                    label: "7d".into(),
                    used_percent: 18.0
                },
            ]
        );
    }

    #[test]
    fn a_window_past_its_reset_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        capture(INPUT.as_bytes(), dir.path()).unwrap();
        let windows = read(dir.path(), "abc-123", 2000);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "7d");
    }

    #[test]
    fn input_without_limits_keeps_the_last_capture() {
        let dir = tempfile::tempdir().unwrap();
        capture(INPUT.as_bytes(), dir.path()).unwrap();
        let later = br#"{"session_id":"abc-123","cwd":"/p"}"#;
        assert!(!capture(later, dir.path()).unwrap());
        let empty = br#"{"session_id":"abc-123","rate_limits":{}}"#;
        assert!(!capture(empty, dir.path()).unwrap());
        assert_eq!(read(dir.path(), "abc-123", 0).len(), 2);
    }

    #[test]
    fn unusable_input_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let usage = dir.path().join("usage");
        for input in [
            "not json",
            r#"{"rate_limits":{}}"#,
            r#"{"session_id":"../escape","rate_limits":{}}"#,
            r#"{"session_id":"","rate_limits":{}}"#,
            r#"{"session_id":"a","rate_limits":null}"#,
        ] {
            assert!(!capture(input.as_bytes(), &usage).unwrap(), "{input}");
        }
        assert!(!usage.exists());
        assert!(read(dir.path(), "../escape", 0).is_empty());
    }

    #[test]
    fn pruning_only_removes_expired_captures() {
        let dir = tempfile::tempdir().unwrap();
        capture(INPUT.as_bytes(), dir.path()).unwrap();
        antigravity::capture(&json!({"agent_state":"working"}), dir.path(), 42, Some(1)).unwrap();
        let active = dir.path().join("agy-42.json");
        let old = dir.path().join("abc-123.json");
        let unrelated = dir.path().join("notes.json");
        fs::write(&unrelated, "{}").unwrap();
        for path in [&old, &unrelated, &active] {
            File::open(path)
                .unwrap()
                .set_modified(SystemTime::now() - MAX_AGE * 2)
                .unwrap();
        }
        prune(dir.path(), |pid| pid == 42);
        assert!(!old.exists());
        assert!(unrelated.exists());
        assert!(active.exists());
        prune(dir.path(), |_| false);
        assert!(!active.exists());
    }

    #[test]
    fn prune_keeps_recent_captures() {
        let dir = tempfile::tempdir().unwrap();
        capture(INPUT.as_bytes(), dir.path()).unwrap();
        prune(dir.path(), |_| false);
        assert_eq!(read(dir.path(), "abc-123", 0).len(), 2);
    }
}
