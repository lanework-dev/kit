//! The chat tools' readers: the Claude Code, Codex and OpenCode chats under
//! `scope.home`, as the agents' own CLIs keep them. Read-only: the CLIs'
//! files are only ever opened to read.
//!
//! - `search_chats` ([`search_chats`], here): the chats that said `query`,
//!   newest first (`electron/main/transcripts/search.ts` in Rust; the app's
//!   search and this one rank and answer alike). Active chats only.
//! - `list_chats` ([`list::list_chats`]): chats by agent, date, title or
//!   first prompt, active or archived.
//! - `read_chat` ([`read::read_chat`]): one chat's turns, tool calls with
//!   their durations, and tokens; never a tool's output.
//!
//! Where each agent keeps them:
//!
//! - Claude Code: `<claude dir>/projects/<folder>/<id>.jsonl`, and those
//!   Lanework archived in `<claude dir>/archived_sessions/<folder>/`
//!   ([`claude`]).
//! - Codex: `<codex home>/sessions/YYYY/MM/DD/rollout-….jsonl`, and its own
//!   archive `<codex home>/archived_sessions/` (zstd-compressed once it
//!   has kept them a while) ([`codex`]).
//! - OpenCode: its `opencode.db`, both schemas ([`opencode`]).
//!
//! Only chats run in one of the scope's folders or inside one are ever
//! listed, read or searched (D4).
//!
//! What follows is the search's own rules.
//!
//! Only what was said is matched: prompts, answers, tool calls and their
//! output. A line that matched only on its metadata (a path, an id, the
//! system prompt) is not a match ([`snippet`]).
//!
//! The query is a literal phrase, matched without regard to case. Only
//! chats run in one of `scope.folders` or in a folder inside one are
//! searched: where the app takes the folders as they are, the contract
//! takes "the folder or inside it".
//!
//! NOTE: Newest transcripts first, in batches that double (128 MB, 256 MB,
//! …); the search stops after the batch that brought `limit` sessions. So a
//! common word answers fast, and a rare one costs a read of the whole
//! history. Read-only: the CLIs' own files are only ever opened to read.

mod claude;
mod codex;
mod js;
mod jsonl;
pub mod list;
mod opencode;
mod prompt;
pub mod read;
mod scan;
mod snippet;
#[cfg(test)]
mod tests;
pub mod util;

use super::types::{ChatAgent, ChatMatch, ChatScope, KitError, SEARCH_CHATS_LIMIT};
use js::Finder;
use std::sync::OnceLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The first batch's size in bytes; each next batch is twice the last.
///
/// NOTE: The transcripts are gigabytes. Searched newest first in growing
/// batches, a query with a recent hit answers after the first batch instead
/// of after the whole history.
const FIRST_BATCH_BYTES: u64 = 128 * 1024 * 1024;
/// The whole search, as the app gives it.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Which of the two JSONL stores a transcript is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Claude,
    Codex,
}

impl Kind {
    fn agent(self) -> ChatAgent {
        match self {
            Kind::Claude => ChatAgent::Claude,
            Kind::Codex => ChatAgent::Codex,
        }
    }
}

/// One transcript file that may be searched, listed or read.
struct Candidate {
    kind: Kind,
    path: PathBuf,
    mtime_ns: u128,
    size: u64,
    /// A Codex rollout's `session_meta` payload, read when it was picked.
    meta: Option<jsonl::Line>,
    /// It is in the agent's archive, not among its live chats.
    archived: bool,
}

impl Candidate {
    /// Its last write, in ms since 1970.
    fn mtime_ms(&self) -> u64 {
        (self.mtime_ns / 1_000_000) as u64
    }
}

/// `path` as a candidate; `None` when it is not a readable file.
fn candidate(kind: Kind, path: PathBuf, meta: Option<jsonl::Line>) -> Option<Candidate> {
    let info = std::fs::metadata(&path).ok().filter(|info| info.is_file())?;
    let mtime_ns = info
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(Candidate {
        kind,
        path,
        mtime_ns,
        size: info.len(),
        meta,
        archived: false,
    })
}

/// A transcript's session, title and folder.
struct Described {
    session_id: String,
    title: String,
    cwd: Option<String>,
    /// When the chat began, ISO 8601, when the transcript says.
    created: Option<String>,
    /// The first prompt somebody typed, tidied.
    first_prompt: Option<String>,
    /// A Codex thread a conversation spawned: part of `session_id`'s chat,
    /// not a chat of its own.
    spawned: bool,
}

/// Whether `text` is a UUID: the only shape of a Claude or Codex session id.
fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The folders whose sessions are searched: each, and what is inside it.
struct Scope {
    folders: Vec<String>,
}

impl Scope {
    fn new(folders: &[String]) -> Scope {
        let mut out: Vec<String> = Vec::new();
        for folder in folders {
            let folder = match folder.trim_end_matches('/') {
                "" if folder.starts_with('/') => "/",
                trimmed => trimmed,
            };
            if !folder.is_empty() && !out.iter().any(|seen| seen == folder) {
                out.push(folder.to_owned());
            }
        }
        Scope { folders: out }
    }

    /// Whether a session run in `cwd` is in scope: `cwd` is one of the
    /// folders or inside one.
    fn contains(&self, cwd: &str) -> bool {
        self.folders.iter().any(|folder| {
            folder == "/" && cwd.starts_with('/')
                || cwd == folder
                || cwd
                    .strip_prefix(folder.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Claude's project folder name for each folder.
    fn claude_dirs(&self) -> Vec<String> {
        claude::project_dirs(&self.folders)
    }
}

/// The chats that said `query`, newest first, `limit` at most.
pub fn search_chats(
    query: &str,
    chats: &ChatScope,
    limit: usize,
) -> Result<Vec<ChatMatch>, KitError> {
    if js::trim(query).is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, SEARCH_CHATS_LIMIT.max);
    let scope = Scope::new(&chats.folders);
    if scope.folders.is_empty() {
        return Ok(Vec::new());
    }
    let finder = Finder::new(query);
    let home = chats.home.as_path();
    let deadline = Instant::now() + TIMEOUT;

    let mut found = Found::default();
    let mut timed_out = false;
    std::thread::scope(|threads| {
        // OpenCode's search is a database's, and runs while the transcripts
        // are read.
        let opencode = threads
            .spawn(|| opencode::search(home, query, &finder, &scope, limit, deadline));
        let codex = threads.spawn(|| codex::candidates(home, &scope));
        let mut candidates = claude::candidates(home, &scope);
        candidates.extend(codex.join().unwrap_or_default());
        // Newest first; a stable sort, so equal times keep Claude first.
        candidates.sort_by_key(|c| std::cmp::Reverse(c.mtime_ns));

        let names: OnceLock<HashMap<String, String>> = OnceLock::new();
        let mut budget = FIRST_BATCH_BYTES;
        let mut at = 0;
        while at < candidates.len() && found.len() < limit {
            let mut end = at;
            let mut bytes = 0u64;
            while end < candidates.len() && (end == at || bytes < budget) {
                bytes += candidates[end].size;
                end += 1;
            }
            let batch = &candidates[at..end];
            at = end;
            budget = budget.saturating_mul(2);
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            let scanned = scan::search_files(batch, &finder, deadline);
            timed_out = scanned.timed_out;
            for (file, matched) in batch.iter().zip(scanned.lines) {
                if matched.is_empty() {
                    continue;
                }
                if let Some(session) = describe(file, matched, home, &scope, &names) {
                    found.keep(session);
                }
            }
            if timed_out {
                break;
            }
        }
        for session in opencode.join().unwrap_or_default() {
            found.keep(session);
        }
    });

    let mut out = found.sessions;
    // ISO 8601 strings of one shape sort as the times do; the sort is stable.
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out.truncate(limit);
    if timed_out && out.is_empty() {
        return Err(KitError::timeout());
    }
    Ok(out)
}

/// The chats found so far, one per agent and id.
#[derive(Default)]
struct Found {
    sessions: Vec<ChatMatch>,
    index: HashMap<(ChatAgent, String), usize>,
}

impl Found {
    fn len(&self) -> usize {
        self.sessions.len()
    }

    fn keep(&mut self, session: ChatMatch) {
        let key = (session.agent, session.id.clone());
        let Some(&at) = self.index.get(&key) else {
            self.index.insert(key, self.sessions.len());
            self.sessions.push(session);
            return;
        };
        // Two files of one session (a Codex thread and its conversation).
        let had = &mut self.sessions[at];
        for line in session.lines {
            if had.lines.len() < scan::LINES_PER_SESSION {
                had.lines.push(line);
            }
        }
        if session.updated_at > had.updated_at {
            had.updated_at = session.updated_at;
        }
    }
}

/// A transcript file with matches, as a chat; `None` if it is not one, or
/// not run in scope.
fn describe(
    file: &Candidate,
    matched: Vec<super::types::MatchLine>,
    home: &Path,
    scope: &Scope,
    names: &OnceLock<HashMap<String, String>>,
) -> Option<ChatMatch> {
    let value = described_in_scope(file, home, scope, names)?;
    Some(ChatMatch {
        agent: file.kind.agent(),
        id: value.session_id,
        title: value.title,
        updated_at: util::iso8601(file.mtime_ms()),
        file: relative_file(file, home)?,
        lines: matched,
    })
}

/// What a transcript is, when it was run in scope.
fn described_in_scope(
    file: &Candidate,
    home: &Path,
    scope: &Scope,
    names: &OnceLock<HashMap<String, String>>,
) -> Option<Described> {
    let value = match file.kind {
        Kind::Claude => claude::described(file)?,
        Kind::Codex => codex::described(file, names.get_or_init(|| codex::index(home)))?,
    };
    // NOTE: Claude's folder name is lossy (`a_b` and `a-b` both become
    // `a-b`), so the transcript's own `cwd` has the last word. A transcript
    // that names none is in scope only as the folder itself.
    let in_scope = match &value.cwd {
        Some(cwd) => scope.contains(cwd),
        None => {
            file.kind == Kind::Codex
                || file
                    .path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|dir| claude::is_exact(&dir.to_string_lossy(), scope))
        }
    };
    in_scope.then_some(value)
}

/// `file`'s path relative to its agent's own folder, `/`-separated.
fn relative_file(file: &Candidate, home: &Path) -> Option<String> {
    let root = match file.kind {
        Kind::Claude => claude::dir(home),
        Kind::Codex => codex::dir(home),
    };
    let relative = file.path.strip_prefix(&root).ok()?;
    Some(
        relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}
