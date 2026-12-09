# lanework-kit (`lwk`)

Fast file, text, structural and chat search for coding agents, as one small
native binary. It is the search kit of the [Lanework](https://github.com/fuongz/lanework)
desktop app, on the command line and as an MCP server.

`lwk` asks the running Lanework app first (its warm index). With no app to
answer, it runs the same tools in-process, in your working folder.
`LWK_NO_SOCKET=1` (any value but empty or `0`) skips the app: every command,
`lwk mcp` included, runs in-process without connecting to its socket. The app
sets it when it spawns lwk for each search, which would otherwise ask the app
back.

## Install

Homebrew (macOS, Linux):

```sh
brew trust lanework-dev/tap   # once; Homebrew 7 loads only trusted non-official taps
brew install lanework-dev/tap/lanework-kit
```

Shell script (macOS, Linux):

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/lanework-dev/kit/releases/latest/download/lanework-kit-installer.sh | sh
```

Builds: Apple silicon and Intel macOS, and x86_64 and aarch64 Linux (musl,
static). macOS binaries are signed and notarized. Each archive holds `lwk`,
`LICENSE` and `THIRD_PARTY_LICENSES.md`.

From source (needs a Rust toolchain):

```sh
cargo install --git https://github.com/lanework-dev/kit lanework-kit
```

or, in a checkout of this repo, `cargo install --path .`.

## Commands

```text
lwk find QUERY [FOLDER]        Fuzzy-find files by path, best first
lwk grep QUERY [PATH]          Search file contents (a literal unless -E)
lwk sg PATTERN [PATH]          Search code by syntax (ast-grep pattern)
lwk ls [FOLDER]                List the files rg would search
lwk image PATH                 Shrink a screenshot (longest side 1024 px) for an agent to look at
lwk chats grep PHRASE [FOLDER] Search what was said in past Claude Code, Codex and OpenCode chats
lwk chats ls [FOLDER]          List chats by agent, date, title or first prompt, archived
lwk chats show ID [FOLDER]     Sum up one chat: turns, tool calls and their durations, tokens
lwk chats archive [ID...]      Archive chats, through the Lanework app (dry run first)
lwk chats restore [ID...]      Restore archived chats, through the Lanework app
lwk hook on|off|status         Claude Code hook that runs plain grep -r as lwk
lwk mcp                        Serve the kit's tools as an MCP server (stdio)
lwk serve [--idle-exit SECS]   Answer kit calls as JSON lines on stdin/stdout
lwk COMMAND [ARGS...]          Run any other command unchanged
```

Options: `--max-edge N`, `--out FILE` (`lwk image`), `--json`, `--limit N`, `--max-lines N`, `--git`, `-E/--regex`,
`-F/--fixed-strings`, `-i/--ignore-case`, `-s/--case-sensitive`,
`-g/--glob GLOB`, `--lang LANG` (`lwk help` has the full text). `.gitignore` is respected. In a git
repository `lwk find` lists hidden files and folders too (never `.git/`), as
the app's quick-open does; the other commands, and `lwk find` outside a
repository, skip them. Exit code: 0 found, 1 nothing found, 2 error.

### A picture for an agent: `lwk image`

A screenshot costs an agent about `width * height / 750` tokens, so a
2880 x 1800 one is some 6900 of them, and most of its pixels are wasted on
it. `lwk image PATH` scales a PNG or JPEG down so its longest side is at most
1024 px (`--max-edge N`, up to 4096; a smaller picture is never enlarged) and
encodes it again as JPEG (quality 80) or PNG, whichever is smaller, PNG
alone when it has transparency. It writes the copy to `--out FILE`, or to a
new file in the temp folder, and prints that path and a line with the sizes:

```text
$ lwk image shots/popover.png
/var/folders/.../lwk-image-popover-4242.jpeg
original 2880x1800, 412345 bytes -> 1024x640, 85000 bytes (jpeg)
```

The original is never written, and `--out` naming it, by any path or link,
is refused. It takes a file of 25 MB at most and 8192 x 8192 pixels at most,
and only PNG and JPEG. Its MCP tool is `read_image`: it answers an image
block and that line. It runs in-process only (the Lanework app has no such
tool), and the path must be inside the working folder.

### Ranking by git state: `find --git`

`lwk find QUERY --git` ranks files with uncommitted changes and recently
committed files higher, the way an editor's quick-open does, so the file you
are working on comes before a same-named file you are not. Without `--git`
the order depends on the query alone. Reading `git status` again costs about
17 ms, and the status is cached for 2 s, so calls in quick succession pay for
it once. (`find_files` takes `git: true` for the same.)

### One file, and how much grep and sg answer

- `lwk grep` and `lwk sg` take one file as `PATH` as well as a folder. The
  file is searched alone and its matches are printed under the path as typed.
  `find` and `ls` still want a folder.
- `-g/--glob` works for `sg` as it does for `grep`: only files matching the
  glob, and a leading `!` excludes.
- `--limit N` counts **files**, each with all its matching lines.
  `--max-lines N` caps the matching lines in total over all files (default
  and most 2000).

### Structural patterns that need a body

A declaration pattern that lacks its body (`def $F($$$A)`, `fn $N($$$A)`,
`impl $T`, `function $F($$$A)`) matches nothing as written, so `lwk sg` runs
it with the body added and says so: on stderr in the CLI, and as the `note`
beside the result in `lwk serve`. The note names the pattern it searched and
what that skips, for example: searched `def $F($$$A): $$$BODY` (added the
body the pattern needs; it skips defs with a return annotation; to match
those, add `-> $R` before the colon).

### File-list cache

`lwk find` and `lwk ls` keep each folder's file list on disk, so a repeat call
does not walk the tree again. Like git's untracked cache, every call checks the
change time of each folder and each ignore file (`.gitignore`, `.ignore`,
`.rgignore`, `.git/info/exclude`, the global excludes file). Only folders that
changed are read again, and a changed ignore file means a full walk. The
answer is always the same as without the cache.

- Location: `$XDG_CACHE_HOME/lwk`, else `~/Library/Caches/lwk` (macOS) or
  `~/.cache/lwk` (Linux). One file per folder; deleting them is always safe.
- `LWK_NO_CACHE=1` turns it off.
- The first call for a folder pays the full walk, and so does the first call
  after an ignore file changes. Trees of more than 500,000 files are not
  cached.
- When the Lanework app answers over its socket, it uses its own index.
- `lwk serve` has this disk cache and a RAM cache on top (below).

## Chats: `lwk chats`

A chat is one conversation with Claude Code, Codex or OpenCode. `lwk chats`
reads them where the agents keep them, only those run in the working
folder or a folder inside it, and never deletes one.

```sh
lwk chats grep "kit socket"                  # what was said, newest first
lwk chats ls --agent codex --since 7d        # chats by agent and date
lwk chats ls --match "fix the build"         # in the title or first prompt
lwk chats ls --archived                      # archived ones
lwk chats show 0199a1b2-…                    # turns, tool calls with durations, tokens
lwk chats archive --agent codex --match test # dry run: the list and a token
lwk chats archive --agent codex --match test --confirm 1796…-9f3c…
```

- `ls` filters: `--agent claude|codex|opencode`, `--since WHEN`, `--until
  WHEN` (last written; WHEN is `2026-11-18`, an ISO time, or `30m`, `12h`,
  `7d`, `2w`), `--match TEXT`, `--archived`. Each chat comes with its turn
  count: the prompts typed.
- `show` gives the turns, each tool call with the turn it answered, its
  input on one line, how long it took and whether it failed, and the
  tokens. Never a tool's output. `--limit N` lists N tool calls (100 by
  default, 200 at most).
- Archived chats are read too: Lanework's Claude archive
  (`~/.claude/archived_sessions/`) and Codex's own
  (`~/.codex/archived_sessions/`, compressed `.jsonl.zst` included).
- `archive` and `restore` take ids, the `ls` filters, or both. They act
  only through the Lanework app, so its chat list follows, and only with
  **Chat management** on (Settings → Harness → Lanework; off by default).
  Without the app, or with the switch off, they refuse and say so. First
  they show what they would do and a token; `--confirm TOKEN` acts on
  exactly that list, `--yes` acts at once. OpenCode chats are skipped.

`--json` prints the tool's answer. Every answer, and the socket methods the
app answers for archive and restore, is in [contract/chats.md](contract/chats.md).
`lwk sessions` is gone: it is `lwk chats grep`.

## `lwk serve`

`lwk serve` is one long-lived process that answers the kit's calls as JSON
lines on stdin and stdout. It is for the Lanework app and for editors: they
keep one process running, and its file lists and fuzzy index stay warm in
memory, so a repeat `find_files` or `list_files` does not start a process,
read the cache file or build an index. It speaks the same wire as the app's
kit socket, so a client of that socket needs no change.

```sh
lwk serve                    # runs until stdin closes or it is sent shutdown
lwk serve --idle-exit 600    # also exits 0 after 600 s with nothing to do
```

Send one JSON object per line, for example
`{"id": 1, "method": "find_files", "params": {"query": "kit sock", "cwd": "/work/app"}}`;
answers come back on stdout, in the order the calls finish, matched by `id`.
Several requests may be in flight, and `cancel` stops one. The full protocol
(methods, errors, `cwd` and `roots`, examples) is in
[contract/serve.md](contract/serve.md); the contract's version is in
`contract/kit.json`.

- `--idle-exit SECS`: exit 0 once SECS seconds pass with nothing in flight
  and no line received. The default, `0`, means never.
- **RAM cache.** Each folder's file list and fuzzy index are kept in memory,
  checked against the folders' and ignore files' change times on every call,
  rebuilt when stale, dropped after a period unused, and bounded in total.
  Nothing from it is kept across runs and it changes no answer, only the time
  to give it.
- **Disk cache.** A fresh `lwk serve` starts from the same on-disk file-list
  cache as the CLI (see above), so its first call for a folder does not
  have to walk the tree if an earlier `lwk` left a cache file.
- `LWK_NO_CACHE=1` turns both off. Serve never reads or writes the app's own
  index.

What it costs is in [BENCHMARKS.md](BENCHMARKS.md): the repeated-call numbers
through one process, next to the CLI's.

## MCP setup

`lwk mcp` serves the kit over stdio. The server name is `lanework-kit`; its
tools are `find_files`, `search_text`, `search_structural`, `list_files`,
`search_chats`, `list_chats`, `read_chat` and `read_image` (a screenshot
shrunk to look at, in place of reading the file), and `archive_chats` and
`restore_chats` while the Lanework app has Chat management on (only then
does `tools/list` name them). Each runs in the folder the agent was
started in. `search_sessions` is now `search_chats`.

Each tool takes `path` for the folder it runs in; `folder` is its older name
and is still accepted (giving both, with different values, is an error).
`search_text` and `search_structural` also take one file as `path`, and
`max_lines`; `find_files` takes `git`.

**Claude Code**

```sh
claude mcp add lanework-kit -- lwk mcp
```

**Codex** (`~/.codex/config.toml`)

```toml
[mcp_servers.lanework-kit]
command = "lwk"
args = ["mcp"]
```

**OpenCode** (`opencode.json`)

```json
{
  "mcp": {
    "lanework-kit": { "type": "local", "command": ["lwk", "mcp"], "enabled": true }
  }
}
```

## Scope rules

The tools search the project folder only:

- A `FOLDER` (or the file for `grep` and `sg`) must be inside the working folder. `..` that climbs out of it is
  refused.
- A symlink that points outside the project folder is refused.
- Your home folder (`$HOME`) itself and `/` are never searched.

(When the Lanework app is running and the folder belongs to the same project,
the app may answer for it.)

## The hook is off by default

`lwk hook on` adds one entry to Claude Code's `PreToolUse` hooks (matcher
`Bash`, command `lwk rewrite`) in `$CLAUDE_CONFIG_DIR/settings.json`
(default `~/.claude/settings.json`). It then turns a plain recursive
`grep -rn "literal" folder` into `lwk grep`. `lwk hook off` removes that entry
and nothing else; other hooks and every other key stay as they were, and a
settings file that does not parse is refused, never repaired. `lwk hook status`
prints `on` or `off`.

Why it is off until you ask:

- It runs before **every** Bash call, and changes what the agent runs.
- `lwk grep` is not `grep`: `.gitignore`d, hidden and binary files are
  skipped, lines print as `path:line: text`, and the answer stops at 200 files.
- Rewriting commands is a decision for the user, not a default. The lesson
  comes from [rtk](https://github.com/rtk-ai/rtk), which rewrites commands
  to save tokens: that has to be opt-in only.

Only a command whose every token is understood is rewritten; anything else
passes through untouched, and a failing hook never blocks a call. The rewritten
command still goes through your own permission rules.

## Benchmarks

See [BENCHMARKS.md](BENCHMARKS.md).

## Credits

lwk stands on these projects. Licenses are those of the versions in
`Cargo.lock`.

| Project | Used for | License |
| --- | --- | --- |
| [ripgrep crates](https://github.com/BurntSushi/ripgrep) by BurntSushi (`ignore`, `globset`, `grep-searcher`, `grep-regex`, `grep-matcher`) | file walking and text search | Unlicense OR MIT |
| [ast-grep](https://github.com/ast-grep/ast-grep) (`ast-grep-core`, `ast-grep-language`) | structural search | MIT |
| [tree-sitter](https://github.com/tree-sitter/tree-sitter) and the grammars for ts/tsx, js/jsx, json, css, html, python, rust and go (`tree-sitter-typescript`, `-javascript`, `-json`, `-css`, `-html`, `-python`, `-rust`, `-go`, from the [tree-sitter org](https://github.com/tree-sitter)) | parsing | MIT (each repository's own license) |
| [neo_frizbee](https://github.com/saghen/frizbee) (`neo_frizbee`), the SIMD Smith-Waterman matcher [fff](https://github.com/dmtrKovalenko/fff) uses | fuzzy file finding | MIT |
| [ruzstd](https://github.com/KillingSpark/zstd-rs) (`ruzstd`), a pure-Rust zstd decoder | reading the chats Codex archived compressed | MIT |
| [fff](https://github.com/dmtrKovalenko/fff)'s ranking, ported (`fff-search`'s `FilePicker::fuzzy_search` and query parser); no fff code is a dependency | how `lwk find` orders and parses queries | MIT |
| [rtk-ai/rtk](https://github.com/rtk-ai/rtk) | inspiration only, no code used; its lesson: rewriting is opt-in only | Apache-2.0 |
| [Lanework desktop app](https://github.com/fuongz/lanework) | origin: lwk began as the app's kit client | MIT (this repo's `LICENSE` and the app's are both "Copyright (c) 2026 fuongz") |

Every dependency's license text is in
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

## License

MIT, see [LICENSE](LICENSE).
