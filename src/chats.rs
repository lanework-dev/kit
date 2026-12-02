//! `lwk chats grep|ls|show|archive|restore`: the chat tools on the command
//! line (BE-03).
//!
//! ```text
//! lwk chats grep PHRASE [FOLDER]   search_chats
//! lwk chats ls [FOLDER]            list_chats
//! lwk chats show ID [FOLDER]       read_chat
//! lwk chats archive [ID...]        archive_chats   (through the app)
//! lwk chats restore [ID...]        restore_chats   (through the app)
//! ```
//!
//! - grep, ls and show ask the app first and run in-process without it,
//!   as `lwk grep` does (`kit::answer`).
//! - archive and restore act only through the app (`manage.rs`): a dry run
//!   unless `--confirm TOKEN` (the dry run's) or `--yes` is given.
//! - `--json` prints the tool's answer as the MCP server gives it.
//! - Exit code: 0 found (or done), 1 nothing found (or nothing to act on),
//!   2 an error, or a chat the app failed to move.

use crate::engine::types::Tool;
use crate::engine::{self};
use crate::{jsonjs, kit, manage, out, socket};
use serde_json::{Map, Value};
use std::ffi::OsString;

const USAGE: &str = "Usage:
  lwk chats grep PHRASE [FOLDER]   Search what was said in past chats
  lwk chats ls [FOLDER]            List chats, newest first
  lwk chats show ID [FOLDER]       Sum up one chat: turns, tool calls, tokens
  lwk chats archive [ID...]        Archive chats (through the Lanework app)
  lwk chats restore [ID...]        Restore archived chats (through the app)

Options:
  --json             Print the tool's JSON answer
  --limit N          grep, ls: chats; show: tool calls; archive, restore:
                     the most chats one call acts on
  --path DIR         The folder whose chats are meant (FOLDER, for
                     archive and restore)
  --agent A          ls, show, archive, restore: claude, codex or opencode
  --since WHEN       ls, archive, restore: last written at or after WHEN
  --until WHEN       ls, archive, restore: last written at or before WHEN
                     (WHEN: 2026-11-18, 2026-11-18T09:30:00Z, or how long
                     ago: 30m, 12h, 7d, 2w)
  --match TEXT       ls, archive, restore: TEXT in the title or first prompt
  --archived         ls: archived chats instead of active ones
  --confirm TOKEN    archive, restore: act on the list the dry run showed
  --yes              archive, restore: act without the dry run

archive and restore go through the Lanework app, with Chat management on
(Settings > Harness > Lanework); without them they refuse. Only chats run
in the working folder, or a folder inside it, are ever listed, read or
moved. Nothing is ever deleted.";

/// What a flag sets, or None when `sub` has no such flag.
fn flag(sub: &str, name: &str) -> Option<&'static str> {
    let any = matches!(sub, "grep" | "ls" | "show" | "archive" | "restore");
    let filters = matches!(sub, "ls" | "archive" | "restore");
    let acts = matches!(sub, "archive" | "restore");
    Some(match name {
        "--limit" if any => "limit",
        "--path" if any => "path",
        "--agent" if filters || sub == "show" => "agent",
        "--since" if filters => "since",
        "--until" if filters => "until",
        "--match" if filters => "match",
        "--archived" if sub == "ls" => "archived",
        "--confirm" if acts => "confirm",
        "--yes" | "-y" if acts => "yes",
        _ => return None,
    })
}

/// Flags that take a value.
fn valued(input: &str) -> bool {
    !matches!(input, "archived" | "yes")
}

struct Parsed {
    sub: String,
    params: Map<String, Value>,
    json: bool,
    yes: bool,
}

fn usage_of(sub: &str) -> String {
    let line = match sub {
        "grep" => "lwk chats grep PHRASE [FOLDER]",
        "ls" => "lwk chats ls [FOLDER]",
        "show" => "lwk chats show ID [FOLDER]",
        "archive" => "lwk chats archive [ID...] [--confirm TOKEN | --yes]",
        _ => "lwk chats restore [ID...] [--confirm TOKEN | --yes]",
    };
    format!("Usage: {line}. See lwk chats help.")
}

/// `lwk chats SUB ARGS` as the tool's params, or the message for a bad one.
fn parse(sub: &str, args: &[String]) -> Result<Parsed, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut params = Map::new();
    let (mut json, mut yes, mut literal) = (false, false, false);
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        i += 1;
        if literal || raw == "-" || !raw.starts_with('-') {
            positional.push(raw.clone());
            continue;
        }
        if raw == "--" {
            literal = true;
            continue;
        }
        let (name, mut value) = match raw.split_once('=') {
            Some((name, value)) if raw.starts_with("--") => (name, Some(value.to_owned())),
            _ => (raw.as_str(), None),
        };
        if name == "--json" {
            json = true;
            continue;
        }
        let Some(input) = flag(sub, name) else {
            return Err(format!("unknown option {name}. See lwk chats help."));
        };
        if valued(input) {
            if value.is_none() {
                value = args.get(i).cloned();
                i += 1;
            }
            let Some(value) = value else {
                return Err(format!("{name} needs a value."));
            };
            let value = match input {
                "limit" => kit::limit_value(&value),
                _ => Value::String(value),
            };
            params.insert(input.into(), value);
        } else if value.is_some() {
            return Err(format!("{name} takes no value."));
        } else if input == "yes" {
            yes = true;
        } else {
            params.insert(input.into(), Value::Bool(true));
        }
    }
    let mut positional = positional.into_iter();
    match sub {
        "grep" | "show" => {
            let key = if sub == "grep" { "query" } else { "id" };
            let Some(first) = positional.next() else {
                return Err(usage_of(sub));
            };
            params.insert(key.into(), Value::String(first));
        }
        "archive" | "restore" => {
            let ids: Vec<Value> = positional.by_ref().map(Value::String).collect();
            if !ids.is_empty() {
                params.insert("ids".into(), Value::Array(ids));
            }
        }
        _ => {}
    }
    if let Some(folder) = positional.next() {
        if params.contains_key("path") {
            return Err("FOLDER and --path name the same input; pass one.".to_owned());
        }
        params.insert("path".into(), Value::String(folder));
    }
    if positional.next().is_some() {
        return Err(usage_of(sub));
    }
    if yes && params.contains_key("confirm") {
        return Err("--confirm and --yes both act; pass one.".to_owned());
    }
    Ok(Parsed { sub: sub.to_owned(), params, json, yes })
}

fn text(value: Option<&Value>) -> String {
    jsonjs::template(value)
}

/// `n` and `word`, plural unless one: `1 turn`, `3 turns`.
fn count(n: Option<&Value>, word: &str) -> String {
    let n = n.and_then(Value::as_u64).unwrap_or(0);
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A chat as one line: agent, id, last write, turns (when counted) and
/// title.
fn chat_line(chat: &Value) -> String {
    let turns = match chat.get("turns") {
        Some(turns @ Value::Number(_)) => format!(" {}", count(Some(turns), "turn")),
        _ => String::new(),
    };
    let archived = if chat.get("archived") == Some(&Value::Bool(true)) { " (archived)" } else { "" };
    format!(
        "{} {} {}{turns}  {}{archived}",
        text(chat.get("agent")),
        text(chat.get("id")),
        text(chat.get("updatedAt")),
        text(chat.get("title")),
    )
}

/// A duration in ms, short: `840ms`, `3.2s`, `4m 05s`.
fn duration(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms}ms"),
        1000..=59_999 => format!("{:.1}s", ms as f64 / 1000.0),
        _ => format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60),
    }
}

fn print_grep(result: &Value, json: bool, raw: &str) -> Option<i32> {
    let chats = result.as_array()?;
    if json {
        out(&format!("{{\"chats\":{raw}}}\n"));
        return Some(if chats.is_empty() { 1 } else { 0 });
    }
    let mut blocks: Vec<String> = Vec::new();
    for chat in chats {
        let mut block = [chat.get("agent"), chat.get("id"), chat.get("updatedAt"), chat.get("title")]
            .map(jsonjs::template)
            .join(" ");
        for line in chat.get("lines")?.as_array()? {
            block.push_str(&format!("\n  {}: {}", text(line.get("line")), text(line.get("text"))));
        }
        blocks.push(block);
    }
    if !blocks.is_empty() {
        out(&format!("{}\n", blocks.join("\n\n")));
    }
    Some(if chats.is_empty() { 1 } else { 0 })
}

fn print_ls(result: &Value, json: bool, raw: &str) -> Option<i32> {
    let chats = result.get("chats")?.as_array()?;
    if json {
        out(&format!("{raw}\n"));
    } else if !chats.is_empty() {
        let lines: Vec<String> = chats.iter().map(chat_line).collect();
        out(&format!("{}\n", lines.join("\n")));
    }
    if jsonjs::truthy(result.get("truncated")) && !json {
        eprintln!("lwk chats: stopped at the chat limit; pass --limit N for more, or narrow the filter.");
    }
    Some(if chats.is_empty() { 1 } else { 0 })
}

fn print_show(chat: &Value, json: bool, raw: &str) -> Option<i32> {
    if json {
        out(&format!("{raw}\n"));
        return Some(0);
    }
    let mut lines = vec![format!(
        "{} {}  {}",
        text(chat.get("agent")),
        text(chat.get("id")),
        text(chat.get("title"))
    )];
    let mut about = vec![format!("folder {}", text(chat.get("cwd")))];
    if let Some(Value::String(model)) = chat.get("model") {
        about.push(format!("model {model}"));
    }
    if let Some(Value::String(created)) = chat.get("createdAt") {
        about.push(format!("created {created}"));
    }
    about.push(format!("updated {}", text(chat.get("updatedAt"))));
    if chat.get("archived") == Some(&Value::Bool(true)) {
        about.push("archived".to_owned());
    }
    lines.push(about.join(", "));
    let mut totals = format!(
        "{}, {}",
        count(chat.get("turnCount"), "turn"),
        count(chat.get("toolCallCount"), "tool call")
    );
    if let Some(Value::Object(tokens)) = chat.get("tokens") {
        let n = |key: &str| tokens.get(key).and_then(Value::as_u64).unwrap_or(0);
        totals.push_str(&format!(
            "; tokens: {} in, {} out, {} cache read, {} cache write",
            n("input"),
            n("output"),
            n("cacheRead"),
            n("cacheWrite")
        ));
    }
    lines.push(totals);
    let turns = chat.get("turns")?.as_array()?;
    if !turns.is_empty() {
        lines.push(String::new());
        lines.push("Turns:".to_owned());
        for (at, turn) in turns.iter().enumerate() {
            lines.push(format!(
                "  {:>3}  {}  {}  {}",
                at + 1,
                text(turn.get("at")),
                count(turn.get("toolCalls"), "tool call"),
                text(turn.get("prompt"))
            ));
        }
    }
    let calls = chat.get("toolCalls")?.as_array()?;
    if !calls.is_empty() {
        lines.push(String::new());
        lines.push("Tool calls (turn, name, time, input):".to_owned());
        for call in calls {
            let took = call.get("durationMs").and_then(Value::as_u64).map_or("?".to_owned(), duration);
            let failed = if call.get("error") == Some(&Value::Bool(true)) { "  (failed)" } else { "" };
            let input = match call.get("input") {
                Some(Value::String(input)) => input.clone(),
                _ => String::new(),
            };
            lines.push(format!(
                "  {:>3}  {}  {took}  {input}{failed}",
                text(call.get("turn")),
                text(call.get("name"))
            ));
        }
    }
    out(&format!("{}\n", lines.join("\n")));
    if jsonjs::truthy(chat.get("truncated")) {
        eprintln!("lwk chats: the summary was cut; pass --limit N for more tool calls (200 at most).");
    }
    Some(0)
}

fn print_manage(result: &Value, json: bool, sub: &str) -> i32 {
    if json {
        out(&format!("{}\n", jsonjs::stringify(result)));
    }
    let list = |key: &str| result.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let (chats, skipped) = (list("chats"), list("skipped"));
    let dry = result.get("dryRun") == Some(&Value::Bool(true));
    if !json {
        let mut lines: Vec<String> = Vec::new();
        if dry {
            if chats.is_empty() {
                lines.push(format!("Nothing to {sub}."));
            } else {
                lines.push(format!("Would {sub} {}:", count(Some(&Value::from(chats.len())), "chat")));
                lines.extend(chats.iter().map(|chat| format!("  {}", chat_line(chat))));
            }
        } else {
            let (done, failed) = (list("done"), list("failed"));
            let verb = if sub == "archive" { "Archived" } else { "Restored" };
            lines.push(format!("{verb} {}.", count(Some(&Value::from(done.len())), "chat")));
            lines.extend(done.iter().map(|chat| format!("  {} {}", text(chat.get("agent")), text(chat.get("id")))));
            if !failed.is_empty() {
                lines.push(format!("Failed for {}:", failed.len()));
                lines.extend(failed.iter().map(|chat| {
                    format!("  {} {}: {}", text(chat.get("agent")), text(chat.get("id")), text(chat.get("message")))
                }));
            }
        }
        if !skipped.is_empty() {
            lines.push("Skipped:".to_owned());
            lines.extend(skipped.iter().map(|chat| format!("  {}: {}", text(chat.get("id")), text(chat.get("reason")))));
        }
        if let (true, Some(Value::String(token))) = (dry, result.get("confirm")) {
            lines.push(format!(
                "Run it again with --confirm {token} (good until {}), or with --yes, to {sub} them.",
                text(result.get("expiresAt"))
            ));
        }
        out(&format!("{}\n", lines.join("\n")));
    }
    let failed = result.get("failed").and_then(Value::as_array).is_some_and(|failed| !failed.is_empty());
    let none = if dry { chats.is_empty() } else { list("done").is_empty() };
    match (failed, none) {
        (true, _) => 2,
        (false, true) => 1,
        (false, false) => 0,
    }
}

/// Run `lwk chats ARGS`. Returns the exit code.
pub fn run(args: &[OsString]) -> i32 {
    let text_args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let Some(sub) = text_args.first() else {
        eprintln!("{USAGE}");
        return 2;
    };
    if matches!(sub.as_str(), "help" | "--help" | "-h") {
        out(&format!("{USAGE}\n"));
        return 0;
    }
    let tool = match sub.as_str() {
        "grep" => Tool::SearchChats,
        "ls" => Tool::ListChats,
        "show" => Tool::ReadChat,
        "archive" => Tool::ArchiveChats,
        "restore" => Tool::RestoreChats,
        other => {
            eprintln!("lwk chats: unknown command {other}.\n{USAGE}");
            return 2;
        }
    };
    let label = format!("chats {sub}");
    let parsed = match parse(sub, &text_args[1..]) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("lwk {label}: {message}");
            return 2;
        }
    };
    if tool.mutates() {
        let ctx = match engine::Context::current() {
            Ok(ctx) => ctx,
            Err(error) => {
                eprintln!("lwk {label}: {}", error.message);
                return 2;
            }
        };
        let params = Value::Object(parsed.params);
        return match manage::run(tool, &params, &ctx, parsed.yes, &socket::call) {
            Ok(result) => print_manage(&result, parsed.json, &parsed.sub),
            Err(error) => {
                eprintln!("lwk {label}: {}", error.message);
                error.exit_code()
            }
        };
    }
    let (raw, _) = match kit::answer(&label, tool.name(), parsed.params) {
        Ok(raw) => raw,
        Err(code) => return code,
    };
    let result: Option<Value> = serde_json::from_str(raw.get()).ok();
    let printed = result.and_then(|result| match tool {
        Tool::SearchChats => print_grep(&result, parsed.json, raw.get()),
        Tool::ListChats => print_ls(&result, parsed.json, raw.get()),
        _ => print_show(&result, parsed.json, raw.get()),
    });
    printed.unwrap_or_else(|| {
        eprintln!("lwk {label}: the answer was not understood.");
        2
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn subcommands_take_their_own_flags() {
        let ls = parse("ls", &args(&["src", "--agent", "codex", "--since=7d", "--match", "fix", "--archived", "--limit", "5"])).unwrap();
        assert_eq!(
            Value::Object(ls.params),
            json!({"agent": "codex", "since": "7d", "match": "fix", "archived": true, "limit": 5, "path": "src"})
        );
        let show = parse("show", &args(&["ses_abc", "--limit=3"])).unwrap();
        assert_eq!(Value::Object(show.params), json!({"id": "ses_abc", "limit": 3}));
        let archive = parse("archive", &args(&["a", "b", "--path", "x", "--yes"])).unwrap();
        assert!(archive.yes);
        assert_eq!(Value::Object(archive.params), json!({"ids": ["a", "b"], "path": "x"}));
        let grep = parse("grep", &args(&["needle", "--json"])).unwrap();
        assert!(grep.json);
        assert_eq!(Value::Object(grep.params), json!({"query": "needle"}));
        assert!(parse("grep", &args(&["x", "--archived"])).is_err());
        assert!(parse("show", &args(&[])).is_err());
        assert!(parse("ls", &args(&["--yes"])).is_err());
        assert!(parse("archive", &args(&["a", "--yes", "--confirm", "t"])).is_err());
        assert!(parse("ls", &args(&["a", "--path", "b"])).is_err());
    }

    #[test]
    fn durations_read_short() {
        assert_eq!(duration(840), "840ms");
        assert_eq!(duration(3_240), "3.2s");
        assert_eq!(duration(245_000), "4m 05s");
    }
}
