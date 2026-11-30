//! End to end through the built binary, each test in its own temp project dir.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use queuey::model::Answer;
use queuey::store::Store;

const WITH_OPTIONS: &str = r#"{"context":"Picking a backend","question":"Which backend?","options":[{"label":"Files","pros":["no deps"],"cons":["no queries"]},{"label":"SQLite","pros":["queries"],"cons":["C build"]}]}"#;
const NO_OPTIONS: &str =
    r#"{"context":"Need a name","question":"What should the project be called?","options":[]}"#;

fn run(dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_queuey"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn queuey");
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
                text: "call it queuey".into(),
            },
        )
        .unwrap();
    let (_, out, _) = run(dir.path(), &["get", "q0001"], None);
    let q = json(&out);
    assert_eq!(q["answer"]["kind"], "free_text");
    assert_eq!(q["answer"]["text"], "call it queuey");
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
    assert!(!dir.path().join(".queuey").exists());
}

#[test]
fn instructions_print_the_agent_guide() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, _) = run(dir.path(), &["instructions"], None);
    assert_eq!(code, 0);
    assert!(out.contains("queuey ask"));
    assert!(out.contains("\"kind\": \"free_text\""));
    assert!(out.contains("Exit codes"));
}
