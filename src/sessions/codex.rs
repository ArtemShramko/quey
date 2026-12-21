//! Codex CLI sessions: live `codex` processes, each matched to the rollout
//! file it is writing under `<CODEX_HOME>/sessions/`.
//!
//! Codex keeps no list of running sessions, so the process table says what is
//! running and the rollout says what it is doing and how much it has used.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::{Agent, Proc, Session, State, Window, canonical, in_folder, window_label};

/// Subcommands that serve other programs instead of running a session.
const SERVER_MODES: [&str; 5] = [
    "app-server",
    "exec-server",
    "remote-control",
    "mcp-server",
    "mcp",
];
/// Options that take a value, so the value is not read as a subcommand.
const VALUE_FLAGS: [&str; 21] = [
    "-c",
    "--config",
    "-p",
    "--profile",
    "-m",
    "--model",
    "-C",
    "--cd",
    "-s",
    "--sandbox",
    "-a",
    "--ask-for-approval",
    "-i",
    "--image",
    "--add-dir",
    "--enable",
    "--disable",
    "--env",
    "--local-provider",
    "--remote",
    "--remote-auth-token-env",
];
const FIRST_CHUNK: u64 = 64 * 1024;
/// How far back a first read looks for usage once the turn state is known.
const USAGE_SEARCH: u64 = 1024 * 1024;
/// The first line holds the session's base instructions and runs to tens of KB.
const MAX_META_LINE: u64 = 4 * 1024 * 1024;
/// Codex creates its first thread at most this long after it starts.
const THREAD_START_SECS: u64 = 15;
/// File times have coarser resolution than process start times.
const MTIME_SLACK_SECS: u64 = 2;

#[derive(Default)]
pub(crate) struct Cache {
    meta: HashMap<PathBuf, Meta>,
    tails: HashMap<PathBuf, Tail>,
    /// The process each thread was last shown for, and the scan time.
    owners: HashMap<PathBuf, (u32, u64)>,
    /// For each process (pid, start time) that has shared its folder:
    /// `u64::MAX` while it does, then the time of its first scan alone.
    peered: HashMap<(u32, u64), u64>,
}

#[derive(Clone)]
struct Meta {
    id: String,
    cwd: PathBuf,
    created: u64,
    /// Started in the CLI: not a subagent, desktop or IDE thread.
    cli: bool,
    /// Started by `codex exec`.
    exec: bool,
}

/// What a rollout says so far, and how much of it has been read.
#[derive(Clone, Default)]
struct Tail {
    read_to: u64,
    working: bool,
    limits: Vec<Limit>,
}

#[derive(Clone, Copy)]
struct Limit {
    used_percent: f64,
    window_minutes: u64,
    resets_at: Option<u64>,
}

struct Rollout {
    path: PathBuf,
    modified: u64,
    len: u64,
}

/// Live sessions whose folder is `root` or below it, oldest first.
pub(crate) fn sessions(
    procs: &[Proc],
    root: &Path,
    home: Option<&Path>,
    cache: &mut Cache,
    now: u64,
) -> Vec<Session> {
    let live: Vec<_> = procs
        .iter()
        .filter(|p| is_session(p, procs, root))
        .map(|p| {
            let codex_home = p.codex_home.clone();
            let codex_home = codex_home.or_else(|| home.map(|h| h.join(".codex")));
            let codex_home = codex_home.map(|h| canonical(&h));
            (p, codex_home, p.cwd.as_deref().map(canonical))
        })
        .collect();
    let mut listings: HashMap<PathBuf, Vec<Rollout>> = HashMap::new();
    let mut rows = Vec::new();
    for (process, codex_home, cwd) in &live {
        let home_cwd = (codex_home, cwd);
        let mut session = Session {
            agent: Agent::Codex,
            pid: process.pid,
            name: String::new(),
            state: State::Other(String::new()),
            usage: Vec::new(),
        };
        if let (Some(codex_home), Some(cwd)) = (codex_home, cwd) {
            // Write times cannot tell apart processes that share a folder, so
            // there a thread goes to the only one that had just started when
            // it was created. A row that stays unmatched shows no state.
            let exec = is_exec(process);
            let peers: Vec<&Proc> = live
                .iter()
                .filter(|(p, h, c)| {
                    p.pid != process.pid && is_exec(p) == exec && (h, c) == home_cwd
                })
                .map(|(p, ..)| *p)
                .collect();
            let opened =
                |at: u64, meta: &Meta| (at..at + THREAD_START_SECS).contains(&meta.created);
            let listing = listings
                .entry(codex_home.clone())
                .or_insert_with(|| list_rollouts(&codex_home.join("sessions")));
            let key = (process.pid, process.start_time);
            if !peers.is_empty() {
                cache.peered.insert(key, u64::MAX);
            } else if let Some(at) = cache.peered.get_mut(&key)
                && *at == u64::MAX
            {
                // Never before the newest write, in case file times run ahead.
                *at = now.max(listing.first().map_or(0, |rollout| rollout.modified));
            }
            // Once alone, a session takes a thread made while it had company
            // only if it was shown for it or it wrote it since: an exited
            // peer cannot.
            let alone_since = cache.peered.get(&key).copied();
            let start = process.start_time;
            let owner = |cache: &Cache, rollout: &Rollout| cache.owners.get(&rollout.path).copied();
            let candidates: Vec<&Rollout> = listing
                .iter()
                .filter(|rollout| {
                    rollout.modified + MTIME_SLACK_SECS >= start
                        // Shown for another process since this one started:
                        // theirs until a new write after going solo proves a
                        // resume. A live peer's claim is settled below.
                        && owner(cache, rollout).is_none_or(|(pid, seen)| {
                            pid == process.pid || seen < start || peers.iter().any(|p| p.pid == pid)
                                || alone_since.is_some_and(|at| rollout.modified > at.saturating_add(MTIME_SLACK_SECS))
                        })
                        && cache.meta(&rollout.path).is_some_and(|meta| {
                            let own = owner(cache, rollout).is_some_and(|(pid, _)| pid == process.pid);
                            meta.cli
                                && meta.exec == exec
                                && meta.cwd == *cwd
                                && if peers.is_empty() {
                                    own || alone_since.is_none_or(|at| {
                                        meta.created >= at
                                            || rollout.modified > at + MTIME_SLACK_SECS
                                    })
                                } else {
                                    (own || opened(start, &meta))
                                        && !peers.iter().any(|p| opened(p.start_time, &meta))
                                }
                        })
                })
                .collect();
            // Alone, a session follows its newest thread. Beside others, it
            // keeps the thread it had, or takes the only one it can have made.
            // A /new in its first 15 s looks like a peer's /new there, so it
            // keeps the thread it had then too.
            let kept = candidates
                .iter()
                .copied()
                .find(|rollout| owner(cache, rollout).is_some_and(|(pid, _)| pid == process.pid));
            let found = if !peers.is_empty() {
                kept.or_else(|| (candidates.len() == 1).then(|| candidates[0]))
            } else if alone_since.is_none() && kept.is_none() && candidates.len() > 1 {
                // On first scan a peer may have exited after writing last.
                // Wait for a new write if no unique start time identifies us.
                cache.peered.insert(key, now.max(candidates[0].modified));
                let mut matches = candidates.iter().copied().filter(|rollout| {
                    cache
                        .meta(&rollout.path)
                        .is_some_and(|meta| opened(start, &meta))
                });
                matches.next().filter(|_| matches.next().is_none())
            } else {
                candidates.first().copied()
            };
            if let Some(rollout) = found {
                cache
                    .owners
                    .insert(rollout.path.clone(), (process.pid, now));
                if let Some(tail) = cache.tail(&rollout.path, rollout.len) {
                    session.state = if tail.working {
                        State::Working
                    } else {
                        State::Idle
                    };
                    session.usage = tail
                        .limits
                        .iter()
                        .filter(|limit| limit.resets_at.is_none_or(|at| at > now))
                        .map(|limit| Window {
                            label: window_label(limit.window_minutes),
                            used_percent: limit.used_percent,
                        })
                        .collect();
                }
                if let Some(meta) = cache.meta(&rollout.path) {
                    session.name = thread_name(codex_home, &meta.id)
                        .unwrap_or_else(|| meta.id.chars().take(8).collect());
                }
            }
        }
        rows.push((process.start_time, session));
    }
    rows.sort_by_key(|(started, session)| (*started, session.pid));
    rows.into_iter().map(|(_, session)| session).collect()
}

fn is_exec(process: &Proc) -> bool {
    matches!(
        super::subcommand(&process.args, &VALUE_FLAGS),
        Some("exec" | "e")
    )
}

fn is_session(process: &Proc, procs: &[Proc], root: &Path) -> bool {
    let is_codex = |p: &Proc| p.name == "codex" || p.name == "codex.exe";
    if !is_codex(process) {
        return false;
    }
    if super::subcommand(&process.args, &VALUE_FLAGS).is_some_and(|arg| SERVER_MODES.contains(&arg))
    {
        return false;
    }
    // Codex can re-run its own binary for a sandboxed command; the session is
    // the outer process.
    let child_of_codex = process
        .parent
        .and_then(|parent| procs.iter().find(|p| p.pid == parent))
        .is_some_and(is_codex);
    if child_of_codex {
        return false;
    }
    process
        .cwd
        .as_deref()
        .is_some_and(|cwd| in_folder(root, cwd))
}

/// Every `rollout-*.jsonl` under `dir` (laid out as `YYYY/MM/DD/`), most
/// recently written first.
fn list_rollouts(dir: &Path) -> Vec<Rollout> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<Rollout>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if metadata.is_dir() {
                if depth < 4 {
                    walk(&path, depth + 1, out);
                }
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
                continue;
            }
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            out.push(Rollout {
                path,
                modified,
                len: metadata.len(),
            });
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(b.path.cmp(&a.path)));
    out
}

impl Cache {
    /// The `session_meta` first line. Only a readable one is remembered, so a
    /// file still being created is tried again on the next scan.
    fn meta(&mut self, path: &Path) -> Option<Meta> {
        if let Some(meta) = self.meta.get(path) {
            return Some(meta.clone());
        }
        let meta = read_meta(path)?;
        self.meta.insert(path.to_path_buf(), meta.clone());
        Some(meta)
    }

    /// Reads only what was appended since the last call.
    fn tail(&mut self, path: &Path, len: u64) -> Option<Tail> {
        let tail = match self.tails.get(path) {
            Some(tail) if tail.read_to == len => return Some(tail.clone()),
            Some(tail) if tail.read_to < len => extend(path, tail.clone(), len),
            _ => first_read(path, len),
        }
        .ok()?;
        self.tails.insert(path.to_path_buf(), tail.clone());
        Some(tail)
    }
}

fn read_meta(path: &Path) -> Option<Meta> {
    let mut line = Vec::new();
    BufReader::new(File::open(path).ok()?)
        .take(MAX_META_LINE)
        .read_until(b'\n', &mut line)
        .ok()?;
    let value: Value = serde_json::from_slice(&line).ok()?;
    if value.get("type")?.as_str()? != "session_meta" {
        return None;
    }
    let payload = value.get("payload")?;
    let subagent = payload.get("thread_source").and_then(Value::as_str) == Some("subagent")
        || payload.get("source").is_some_and(Value::is_object);
    let originator = payload.get("originator").and_then(Value::as_str);
    let created = payload.get("timestamp").and_then(Value::as_str);
    Some(Meta {
        id: payload.get("id")?.as_str()?.to_string(),
        cwd: canonical(Path::new(payload.get("cwd")?.as_str()?)),
        created: created
            .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
            .map_or(0, |time| time.timestamp() as u64),
        cli: !subagent
            && originator.is_none_or(|o| ["codex-tui", "codex_cli_rs", "codex_exec"].contains(&o)),
        exec: originator == Some("codex_exec"),
    })
}

fn read_range(path: &Path, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(to - from).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads backwards in growing chunks until the turn state is known. A turn
/// can run for megabytes of output, so there is no cap on that search; usage
/// is looked for in at least the last `USAGE_SEARCH` bytes.
fn first_read(path: &Path, len: u64) -> io::Result<Tail> {
    let mut chunk = FIRST_CHUNK;
    loop {
        let start = len.saturating_sub(chunk);
        let bytes = read_range(path, start, len)?;
        // A chunk that starts mid-file starts mid-line.
        let skip = if start == 0 {
            0
        } else {
            bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |i| i + 1)
        };
        let mut tail = Tail::default();
        let (consumed, seen) = apply_lines(&bytes[skip..], &mut tail);
        if start == 0 || (seen.turn && (seen.limits || chunk >= USAGE_SEARCH)) {
            tail.read_to = start + (skip + consumed) as u64;
            return Ok(tail);
        }
        chunk *= 2;
    }
}

fn extend(path: &Path, mut tail: Tail, len: u64) -> io::Result<Tail> {
    let bytes = read_range(path, tail.read_to, len)?;
    let (consumed, _) = apply_lines(&bytes, &mut tail);
    tail.read_to += consumed as u64;
    Ok(tail)
}

#[derive(Default)]
struct Seen {
    turn: bool,
    limits: bool,
}

/// Applies every complete line, oldest first, so the last event wins.
/// Returns how many bytes those lines took.
fn apply_lines(bytes: &[u8], tail: &mut Tail) -> (usize, Seen) {
    let mut seen = Seen::default();
    let mut consumed = 0;
    while let Some(end) = bytes[consumed..].iter().position(|b| *b == b'\n') {
        let line = &bytes[consumed..consumed + end];
        consumed += end + 1;
        // Most lines are model output; only event lines are worth parsing.
        if !contains(line, b"\"event_msg\"") {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(payload) = value.get("payload") else {
            continue;
        };
        match payload.get("type").and_then(Value::as_str) {
            Some("task_started" | "turn_started") => {
                tail.working = true;
                seen.turn = true;
            }
            Some("task_complete" | "turn_complete" | "turn_aborted") => {
                tail.working = false;
                seen.turn = true;
            }
            Some("token_count") => {
                let limits = parse_limits(payload.get("rate_limits"));
                if !limits.is_empty() {
                    tail.limits = limits;
                    seen.limits = true;
                }
            }
            _ => {}
        }
    }
    (consumed, seen)
}

fn parse_limits(rate_limits: Option<&Value>) -> Vec<Limit> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = rate_limits?.get(key)?;
            Some(Limit {
                used_percent: window.get("used_percent")?.as_f64()?,
                window_minutes: window
                    .get("window_minutes")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                resets_at: window.get("resets_at").and_then(Value::as_u64),
            })
        })
        .collect()
}

/// The title Codex gave the session, from `session_index.jsonl`. The file is
/// append-only, so the last line for an id is the current one.
fn thread_name(codex_home: &Path, id: &str) -> Option<String> {
    let bytes = fs::read(codex_home.join("session_index.jsonl")).ok()?;
    bytes
        .split(|b| *b == b'\n')
        .filter(|line| contains(line, id.as_bytes()))
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .filter(|value| value.get("id").and_then(Value::as_str) == Some(id))
        .filter_map(|value| Some(value.get("thread_name")?.as_str()?.to_string()))
        .next_back()
        .filter(|name| !name.trim().is_empty())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    const STARTED: &str = r#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
    const COMPLETE: &str = r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#;
    const ABORTED: &str = r#"{"type":"event_msg","payload":{"type":"turn_aborted"}}"#;
    const FAR: u64 = 9_999_999_999;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        now: u64,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = canonical(tmp.path());
        let root = base.join("project");
        let home = base.join("codex-home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(home.join("sessions/2026/12/17")).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Fixture {
            _tmp: tmp,
            root,
            home,
            now,
        }
    }

    impl Fixture {
        fn meta(&self, id: &str, cwd: &Path, extra: &str) -> String {
            format!(
                r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":{}{extra}}}}}"#,
                serde_json::to_string(cwd.to_str().unwrap()).unwrap()
            )
        }

        /// A rollout for `self.root`, last written `age` seconds ago.
        fn rollout(&self, id: &str, age: u64, lines: &[&str]) -> PathBuf {
            let meta = self.meta(id, &self.root, r#","thread_source":"user""#);
            self.write(id, age, &meta, lines)
        }

        /// A rollout for `self.root` whose thread was created `created` seconds ago.
        fn thread(&self, id: &str, created: u64, age: u64, lines: &[&str]) {
            let at = chrono::DateTime::from_timestamp((self.now - created) as i64, 0);
            let at = format!(r#","timestamp":"{}""#, at.unwrap().to_rfc3339());
            self.write(id, age, &self.meta(id, &self.root, &at), lines);
        }

        fn write(&self, id: &str, age: u64, meta: &str, lines: &[&str]) -> PathBuf {
            let path = self.home.join(format!(
                "sessions/2026/12/17/rollout-2026-12-17T10-00-00-{id}.jsonl"
            ));
            let mut file = File::create(&path).unwrap();
            writeln!(file, "{meta}").unwrap();
            for line in lines {
                writeln!(file, "{line}").unwrap();
            }
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
            path
        }

        fn process(&self, pid: u32, started_ago: u64) -> Proc {
            Proc {
                pid,
                name: "codex".into(),
                cwd: Some(self.root.clone()),
                args: vec!["codex".into()],
                start_time: self.now - started_ago,
                codex_home: Some(self.home.clone()),
                ..Proc::default()
            }
        }

        fn scan(&self, procs: &[Proc]) -> Vec<Session> {
            sessions(procs, &self.root, None, &mut Cache::default(), self.now)
        }
    }

    fn token_count(used: f64, minutes: u64, resets_at: u64) -> String {
        format!(
            r#"{{"type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{used},"window_minutes":{minutes},"resets_at":{resets_at}}},"secondary":null}}}}}}"#
        )
    }

    #[test]
    fn the_last_turn_event_decides_the_state() {
        for (lines, state) in [
            (vec![STARTED], State::Working),
            (vec![STARTED, COMPLETE], State::Idle),
            (vec![STARTED, ABORTED], State::Idle),
            (vec![STARTED, COMPLETE, STARTED], State::Working),
            (vec![], State::Idle),
        ] {
            let f = fixture();
            f.rollout("aaaaaaaa-1111", 10, &lines);
            let rows = f.scan(&[f.process(7, 60)]);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].state, state, "{lines:?}");
            assert_eq!(rows[0].agent, Agent::Codex);
            assert_eq!(rows[0].name, "aaaaaaaa");
        }
    }

    #[test]
    fn usage_is_the_last_reported_window_and_expires_with_it() {
        let f = fixture();
        let old = token_count(33.0, 10080, FAR);
        let new = token_count(98.0, 10080, FAR);
        let none = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":null,"secondary":null}}}"#;
        f.rollout("aaaaaaaa-1111", 10, &[STARTED, &old, &new, none, COMPLETE]);
        let rows = f.scan(&[f.process(7, 60)]);
        assert_eq!(
            rows[0].usage,
            vec![Window {
                label: "7d".into(),
                used_percent: 98.0
            }]
        );

        let g = fixture();
        g.rollout("bbbbbbbb-2222", 10, &[&token_count(98.0, 300, g.now - 1)]);
        assert!(g.scan(&[g.process(7, 60)])[0].usage.is_empty());
    }

    #[test]
    fn usage_is_found_behind_a_long_run_of_output() {
        let f = fixture();
        let filler = format!(
            r#"{{"type":"response_item","payload":{{"text":"{}"}}}}"#,
            "x".repeat(4000)
        );
        let usage = token_count(40.0, 300, FAR);
        let mut lines = vec![usage.as_str()];
        lines.extend(std::iter::repeat_n(filler.as_str(), 60));
        lines.push(STARTED);
        f.rollout("aaaaaaaa-1111", 10, &lines);
        let rows = f.scan(&[f.process(7, 60)]);
        assert_eq!(rows[0].state, State::Working);
        assert_eq!(rows[0].usage[0].label, "5h");
    }

    #[test]
    fn a_turn_longer_than_the_usage_search_still_reads_as_working() {
        let f = fixture();
        let filler = format!(
            r#"{{"type":"response_item","payload":{{"text":"{}"}}}}"#,
            "x".repeat(64 * 1024)
        );
        let mut lines = vec![STARTED];
        lines.extend(std::iter::repeat_n(filler.as_str(), 20));
        f.rollout("aaaaaaaa-1111", 10, &lines);
        assert_eq!(f.scan(&[f.process(7, 60)])[0].state, State::Working);
    }

    #[test]
    fn appended_events_are_picked_up_on_the_next_scan() {
        let f = fixture();
        let path = f.rollout("aaaaaaaa-1111", 10, &[STARTED]);
        let procs = [f.process(7, 60)];
        let mut cache = Cache::default();
        let scan = |cache: &mut Cache| sessions(&procs, &f.root, None, cache, f.now);
        assert_eq!(scan(&mut cache)[0].state, State::Working);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        // A line still being written is left for the next scan.
        write!(file, "{}", &COMPLETE[..20]).unwrap();
        assert_eq!(scan(&mut cache)[0].state, State::Working);
        writeln!(file, "{}", &COMPLETE[20..]).unwrap();
        assert_eq!(scan(&mut cache)[0].state, State::Idle);
    }

    #[test]
    fn only_this_folder_and_only_user_threads_match() {
        let f = fixture();
        let elsewhere = f.root.parent().unwrap();
        f.write(
            "cccccccc-3333",
            5,
            &f.meta("cccccccc-3333", elsewhere, ""),
            &[STARTED],
        );
        let subagent = f.meta(
            "dddddddd-4444",
            &f.root,
            r#","thread_source":"subagent","source":{"subagent":{}}"#,
        );
        f.write("dddddddd-4444", 6, &subagent, &[STARTED]);
        let desktop = f.meta(
            "ffffffff-6666",
            &f.root,
            r#","thread_source":"user","originator":"Codex Desktop""#,
        );
        f.write("ffffffff-6666", 7, &desktop, &[STARTED]);
        f.rollout("aaaaaaaa-1111", 30, &[STARTED, COMPLETE]);
        let rows = f.scan(&[f.process(7, 60)]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "aaaaaaaa");
        assert_eq!(rows[0].state, State::Idle);
    }

    #[test]
    fn processes_sharing_a_folder_take_the_thread_created_after_they_started() {
        let f = fixture();
        // The older session wrote last, so write times would swap the two.
        f.thread("aaaaaaaa-1111", 99, 1, &[STARTED]);
        f.thread("bbbbbbbb-2222", 39, 10, &[STARTED, COMPLETE]);
        // Created before any of these processes started.
        f.thread("eeeeeeee-5555", 500, 2, &[STARTED]);
        let rows = f.scan(&[f.process(1, 100), f.process(2, 40), f.process(3, 5)]);
        let summary: Vec<_> = rows
            .iter()
            .map(|s| (s.pid, s.name.as_str(), s.state.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (1, "aaaaaaaa", State::Working),
                (2, "bbbbbbbb", State::Idle),
                (3, "", State::Other(String::new())),
            ]
        );
        // Either of two processes could have created this one, so neither shows it.
        f.thread("cccccccc-3333", 18, 0, &[STARTED]);
        let rows = f.scan(&[f.process(4, 20), f.process(5, 19)]);
        assert!(rows.iter().all(|s| s.name.is_empty()), "{rows:?}");
    }

    #[test]
    fn an_exited_peers_last_write_does_not_win_the_first_scan() {
        let f = fixture();
        f.thread("aaaaaaaa-1111", 99, 30, &[STARTED, COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 1, &[STARTED]);
        let mut cache = Cache::default();
        let live = [f.process(1, 100)];
        for _ in 0..2 {
            let rows = sessions(&live, &f.root, None, &mut cache, f.now);
            assert_eq!(rows[0].name, "aaaaaaaa");
        }
    }

    #[test]
    fn a_fresh_write_can_resume_an_exited_peers_thread() {
        let f = fixture();
        f.thread("aaaaaaaa-1111", 99, 30, &[COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 20, &[COMPLETE]);
        let mut cache = Cache::default();
        let pair = [f.process(1, 100), f.process(2, 40)];
        sessions(&pair, &f.root, None, &mut cache, f.now - 10);
        sessions(&pair[..1], &f.root, None, &mut cache, f.now - 6);
        f.thread("bbbbbbbb-2222", 39, 0, &[COMPLETE, STARTED]);
        let rows = sessions(&pair[..1], &f.root, None, &mut cache, f.now);
        assert_eq!(rows[0].name, "bbbbbbbb");
        assert_eq!(rows[0].state, State::Working);
    }

    #[test]
    fn a_session_keeps_its_thread_when_a_peer_exits_or_starts_another() {
        let f = fixture();
        let mut cache = Cache::default();
        let mut scan = |procs: &[Proc]| {
            let rows = sessions(procs, &f.root, None, &mut cache, f.now);
            let rows = rows.into_iter().map(|s| (s.pid, s.name, s.state));
            rows.collect::<Vec<_>>()
        };
        let named = |pid, name: &str, state| (pid, name.to_string(), state);
        f.thread("aaaaaaaa-1111", 99, 30, &[STARTED, COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 1, &[STARTED]);
        let both = [f.process(1, 100), f.process(2, 40)];
        assert_eq!(
            scan(&both),
            vec![
                named(1, "aaaaaaaa", State::Idle),
                named(2, "bbbbbbbb", State::Working)
            ]
        );
        // Session 2 exits mid-turn: its thread was written last, but it is not 1's.
        assert_eq!(scan(&both[..1]), vec![named(1, "aaaaaaaa", State::Idle)]);

        // Session 3 has a thread; session 1 runs /new inside 3's first 15 s.
        f.thread("cccccccc-3333", 9, 9, &[STARTED, COMPLETE]);
        let with_3 = [f.process(1, 100), f.process(3, 10)];
        assert_eq!(scan(&with_3)[1], named(3, "cccccccc", State::Idle));
        f.thread("dddddddd-4444", 5, 0, &[STARTED]);
        assert_eq!(scan(&with_3)[1], named(3, "cccccccc", State::Idle));
    }

    #[test]
    fn a_survivor_takes_neither_a_peers_new_thread_nor_one_seen_before_the_peer() {
        let f = fixture();
        let mut cache = Cache::default();
        let mut names = |procs: &[Proc]| {
            let rows = sessions(procs, &f.root, None, &mut cache, f.now);
            rows.into_iter()
                .map(|s| (s.pid, s.name))
                .collect::<Vec<_>>()
        };
        let named = |pid, name: &str| (pid, name.to_string());
        // Session 2's thread is listed before session 2 is in the process table.
        f.thread("aaaaaaaa-1111", 99, 30, &[STARTED, COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 1, &[STARTED]);
        let both = [f.process(1, 100), f.process(2, 40)];
        names(&both[..1]);
        let pair = vec![named(1, "aaaaaaaa"), named(2, "bbbbbbbb")];
        assert_eq!(names(&both), pair);
        // Session 2 runs /new after its first 15 s, then exits.
        f.thread("cccccccc-3333", 10, 0, &[STARTED]);
        assert_eq!(names(&both), pair);
        assert_eq!(names(&both[..1]), vec![named(1, "aaaaaaaa")]);
        // A /new by session 1 once it is alone is followed.
        f.thread("dddddddd-4444", 0, 0, &[STARTED]);
        assert_eq!(names(&both[..1]), vec![named(1, "dddddddd")]);
    }

    #[test]
    fn a_survivor_follows_a_thread_it_made_or_resumed_while_it_had_company() {
        let f = fixture();
        let mut cache = Cache::default();
        f.thread("aaaaaaaa-1111", 99, 30, &[STARTED, COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 20, &[STARTED, COMPLETE]);
        let both = [f.process(1, 100), f.process(2, 40)];
        sessions(&both, &f.root, None, &mut cache, f.now - 20);
        // While both run, session 1 runs /new, then session 2 exits.
        f.thread("cccccccc-3333", 10, 6, &[STARTED]);
        sessions(&both, &f.root, None, &mut cache, f.now - 5);
        let alone = sessions(&both[..1], &f.root, None, &mut cache, f.now - 3);
        assert_eq!(
            (alone[0].name.as_str(), &alone[0].state),
            ("aaaaaaaa", &State::Idle)
        );
        // Its first write after being left alone shows it is session 1's.
        f.thread("cccccccc-3333", 10, 0, &[STARTED]);
        let rows = sessions(&both[..1], &f.root, None, &mut cache, f.now);
        assert_eq!(
            (rows[0].name.as_str(), &rows[0].state),
            ("cccccccc", &State::Working)
        );
    }

    #[test]
    fn a_session_with_a_peer_follows_a_thread_it_was_shown_for() {
        let f = fixture();
        let mut cache = Cache::default();
        f.thread("aaaaaaaa-1111", 99, 60, &[STARTED, COMPLETE]);
        let one = f.process(1, 100);
        sessions(
            std::slice::from_ref(&one),
            &f.root,
            None,
            &mut cache,
            f.now - 50,
        );
        f.thread("nnnnnnnn-2222", 45, 40, &[STARTED, COMPLETE]);
        sessions(
            std::slice::from_ref(&one),
            &f.root,
            None,
            &mut cache,
            f.now - 30,
        );
        // Session 3 opens; session 1 starts a turn in its /new thread.
        f.thread("nnnnnnnn-2222", 45, 0, &[STARTED]);
        let rows = sessions(&[one, f.process(3, 10)], &f.root, None, &mut cache, f.now);
        assert_eq!(
            (rows[0].name.as_str(), &rows[0].state),
            ("nnnnnnnn", &State::Working)
        );
    }

    #[test]
    fn a_reused_pid_and_file_times_ahead_of_the_clock_change_nothing() {
        let f = fixture();
        let mut cache = Cache::default();
        f.thread("aaaaaaaa-1111", 99, 60, &[STARTED, COMPLETE]);
        f.thread("bbbbbbbb-2222", 39, 60, &[STARTED, COMPLETE]);
        let both = [f.process(1, 100), f.process(2, 40)];
        sessions(&both, &f.root, None, &mut cache, f.now - 30);
        // Both exit. A new session gets pid 1 and finishes a turn before the next scan.
        f.thread("dddddddd-4444", 9, 5, &[STARTED, COMPLETE]);
        let reused = f.process(1, 10);
        let rows = sessions(&[reused], &f.root, None, &mut cache, f.now);
        assert_eq!(rows[0].name, "dddddddd");

        // Peer 2 writes a thread at file time now and exits; the scan clock is 5 s behind.
        let g = fixture();
        let mut cache = Cache::default();
        g.thread("aaaaaaaa-1111", 99, 60, &[STARTED, COMPLETE]);
        g.thread("bbbbbbbb-2222", 39, 60, &[STARTED, COMPLETE]);
        let both = [g.process(1, 100), g.process(2, 40)];
        sessions(&both, &g.root, None, &mut cache, g.now - 30);
        g.thread("xxxxxxxx-3333", 10, 0, &[STARTED]);
        let rows = sessions(&both[..1], &g.root, None, &mut cache, g.now - 5);
        assert_eq!(rows[0].name, "aaaaaaaa");
    }

    #[test]
    fn a_survivor_left_unmatched_shows_no_state() {
        let f = fixture();
        let mut cache = Cache::default();
        f.thread("cccccccc-3333", 18, 5, &[STARTED]);
        let pair = [f.process(4, 20), f.process(5, 19)];
        sessions(&pair, &f.root, None, &mut cache, f.now - 4);
        let rows = sessions(&pair[..1], &f.root, None, &mut cache, f.now);
        assert_eq!(
            (rows[0].name.as_str(), &rows[0].state),
            ("", &State::Other(String::new()))
        );
    }

    #[test]
    fn the_exec_alias_counts_after_options() {
        let args = |list: &[&str]| Proc {
            args: list.iter().map(|a| a.to_string()).collect(),
            ..Proc::default()
        };
        assert!(is_exec(&args(&["codex", "e", "fix it"])));
        assert!(is_exec(&args(&["codex", "-c", "model=o3", "e", "fix it"])));
        assert!(is_exec(&args(&["codex", "-m", "o3", "e"])));
        assert!(!is_exec(&args(&["codex", "-p", "e"])));
        assert!(!is_exec(&args(&["codex", "--profile", "e", "resume"])));
        assert!(!is_exec(&args(&["codex", "--add-dir", "e"])));
        assert!(!is_exec(&args(&["codex", "--remote", "e"])));
        assert!(!is_exec(&args(&["codex", "--profile", "exec"])));
        assert!(!is_exec(&args(&["codex", "--", "exec"])));
    }

    #[test]
    fn a_server_name_as_a_profile_or_prompt_is_not_a_server() {
        let f = fixture();
        for args in [["codex", "-p", "mcp"], ["codex", "exec", "mcp"]] {
            let mut proc = f.process(1, 60);
            proc.args = args.into_iter().map(String::from).collect();
            assert_eq!(f.scan(&[proc]).len(), 1);
        }
    }

    #[test]
    fn a_profile_named_e_is_not_an_exec_run() {
        let f = fixture();
        f.rollout("aaaaaaaa-1111", 10, &[STARTED]);
        let profile = Proc {
            args: vec!["codex".into(), "-p".into(), "e".into()],
            ..f.process(1, 60)
        };
        assert_eq!(f.scan(&[profile])[0].name, "aaaaaaaa");
    }

    #[test]
    fn the_exec_alias_and_a_symlinked_home_are_matched() {
        let f = fixture();
        let exec = f.meta("bbbbbbbb-2222", &f.root, r#","originator":"codex_exec""#);
        f.write("bbbbbbbb-2222", 1, &exec, &[STARTED]);
        let alias = Proc {
            args: vec!["codex".into(), "e".into(), "fix it".into()],
            ..f.process(2, 40)
        };
        let rows = f.scan(std::slice::from_ref(&alias));
        assert_eq!(
            (rows[0].name.as_str(), &rows[0].state),
            ("bbbbbbbb", &State::Working)
        );

        #[cfg(unix)]
        {
            f.thread("aaaaaaaa-1111", 99, 30, &[STARTED]);
            f.thread("cccccccc-3333", 39, 1, &[STARTED]);
            let link = f.home.with_file_name("codex-link");
            std::os::unix::fs::symlink(&f.home, &link).unwrap();
            let linked = Proc {
                codex_home: Some(link),
                ..f.process(3, 40)
            };
            let rows = f.scan(&[f.process(1, 100), linked]);
            let names: Vec<_> = rows.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["aaaaaaaa", "cccccccc"]);
        }
    }

    #[test]
    fn an_exec_run_and_a_resumed_session_keep_their_own_threads() {
        let f = fixture();
        // Resumed: created long before its process started.
        f.thread("aaaaaaaa-1111", 900, 5, &[STARTED]);
        let exec = f.meta("bbbbbbbb-2222", &f.root, r#","originator":"codex_exec""#);
        f.write("bbbbbbbb-2222", 1, &exec, &[STARTED]);
        let run = Proc {
            args: vec!["codex".into(), "exec".into(), "fix it".into()],
            ..f.process(2, 40)
        };
        let rows = f.scan(&[f.process(1, 100), run]);
        let names: Vec<_> = rows.iter().map(|s| (s.pid, s.name.as_str())).collect();
        assert_eq!(names, vec![(1, "aaaaaaaa"), (2, "bbbbbbbb")]);
        assert!(rows.iter().all(|s| s.state == State::Working));
    }

    #[test]
    fn servers_children_and_other_folders_are_not_sessions() {
        let f = fixture();
        f.rollout("aaaaaaaa-1111", 10, &[STARTED]);
        let server = Proc {
            args: vec!["codex".into(), "app-server".into(), "--listen".into()],
            ..f.process(1, 60)
        };
        let child = Proc {
            parent: Some(5),
            ..f.process(2, 60)
        };
        let elsewhere = Proc {
            cwd: Some(f.root.parent().unwrap().to_path_buf()),
            ..f.process(3, 60)
        };
        let wrapper = Proc {
            name: "node".into(),
            ..f.process(4, 60)
        };
        let session = f.process(5, 60);
        let pids: Vec<_> = f
            .scan(&[server, child, elsewhere, wrapper, session])
            .iter()
            .map(|s| s.pid)
            .collect();
        assert_eq!(pids, vec![5]);
    }

    #[test]
    fn the_name_is_the_latest_title_in_the_session_index() {
        let f = fixture();
        f.rollout("aaaaaaaa-1111", 10, &[STARTED]);
        fs::write(
            f.home.join("session_index.jsonl"),
            concat!(
                r#"{"id":"aaaaaaaa-1111","thread_name":"First title"}"#,
                "\n",
                r#"{"id":"zzzzzzzz-9999","thread_name":"Someone else"}"#,
                "\n",
                r#"{"id":"aaaaaaaa-1111","thread_name":"Look around"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(f.scan(&[f.process(7, 60)])[0].name, "Look around");
    }
}
