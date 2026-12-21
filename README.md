# quey

A per-project Q&A queue between agents and you. Agents post questions with the CLI, you answer them in a terminal UI, agents read the answers back.

## Build

```
cargo install --locked --path .
```

or `cargo build --release` and put `target/release/quey` on your PATH.

## Use

From the project root:

```
quey                  # open the TUI
quey instructions     # what agents are told; point them at it
```

The queue lives in `<root>/.quey/questions/`, one JSON file per question. `quey` walks up from the current directory to the nearest existing `.quey/questions/` (stopping before `$HOME`), falling back to the current directory; pass `-C <dir>` / `--dir <dir>` or set `QUEY_DIR` to override it. Add `.quey/` to the project's `.gitignore` if questions should not be committed. If they are, ignore the empty `.quey/questions/.lock` that answering or dropping creates.

## Keys

| Key | Action |
|---|---|
| j / k, arrows | move |
| Tab | switch between the question list and the options |
| Enter | open the question's options; on an option, save it as the answer; on "Free text", type an answer |
| Esc | back to the question list, or cancel free text |
| f | filter: posed (default), answered, all |
| c | show or hide the agent's context notes |
| r | reload now (the list also refreshes every second) |
| J / K, g / G | scroll a long question (up to 5 lines, top, bottom); with the options focused, J / K scroll an option that does not fit |
| [ / ] | scroll a long context block |
| PgUp / PgDn | select a session in the Sessions pane; press again to move |
| Enter, on a session | bring that session's terminal to the front |
| j / k, arrows, Tab, Esc, on a session | back to where you were |
| q | quit |

In the free-text editor: `Left` / `Right` move the cursor, `Home` / `Ctrl+A` and `End` / `Ctrl+E` jump to line ends, `Backspace` / `Delete` / `Ctrl+W` / `Ctrl+U` edit, `Ctrl+J` / `Alt+Enter` insert a newline, `Enter` saves, and `Esc` cancels.

## Sessions

The pane under the question list shows the Claude Code, Codex CLI and Antigravity CLI sessions whose working folder is this project or below it. Each row has the agent, its state (working, idle, or waiting on you), the subscription % the session last reported, and its name. The pane refreshes every two seconds.

Codex writes its usage to its own session files, so its % needs no setup. Codex threads run from a desktop app or an IDE extension are not listed. A Codex row never shows waiting: one that says working may be waiting on you. With several Codex sessions in one folder, a row follows the thread its session started with. It may have no name or state if the session was resumed, or opened within 15 seconds of another.

### Claude usage %

Claude Code gives usage figures only to its status line command. Set that command to `quey statusline` in the `settings.json` of each Claude config dir you use:

```json
"statusLine": { "type": "command", "command": "quey statusline" }
```

`quey statusline` prints nothing and saves the figures to `~/.quey/usage/`. To keep a status line of your own, pass it after `--`:

```json
"statusLine": { "type": "command", "command": "quey statusline -- ~/.claude/statusline.sh" }
```

The % appears after the session's first reply, on plans that have subscription limits.

### Antigravity state and quota

An `agy` session is listed as soon as it runs in the folder. Its state, title and quota come from Antigravity's status line, so add this to `~/.gemini/antigravity-cli/settings.json`:

```json
"statusLine": { "type": "command", "command": "quey statusline", "stack_with_default": true }
```

`stack_with_default` keeps Antigravity's own status line on screen. Without the setting the row shows the session with no state or quota.

### Jumping to a session

PgUp or PgDn selects a session and Enter brings its terminal to the front. Only the terminal knows which of its windows shows a session, so quey runs a command in that session's environment:

- kitty is built in. It needs remote control over a socket, so add these lines to `kitty.conf` and restart kitty:

  ```
  allow_remote_control socket-only
  listen_on unix:/tmp/kitty
  ```

- For any other terminal or multiplexer, set `QUEY_FOCUS` to a shell command before starting quey. The command receives the session's terminal variables and `QUEY_SESSION_PID`. It uses quey's `PATH` and ignores shell startup and loader overrides from the session. These two examples follow the tools' documentation and have not been tested with quey:

  ```
  export QUEY_FOCUS='tmux switch-client -t "$TMUX_PANE"'
  export QUEY_FOCUS='wezterm cli activate-pane --pane-id "$WEZTERM_PANE"'
  ```

- With neither, on macOS quey brings the session's app forward, if it is a different app from the one quey runs in.

## Skills for agents

- **Claude Code:** `.claude/skills/quey/SKILL.md` loads for sessions started in this repository; for other projects copy the folder to `~/.claude/skills/quey/`.
- **Antigravity (`agy`):** `.agents/skills/quey/SKILL.md` teaches `agy` when to use `quey` vs `ask_question`, how to block asynchronously with `quey wait`, and how to drop obsolete questions; copy or symlink it into your project's `.agents/skills/quey/` or `~/.agents/skills/quey/`.

## Agent commands

```
quey ask question.json            # or pipe JSON on stdin; prints {"id","status"}
quey list --status posed          # JSON array
quey get q0001                    # one question with its answer
quey wait q0001                   # block until answered (--any, --timeout SECS)
quey drop q0001                   # remove an unanswered question
```

Pass `-C <dir>` / `--dir <dir>` or set `QUEY_DIR` on any command to target a specific project directory. `quey instructions` prints the full guide, including the question JSON format.

## License

MIT, see LICENSE.
