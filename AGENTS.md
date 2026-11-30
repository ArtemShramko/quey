# queuey: instructions for agents

queuey is a queue of decisions you hand to the human. You post a question, carry on with work that does not depend on it, and read the answer back later. The human answers in a terminal UI. You never edit the queue files yourself.

The queue is `./.queuey/questions/` in the current directory. Run every queuey command from the project root so you and the human see the same queue.

## When to post

One decision per question. Post when the choice is the human's to make and you cannot settle it from the request, the code or sensible defaults. Do not post questions you can answer yourself, and do not bundle several decisions into one question.

## Question format

`queuey ask` reads this JSON from a file or from stdin:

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
queuey ask question.json
echo '{"context":"...","question":"...","options":[]}' | queuey ask
```

Prints `{"id":"q0001","status":"posed"}`. Exit code 2 with a message on stderr if the JSON is invalid; nothing is stored.

List questions:

```
queuey list
queuey list --status posed
queuey list --status answered
```

Prints a JSON array of full questions, oldest first.

Read one question:

```
queuey get q0001
```

Prints the question. Exit code 1 if the id does not exist.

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

Run `queuey get <id>` when you reach the point where you need the answer. Do not poll in a tight loop. If you must wait, sleep at least 30 seconds between checks.

## Exit codes

0 success. 1 not found or I/O error. 2 invalid question.
