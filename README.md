# quey

A per-project Q&A queue between agents and you. Agents post questions with the CLI, you answer them in a terminal UI, agents read the answers back.

## Build

```
cargo install --path .
```

or `cargo build --release` and put `target/release/quey` on your PATH.

## Use

From the project root:

```
quey                  # open the TUI
quey instructions     # what agents are told; point them at it
```

The queue lives in `./.quey/questions/`, one JSON file per question. Add `.quey/` to the project's `.gitignore` if questions should not be committed.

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
| q | quit |

## Skill for Claude Code

`.claude/skills/quey/SKILL.md` teaches an agent when and how to use the queue. It loads for sessions started in this repository; for other projects copy the folder to `~/.claude/skills/quey/`.

## Agent commands

```
quey ask question.json        # or pipe JSON on stdin; prints {"id","status"}
quey list --status posed      # JSON array
quey get q0001                # one question with its answer
```

`quey instructions` prints the full guide, including the question JSON format.

## License

MIT, see LICENSE.
