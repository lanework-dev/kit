//! archive_chats and restore_chats: the chats to act on picked here, the
//! act itself left to the Lanework app over its kit socket, so the app's
//! own record of its chats follows (BE-03, the app side FE-153).
//!
//! - Off unless the app says so: before anything, the app is asked
//!   `chats_status`. No app, an app too old to know the method, or Chat
//!   management switched off (Settings → Harness → Lanework, off by
//!   default) is a refusal that says which (D1, D2).
//! - A dry run first (D8): without `confirm`, the answer is the list the
//!   call would act on and a `confirm` token. The second call, with that
//!   token, acts; `lwk chats archive --yes` acts at once.
//! - The token is no secret: it is the action, the scope, the chats and
//!   its expiry, hashed. A second call whose chats are not the ones the dry
//!   run showed (a filter that now picks another chat) is refused, so what
//!   was shown is what is acted on.
//! - The chats come from the in-process readers, scoped to the project's
//!   folders as every chat tool is (D4); the app checks each again before
//!   it moves a file. OpenCode chats are never archived through Lanework
//!   (FE-104/D11): they are listed as skipped. Nothing is ever deleted (D3).
//!
//! The socket methods (`chats_status`, `chats_archive`, `chats_restore`)
//! and their answers are in `contract/chats.md`.

use crate::engine::sessions::{list, util};
use crate::engine::types::{ChatAgent, KitError, KitErrorCode, ListedChat, Tool};
use crate::engine::{self, Context};
use crate::socket::{self, Answer};
use serde_json::{json, Map, Value};

/// How long a dry run's token stays good.
const TOKEN_TTL_MS: u64 = 15 * 60 * 1000;

const OPEN_APP: &str = "Archiving and restoring chats goes through the Lanework app, so its chat list stays right, and the app is not running. Open Lanework, turn on Chat management (Settings → Harness → Lanework), and try again. Reading chats (search_chats, list_chats, read_chat) works without it.";
const NO_SOCKET: &str = "Archiving and restoring chats goes through the Lanework app, and LWK_NO_SOCKET is set, so lwk does not ask it. Run it without LWK_NO_SOCKET, with Lanework open and Chat management on (Settings → Harness → Lanework).";
const UPDATE_APP: &str = "This Lanework app cannot archive or restore chats yet. Update Lanework, then turn on Chat management (Settings → Harness → Lanework).";
const TURN_ON: &str = "Chat management is off in Lanework. Turn it on in Settings → Harness → Lanework → Chat management to let agents archive and restore chats, then try again.";

/// What asks the app: [`socket::call`], or a stand-in in tests.
pub type Ask<'a> = &'a dyn Fn(&str, Map<String, Value>) -> Answer;

/// The socket's own params for a call from `ctx`: its `cwd` and `roots`.
fn scope_params(ctx: &Context) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("cwd".into(), Value::String(ctx.cwd.to_string_lossy().into_owned()));
    let roots: Vec<Value> = ctx
        .roots
        .iter()
        .map(|root| Value::String(root.to_string_lossy().into_owned()))
        .collect();
    params.insert("roots".into(), Value::Array(roots));
    params
}

/// Whether the app lets agents archive and restore chats: it runs, knows
/// `chats_status`, and says `enabled`. The refusal to give otherwise.
fn check_app(ask: Ask, ctx: &Context) -> Result<(), KitError> {
    if socket::turned_off() {
        return Err(KitError::new(KitErrorCode::Unavailable, NO_SOCKET));
    }
    match ask("chats_status", scope_params(ctx)) {
        Answer::Absent => Err(KitError::new(KitErrorCode::Unavailable, OPEN_APP)),
        Answer::Unsupported => Err(KitError::new(KitErrorCode::Unavailable, UPDATE_APP)),
        Answer::Failed(error) if error.code == KitErrorCode::Disabled => {
            Err(KitError::new(KitErrorCode::Disabled, TURN_ON))
        }
        Answer::Failed(error) => Err(error),
        Answer::Result(raw) => {
            let status: Option<Value> = raw.and_then(|raw| serde_json::from_str(raw.get()).ok());
            match status.as_ref().and_then(|status| status.get("enabled")) {
                Some(Value::Bool(true)) => Ok(()),
                Some(Value::Bool(false)) => Err(KitError::new(KitErrorCode::Disabled, TURN_ON)),
                _ => Err(KitError::new(
                    KitErrorCode::Unavailable,
                    "The Lanework app did not say whether Chat management is on.",
                )),
            }
        }
    }
}

/// Whether archive_chats and restore_chats can act now, as far as the app
/// tells: what `lwk mcp` asks before it lists them (V4).
pub fn enabled(ask: Ask, ctx: &Context) -> bool {
    check_app(ask, ctx).is_ok()
}

/// FNV-1a, 64 bits: the token's hash. Not a secret, a fingerprint.
fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The token for acting on `chats` with `tool` in `scope`, good until
/// `expires` (ms since 1970): `<expires>-<hash>`.
fn token(tool: Tool, scope: &[String], chats: &[&ListedChat], expires: u64) -> String {
    let mut keys: Vec<String> = chats
        .iter()
        .map(|chat| format!("{}:{}", chat.agent.name(), chat.id))
        .collect();
    keys.sort();
    let text = format!("{}\n{}\n{}\n{}", tool.name(), scope.join("\n"), expires, keys.join("\n"));
    format!("{expires}-{:016x}", fnv1a(&text))
}

/// Whether `given` is the token for these chats now, or why not.
fn check_token(given: &str, tool: Tool, scope: &[String], chats: &[&ListedChat]) -> Result<(), KitError> {
    let expires = given
        .split_once('-')
        .and_then(|(expires, _)| expires.parse::<u64>().ok())
        .ok_or_else(|| {
            KitError::invalid(format!(
                "That confirm token is not one {} gave. Run it without confirm to see the list and get one.",
                tool.name()
            ))
        })?;
    if util::now_ms() > expires {
        return Err(KitError::invalid(
            "That confirm token has expired. Run it again without confirm to see the list and get a new one.",
        ));
    }
    if token(tool, scope, chats, expires) != given {
        return Err(KitError::invalid(
            "That confirm token is for other chats: the list changed since the dry run, or the call asks for other chats. Run it again without confirm to see the list.",
        ));
    }
    Ok(())
}

/// A skipped chat, and why.
fn skip(agent: Option<ChatAgent>, id: &str, reason: &str) -> Value {
    let mut out = Map::new();
    if let Some(agent) = agent {
        out.insert("agent".into(), Value::String(agent.name().to_owned()));
    }
    out.insert("id".into(), Value::String(id.to_owned()));
    out.insert("reason".into(), Value::String(reason.to_owned()));
    Value::Object(out)
}

/// Run archive_chats or restore_chats (`tool`) on `params` for `ctx`.
/// `yes` acts without the dry run (the CLI's `--yes`).
///
/// Fails `unavailable` with no app to act, `disabled` with Chat management
/// off, `invalid` for bad params or a token that does not fit.
pub fn run(tool: Tool, params: &Value, ctx: &Context, yes: bool, ask: Ask) -> Result<Value, KitError> {
    let request = engine::manage_request(tool, params, ctx)?;
    check_app(ask, ctx)?;
    let action = if tool == Tool::ArchiveChats { "archive" } else { "restore" };
    let (found, missing) = list::select(&request.filter, &request.ids, &request.chats);

    let state = if tool == Tool::ArchiveChats { "active" } else { "archived" };
    let mut skipped: Vec<Value> = missing
        .iter()
        .map(|id| {
            skip(
                None,
                id,
                &format!("No {state} chat with this id in this project's folders (or the filter leaves it out)."),
            )
        })
        .collect();
    let mut acting: Vec<&ListedChat> = Vec::new();
    for chat in &found {
        if chat.agent == ChatAgent::Opencode {
            skipped.push(skip(
                Some(chat.agent),
                &chat.id,
                "OpenCode chats are not archived or restored through Lanework.",
            ));
        } else {
            acting.push(chat);
        }
    }
    if acting.len() > request.limit {
        return Err(KitError::invalid(format!(
            "{} chats match, more than the limit of {} for one call. Narrow the filter or name the ids, or raise limit ({} at most).",
            acting.len(),
            request.limit,
            Tool::ArchiveChats.limits().max,
        )));
    }

    let scope = &request.chats.folders;
    let listed: Vec<Value> = acting
        .iter()
        .map(|chat| serde_json::to_value(chat).unwrap_or(Value::Null))
        .collect();
    if !yes && request.confirm.is_none() {
        let (confirm, expires) = if acting.is_empty() {
            (Value::Null, Value::Null)
        } else {
            let expires = util::now_ms() + TOKEN_TTL_MS;
            (
                Value::String(token(tool, scope, &acting, expires)),
                Value::String(util::iso8601(expires)),
            )
        };
        return Ok(json!({
            "action": action,
            "dryRun": true,
            "chats": listed,
            "skipped": skipped,
            "confirm": confirm,
            "expiresAt": expires,
        }));
    }
    if let (false, Some(given)) = (yes, request.confirm.as_deref()) {
        check_token(given, tool, scope, &acting)?;
    }
    if acting.is_empty() {
        return Ok(json!({ "action": action, "dryRun": false, "done": [], "failed": [], "skipped": skipped }));
    }

    let mut params = scope_params(ctx);
    let chats: Vec<Value> = acting
        .iter()
        .map(|chat| json!({ "agent": chat.agent.name(), "id": chat.id, "cwd": chat.cwd }))
        .collect();
    params.insert("chats".into(), Value::Array(chats));
    let method = if tool == Tool::ArchiveChats { "chats_archive" } else { "chats_restore" };
    let answer = match ask(method, params) {
        Answer::Result(Some(raw)) => serde_json::from_str::<Value>(raw.get()).ok(),
        Answer::Result(None) => None,
        Answer::Absent => {
            return Err(KitError::new(
                KitErrorCode::Unavailable,
                "The Lanework app went away before it answered. Open it and try again; run list_chats to see what changed.",
            ))
        }
        Answer::Unsupported => return Err(KitError::new(KitErrorCode::Unavailable, UPDATE_APP)),
        Answer::Failed(error) if error.code == KitErrorCode::Disabled => {
            return Err(KitError::new(KitErrorCode::Disabled, TURN_ON))
        }
        Answer::Failed(error) => return Err(error),
    };
    let list_of = |key: &str| {
        answer
            .as_ref()
            .and_then(|answer| answer.get(key))
            .and_then(Value::as_array)
            .cloned()
    };
    let (Some(done), Some(failed)) = (list_of("done"), list_of("failed")) else {
        return Err(KitError::internal(
            "The Lanework app's answer was not understood. Run list_chats to see what changed.",
        ));
    };
    Ok(json!({ "action": action, "dryRun": false, "done": done, "failed": failed, "skipped": skipped }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::value::RawValue;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    const ID_A: &str = "11111111-1111-4111-8111-111111111111";
    const ID_B: &str = "22222222-2222-4222-8222-222222222222";
    const ID_OUT: &str = "33333333-3333-4333-8333-333333333333";

    /// A project folder and a fake home with three Claude chats: two in
    /// the project, one outside it.
    fn setup(tag: &str) -> Option<Context> {
        if std::env::var_os("CLAUDE_CONFIG_DIR").is_some()
            || std::env::var_os("CODEX_HOME").is_some()
            || socket::turned_off()
        {
            return None;
        }
        let base = std::env::temp_dir().join(format!("lwk-manage-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let project = std::fs::canonicalize(project).unwrap();
        let home = base.join("home");
        let chat = |cwd: &Path, id: &str| {
            // Claude's folder name: every character but [A-Za-z0-9] is `-`.
            let name: String = cwd
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let dir = home.join(".claude/projects").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let line = json!({"type": "user", "cwd": cwd, "timestamp": "2026-11-18T10:00:00.000Z",
                              "message": {"content": format!("prompt {id}")}});
            std::fs::write(dir.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
        };
        chat(&project, ID_A);
        chat(&project.join("sub"), ID_B);
        chat(&base.join("elsewhere"), ID_OUT);
        Some(Context { cwd: project.clone(), roots: vec![project], home })
    }

    fn raw(value: Value) -> Option<Box<RawValue>> {
        RawValue::from_string(value.to_string()).ok()
    }

    /// The files under the fake home, to prove a dry run moved none.
    fn files(home: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![home.to_owned()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    stack.push(entry.path());
                } else {
                    out.push(entry.path());
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn refused_without_the_app_or_with_the_switch_off() {
        let Some(ctx) = setup("refused") else { return };
        let params = json!({"ids": [ID_A]});
        let absent = |_: &str, _: Map<String, Value>| Answer::Absent;
        let error = run(Tool::ArchiveChats, &params, &ctx, false, &absent).unwrap_err();
        assert_eq!(error.code, KitErrorCode::Unavailable);
        assert!(error.message.contains("Open Lanework"), "{}", error.message);
        let old = |_: &str, _: Map<String, Value>| Answer::Unsupported;
        let error = run(Tool::RestoreChats, &params, &ctx, true, &old).unwrap_err();
        assert!(error.message.contains("Update Lanework"), "{}", error.message);
        let off = |_: &str, _: Map<String, Value>| Answer::Result(raw(json!({"enabled": false})));
        let error = run(Tool::ArchiveChats, &params, &ctx, true, &off).unwrap_err();
        assert_eq!(error.code, KitErrorCode::Disabled);
        assert!(error.message.contains("Chat management"), "{}", error.message);
        assert!(!enabled(&off, &ctx));
        assert!(!enabled(&absent, &ctx));
        // Params are checked first: no ids and no filter.
        let error = run(Tool::ArchiveChats, &json!({}), &ctx, false, &absent).unwrap_err();
        assert_eq!(error.code, KitErrorCode::Invalid);
        let _ = std::fs::remove_dir_all(ctx.home.parent().unwrap());
    }

    #[test]
    fn a_dry_run_lists_and_changes_nothing_then_the_token_acts() {
        let Some(ctx) = setup("dry") else { return };
        let calls: RefCell<Vec<(String, Value)>> = RefCell::new(Vec::new());
        let app = |method: &str, params: Map<String, Value>| {
            calls.borrow_mut().push((method.to_owned(), Value::Object(params.clone())));
            match method {
                "chats_status" => Answer::Result(raw(json!({"enabled": true}))),
                _ => {
                    let done: Vec<Value> = params["chats"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|chat| json!({"agent": chat["agent"], "id": chat["id"]}))
                        .collect();
                    Answer::Result(raw(json!({"done": done, "failed": []})))
                }
            }
        };
        let before = files(&ctx.home);
        let params = json!({"ids": [ID_A, ID_B, ID_OUT]});
        let dry = run(Tool::ArchiveChats, &params, &ctx, false, &app).unwrap();
        assert_eq!(dry["dryRun"], true);
        let ids: Vec<&str> = dry["chats"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&ID_A) && ids.contains(&ID_B));
        // The chat outside the project is never picked (V5).
        assert_eq!(dry["skipped"][0]["id"], ID_OUT);
        assert_eq!(files(&ctx.home), before, "a dry run moves nothing");
        assert!(calls.borrow().iter().all(|(method, _)| method == "chats_status"));

        // The token for this list acts on it, and only on it.
        let token = dry["confirm"].as_str().unwrap().to_owned();
        let other = run(Tool::ArchiveChats, &json!({"ids": [ID_A], "confirm": token}), &ctx, false, &app);
        assert_eq!(other.unwrap_err().code, KitErrorCode::Invalid);
        let bad = run(Tool::ArchiveChats, &json!({"ids": [ID_A], "confirm": "nope"}), &ctx, false, &app);
        assert_eq!(bad.unwrap_err().code, KitErrorCode::Invalid);
        let mut confirmed = params.clone();
        confirmed["confirm"] = json!(token);
        let done = run(Tool::ArchiveChats, &confirmed, &ctx, false, &app).unwrap();
        assert_eq!(done["dryRun"], false);
        assert_eq!(done["done"].as_array().unwrap().len(), 2);
        let (method, sent) = calls.borrow().last().cloned().unwrap();
        assert_eq!(method, "chats_archive");
        assert_eq!(sent["cwd"], json!(ctx.cwd));
        assert_eq!(sent["roots"], json!([ctx.cwd]));
        let sent_ids: Vec<&str> = sent["chats"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert!(!sent_ids.contains(&ID_OUT));
        assert_eq!(sent["chats"][0]["agent"], "claude");

        // Restore looks among archived chats: none here.
        let restore = run(Tool::RestoreChats, &json!({"ids": [ID_A]}), &ctx, false, &app).unwrap();
        assert_eq!(restore["chats"], json!([]));
        assert_eq!(restore["confirm"], Value::Null);
        let _ = std::fs::remove_dir_all(ctx.home.parent().unwrap());
    }

    #[test]
    fn tokens_expire_and_fit_one_list() {
        let chat = |id: &str| ListedChat {
            agent: ChatAgent::Codex,
            id: id.to_owned(),
            title: String::new(),
            created_at: None,
            updated_at: String::new(),
            turns: None,
            archived: false,
            cwd: None,
            file: String::new(),
        };
        let (a, b) = (chat(ID_A), chat(ID_B));
        let scope = vec!["/w/p".to_owned()];
        let later = util::now_ms() + 60_000;
        let given = token(Tool::ArchiveChats, &scope, &[&a, &b], later);
        // The order of the chats does not matter; the action and scope do.
        assert!(check_token(&given, Tool::ArchiveChats, &scope, &[&b, &a]).is_ok());
        assert!(check_token(&given, Tool::RestoreChats, &scope, &[&a, &b]).is_err());
        assert!(check_token(&given, Tool::ArchiveChats, &["/w".to_owned()], &[&a, &b]).is_err());
        assert!(check_token(&given, Tool::ArchiveChats, &scope, &[&a]).is_err());
        let old = token(Tool::ArchiveChats, &scope, &[&a], 1000);
        let error = check_token(&old, Tool::ArchiveChats, &scope, &[&a]).unwrap_err();
        assert!(error.message.contains("expired"));
    }
}
