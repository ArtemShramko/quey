# quey: instructions for agents

quey is a queue of decisions you hand to the human. You post a question, carry on with work that does not depend on it, and read the answer back later. The human answers in a terminal UI. You never edit the queue files yourself.

The queue is `<root>/.quey/questions/`. By default, `quey` walks up from the current directory to the nearest existing `.quey/questions/` (stopping before `$HOME`) and falls back to the current directory. Post the first question from the project root; later commands find that queue from any subfolder. Pass `-C <dir>` / `--dir <dir>` or set `QUEY_DIR` to target a specific root, which must exist.

## When to post

One decision per question. Post when the choice is the human's to make and you cannot settle it from the request, the code or sensible defaults. Do not post questions you can answer yourself, and do not bundle several decisions into one question.

## Question format

`quey ask` reads this JSON from a file or from stdin:

```json
{
  "context": "Why you are asking, what you already ruled out, what each outcome changes. Stored for you and other agents; the human sees it only on request.",
  "question": "The single question the human sees, in their terms.",
  "options": [
    {
      "label": "Short name of the option",
      "pros": ["One upside per item"],
      "cons": ["One downside per item"]
    }
  ]
}
```

Rules:

- `context`, `question` and `options` are required. `context` and `question` must not be blank.
- `options` may be empty and has no upper limit.
- Every option needs `label`, `pros` and `cons`. `pros` and `cons` are lists with at least one non-blank item each. `null` is rejected.
- The human can always type a free-text answer. Do not add an "Other" or "Something else" option.
- Unknown fields are rejected.

## Commands

Post a question:

```
quey ask question.json
echo '{"context":"...","question":"...","options":[]}' | quey ask
```

Prints `{"id":"q0001","status":"posed"}`. Exit code 2 with a message on stderr if the JSON is invalid; nothing is stored.

List questions:

```
quey list
quey list --status posed
quey list --status answered
```

Prints a JSON array of full questions, oldest first.

Read one question:

```
quey get q0001
```

Prints the question. Exit code 1 if the id does not exist.

Wait for one or more answers:

```
quey wait q0001
quey wait --any q0001 q0002
quey wait q0001 --timeout 300
```

Blocks until the question is answered (all listed ids by default, or the first with `--any`), then prints the answered question JSON (or a JSON array for multiple ids without `--any`). Exit code 3 if `--timeout` elapses first.

Drop an obsolete unanswered question:

```
quey drop q0001
```

Removes the question only if its status is `posed`, printing `{"id":"q0001","status":"dropped"}`. The id is not used again. Refuses with exit code 1 if the question is already answered or does not exist.

## Reading the answer

A question has `"status": "posed"` until the human answers it. Then `status` is `"answered"`, `answered_at` is set, and `answer` is one of:

```json
{"kind": "option", "index": 0, "label": "Short name of the option"}
{"kind": "free_text", "text": "What the human typed"}
```

`index` is the position in the `options` array you posted. An answer does not change once given.

A stored question looks like this:

```json
{
  "id": "q0001",
  "status": "answered",
  "created_at": "2026-11-30T14:30:22Z",
  "answered_at": "2026-11-30T14:41:05Z",
  "context": "...",
  "question": "...",
  "options": [{ "label": "...", "pros": ["..."], "cons": ["..."] }],
  "answer": { "kind": "option", "index": 0, "label": "..." }
}
```

Run `quey get <id>` or `quey wait <id>` when you reach the point where you need the answer. Never poll in a tight loop.

## Exit codes

0 success. 1 not found, already answered, or I/O error. 2 invalid question or invalid arguments. 3 wait timed out.
