//! `list_chats`: the chats run in scope, newest first, by agent, by when
//! they were last written, by a text in their title or first prompt, and
//! active or archived. Each with its turn count: the prompts the person
//! typed.
//!
//! NOTE: Only each transcript's head (and a Claude one's tail, for its
//! title) is read to list it. The turns are counted only for the chats
//! answered, after the filters and the limit, with a deadline: a chat not
//! counted in time answers `turns: null`.

use super::js::Finder;
use super::opencode;
use super::read::count_turns;
use super::util::{iso8601, parallel_map};
use super::{claude, codex, Candidate, Scope};
use crate::engine::types::{ChatAgent, ChatFilter, ChatList, ChatScope, KitError, ListedChat};
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The whole listing, turn counts included.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Where a listed chat lives, to count its turns.
enum Source {
    File(Candidate),
    Opencode(opencode::Chat),
}

/// A chat that passed the filters.
struct Entry {
    chat: ListedChat,
    source: Source,
    /// Its last write, ms since 1970.
    updated: u64,
}

/// The chats in scope that pass `filter`, newest first, `limit` at most;
/// with their turns counted when `count`.
pub fn list_chats(
    filter: &ChatFilter,
    chats: &ChatScope,
    limit: usize,
    count: bool,
) -> Result<ChatList, KitError> {
    let deadline = Instant::now() + TIMEOUT;
    let mut entries = entries(filter, chats, deadline);
    let truncated = entries.len() > limit;
    entries.truncate(limit);
    if count {
        count_all(&mut entries, chats, deadline);
    }
    Ok(ChatList {
        chats: entries.into_iter().map(|entry| entry.chat).collect(),
        truncated,
    })
}

/// Every chat in scope that passes `filter`, newest first, uncounted.
fn entries(filter: &ChatFilter, chats: &ChatScope, deadline: Instant) -> Vec<Entry> {
    let scope = Scope::new(&chats.folders);
    if scope.folders.is_empty() {
        return Vec::new();
    }
    let home = chats.home.as_path();
    let wants = |agent: ChatAgent| filter.agent.is_none_or(|one| one == agent);
    let in_time = |ms: u64| {
        filter.since.is_none_or(|since| ms >= since) && filter.until.is_none_or(|until| ms <= until)
    };
    let finder = filter.matching.as_deref().map(Finder::new);
    let matches = |title: &str, first: Option<&str>| {
        finder.as_ref().is_none_or(|finder| {
            finder.prefilter(title.as_bytes()) || first.is_some_and(|first| finder.prefilter(first.as_bytes()))
        })
    };

    let mut files: Vec<Candidate> = Vec::new();
    if wants(ChatAgent::Claude) {
        files.extend(match filter.archived {
            false => claude::candidates(home, &scope),
            true => claude::archived(home, &scope),
        });
    }
    if wants(ChatAgent::Codex) {
        files.extend(match filter.archived {
            false => codex::candidates(home, &scope),
            true => codex::archived(home, &scope),
        });
    }
    files.retain(|file| in_time(file.mtime_ms()));
    let names = OnceLock::new();
    let described = parallel_map(&files, |file| super::described_in_scope(file, home, &scope, &names));

    let mut out: Vec<Entry> = Vec::new();
    let mut seen: HashSet<(ChatAgent, String)> = HashSet::new();
    for (file, described) in files.into_iter().zip(described) {
        // A thread a Codex chat spawned is part of that chat.
        let Some(described) = described.filter(|described| !described.spawned) else {
            continue;
        };
        if !matches(&described.title, described.first_prompt.as_deref()) {
            continue;
        }
        if !seen.insert((file.kind.agent(), described.session_id.clone())) {
            continue;
        }
        let Some(relative) = super::relative_file(&file, home) else {
            continue;
        };
        out.push(Entry {
            chat: ListedChat {
                agent: file.kind.agent(),
                id: described.session_id,
                title: described.title,
                created_at: described.created,
                updated_at: iso8601(file.mtime_ms()),
                turns: None,
                archived: file.archived,
                cwd: described.cwd,
                file: relative,
            },
            updated: file.mtime_ms(),
            source: Source::File(file),
        });
    }
    if wants(ChatAgent::Opencode) {
        for chat in opencode::chats(home, &scope, deadline) {
            if chat.archived != filter.archived
                || !in_time(chat.updated)
                || !matches(&chat.title, chat.first_prompt.as_deref())
            {
                continue;
            }
            out.push(Entry {
                chat: ListedChat {
                    agent: ChatAgent::Opencode,
                    id: chat.id.clone(),
                    title: chat.title.clone(),
                    created_at: chat.created.map(iso8601),
                    updated_at: iso8601(chat.updated),
                    turns: None,
                    archived: chat.archived,
                    cwd: Some(chat.cwd.clone()),
                    file: "opencode.db".to_owned(),
                },
                updated: chat.updated,
                source: Source::Opencode(chat),
            });
        }
    }
    // Newest first; a stable sort, so equal times keep Claude, Codex,
    // OpenCode.
    out.sort_by_key(|entry| std::cmp::Reverse(entry.updated));
    out
}

/// Count the turns of `entries`, as far as the deadline lets.
fn count_all(entries: &mut [Entry], chats: &ChatScope, deadline: Instant) {
    let counted = parallel_map(entries, |entry| match &entry.source {
        Source::File(file) => count_turns(file, deadline),
        Source::Opencode(_) => None,
    });
    let opencode: Vec<&opencode::Chat> = entries
        .iter()
        .filter_map(|entry| match &entry.source {
            Source::Opencode(chat) => Some(chat),
            Source::File(_) => None,
        })
        .collect();
    let by_id = if opencode.is_empty() {
        Default::default()
    } else {
        opencode::turns(&chats.home, &opencode, deadline)
    };
    for (entry, turns) in entries.iter_mut().zip(counted) {
        entry.chat.turns = match &entry.source {
            Source::File(_) => turns,
            Source::Opencode(chat) => by_id.get(&chat.id).copied(),
        };
    }
}

/// The chats in scope that pass `filter`, and, when `ids` is not empty,
/// have one of them: archive_chats' and restore_chats' list, newest first.
/// The ids that named no such chat come back as the second list.
pub fn select(
    filter: &ChatFilter,
    ids: &[String],
    chats: &ChatScope,
) -> (Vec<ListedChat>, Vec<String>) {
    let deadline = Instant::now() + TIMEOUT;
    let found: Vec<ListedChat> = entries(filter, chats, deadline)
        .into_iter()
        .map(|entry| entry.chat)
        .filter(|chat| ids.is_empty() || ids.contains(&chat.id))
        .collect();
    let missing = ids
        .iter()
        .filter(|id| !found.iter().any(|chat| &chat.id == *id))
        .cloned()
        .collect();
    (found, missing)
}
