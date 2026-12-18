---
name: quey
description: Hand a decision to the human without stopping work. Post the question to the project's quey queue with context and options that carry pros and cons, carry on, and read the answer back later. Use whenever a choice is the user's to make and cannot be settled from the request, the code or sensible defaults.
---

# quey

The human answers in a terminal UI (`quey`) whenever they like. You never edit the queue files.

## Rules

- One decision per question. Never bundle several choices into one.
- `quey` walks up to the nearest existing `.quey/questions/` (stopping before `$HOME`). Post the first question from the project root; later commands find that queue from any subfolder. Pass `-C <dir>` or set `QUEY_DIR` to target a specific root.
- Every option needs `label`, `pros` and `cons`, each list with at least one item. Pros and cons are what the human decides on, so they must be specific to this choice.
- `context` is for you and other agents: why you ask, what you ruled out, what each outcome changes. The human sees it only on request.
- Free text is always available to the human. Do not add an "Other" option.
- When you need the human's approval of an exact text (a message, a ticket, a commit), put the full text in `question`.

## Ask

```sh
quey ask <<'JSON'
{
  "context": "Why this is asked, what was ruled out, what changes with each answer.",
  "question": "The single question, in the human's terms.",
  "options": [
    { "label": "Short name", "pros": ["one upside per item"], "cons": ["one downside per item"] }
  ]
}
JSON
```

Prints `{"id":"q0007","status":"posed"}`. Exit code 2 means the JSON was rejected; the message names the field. `options` may be empty when only free text makes sense.

## Read, wait, or drop

```sh
quey get q0007              # one question with its answer
quey wait q0007             # block until answered and print JSON (--any, --timeout SECS)
quey list --status posed    # still open
quey drop q0007             # delete an obsolete unanswered question
```

Avoid dumping unfiltered `quey list` or `--status answered` directly into context on mature queues; pipe through `jq` if inspecting history.

An answered question has `"status": "answered"` and `answer` is either `{"kind":"option","index":0,"label":"..."}` (`index` into your `options`) or `{"kind":"free_text","text":"..."}`. Answers do not change once given, and `quey drop` refuses already-answered questions.

## Keep working

Post, then do everything that does not depend on the answer. Check `quey get` or block with `quey wait` when you reach the point that needs it; never poll in a tight loop. If an unanswered question becomes obsolete, remove it with `quey drop` instead of editing queue files. A free-text answer that asks you something is answered with a new `quey ask`, not in chat.

Full reference: `quey instructions`.
