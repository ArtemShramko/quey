//! Bringing a session's terminal to the front.
//!
//! The OS can raise an app, but only the terminal knows which of its windows
//! or tabs shows a given session. So the jump is a shell command run in the
//! session's own environment, where each terminal leaves its handle
//! (`KITTY_WINDOW_ID`, `TMUX_PANE`, ...). The terminal-specific part is the
//! `BUILT_IN` table, or the user's `QUEY_FOCUS`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// `(variable the terminal sets in its children, command that focuses it)`.
/// The first row whose variable the session carries is used.
///
/// kitty is driven through its socket only. Without one, `kitten` would talk
/// to whichever kitty quey itself runs in, where the session's window id can
/// name a different window.
const BUILT_IN: &[(&str, &str)] = &[
    (
        "KITTY_LISTEN_ON",
        r#"kitten @ focus-window --match "id:$KITTY_WINDOW_ID""#,
    ),
    (
        "KITTY_WINDOW_ID",
        "echo 'kitty remote control is off: add allow_remote_control and listen_on (see README)' >&2; exit 1",
    ),
];

const TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) const NO_TARGET: &str =
    "cannot focus this session's terminal; set QUEY_FOCUS (see README)";

/// The command for a session with environment `env`: the user's `custom`
/// command if there is one, else the built-in one for its terminal.
pub(crate) fn command(env: &[(String, String)], custom: Option<&str>) -> Option<String> {
    if let Some(custom) = custom.filter(|c| !c.trim().is_empty()) {
        return Some(custom.to_string());
    }
    BUILT_IN
        .iter()
        .find(|(variable, _)| env.iter().any(|(key, _)| key == variable))
        .map(|(_, command)| command.to_string())
}

/// Runs `command` through `sh -c` in the session's environment (not quey's
/// own, which may belong to another terminal) plus `QUEY_SESSION_PID`. Fails
/// with the command's first line of stderr.
pub(crate) fn run(command: &str, env: &[(String, String)], pid: u32) -> Result<(), String> {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .env("QUEY_SESSION_PID", pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run the focus command: {e}"))?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the focus command timed out".to_string());
            }
            Err(e) => return Err(format!("cannot run the focus command: {e}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("cannot run the focus command: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.lines().find(|line| !line.trim().is_empty());
    Err(match reason {
        Some(line) => format!("focus failed: {}", line.trim()),
        None => format!("focus failed: {}", output.status),
    })
}

/// The macOS app bundle hosting a session, given the executables of the
/// session's process and its ancestors, nearest first.
pub(crate) fn app_bundle(exes: &[PathBuf]) -> Option<PathBuf> {
    exes.iter().find_map(|exe| {
        let macos_dir = exe.parent()?;
        let contents = macos_dir.parent()?;
        let bundle = contents.parent()?;
        let is_bundle = macos_dir.file_name()? == "MacOS"
            && contents.file_name()? == "Contents"
            && bundle.extension()? == "app";
        is_bundle.then(|| bundle.to_path_buf())
    })
}

/// The parent of `pid` as `ps` reports it, for processes whose parent the
/// process table withholds.
#[cfg(unix)]
pub(crate) fn parent_pid(pid: u32) -> Option<u32> {
    let output = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let parent = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .ok()?;
    (parent != 0 && parent != pid).then_some(parent)
}

#[cfg(not(unix))]
pub(crate) fn parent_pid(_pid: u32) -> Option<u32> {
    None
}

/// Brings the app forward. This reaches the app, not a tab inside it.
#[cfg(target_os = "macos")]
pub(crate) fn activate_app(bundle: &Path) -> Result<(), String> {
    let status = Command::new("open")
        .arg("-a")
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run open: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("could not bring {} forward", bundle.display()))
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn activate_app(_bundle: &Path) -> Result<(), String> {
    Err(NO_TARGET.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_users_command_wins_over_the_built_in_one() {
        let kitty = env(&[("KITTY_WINDOW_ID", "5"), ("KITTY_LISTEN_ON", "unix:/tmp/k")]);
        assert_eq!(
            command(&kitty, None).as_deref(),
            Some(r#"kitten @ focus-window --match "id:$KITTY_WINDOW_ID""#)
        );
        assert_eq!(command(&kitty, Some("mine")).as_deref(), Some("mine"));
        assert!(command(&kitty, Some("  ")).unwrap().starts_with("kitten"));
        assert_eq!(command(&env(&[("TERM", "xterm")]), None), None);
    }

    #[cfg(unix)]
    #[test]
    fn kitty_without_a_socket_explains_instead_of_guessing_a_window() {
        let no_socket = env(&[("KITTY_WINDOW_ID", "5")]);
        let error = run(&command(&no_socket, None).unwrap(), &no_socket, 1).unwrap_err();
        assert!(error.contains("kitty remote control is off"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn the_command_does_not_inherit_queys_own_environment() {
        // Cargo sets this for the test process, so it is in quey's own environment.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let error = run(r#"echo "[$CARGO_MANIFEST_DIR]" >&2; exit 1"#, &[], 1);
        assert_eq!(error, Err("focus failed: []".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn the_command_sees_the_sessions_variables_and_pid() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let session = env(&[("KITTY_WINDOW_ID", "15"), ("OUT", out.to_str().unwrap())]);
        run(
            r#"printf '%s %s' "$KITTY_WINDOW_ID" "$QUEY_SESSION_PID" > "$OUT""#,
            &session,
            4242,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(out).unwrap(), "15 4242");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_command_reports_its_first_stderr_line() {
        let error = run(
            "echo 'remote control is off' >&2; echo more >&2; exit 3",
            &[],
            1,
        );
        assert_eq!(
            error,
            Err("focus failed: remote control is off".to_string())
        );
        assert!(
            run("exit 3", &[], 1)
                .unwrap_err()
                .starts_with("focus failed: ")
        );
    }

    #[cfg(unix)]
    #[test]
    fn ps_gives_the_parent_pid() {
        assert_eq!(
            parent_pid(std::process::id()),
            Some(std::os::unix::process::parent_id())
        );
        assert_eq!(parent_pid(1), None);
        assert_eq!(parent_pid(u32::MAX), None);
    }

    #[test]
    fn the_app_bundle_is_the_nearest_ancestor_inside_one() {
        let exes = [
            PathBuf::from("/opt/homebrew/bin/claude"),
            PathBuf::from("/bin/zsh"),
            PathBuf::from("/Applications/kitty.app/Contents/MacOS/kitty"),
            PathBuf::from("/Applications/Other.app/Contents/MacOS/other"),
        ];
        assert_eq!(
            app_bundle(&exes),
            Some(PathBuf::from("/Applications/kitty.app"))
        );
        assert_eq!(app_bundle(&exes[..2]), None);
        assert_eq!(app_bundle(&[PathBuf::from("/x.app/Contents/bin/y")]), None);
    }
}
