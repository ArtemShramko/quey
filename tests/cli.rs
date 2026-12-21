//! End to end through the built binary, each test in its own temp project dir.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use quey::model::Answer;
use quey::store::Store;

const WITH_OPTIONS: &str = r#"{"context":"Picking a backend","question":"Which backend?","options":[{"label":"Files","pros":["no deps"],"cons":["no queries"]},{"label":"SQLite","pros":["queries"],"cons":["C build"]}]}"#;
const NO_OPTIONS: &str =
    r#"{"context":"Need a name","question":"What should the project be called?","options":[]}"#;

fn run(dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    run_in_home(dir, dir, args, stdin)
}

/// Like `run`, with the user's home directory set to `home`.
fn run_in_home(
    dir: &Path,
    home: &Path,
    args: &[&str],
    stdin: Option<&str>,
) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_quey"))
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("QUEY_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn quey");
    let mut handle = child.stdin.take().expect("stdin");
    if let Some(input) = stdin {
        handle.write_all(input.as_bytes()).expect("write stdin");
    }
    drop(handle);
    let out = child.wait_with_output().expect("wait");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("not JSON: {e}\n{s}"))
}

fn ids(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|q| q["id"].as_str().expect("id").to_string())
        .collect()
}

#[test]
fn ask_list_answer_get_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = run(dir.path(), &["ask"], Some(WITH_OPTIONS));
    assert_eq!(code, 0, "{err}");
    let posted = json(&out);
    assert_eq!(posted["id"], "q0001");
    assert_eq!(posted["status"], "posed");

    let (code, out, _) = run(dir.path(), &["ask"], Some(NO_OPTIONS));
    assert_eq!(code, 0);
    assert_eq!(json(&out)["id"], "q0002");

    let (code, out, _) = run(dir.path(), &["list", "--status", "posed"], None);
    assert_eq!(code, 0);
    assert_eq!(ids(&json(&out)), ["q0001", "q0002"]);

    // What the TUI does when the human picks the second option.
    Store::open(dir.path())
        .answer(
            "q0001",
            Answer::Choice {
                index: 1,
                label: "SQLite".into(),
            },
        )
        .unwrap();

    let (code, out, _) = run(dir.path(), &["get", "q0001"], None);
    assert_eq!(code, 0);
    let q = json(&out);
    assert_eq!(q["status"], "answered");
    assert_eq!(q["answer"]["kind"], "option");
    assert_eq!(q["answer"]["index"], 1);
    assert_eq!(q["answer"]["label"], "SQLite");
    assert!(q["answered_at"].is_string());
    assert_eq!(q["options"].as_array().unwrap().len(), 2);

    let (_, out, _) = run(dir.path(), &["list", "--status", "answered"], None);
    assert_eq!(ids(&json(&out)), ["q0001"]);
    let (_, out, _) = run(dir.path(), &["list", "--status", "posed"], None);
    assert_eq!(ids(&json(&out)), ["q0002"]);
    let (_, out, _) = run(dir.path(), &["list"], None);
    assert_eq!(ids(&json(&out)), ["q0001", "q0002"]);
}

#[test]
fn free_text_answer_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &["ask"], Some(NO_OPTIONS));
    Store::open(dir.path())
        .answer(
            "q0001",
            Answer::FreeText {
                text: "call it quey".into(),
            },
        )
        .unwrap();
    let (_, out, _) = run(dir.path(), &["get", "q0001"], None);
    let q = json(&out);
    assert_eq!(q["answer"]["kind"], "free_text");
    assert_eq!(q["answer"]["text"], "call it quey");
}

#[test]
fn ask_from_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("question.json");
    std::fs::write(&file, WITH_OPTIONS).unwrap();
    let (code, out, err) = run(dir.path(), &["ask", file.to_str().unwrap()], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(json(&out)["id"], "q0001");
}

#[test]
fn get_unknown_id_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = run(dir.path(), &["get", "q0999"], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("q0999"), "{err}");
}

#[test]
fn ask_with_empty_pros_exits_2_and_stores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let bad = r#"{"context":"c","question":"q","options":[{"label":"a","pros":[],"cons":["b"]}]}"#;
    let (code, out, err) = run(dir.path(), &["ask"], Some(bad));
    assert_eq!(code, 2);
    assert!(out.is_empty());
    assert!(err.contains("options[0].pros"), "{err}");
    let (_, out, _) = run(dir.path(), &["list"], None);
    assert_eq!(out.trim(), "[]");
}

#[test]
fn ask_with_null_cons_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let bad =
        r#"{"context":"c","question":"q","options":[{"label":"a","pros":["x"],"cons":null}]}"#;
    let (code, _, err) = run(dir.path(), &["ask"], Some(bad));
    assert_eq!(code, 2);
    assert!(err.contains("invalid question JSON"), "{err}");
}

#[test]
fn ask_with_unknown_field_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let bad =
        r#"{"context":"c","question":"q","options":[],"answer":{"kind":"free_text","text":"x"}}"#;
    let (code, _, err) = run(dir.path(), &["ask"], Some(bad));
    assert_eq!(code, 2);
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn list_in_a_fresh_dir_prints_empty_array_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, _) = run(dir.path(), &["list"], None);
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "[]");
    assert!(!dir.path().join(".quey").exists());
}

#[test]
fn instructions_print_the_agent_guide() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, _) = run(dir.path(), &["instructions"], None);
    assert_eq!(code, 0);
    assert!(out.contains("quey ask"));
    assert!(out.contains("\"kind\": \"free_text\""));
    assert!(out.contains("Exit codes"));
}

const STATUS_INPUT: &str = r#"{"session_id":"5fc7-test","cwd":"/p","rate_limits":{"five_hour":{"used_percentage":42,"resets_at":4102444800},"seven_day":{"used_percentage":18,"resets_at":4102444800}}}"#;

#[test]
fn statusline_saves_the_usage_and_prints_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let (code, out, err) =
        run_in_home(dir.path(), home.path(), &["statusline"], Some(STATUS_INPUT));
    assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""));
    let saved = std::fs::read_to_string(home.path().join(".quey/usage/5fc7-test.json")).unwrap();
    let saved = json(&saved);
    assert_eq!(saved["session_id"], "5fc7-test");
    assert_eq!(saved["rate_limits"]["five_hour"]["used_percentage"], 42);
    assert_eq!(saved["rate_limits"]["seven_day"]["used_percentage"], 18);
    assert!(!dir.path().join(".quey").exists(), "nothing in the project");
}

#[test]
fn statusline_stays_silent_on_input_it_cannot_use() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for input in [
        "not json",
        "",
        r#"{"session_id":"../../escape","rate_limits":{"five_hour":{"used_percentage":1}}}"#,
        r#"{"session_id":"no-limits-yet","cwd":"/p"}"#,
    ] {
        let (code, out, err) = run_in_home(dir.path(), home.path(), &["statusline"], Some(input));
        assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""), "{input}");
    }
    assert!(!home.path().join(".quey").exists());
    assert!(!home.path().join("escape.json").exists());
}

#[test]
fn statusline_handles_an_antigravity_payload_based_on_parent_process() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let input = r#"{"product":"antigravity","cwd":"/p","session_id":"","agent_state":"initializing","email":"someone@example.com","quota":{"gemini-weekly":{"remaining_fraction":1,"reset_time":"2099-01-01T00:00:00Z"}}}"#;
    let (code, out, err) = run_in_home(dir.path(), home.path(), &["statusline"], Some(input));
    assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""));
    let usage_dir = home.path().join(".quey/usage");
    if usage_dir.exists() {
        // Running inside an `agy` session: the binary finds its `agy` ancestor
        // and captures the payload without the email address.
        let entries: Vec<_> = std::fs::read_dir(&usage_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != ".lock")
            .collect();
        assert_eq!(entries.len(), 1);
        let name = entries[0].file_name();
        let name = name.to_string_lossy();
        assert!(
            name.starts_with("agy-") && name.ends_with(".json"),
            "{name}"
        );
        let saved = std::fs::read_to_string(entries[0].path()).unwrap();
        assert!(!saved.contains("example.com"), "{saved}");
        assert_eq!(json(&saved)["agent_state"], "initializing");
    } else {
        assert!(!home.path().join(".quey").exists());
    }
}

#[cfg(unix)]
#[test]
fn statusline_runs_the_users_own_command_on_the_same_input() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let args = ["statusline", "--", "sh", "-c", "tr a-z A-Z; exit 7"];
    let (code, out, _) = run_in_home(dir.path(), home.path(), &args, Some(STATUS_INPUT));
    assert_eq!(code, 7);
    assert_eq!(out, STATUS_INPUT.to_uppercase());
    assert!(home.path().join(".quey/usage/5fc7-test.json").exists());

    let missing = ["statusline", "--", "/no/such/command"];
    let (code, out, _) = run_in_home(dir.path(), home.path(), &missing, Some(STATUS_INPUT));
    assert_eq!((code, out.as_str()), (0, ""));
}

#[test]
fn ask_missing_file_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = run(dir.path(), &["ask", "does-not-exist.json"], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("does-not-exist.json"), "{err}");
}

#[test]
fn drop_removes_posed_and_refuses_answered() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &["ask"], Some(NO_OPTIONS));
    run(dir.path(), &["ask"], Some(WITH_OPTIONS));
    Store::open(dir.path())
        .answer(
            "q0002",
            Answer::FreeText {
                text: "keep".into(),
            },
        )
        .unwrap();

    let (code, out, err) = run(dir.path(), &["drop", "q0001"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(json(&out)["id"], "q0001");
    assert_eq!(json(&out)["status"], "dropped");

    let (code, _, _) = run(dir.path(), &["get", "q0001"], None);
    assert_eq!(code, 1);

    let (code, out, err) = run(dir.path(), &["drop", "q0002"], None);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("already answered"), "{err}");
}

#[test]
fn wait_blocks_until_answered_supports_any_multi_and_timeout() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &["ask"], Some(NO_OPTIONS));
    run(dir.path(), &["ask"], Some(WITH_OPTIONS));

    // Timeout while unanswered exits 3.
    let (code, out, err) = run(dir.path(), &["wait", "q0001", "--timeout", "0"], None);
    assert_eq!(code, 3);
    assert!(out.is_empty());
    assert!(err.contains("q0001"), "{err}");

    // Unknown id exits 1 immediately.
    let (code, _, _) = run(dir.path(), &["wait", "q0999"], None);
    assert_eq!(code, 1);

    // Answer q0002 from a background thread while `wait --any q0001 q0002` blocks.
    let root = dir.path().to_path_buf();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        Store::open(&root)
            .answer(
                "q0002",
                Answer::FreeText {
                    text: "first".into(),
                },
            )
            .unwrap();
    });
    let (code, out, err) = run(
        dir.path(),
        &["wait", "--any", "--timeout", "5", "q0001", "q0002"],
        None,
    );
    handle.join().unwrap();
    assert_eq!(code, 0, "{err}");
    let q = json(&out);
    assert_eq!(q["id"], "q0002");
    assert_eq!(q["answer"]["text"], "first");

    // Even the largest accepted timeout must allow an immediate answer.
    let (code, _, err) = run(
        dir.path(),
        &["wait", "q0002", "--timeout", &u64::MAX.to_string()],
        None,
    );
    assert_eq!(code, 0, "{err}");

    // Answer q0001 and wait for both: returns a JSON array in requested order.
    Store::open(dir.path())
        .answer(
            "q0001",
            Answer::FreeText {
                text: "second".into(),
            },
        )
        .unwrap();
    let (code, out, err) = run(dir.path(), &["wait", "q0001", "q0002"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(ids(&json(&out)), ["q0001", "q0002"]);
}

#[test]
fn queue_root_discovers_ancestor_and_respects_flag_and_env() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().join("project");
    let nested = project.join("packages/sub");
    let other = home.path().join("other");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&other).unwrap();

    // Post in project root.
    let (code, out, err) = run_in_home(&project, home.path(), &["ask"], Some(NO_OPTIONS));
    assert_eq!(code, 0, "{err}");
    assert_eq!(json(&out)["id"], "q0001");

    // Running from a nested subdir finds project's queue and posts q0002 there.
    let (code, out, err) = run_in_home(&nested, home.path(), &["ask"], Some(NO_OPTIONS));
    assert_eq!(code, 0, "{err}");
    assert_eq!(json(&out)["id"], "q0002");
    assert!(!nested.join(".quey").exists());

    // Explicit -C targets `project` even from `other`.
    let (code, out, err) = run_in_home(
        &other,
        home.path(),
        &["-C", project.to_str().unwrap(), "list"],
        None,
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(ids(&json(&out)), ["q0001", "q0002"]);

    // QUEY_DIR targets `project` from `other`.
    let output = Command::new(env!("CARGO_BIN_EXE_quey"))
        .args(["get", "q0001"])
        .current_dir(&other)
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("QUEY_DIR", &project)
        .output()
        .expect("spawn quey");
    assert_eq!(output.status.code(), Some(0));
    let q = json(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(q["id"], "q0001");

    // A mistyped root is refused instead of becoming a new queue.
    let typo = home.path().join("porject");
    let args = ["-C", typo.to_str().unwrap(), "ask"];
    let (code, out, err) = run_in_home(&other, home.path(), &args, Some(NO_OPTIONS));
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("no such directory"), "{err}");
    assert!(!typo.exists());
}

#[test]
fn a_reader_that_stops_early_ends_list_quietly() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path());
    for _ in 0..300 {
        store
            .create(serde_json::from_str(WITH_OPTIONS).unwrap())
            .unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_quey"))
        .arg("list")
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env_remove("QUEY_DIR")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0; 16];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut first).unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn the_tui_refuses_to_start_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = run(dir.path(), &[], None);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("needs a terminal"), "{err}");
}
