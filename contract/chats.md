# Chats: the tools, and what the Lanework app answers

Version: the contract's (`contract/kit.json`, 2.0.0). Card BE-03 (kit side);
the app side is FE-153.

The kit reads and manages the chats of three coding agents: Claude Code,
Codex and OpenCode. "Chat" is the kit's word for one conversation with
one agent (the app's UI still says "Sessions"). Five tools:

| MCP tool        | `lwk`                         | What it does                                   |
| --------------- | ----------------------------- | ---------------------------------------------- |
| `search_chats`  | `lwk chats grep PHRASE`       | A phrase in what was said, newest first        |
| `list_chats`    | `lwk chats ls`                | Chats by agent, date, title or first prompt, active or archived |
| `read_chat`     | `lwk chats show ID`           | One chat summed up: turns, tool calls with their durations, tokens |
| `archive_chats` | `lwk chats archive [ID...]`   | Archive chats, through the app                 |
| `restore_chats` | `lwk chats restore [ID...]`   | Bring archived chats back, through the app     |

`search_sessions` and `lwk sessions` are gone, with no alias: they are
`search_chats` and `lwk chats grep`.

## Rules every chat tool keeps

- **Scope.** Only chats run in the working folder, or in a folder inside
  it (`path` narrows it), are ever searched, listed, read, archived or
  restored. A chat run elsewhere is "not found", even by its exact id.
- **Read-only, except archive and restore.** The agents' files are only
  ever opened to read. Archive and restore are done by the app; the kit
  never moves a file itself.
- **Never deleted.** No tool deletes a chat. Permanent delete stays in the
  app.
- **Never a tool's output.** `read_chat` gives each tool call's name, a
  one-line input, when it ran, how long it took and whether it failed,
  but never what it printed.

## Where the chats are read from

| Agent       | Active                                                  | Archived                                                       |
| ----------- | ------------------------------------------------------- | -------------------------------------------------------------- |
| Claude Code | `$CLAUDE_CONFIG_DIR/projects/<folder>/<id>.jsonl` (else `~/.claude`) | `…/archived_sessions/<folder>/<id>.jsonl` (where Lanework moves them) |
| Codex       | `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-…-<id>.jsonl` (else `~/.codex`) | `$CODEX_HOME/archived_sessions/rollout-…-<id>.jsonl` or `.jsonl.zst` |
| OpenCode    | `opencode.db`, `session_v2` and the older `session` table | the row's `time_archived` (OpenCode's own; Lanework does not archive OpenCode chats) |

A Codex thread that another chat spawned is part of that chat and is not
listed on its own. An OpenCode sub-agent's session is part of its parent's.

## `list_chats`

Inputs: `agent` (`claude`, `codex`, `opencode`), `since`, `until`, `match`,
`archived` (default false: active chats), `limit` (default 50, at most
200), `path`.

- `since` and `until` compare with when the chat was **last written**.
  Each takes a date (`2026-11-18`, UTC), an ISO 8601 time
  (`2026-11-18T09:30:00Z`, `+07:00`), or how long ago (`30m`, `12h`,
  `7d`, `2w`). A date alone as `until` means the end of that day.
- `match` is a literal, case ignored, found in the title or in the first
  prompt typed.
- `turns` is how many prompts the person typed (not tool results, not
  what the CLI injected, not a compacted summary). It is counted only for
  the chats answered, within the call's 10 s; one not counted in time is
  `null`.

Answer:

```json
{"chats": [{"agent": "codex", "id": "0199…", "title": "Fix the build",
            "createdAt": "2026-11-18T08:00:00.000Z", "updatedAt": "2026-11-18T09:12:40.120Z",
            "turns": 4, "archived": false, "cwd": "/work/app", "file": "sessions/2026/11/18/rollout-….jsonl"}],
 "truncated": false}
```

## `read_chat`

Inputs: `id` (required: a UUID, or OpenCode's `ses_…`), `agent` (only when
two agents have a chat with that id), `limit` (tool calls listed, default
100, at most 200), `path`.

Answer:

```json
{"agent": "claude", "id": "1111…", "title": "Fix the build", "cwd": "/work/app",
 "model": "claude-…", "createdAt": "…", "updatedAt": "…", "archived": false,
 "file": "projects/-work-app/1111….jsonl",
 "turnCount": 2, "turns": [{"at": "…", "prompt": "please fix the build", "toolCalls": 2}],
 "toolCallCount": 2,
 "toolCalls": [{"turn": 1, "name": "Bash", "input": "cargo build", "at": "…", "durationMs": 1500, "error": false}],
 "tokens": {"input": 10, "output": 5, "cacheRead": 100, "cacheWrite": 20, "reasoning": 2},
 "truncated": false}
```

- `turns` lists the first 100; `toolCalls` the first `limit`, in order.
  `turnCount`, `toolCallCount` and `tokens` cover the whole chat;
  `truncated` says a list was cut.
- `durationMs` is from the call to its result (Claude Code: the
  `tool_use` line to the `tool_result` line; Codex: the call to its
  `…_output`; OpenCode: the tool part's own times). `null` when the call
  never got a result. `error` is `null` when the agent does not say.
- `tokens` are as the agent reports them: Claude Code's `usage` once per
  API message; Codex's last `token_count` totals (its `input` includes the
  cached part); OpenCode's session totals.

## `archive_chats` and `restore_chats`

Inputs: `ids` (up to 100), and/or the `list_chats` filters (`agent`,
`since`, `until`, `match`; not `archived`); at least one of the two.
`confirm`, `limit` (the most chats one call acts on, default 50, at most
100; more matching is refused, not cut), `path`.

`archive_chats` picks among active chats, `restore_chats` among archived
ones. OpenCode chats are listed under `skipped`.

### The dry run, then the act (D8)

1. Called **without** `confirm`, the tool changes nothing. It answers:

   ```json
   {"action": "archive", "dryRun": true,
    "chats": [ /* as list_chats, without turns */ ],
    "skipped": [{"id": "…", "reason": "No active chat with this id in this project's folders (or the filter leaves it out)."},
                {"agent": "opencode", "id": "ses_…", "reason": "OpenCode chats are not archived or restored through Lanework."}],
    "confirm": "1796280000000-9f3c0a1b2c3d4e5f",
    "expiresAt": "2026-11-18T10:15:00.000Z"}
   ```

   `confirm` is `null` when there is nothing to act on.

2. Called again with the **same** ids or filters and `confirm` set to that
   token, it acts on exactly those chats. The token fits one action, one
   scope and one list, for 15 minutes: if the filters now pick another
   chat, or the list changed, the call is refused `invalid` and nothing
   moves. Run the dry run again.

   ```json
   {"action": "archive", "dryRun": false,
    "done": [{"agent": "codex", "id": "0199…"}],
    "failed": [{"agent": "claude", "id": "1111…", "message": "That conversation is already there."}],
    "skipped": []}
   ```

`lwk chats archive … --yes` acts without the dry run (the CLI only; MCP
always needs the token). The token is not a secret: it makes sure the
list acted on is the list that was shown.

### When it refuses (D1, D2)

Both tools ask the app first (`chats_status`, below), dry run included, and
refuse without changing anything:

| Case | `error` | Message says |
| ---- | ------- | ------------ |
| No app running (no socket, or it does not answer) | `unavailable` | Open Lanework, turn on Chat management (Settings → Harness → Lanework) |
| `LWK_NO_SOCKET` set | `unavailable` | lwk does not ask the app while it is set |
| The app does not know `chats_status` (older than FE-153) | `unavailable` | Update Lanework, then turn on Chat management |
| Chat management off (the default) | `disabled` | Turn it on in Settings → Harness → Lanework → Chat management |

`lwk mcp` lists `archive_chats` and `restore_chats` in `tools/list` only
while `chats_status` answers `enabled: true`; asked to call them anyway,
it refuses as above. `lwk serve` never runs them (`invalid`): it is the
engine the app runs, not a client of the app.

## The app's side: kit socket methods (FE-153)

What the Lanework app answers on its kit socket (`<app home>/run/kit.sock`,
the wire of `electron/main/kit-socket.ts`: one JSON object per line each
way, `id` echoed). lwk opens one connection per call.

### Read tools: forward to `lwk serve`

`search_chats`, `list_chats` and `read_chat` take the same params as the
tools, plus `cwd` and `roots` as every kit method does. The app forwards
them to its `lwk serve` with the resolved scope, as it does
`find_files`. Add them to `KIT_METHODS` (and drop `search_sessions`). An app
that answers `invalid` "Unknown method: …" is older than them: lwk then
runs the tool in-process.

### `chats_status`

```
→ {"id": 1, "method": "chats_status", "params": {"cwd": "/work/app", "roots": ["/work/app"]}}
← {"id": 1, "result": {"enabled": false}}
```

- `enabled`: the "Chat management" switch (Settings → Harness → Lanework),
  **off by default**. Nothing else is required in the answer.
- Must be cheap: `lwk mcp` asks it on every `tools/list`.

### `chats_archive` and `chats_restore`

Sent only after `chats_status` said `enabled: true`, and after the dry run
was confirmed (or `--yes`).

```
→ {"id": 1, "method": "chats_archive", "params": {
     "cwd": "/work/app", "roots": ["/work/app"],
     "chats": [{"agent": "claude", "id": "1111…", "cwd": "/work/app"},
               {"agent": "codex", "id": "0199…", "cwd": "/work/app/sub"}]}}
← {"id": 1, "result": {"done": [{"agent": "claude", "id": "1111…"}],
                       "failed": [{"agent": "codex", "id": "0199…", "message": "codex archive failed: …"}]}}
```

- `chats` (1 to 100): `agent` is `claude` or `codex`; `id` a chat id;
  `cwd` the folder the chat ran in, as its transcript records it: the
  `folder` `agent-archive.ts` takes.
- The app must **not** trust the list. For each chat it checks that the
  switch is on, that `cwd` lies inside the request's scope (`cwd` and
  `roots`, resolved as for any kit method), that the id is a chat id, and
  that the chat is one of that folder's (its session store or the
  transcript), then calls `archiveAgentTranscript` /
  `unarchiveAgentTranscript` (FE-72) so the session store follows
  (FE-112). A chat that fails goes under `failed` with a message; the
  others still go through.
- Every chat sent is answered in `done` or `failed`.
- Switch off when the call arrives: answer
  `{"error": {"code": "disabled", "message": "…"}}` and move nothing.
- Errors are the contract's `errorCodes`; `disabled` is new in 2.0.0.

lwk waits up to 60 s for the answer. If the app goes away mid-call, lwk
says so and suggests `list_chats` to see what changed.
