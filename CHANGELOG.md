# Changelog

All notable changes to lwk are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
The kit contract (`contract/kit.json`) has its own semantic version, given in each release.

## [Unreleased]

## [0.5.1] - 2026-12-24

Kit contract: **2.1.0**, unchanged (no tool, input or answer changed).

### Changed

- `find_files` with git signals runs `git` with fsmonitor, hooks, signature checks and lazy fetching off, without the filters a repository sets in its own config, and does not look inside submodules for changes. Filters in your own git config, such as Git LFS's, still run.

## [0.5.0] - 2026-12-09

Kit contract: **2.1.0** (a new tool, `read_image`; nothing existing changed).

### Added

- `read_image` (MCP) and `lwk image PATH` (CLI): a PNG or JPEG shrunk for an agent to look at. A screenshot costs about `width * height / 750` tokens; this scales it so its longest side is at most 1024 px (`max_edge` / `--max-edge`, up to 4096, never enlarged) and encodes it again as JPEG (quality 80) or PNG, whichever is smaller (PNG when it has transparency). The MCP tool answers an image block and a line with the original and new width, height and bytes; the command writes the copy to `--out FILE` or a new temp file and prints its path and that line. The original is never written (`--out` naming it is refused). Files over 25 MB, pictures over 8192 x 8192 and other formats are `invalid`; the path follows the other tools' scope rules.
- `lwk mcp` tells agents to prefer `read_image` to reading a screenshot's file.
- `lwk serve` answers `read_image` too (`data` in base64). The Lanework app's kit socket has no such tool, so it is always answered in-process.
- Pure-Rust `image` (png and jpeg codecs only) and `base64` are new dependencies.

## [0.4.1] - 2026-12-05

Kit contract: **2.0.0**, unchanged (no tool, input or answer changed).

### Changed

- `lwk mcp` tells agents two more rules in its instructions (BE-07): an empty answer is complete, so do not search again with grep or find; and use the shell only for what the tools skip on purpose (files .gitignore excludes, such as node_modules, dist or .env, and git history). The Lanework app can then stop sending its own copy of these rules.

## [0.4.0] - 2026-12-02

Kit contract: **2.0.0** (breaking: `search_sessions` is removed; the `chats` tools and the `disabled` error code are new).

### Added

- `lwk chats`, the chat tools (BE-03). A chat is one conversation with Claude Code, Codex or OpenCode; only those run in the working folder or inside it are reached. Everything is in [`contract/chats.md`](contract/chats.md).
  - `lwk chats ls` (`list_chats`): chats newest first, filtered by `--agent`, `--since` / `--until` (a date, an ISO time, or `7d`-style), `--match` on the title or first prompt, and `--archived`. Each comes with its turn count.
  - `lwk chats show ID` (`read_chat`): one chat summed up. Its turns, each tool call with the turn it answered, a one-line input, its duration and whether it failed, and the token totals. Never a tool's output; 100 tool calls by default, 200 at most.
  - `lwk chats archive` / `lwk chats restore` (`archive_chats`, `restore_chats`): by ids or by the `ls` filters. A dry run first, which answers the list and a `confirm` token; the second call with that token (or `--yes` on the command line) acts on exactly that list. They act only through the Lanework app, with Chat management turned on there (off by default), so the app's chat list follows. Without the app, with an app too old, or with the switch off, they refuse and say what to do. `lwk mcp` lists them only while the app allows them. OpenCode chats are skipped; nothing is ever deleted.
- Archived chats are read: Lanework's Claude archive (`archived_sessions/` in the Claude config folder) and Codex's own (`$CODEX_HOME/archived_sessions/`, `.jsonl.zst` included, through the pure-Rust `ruzstd` decoder).
- Error code `disabled`: the app's switch for an action is off.

### Changed

- `lwk mcp` names the chat tools in its instructions to agents, and says to show archive/restore's dry run to the user before confirming.
- An app that answers "Unknown method" for a tool lwk knows (it is older than this lwk) no longer fails the call: the tool runs in-process.

### Removed

- `search_sessions` and `lwk sessions`, with no alias. Use `search_chats` and `lwk chats grep`, which answer each chat as `{agent, id, title, updatedAt, file, lines}` (was `{harness, sessionId, title, at, file, lines}`); the MCP answer is `{"chats": [...]}` (was `{"sessions": [...]}`).

## [0.3.0] - 2026-11-19

Kit contract: **1.2.0**, unchanged (no input or answer changed shape; only the `find_files` description now mentions hidden files).

### Added

- `LWK_NO_SOCKET=1` (any value but empty or `0`) makes every command (`find`, `grep`, `sg`, `ls`, `sessions`) and every `lwk mcp` tool call run in-process without connecting to the app's `kit.sock`. The Lanework app sets it when it spawns lwk for each search, which would otherwise ask the app back.

### Changed

- `find_files` (`lwk find`) lists hidden files and folders in a git repository, as the app's quick-open (fff) does: `.gitignore` and the other ignore files still apply, and nothing named `.git` is ever listed. Outside a repository hidden files are still skipped, as fff skips them. `list_files`, `search_text` and `search_structural` still skip hidden files; `lwk ls` answers exactly as before. The file-list cache keeps the hidden walk in its own file (`<hash>-hidden.bin`).
- `lwk mcp` tells agents when to use each tool instead of the shell (`grep -r`, `find`, `ls -R`, `cat`/`head`/`sed -n`), with example structural patterns, that answers are already capped, and to load the tools first when they load on demand.

### Fixed

- `lwk mcp` reports the binary's version in `serverInfo` (it said 0.1.0).
- `find_files` breaks ties as fff-search 0.11.0 does, with or without `git`: equal files come in fff's file order (files fff can index first, then by folder, then by name), and the page is cut with fff's partial sort. With `git: true` the top 20 of all 10 comparison queries on the Lanework checkout are now the same as the app's. With more than 4,096 matches equal files stay in fff's file order without the partial sort: on trees that big fff's own order of equal files changes from call to call.

## [0.2.0] - 2026-11-18

Kit contract: **1.2.0** (additive; calls written for 1.0.0 answer as before).

### Added

- `lwk serve`: a long-running server that reads JSON lines on stdin and writes answers on stdout, in the wire format of the Lanework app's kit socket. Calls can run in parallel and answer out of order. `hello` returns the versions, `cancel` stops a call, `shutdown` stops the server, and `--idle-exit SECS` exits after a quiet period. File lists stay in memory between calls. Protocol: [`contract/serve.md`](https://github.com/lanework-dev/kit/blob/v0.2.0/contract/serve.md).
- `lwk find --git` (tool input `git: true`): files with uncommitted changes and files from recent commits rank higher, as in fff-search 0.11.0. git runs as a subprocess. Commits are cached until HEAD moves; status is kept for 2 s.
- `lwk grep` and `lwk sg` can search a single file. The CLI prints the path as you typed it.
- `--max-lines N` for `grep` and `sg` (tool input `max_lines`, default and maximum 2000) caps the total number of lines returned.
- `lwk sg -g/--glob GLOB` (tool input `globs`): the same globs and `!` excludes as `grep`.
- Structural patterns that lack a body, such as `def $F($$$ARGS)`, `fn $N($$$A)` or `function $F($$$A)`, are retried with the body added. The answer's `note` names the pattern that was searched and the declarations it skips.
- Example patterns for each language in the `search_structural` tool description.
- Error code `cancelled` and the optional `note` field in answers.
- `bench/serve_bench.py` and a serve section in BENCHMARKS.md.

### Changed

- The tool input `folder` is now `path`, which may name a folder or a file. `folder` is still accepted as an alias.
- `lwk help` and the tool descriptions say that `--limit` counts files, each returned with all its matching lines.
- A path outside the project now answers with the error code `scope` instead of `not_found`, so lwk does not reveal what exists outside it.

### Fixed

- `lwk grep` and `lwk sg` refused a file path with "That is not a folder".
- `lwk sg` rejected `-g`, although the README listed it as a common option.

## [0.1.0] - 2026-11-18

First release. Kit contract: **1.0.0**.

### Added

- `lwk find QUERY` (`find_files`): fuzzy, typo-tolerant file search, best first, with fff's ranking on [frizbee](https://github.com/saghen/frizbee).
- `lwk grep QUERY` (`search_text`): text search on ripgrep's crates. The query is a literal unless you pass `-E`; globs support `!` excludes.
- `lwk sg PATTERN` (`search_structural`): search by syntax with ast-grep patterns, in ts, tsx, js, jsx, json, css, html, python, rust and go.
- `lwk ls` (`list_files`): the files `rg` would search.
- `lwk sessions QUERY` (`search_sessions`): past Claude Code, Codex and OpenCode conversations about the folder.
- `lwk mcp`: a stdio MCP server named `lanework-kit` that serves the same five tools.
- `--json` output in the shapes of `contract/kit.json`, and `lwk version --json`.
- Answers are capped for an agent's context. They respect `.gitignore`, skip hidden and binary files, and say when they were cut. Exit codes: 0 found, 1 nothing found, 2 error.
- Scope rules: searches stay inside the project folder. A path that climbs out with `..`, a symlink pointing outside, and `$HOME` or `/` are refused.
- An on-disk file-list cache for `find` and `ls`, checked against folder and ignore-file change times; `LWK_NO_CACHE=1` turns it off.
- When the Lanework app is running, lwk asks the app's kit socket first.
- `lwk COMMAND ARGS` runs any other command unchanged.
- `lwk hook on|off|status`: an opt-in Claude Code hook that rewrites plain `grep -r` to `lwk grep` (off by default).
- Releases for macOS (signed with a Developer ID, notarized) and Linux (static musl), a shell installer and a Homebrew tap.

[Unreleased]: https://github.com/lanework-dev/kit/compare/v0.5.1...HEAD
[0.5.1]: https://github.com/lanework-dev/kit/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/lanework-dev/kit/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/lanework-dev/kit/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/lanework-dev/kit/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/lanework-dev/kit/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/lanework-dev/kit/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/lanework-dev/kit/releases/tag/v0.1.0
