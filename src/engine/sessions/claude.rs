//! Claude Code's transcripts: `<claude dir>/projects/<folder>/<id>.jsonl`,
//! and those Lanework archived (`agent-archive.ts`, FE-72) in
//! `<claude dir>/archived_sessions/<folder>/<id>.jsonl`, where
//! `claude --resume` never looks.
//!
//! A sub-agent's own transcript (`<id>/subagents/`) is not searched: what it
//! was asked and what it answered are in its parent's transcript already.

use super::js;
use super::jsonl::{claude_project_dir, lines, read_range, tidy, Line, CHUNK};
use super::{candidate, is_uuid, Candidate, Described, Kind, Scope};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// How far into a transcript its title is looked for when the head holds
/// none: a first prompt with an image pasted in is that long.
const OPENING_MAX: u64 = 4 * 1024 * 1024;

/// Claude Code's own home: `$CLAUDE_CONFIG_DIR`, as it reads it, or
/// `~/.claude`.
pub fn dir(home: &Path) -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home.join(".claude"),
    }
}

/// Whether the project folder `name` can hold sessions run in `scope`:
/// Claude names it for the folder's path, so a folder inside one is named
/// as that folder, a `-` and more.
fn in_scope(name: &str, scope: &Scope) -> bool {
    scope.claude_dirs().iter().any(|dir| {
        dir == "-" || name == dir || name.strip_prefix(dir.as_str()).is_some_and(|r| r.starts_with('-'))
    })
}

/// Whether `name` is exactly a folder of `scope`'s project folder.
pub fn is_exact(name: &str, scope: &Scope) -> bool {
    scope.claude_dirs().iter().any(|dir| dir == name)
}

/// Claude's live transcripts of the project folders `scope` can reach.
pub fn candidates(home: &Path, scope: &Scope) -> Vec<Candidate> {
    candidates_in(&dir(home).join("projects"), scope, false)
}

/// The transcripts Lanework archived, of the folders `scope` can reach.
pub fn archived(home: &Path, scope: &Scope) -> Vec<Candidate> {
    candidates_in(&dir(home).join("archived_sessions"), scope, true)
}

/// The transcripts of chat `id`, live and archived, in the folders `scope`
/// can reach: only `<folder>/<id>.jsonl` is looked for.
pub fn named(home: &Path, scope: &Scope, id: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    for (root, archived) in [("projects", false), ("archived_sessions", true)] {
        let root = dir(home).join(root);
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !in_scope(&name, scope) {
                continue;
            }
            let path = root.join(&name).join(format!("{id}.jsonl"));
            out.extend(candidate(Kind::Claude, path, None).map(|mut found| {
                found.archived = archived;
                found
            }));
        }
    }
    out
}

fn candidates_in(root: &Path, scope: &Scope, archived: bool) -> Vec<Candidate> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !in_scope(&name, scope) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(root.join(&name)) else {
            continue;
        };
        for file in files.flatten() {
            let file_name = file.file_name().to_string_lossy().into_owned();
            let Some(id) = file_name.strip_suffix(".jsonl") else {
                continue;
            };
            if is_uuid(id) {
                out.extend(candidate(Kind::Claude, file.path(), None).map(|mut found| {
                    found.archived = archived;
                    found
                }));
            }
        }
    }
    out
}

/// A transcript's id, title and folder, the way the rail names it
/// (`agent-sessions.ts`): its latest `ai-title`, else its first prompt.
pub fn described(file: &Candidate) -> Option<Described> {
    let head = lines(&read_range(&file.path, 0, CHUNK).ok()?, true);
    let tail = if file.size > CHUNK {
        Some(lines(
            &read_range(&file.path, file.size - CHUNK, CHUNK).ok()?,
            false,
        ))
    } else {
        None
    };
    let tail = tail.as_deref().unwrap_or(&head);
    // The latest: the head's last line backwards, then the tail's.
    let named = head
        .iter()
        .rev()
        .chain(tail.iter().rev())
        .find_map(|line| {
            (line.get("type").and_then(Value::as_str) == Some("ai-title"))
                .then(|| line.get("aiTitle").and_then(Value::as_str))
                .flatten()
        })
        .filter(|title| !title.is_empty());
    let cwd = head
        .iter()
        .find_map(|line| line.get("cwd").and_then(Value::as_str))
        .map(str::to_owned);
    let created = head
        .iter()
        .find_map(|line| line.get("timestamp").and_then(Value::as_str))
        .map(str::to_owned);
    let first_prompt = head.iter().filter_map(turn_text).find(|t| !t.is_empty());
    let mut title = match named {
        Some(named) => Some(tidy(named)),
        None => head.iter().filter_map(prompt).find(|t| !t.is_empty()),
    }
    .filter(|title| !title.is_empty());
    // A first prompt longer than the head (an image or a long paste in it):
    // read further, as the rail does.
    if title.is_none() {
        let opening = lines(&read_range(&file.path, 0, OPENING_MAX).ok()?, true);
        title = opening
            .iter()
            .filter_map(prompt)
            .find(|t| !t.is_empty())
            .or_else(|| opening.iter().filter_map(image_prompt).find(|t| !t.is_empty()));
    }
    Some(Described {
        session_id: file.path.file_stem()?.to_string_lossy().into_owned(),
        title: title.unwrap_or_else(|| "Untitled conversation".to_owned()),
        cwd,
        created,
        first_prompt,
        spawned: false,
    })
}

/// Whether a line is a person's own turn: a user line that is no meta line,
/// no sub-agent's and no summary Claude wrote when it compacted the chat.
fn own_user_line(line: &Line) -> bool {
    line.get("type").and_then(Value::as_str) == Some("user")
        && !line.get("isMeta").is_some_and(js::truthy)
        && !line.get("isSidechain").is_some_and(js::truthy)
        && !line.get("isCompactSummary").is_some_and(js::truthy)
}

/// Whether a line is a turn the person took: a prompt sent
/// ([`super::prompt::turn`]), or images pasted with nothing typed.
pub fn is_turn(line: &Line) -> bool {
    turn_text(line).is_some()
}

/// What a turn said, as a line: its prompt, or what images it held.
pub fn turn_text(line: &Line) -> Option<String> {
    text_with(line, super::prompt::turn).or_else(|| image_prompt(line))
}

/// The prompt a Claude line holds, if it is one somebody typed: the
/// rail's title rule.
fn prompt(line: &Line) -> Option<String> {
    text_with(line, super::prompt::typed)
}

/// A person's own line's first text, read by `rule`.
fn text_with(line: &Line, rule: fn(&str) -> Option<String>) -> Option<String> {
    if !own_user_line(line) {
        return None;
    }
    match line.get("message")?.as_object()?.get("content")? {
        Value::String(text) => rule(text),
        Value::Array(parts) => {
            for part in parts {
                if part.get("type").and_then(Value::as_str) == Some("text") {
                    return part.get("text").and_then(Value::as_str).and_then(rule);
                }
            }
            None
        }
        _ => None,
    }
}

/// A Claude prompt that is only images (a screenshot pasted, nothing
/// typed), named by what it holds: the title of last resort.
fn image_prompt(line: &Line) -> Option<String> {
    if !own_user_line(line) {
        return None;
    }
    let content = line.get("message")?.as_object()?.get("content")?.as_array()?;
    let kind = |part: &Value| part.get("type").and_then(Value::as_str).map(str::to_owned);
    if content
        .iter()
        .any(|part| kind(part).as_deref() == Some("tool_result"))
    {
        return None;
    }
    let images = content
        .iter()
        .filter(|part| kind(part).as_deref() == Some("image"))
        .count();
    match images {
        0 => None,
        1 => Some("Image".to_owned()),
        n => Some(format!("{n} images")),
    }
}

/// Claude's folder name for each folder of `folders`.
pub fn project_dirs(folders: &[String]) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    for folder in folders {
        let name = claude_project_dir(folder);
        if !dirs.contains(&name) {
            dirs.push(name);
        }
    }
    dirs
}
