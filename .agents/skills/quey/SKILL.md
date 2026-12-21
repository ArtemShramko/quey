---
name: quey
description: >-
  Hand a decision to the human asynchronously through the project's quey queue
  without stopping work. Use during autonomous, long-running, background,
  subagent, or workflow runs, for batch approval queues, or whenever you have
  independent work to continue while the human decides. Do not use for a quick
  clarification during an active interactive turn where chat or ask_question is
  faster.
---

# quey

A per-project Q&A queue. You post decisions with the CLI; the human answers in
the `quey` TUI whenever they like. Never edit `.quey/questions/*.json` files
yourself.

## When to use `quey` vs chat / `ask_question`

- **Use `quey`** when running autonomously (`/goal`, multi-step plans,
  subagents, workflows, `/swarm`), posting batch approvals, or whenever other
  work can continue while waiting.
- **Use `ask_question` or direct chat** when the human is actively paired with
  you in this turn and nothing else can move forward without one quick answer.

## Queue location

`quey` walks up from the working directory to the nearest existing
`.quey/questions/` (stopping before `$HOME`) and falls back to the current
directory. Post the first question from the project root; later commands find
that queue from any subfolder. Pass `-C <dir>` or set `QUEY_DIR` when targeting
another root.

## Rules

- One decision per question. Do not bundle unrelated choices.
- Every option needs `label`, `pros`, and `cons`, each list with at least one
  non-blank item. Pros and cons must be specific to this choice.
- `context` is for you and other agents: why you ask, what you ruled out, what
  each outcome changes. The human sees it only on request (`c`).
- Free text is always available in the TUI. Do not add an "Other" option.
- For approvals of exact text (a message, ticket, or commit), lead with a short
  summary so the question list stays scannable, then include the exact text.

## Ask

```sh
quey ask question.json
```

Or pipe JSON on stdin:

```sh
quey ask <<'JSON'
{
  "context": "Why this is asked, what was ruled out, what changes with each answer.",
  "question": "The single question, in the human's terms.",
  "options": [
    {
      "label": "Short name",
      "pros": ["one upside per item"],
      "cons": ["one downside per item"]
    }
  ]
}
JSON
```

When running outside the sandbox, prefer writing a JSON file to your scratch
directory and calling `quey ask /path/to/question.json` so approvals stay
prefix-matchable.

Prints `{"id":"q0007","status":"posed"}`. Exit code `2` means the JSON was
rejected; stderr names the field. `options` may be empty when only free text
makes sense.

## Wait or keep working

Post, then do everything that does not depend on the answer.

When you want to be notified as soon as the human answers:

```sh
quey wait q0007
quey wait --any q0007 q0008
quey wait q0007 --timeout 3600
```

Launch `quey wait` as a background command (`WaitMsBeforeAsync: 500`): it stays
idle with minimal overhead, prints the answered JSON to stdout, and exits `0`
the moment the human answers, waking you automatically. Never poll in a shell
`sleep` loop; use `quey wait` or `schedule` instead.

Exit code `3` means `--timeout` elapsed before an answer arrived.

## Read and maintain

```sh
quey get q0007              # one question with its answer
quey list --status posed    # currently open questions
quey drop q0007             # remove an obsolete unanswered question
```

- Avoid dumping bare `quey list` or `quey list --status answered` straight into
  context on large queues; pipe through `jq` to select only the fields you need.
- An answered question has `"status": "answered"` and `answer` is either
  `{"kind":"option","index":0,"label":"..."}` or `{"kind":"free_text","text":"..."}`.
  Answers never change once given.
- Use `quey drop <id>` if a posed question becomes obsolete before the human
  answers it. `quey drop` refuses already-answered questions (exit `1`).
- If a free-text answer asks you something, answer it with a new `quey ask`,
  not in chat.

Full reference: `quey instructions`.
