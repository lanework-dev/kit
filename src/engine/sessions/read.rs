//! `read_chat`: one chat as a compact summary. Its turns (the prompts the
//! person typed), its tool calls with how long each took, and the tokens it
//! used; never a tool's output (D9).
//!
//! - Claude Code: a `tool_use` in an assistant line is answered by the
//!   `tool_result` with its id in a later user line; the call took from the
//!   one line's `timestamp` to the other's. Tokens are each API message's
//!   `usage`, once per message id (Claude writes one line per content block,
//!   each with the same usage).
//! - Codex: a `function_call` (or `custom_tool_call`, `local_shell_call`,
//!   …) is answered by the `…_output` with its `call_id`. Tokens are the
//!   last `token_count` event's totals.
//! - OpenCode: its database's tool parts, with their own times; tokens are
//!   the session's totals ([`super::opencode::read`]).
//!
//! The same file read only for its turn count ([`count_turns`], for
//! `list_chats`) skips every line that cannot be a prompt without parsing
//! it.

use super::jsonl::{self, tidy_max, Line};
use super::util::{iso8601, parse_iso};
use super::{claude, codex, is_uuid, opencode, Candidate, Kind, Scope};
use crate::engine::types::{
    ChatAgent, ChatScope, ChatSummary, ChatTokens, ChatToolCall, ChatTurn, KitError,
    CHAT_TURNS_MAX, READ_CHAT_LIMIT,
};
use serde_json::Value;
use std::sync::OnceLock;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::time::{Duration, Instant};

/// How long one read may take.
const TIMEOUT: Duration = Duration::from_secs(10);
/// A tool call's input, as one line, in characters.
const INPUT_MAX: usize = 160;
/// How many lines are read between looks at the clock.
const CLOCK_EVERY: u64 = 1024;

/// A prompt, as a reader found it.
pub struct RawTurn {
    /// Where it sits among the chat's turns and calls.
    pub order: u64,
    /// ms since 1970.
    pub at: Option<u64>,
    pub prompt: String,
}

/// A tool call, as a reader found it.
pub struct RawCall {
    pub order: u64,
    pub name: String,
    pub input: Value,
    /// When it was called, ms since 1970.
    pub at: Option<u64>,
    /// When its result came, ms since 1970.
    pub done: Option<u64>,
    pub error: Option<bool>,
}

/// What a reader found in one chat.
#[derive(Default)]
pub struct Raw {
    pub turns: Vec<RawTurn>,
    pub calls: Vec<RawCall>,
    pub tokens: Option<ChatTokens>,
    pub model: Option<String>,
}

/// Whether `id` can name a chat: a UUID (Claude Code, Codex) or OpenCode's
/// `ses_…`.
pub fn is_chat_id(id: &str) -> bool {
    is_uuid(id) || is_opencode_id(id)
}

fn is_opencode_id(id: &str) -> bool {
    id.strip_prefix("ses_")
        .is_some_and(|rest| !rest.is_empty() && rest.len() <= 64 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The chat `id` (of `agent`, when given) run in scope, summed up with up
/// to `limit` tool calls.
///
/// Fails `invalid` for an id of no chat's shape, or one two agents share
/// with no `agent` given; `not_found` when no chat in scope has it.
pub fn read_chat(
    id: &str,
    agent: Option<ChatAgent>,
    chats: &ChatScope,
    limit: usize,
) -> Result<ChatSummary, KitError> {
    if !is_chat_id(id) {
        return Err(KitError::invalid(
            "id must be a chat's id: a UUID (Claude Code, Codex) or ses_… (OpenCode).",
        ));
    }
    let limit = limit.clamp(1, READ_CHAT_LIMIT.max);
    let scope = Scope::new(&chats.folders);
    let home = chats.home.as_path();
    let deadline = Instant::now() + TIMEOUT;
    let missing = || KitError::not_found(format!("No chat {id} in this project's folders."));
    if scope.folders.is_empty() {
        return Err(missing());
    }
    let wants = |one: ChatAgent| agent.is_none_or(|agent| agent == one);

    let mut files: Vec<(Candidate, super::Described)> = Vec::new();
    let names = OnceLock::new();
    if is_uuid(id) {
        let mut found = Vec::new();
        if wants(ChatAgent::Claude) {
            found.extend(claude::named(home, &scope, id));
        }
        if wants(ChatAgent::Codex) {
            found.extend(codex::named(home, &scope, id));
        }
        for file in found {
            let Some(described) = super::described_in_scope(&file, home, &scope, &names) else {
                continue;
            };
            if described.session_id == id && !described.spawned {
                files.push((file, described));
            }
        }
    }
    let agents: Vec<ChatAgent> = files.iter().map(|(file, _)| file.kind.agent()).collect();
    if agents.contains(&ChatAgent::Claude) && agents.contains(&ChatAgent::Codex) {
        return Err(KitError::invalid(format!(
            "Both a Claude Code and a Codex chat have the id {id}; pass agent."
        )));
    }
    // A live copy over an archived one: the agent reads that one.
    files.sort_by_key(|(file, _)| file.archived);
    if let Some((file, described)) = files.into_iter().next() {
        let raw = match file.kind {
            Kind::Claude => claude_raw(&file, deadline),
            Kind::Codex => codex_raw(&file, deadline),
        }?;
        let mut summary = summarize(raw, limit);
        summary.agent = file.kind.agent();
        summary.id = described.session_id;
        summary.title = described.title;
        summary.cwd = described.cwd;
        summary.created_at = described.created;
        summary.updated_at = iso8601(file.mtime_ms());
        summary.archived = file.archived;
        summary.file = super::relative_file(&file, home).unwrap_or_default();
        return Ok(summary);
    }
    if is_opencode_id(id) && wants(ChatAgent::Opencode) {
        let chat = opencode::chats(home, &scope, deadline)
            .into_iter()
            .find(|chat| chat.id == id)
            .ok_or_else(missing)?;
        let raw = opencode::read(home, &chat, deadline)
            .ok_or_else(|| KitError::internal("OpenCode's database could not be read."))?;
        let mut summary = summarize(raw, limit);
        summary.agent = ChatAgent::Opencode;
        summary.id = chat.id;
        summary.title = chat.title;
        summary.cwd = Some(chat.cwd);
        summary.created_at = chat.created.map(iso8601);
        summary.updated_at = iso8601(chat.updated);
        summary.archived = chat.archived;
        summary.file = "opencode.db".to_owned();
        return Ok(summary);
    }
    Err(missing())
}

/// The summary of what a reader found; the chat's own fields left for the
/// caller.
fn summarize(mut raw: Raw, limit: usize) -> ChatSummary {
    raw.turns.sort_by_key(|turn| turn.order);
    raw.calls.sort_by_key(|call| call.order);
    let orders: Vec<u64> = raw.turns.iter().map(|turn| turn.order).collect();
    // The turn a call answered: how many prompts came before it.
    let turn_of = |order: u64| orders.partition_point(|at| *at < order) as u64;
    let mut per_turn: HashMap<u64, u64> = HashMap::new();
    for call in &raw.calls {
        *per_turn.entry(turn_of(call.order)).or_default() += 1;
    }
    let truncated = raw.turns.len() > CHAT_TURNS_MAX || raw.calls.len() > limit;
    let turns = raw
        .turns
        .iter()
        .take(CHAT_TURNS_MAX)
        .enumerate()
        .map(|(at, turn)| ChatTurn {
            at: turn.at.map(iso8601),
            prompt: turn.prompt.clone(),
            tool_calls: per_turn.get(&(at as u64 + 1)).copied().unwrap_or(0),
        })
        .collect();
    let tool_calls = raw
        .calls
        .iter()
        .take(limit)
        .map(|call| ChatToolCall {
            turn: turn_of(call.order),
            name: call.name.clone(),
            input: input_line(&call.input),
            at: call.at.map(iso8601),
            duration_ms: match (call.at, call.done) {
                (Some(at), Some(done)) if done >= at => Some(done - at),
                _ => None,
            },
            error: call.error,
        })
        .collect();
    ChatSummary {
        agent: ChatAgent::Claude,
        id: String::new(),
        title: String::new(),
        cwd: None,
        model: raw.model,
        created_at: None,
        updated_at: String::new(),
        archived: false,
        file: String::new(),
        turn_count: raw.turns.len() as u64,
        turns,
        tool_call_count: raw.calls.len() as u64,
        tool_calls,
        tokens: raw.tokens,
        truncated,
    }
}

/// A tool call's input as one short line: the field that says the most
/// (the command, the file, the pattern, …), else the whole input.
fn input_line(input: &Value) -> Option<String> {
    const TELLING: [&str; 12] = [
        "command", "cmd", "file_path", "filePath", "path", "pattern", "query", "url", "description",
        "prompt", "skill", "name",
    ];
    let text = match input {
        Value::Null => return None,
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(_)) => return input_line(&serde_json::from_str(text).ok()?),
            _ => text.clone(),
        },
        Value::Object(map) => TELLING
            .iter()
            .find_map(|key| match map.get(*key) {
                Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
                Some(Value::Array(parts)) if !parts.is_empty() => Some(
                    parts.iter().map(|part| part.as_str().map_or_else(|| part.to_string(), str::to_owned)).collect::<Vec<_>>().join(" "),
                ),
                _ => None,
            })
            .unwrap_or_else(|| input.to_string()),
        other => other.to_string(),
    };
    let line = tidy_max(&text, INPUT_MAX);
    (!line.is_empty()).then_some(line)
}

/// A line's `timestamp`, in ms since 1970.
fn stamp(line: &Line) -> Option<u64> {
    line.get("timestamp").and_then(Value::as_str).and_then(parse_iso)
}

/// Each line of `file`, numbered from 1, until `visit` says stop or the
/// deadline passes. Fails `timeout` when it passed.
fn each_line(
    file: &Candidate,
    deadline: Instant,
    mut visit: impl FnMut(u64, &[u8]),
) -> Result<(), KitError> {
    let reader = jsonl::open(&file.path)
        .map_err(|error| KitError::internal(format!("{}: {error}", file.path.display())))?;
    let mut reader = BufReader::with_capacity(256 * 1024, reader);
    let mut buf: Vec<u8> = Vec::new();
    let mut number = 0u64;
    loop {
        if number.is_multiple_of(CLOCK_EVERY) && Instant::now() >= deadline {
            return Err(KitError::new(
                crate::engine::types::KitErrorCode::Timeout,
                "The chat took too long to read.",
            ));
        }
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return Ok(()),
            Ok(_) => {}
        }
        number += 1;
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        visit(number, &buf);
    }
}

fn has(bytes: &[u8], needle: &[u8]) -> bool {
    super::js::contains_bytes(bytes, needle)
}

/// A Claude Code transcript's turns, tool calls and tokens.
fn claude_raw(file: &Candidate, deadline: Instant) -> Result<Raw, KitError> {
    let mut raw = Raw::default();
    let mut pending: HashMap<String, usize> = HashMap::new();
    let mut usage: HashMap<String, ChatTokens> = HashMap::new();
    each_line(file, deadline, |number, bytes| {
        if !has(bytes, br#""type":"user""#) && !has(bytes, br#""type":"assistant""#) {
            return;
        }
        let Some(line) = jsonl::parse_line(bytes) else { return };
        if line.get("isSidechain").is_some_and(super::js::truthy) {
            return;
        }
        let at = stamp(&line);
        let message = line.get("message").and_then(Value::as_object);
        let parts = message
            .and_then(|message| message.get("content"))
            .and_then(Value::as_array);
        match line.get("type").and_then(Value::as_str) {
            Some("user") => {
                if claude::is_turn(&line) {
                    raw.turns.push(RawTurn {
                        order: number * 1000,
                        at,
                        prompt: claude::turn_text(&line).unwrap_or_default(),
                    });
                    return;
                }
                for part in parts.into_iter().flatten() {
                    if part.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let id = part.get("tool_use_id").and_then(Value::as_str);
                    if let Some(&index) = id.and_then(|id| pending.get(id)) {
                        let call = &mut raw.calls[index];
                        call.done = at;
                        call.error = Some(part.get("is_error").is_some_and(super::js::truthy));
                    }
                }
            }
            Some("assistant") => {
                let Some(message) = message else { return };
                if let Some(model) = message.get("model").and_then(Value::as_str) {
                    if !model.starts_with('<') {
                        raw.model = Some(model.to_owned());
                    }
                }
                if let (Some(id), Some(Value::Object(used))) =
                    (message.get("id").and_then(Value::as_str), message.get("usage"))
                {
                    let n = |key: &str| used.get(key).and_then(Value::as_u64).unwrap_or(0);
                    let reasoning = used
                        .get("output_tokens_details")
                        .and_then(|details| details.get("thinking_tokens"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    usage.insert(
                        id.to_owned(),
                        ChatTokens {
                            input: n("input_tokens"),
                            output: n("output_tokens"),
                            cache_read: n("cache_read_input_tokens"),
                            cache_write: n("cache_creation_input_tokens"),
                            reasoning,
                        },
                    );
                }
                for (index, part) in parts.into_iter().flatten().enumerate() {
                    if part.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    if let Some(id) = part.get("id").and_then(Value::as_str) {
                        pending.insert(id.to_owned(), raw.calls.len());
                    }
                    raw.calls.push(RawCall {
                        order: number * 1000 + index as u64,
                        name: part.get("name").and_then(Value::as_str).unwrap_or("tool").to_owned(),
                        input: part.get("input").cloned().unwrap_or(Value::Null),
                        at,
                        done: None,
                        error: None,
                    });
                }
            }
            _ => {}
        }
    })?;
    if !usage.is_empty() {
        let mut total = ChatTokens::default();
        for used in usage.values() {
            total.input += used.input;
            total.output += used.output;
            total.cache_read += used.cache_read;
            total.cache_write += used.cache_write;
            total.reasoning += used.reasoning;
        }
        raw.tokens = Some(total);
    }
    Ok(raw)
}

/// What a Codex `response_item` of a call is called, and its input.
fn codex_call(payload: &serde_json::Map<String, Value>) -> Option<(String, Value)> {
    let kind = payload.get("type")?.as_str()?;
    let named = || payload.get("name").and_then(Value::as_str).map(str::to_owned);
    match kind {
        "function_call" => Some((named()?, payload.get("arguments").cloned().unwrap_or(Value::Null))),
        "custom_tool_call" => Some((named()?, payload.get("input").cloned().unwrap_or(Value::Null))),
        "local_shell_call" => Some(("shell".to_owned(), payload.get("action").cloned().unwrap_or(Value::Null))),
        _ if kind.ends_with("_call") => Some((
            named().unwrap_or_else(|| kind.trim_end_matches("_call").to_owned()),
            payload.get("action").or_else(|| payload.get("arguments")).cloned().unwrap_or(Value::Null),
        )),
        _ => None,
    }
}

/// A Codex rollout's turns, tool calls and tokens.
fn codex_raw(file: &Candidate, deadline: Instant) -> Result<Raw, KitError> {
    let mut raw = Raw::default();
    let mut events: Vec<RawTurn> = Vec::new();
    let mut pending: HashMap<String, usize> = HashMap::new();
    each_line(file, deadline, |number, bytes| {
        let item = has(bytes, br#""type":"response_item""#);
        if !item && !has(bytes, br#""type":"event_msg""#) && !has(bytes, br#""type":"turn_context""#) {
            return;
        }
        // An event that is neither a prompt nor the token count is passed
        // over unparsed: most of a rollout is tool output.
        if !item
            && has(bytes, br#""type":"event_msg""#)
            && !has(bytes, br#""user_message""#)
            && !has(bytes, br#""token_count""#)
        {
            return;
        }
        let Some(line) = jsonl::parse_line(bytes) else { return };
        let at = stamp(&line);
        let Some(payload) = line.get("payload").and_then(Value::as_object) else { return };
        match line.get("type").and_then(Value::as_str) {
            Some("turn_context") => {
                if let Some(model) = payload.get("model").and_then(Value::as_str) {
                    raw.model = Some(model.to_owned());
                }
            }
            Some("event_msg") => {
                if let Some(said) = codex::event_prompt(&line) {
                    if let Some(prompt) = said {
                        events.push(RawTurn { order: number * 1000, at, prompt });
                    }
                    return;
                }
                if payload.get("type").and_then(Value::as_str) == Some("token_count") {
                    let total = payload
                        .get("info")
                        .and_then(|info| info.get("total_token_usage"))
                        .and_then(Value::as_object);
                    if let Some(total) = total {
                        let n = |key: &str| total.get(key).and_then(Value::as_u64).unwrap_or(0);
                        raw.tokens = Some(ChatTokens {
                            input: n("input_tokens"),
                            output: n("output_tokens"),
                            cache_read: n("cached_input_tokens"),
                            cache_write: n("cache_write_input_tokens"),
                            reasoning: n("reasoning_output_tokens"),
                        });
                    }
                }
            }
            Some("response_item") => {
                if let Some(prompt) = codex::item_prompt(&line) {
                    raw.turns.push(RawTurn { order: number * 1000, at, prompt });
                    return;
                }
                let kind = payload.get("type").and_then(Value::as_str).unwrap_or("");
                let call_id = payload
                    .get("call_id")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if kind.ends_with("_output") {
                    if let Some(&index) = call_id.as_ref().and_then(|id| pending.get(id)) {
                        raw.calls[index].done = at;
                    }
                    return;
                }
                if let Some((name, input)) = codex_call(payload) {
                    if let Some(id) = call_id {
                        pending.insert(id, raw.calls.len());
                    }
                    let done = match payload.get("status").and_then(Value::as_str) {
                        // A call with no output of its own (a web search).
                        Some("completed") if !kind.starts_with("function") && !kind.starts_with("custom") => at,
                        _ => None,
                    };
                    raw.calls.push(RawCall { order: number * 1000, name, input, at, done, error: None });
                }
            }
            _ => {}
        }
    })?;
    // Older CLIs log each prompt as an event too: those are the turns then.
    if !events.is_empty() {
        raw.turns = events;
    }
    Ok(raw)
}

/// The prompts the person typed in a transcript, counted without parsing
/// the lines that cannot be one; None when the deadline came first.
pub(super) fn count_turns(file: &Candidate, deadline: Instant) -> Option<u64> {
    let (mut turns, mut events) = (0u64, 0u64);
    let read = each_line(file, deadline, |_, bytes| match file.kind {
        Kind::Claude => {
            // A tool's result is a user line too, and most of the file.
            if !has(bytes, br#""type":"user""#) || has(bytes, br#""type":"tool_result""#) {
                return;
            }
            if jsonl::parse_line(bytes).is_some_and(|line| claude::is_turn(&line)) {
                turns += 1;
            }
        }
        Kind::Codex => {
            if has(bytes, br#""user_message""#) {
                let line = jsonl::parse_line(bytes);
                if line.as_ref().and_then(codex::event_prompt).flatten().is_some() {
                    events += 1;
                }
            } else if has(bytes, br#""role":"user""#)
                && has(bytes, br#""type":"response_item""#)
                && jsonl::parse_line(bytes).and_then(|line| codex::item_prompt(&line)).is_some()
            {
                turns += 1;
            }
        }
    });
    read.ok()?;
    Some(if events > 0 { events } else { turns })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_input_is_its_telling_field() {
        assert_eq!(input_line(&json!({"command": "ls -la", "description": "list"})).as_deref(), Some("ls -la"));
        assert_eq!(input_line(&json!("{\"cmd\": [\"rg\", \"x\"]}")).as_deref(), Some("rg x"));
        assert_eq!(input_line(&json!("plain   text\n here")).as_deref(), Some("plain text here"));
        assert_eq!(input_line(&json!({"a": 1})).as_deref(), Some("{\"a\":1}"));
        assert_eq!(input_line(&Value::Null), None);
        let long = input_line(&json!({"command": "x".repeat(500)})).unwrap();
        assert_eq!(long.chars().count(), INPUT_MAX);
    }

    #[test]
    fn chat_ids() {
        assert!(is_chat_id("11111111-1111-4111-8111-111111111111"));
        assert!(is_chat_id("ses_abc123"));
        assert!(!is_chat_id("ses_"));
        assert!(!is_chat_id("ses_a/b"));
        assert!(!is_chat_id("../etc"));
    }
}
