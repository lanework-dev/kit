//! Tests of the chat readers, against a fake home folder they are pointed
//! at. The real machine's transcripts are never read.

use super::js::{self, Finder};
use super::{prompt, snippet, util, Scope};
use crate::engine::types::{
    ChatAgent, ChatFilter, ChatMatch, ChatScope, KitError, KitErrorCode, ListedChat,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

const ID_A: &str = "11111111-1111-4111-8111-111111111111";
const ID_B: &str = "22222222-2222-4222-8222-222222222222";
const ID_C: &str = "33333333-3333-4333-8333-333333333333";
const ID_D: &str = "44444444-4444-4444-8444-444444444444";
const ID_E: &str = "55555555-5555-4555-8555-555555555555";

/// A fresh fake home under the temp folder; `None` when the environment
/// points the CLIs somewhere else, which would leak the real machine in.
fn fake_home(name: &str) -> Option<PathBuf> {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() || std::env::var_os("CODEX_HOME").is_some()
    {
        return None;
    }
    let home = std::env::temp_dir().join(format!("lwk-sessions-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    Some(home)
}

fn write(path: &Path, lines: &[serde_json::Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
    std::fs::write(path, format!("{}\n", text.join("\n"))).unwrap();
}

fn claude(home: &Path, dir: &str, id: &str, cwd: &str, said: &str) {
    write(
        &home.join(".claude/projects").join(dir).join(format!("{id}.jsonl")),
        &[
            json!({"type": "ai-title", "aiTitle": format!("Title {id}")}),
            json!({"type": "user", "cwd": cwd, "message": {"content": said}}),
        ],
    );
}

fn codex(home: &Path, name: &str, meta: serde_json::Value, said: &str) {
    write(
        &home.join(".codex/sessions/2026/11/18").join(format!("rollout-{name}.jsonl")),
        &[
            json!({"type": "session_meta", "payload": meta}),
            json!({"type": "event_msg", "payload": {"type": "user_message", "message": said}}),
        ],
    );
}

/// What the search tests ask: folders and a limit.
struct SessionOptions {
    chats: ChatScope,
    limit: usize,
}

fn options(home: &Path, folders: &[&str]) -> SessionOptions {
    SessionOptions {
        chats: scope_of(home, folders),
        limit: 20,
    }
}

fn scope_of(home: &Path, folders: &[&str]) -> ChatScope {
    ChatScope {
        folders: folders.iter().map(|f| (*f).to_owned()).collect(),
        home: home.to_owned(),
    }
}

fn search_in(query: &str, options: &SessionOptions) -> Result<Vec<ChatMatch>, KitError> {
    super::search_chats(query, &options.chats, options.limit)
}

fn ids(found: &[ChatMatch]) -> Vec<String> {
    let mut ids: Vec<String> = found.iter().map(|s| s.id.clone()).collect();
    ids.sort();
    ids
}

#[test]
fn iso8601_is_to_iso_string() {
    assert_eq!(util::iso8601(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(util::iso8601(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    // A leap day.
    assert_eq!(util::iso8601(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
}

#[test]
fn js_whitespace_and_case_rules() {
    assert_eq!(js::trim("\u{feff} a \u{a0}"), "a");
    // NEL is not JavaScript whitespace.
    assert_eq!(js::trim("\u{85}a"), "\u{85}a");
    let finder = Finder::new("kelvin σ");
    let text = js::utf16("a \u{212a}ELVIN ς b");
    assert_eq!(finder.find(&text, 0), Some(2));
    assert_eq!(finder.len(), 8);
    assert!(Finder::new("ǅ").find(&js::utf16("ǆ"), 0).is_some());
    // Dotless i has no simple fold.
    assert!(Finder::new("i").find(&js::utf16("ı"), 0).is_none());
}

#[test]
fn prompts_are_what_the_rail_calls_them() {
    assert_eq!(prompt::typed("  hi\n  there  ").as_deref(), Some("hi there"));
    assert_eq!(prompt::typed("<local-command-caveat>x"), None);
    assert_eq!(
        prompt::typed(r#"fix @"/Users/me/a b/c.csv" and @/x/y/ and @plain and a@b.c"#).as_deref(),
        Some("fix c.csv and y and @plain and a@b.c")
    );
    // A turn: also a slash command, a shell command, a prompt the app wrapped.
    assert_eq!(prompt::turn("<command-name>/review</command-name>\n<command-args>42</command-args>").as_deref(), Some("/review 42"));
    assert_eq!(prompt::turn("<bash-input>ls</bash-input>").as_deref(), Some("!ls"));
    assert_eq!(prompt::turn("<lanework_summary>handoff</lanework_summary>\n\nWork on BE-03.").as_deref(), Some("Work on BE-03."));
    assert_eq!(prompt::turn("<local-command-stdout>x</local-command-stdout>"), None);
    assert_eq!(prompt::turn("<system-reminder>x</system-reminder>"), None);
    assert_eq!(prompt::typed("<lanework_summary>handoff</lanework_summary>\n\nWork"), None);
    let wrapped = "<lanework_orchestrate>\nrules\n<user_request>\nbuild it\n</user_request>";
    assert_eq!(prompt::typed(wrapped).as_deref(), Some("/orchestrate build it"));
    let long = "x".repeat(300);
    let title = prompt::typed(&long).unwrap();
    assert_eq!(title.encode_utf16().count(), 120);
    assert!(title.ends_with('…'));
}

#[test]
fn snippets_mark_every_match_and_cut_around_the_first() {
    let finder = Finder::new("needle");
    let text = format!("{}  Needle \n\t and a NEEDLE {}", "a".repeat(300), "b".repeat(300));
    let found = snippet::snippet_from(&[text.as_str()], 7, &finder).unwrap();
    assert_eq!(found.line, 7);
    assert!(found.text.starts_with('…') && found.text.ends_with('…'));
    assert_eq!(found.ranges.len(), 2);
    let units = js::utf16(&found.text);
    for [start, end] in &found.ranges {
        assert!(finder.find(&units[*start..*end], 0).is_some());
        assert_eq!(end - start, 6);
    }
    // Whitespace is one space, so the two sit "Needle" and " and a " apart.
    assert_eq!(found.ranges[1][0] - found.ranges[0][0], 6 + " and a ".len());
}

#[test]
fn only_what_was_said_matches() {
    let finder = Finder::new("needle");
    let value = json!({
        "id": "needle", "type": "needle", "cwd": "/needle",
        "a": "<system-reminder>needle</system-reminder>",
        "b": "# AGENTS.md needle",
        "c": [{"data": "needle"}, "said a needle here"],
    });
    let mut texts = Vec::new();
    snippet::said(&value, &mut texts, 0);
    assert_eq!(texts, vec!["said a needle here"]);
    assert!(snippet::snippet_from(&texts, 1, &finder).is_some());
}

#[test]
fn scope_is_the_folder_and_what_is_inside_it() {
    let scope = Scope::new(&["/w/proj".to_owned(), "/w/proj/".to_owned(), "/private/w/proj".to_owned()]);
    assert_eq!(scope.folders.len(), 2);
    assert!(scope.contains("/w/proj"));
    assert!(scope.contains("/w/proj/sub/deeper"));
    assert!(scope.contains("/private/w/proj/x"));
    assert!(!scope.contains("/w/proj-other"));
    assert!(!scope.contains("/w/pro"));
    assert!(!scope.contains("/w"));
}

#[test]
fn claude_and_codex_sessions_in_the_folder_or_inside_it() {
    let Some(home) = fake_home("scope") else { return };
    claude(&home, "-w-proj", ID_A, "/w/proj", "the needle is here");
    claude(&home, "-w-proj-sub", ID_B, "/w/proj/sub", "a needle in a subfolder");
    // Named like a subfolder, but a sibling: `/w/proj-other`.
    claude(&home, "-w-proj-other", ID_C, "/w/proj-other", "needle in a sibling");
    // The folder name is lossy: this one is `/w/proj_x`, not inside.
    claude(&home, "-w-proj-x", ID_D, "/w/proj_x", "needle in another");
    claude(&home, "-w-elsewhere", ID_E, "/w/elsewhere", "needle elsewhere");
    codex(&home, "a", json!({"id": ID_A, "cwd": "/w/proj/deep/er"}), "codex needle");
    codex(&home, "b", json!({"id": ID_B, "cwd": "/w/proj-other"}), "codex needle other");

    let found = search_in("NEEDLE", &options(&home, &["/w/proj"])).unwrap();
    let claude_ids: Vec<&str> = found
        .iter()
        .filter(|s| s.agent == ChatAgent::Claude)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(claude_ids.len(), 2, "{found:?}");
    assert!(claude_ids.contains(&ID_A) && claude_ids.contains(&ID_B));
    let codex_ids: Vec<&str> = found
        .iter()
        .filter(|s| s.agent == ChatAgent::Codex)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(codex_ids, vec![ID_A]);

    let one = found.iter().find(|s| s.id == ID_B && s.agent == ChatAgent::Claude);
    let one = one.unwrap();
    assert_eq!(one.title, format!("Title {ID_B}"));
    assert_eq!(one.file, format!("projects/-w-proj-sub/{ID_B}.jsonl"));
    assert_eq!(one.lines[0].line, 2);
    assert_eq!(one.lines[0].text, "a needle in a subfolder");
    assert_eq!(one.lines[0].ranges, vec![[2, 8]]);

    // Newest first, as ISO 8601.
    assert!(found.windows(2).all(|pair| pair[0].updated_at >= pair[1].updated_at));
    assert!(found[0].updated_at.ends_with('Z') && found[0].updated_at.len() == 24);

    // A narrower folder finds only what is in it; a limit cuts the list.
    let sub = search_in("needle", &options(&home, &["/w/proj/sub"])).unwrap();
    assert_eq!(ids(&sub), vec![ID_B.to_owned()]);
    let mut limited = options(&home, &["/w/proj"]);
    limited.limit = 1;
    assert_eq!(search_in("needle", &limited).unwrap().len(), 1);
    // No folder, blank query, nothing found.
    assert!(search_in("needle", &options(&home, &[])).unwrap().is_empty());
    assert!(search_in("  \t", &options(&home, &["/w/proj"])).unwrap().is_empty());
    assert!(search_in("absent", &options(&home, &["/w/proj"])).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn metadata_alone_is_no_match_and_a_session_keeps_three_snippets() {
    let Some(home) = fake_home("said") else { return };
    // The query is only in the `cwd` of every line, and in a meta turn.
    write(
        &home.join(".claude/projects/-w-needle").join(format!("{ID_A}.jsonl")),
        &[
            json!({"type": "user", "cwd": "/w/needle", "message": {"content": "nothing"}}),
            json!({"type": "user", "cwd": "/w/needle", "isMeta": true, "message": {"content": "needle"}}),
            json!({"type": "attachment", "cwd": "/w/needle", "message": {"content": "needle"}}),
        ],
    );
    let lines: Vec<serde_json::Value> = (0..6)
        .map(|n| json!({"type": "assistant", "cwd": "/w/needle", "message": {"content": [{"type": "text", "text": format!("needle {n}")}]}}))
        .collect();
    write(&home.join(".claude/projects/-w-needle").join(format!("{ID_B}.jsonl")), &lines);
    let found = search_in("needle", &options(&home, &["/w/needle"])).unwrap();
    assert_eq!(ids(&found), vec![ID_B.to_owned()]);
    assert_eq!(found[0].lines.len(), 3);
    assert_eq!(found[0].title, "Untitled conversation");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn codex_helpers_are_skipped_and_spawned_threads_join_their_conversation() {
    let Some(home) = fake_home("codex") else { return };
    codex(&home, "root", json!({"id": ID_A, "cwd": "/w/p"}), "needle from the root");
    codex(
        &home,
        "child",
        json!({"id": ID_B, "cwd": "/w/p", "session_id": ID_A,
               "source": {"subagent": {"thread_spawn": {"parent_thread_id": ID_A}}}}),
        "needle from a spawned thread",
    );
    codex(
        &home,
        "helper",
        json!({"id": ID_C, "cwd": "/w/p", "source": {"subagent": "guardian"}}),
        "needle from a helper",
    );
    write(
        &home.join(".codex/session_index.jsonl"),
        &[json!({"id": ID_A, "thread_name": "Named\n thread"})],
    );
    let found = search_in("needle", &options(&home, &["/w/p"])).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].id, ID_A);
    assert_eq!(found[0].title, "Named thread");
    assert_eq!(found[0].lines.len(), 2);
    assert!(found[0].file.starts_with("sessions/2026/11/18/rollout-"));
    let _ = std::fs::remove_dir_all(&home);
}

/// OpenCode's database, made with the `sqlite3` command; `false` when it is
/// not installed, and the test has nothing to run.
fn opencode_db(home: &Path) -> bool {
    let dir = home.join(".local/share/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    let sql = r#"CREATE TABLE session_v2 (id TEXT, parent_id TEXT, title TEXT, time_updated INTEGER, directory TEXT);
         CREATE TABLE session_message (session_id TEXT, seq INTEGER, type TEXT, data TEXT);
         INSERT INTO session_v2 VALUES ('ses_root', NULL, 'Named session', 1700000000000, '/w/o');
         INSERT INTO session_v2 VALUES ('ses_child', 'ses_root', 'x', 1700000100000, '/w/o/sub');
         INSERT INTO session_v2 VALUES ('ses_plain', NULL, 'New session - 2026-11-18T00:00:00Z', 1700000200000, '/w/o');
         INSERT INTO session_v2 VALUES ('ses_out', NULL, 'Out', 1700000300000, '/w/other');
         INSERT INTO session_message VALUES ('ses_root', 1, 'user', '{"text": "a Needle at the root"}');
         INSERT INTO session_message VALUES ('ses_child', 1, 'assistant', '{"text": "another needle"}');
         INSERT INTO session_message VALUES ('ses_child', 2, 'system', '{"text": "needle but a system row"}');
         INSERT INTO session_message VALUES ('ses_plain', 1, 'user', '{"text": "  the first needle prompt "}');
         INSERT INTO session_message VALUES ('ses_out', 1, 'user', '{"text": "needle, out of scope"}');"#;
    Command::new("sqlite3")
        .arg(dir.join("opencode.db"))
        .arg(sql)
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn opencode_sessions_in_scope_and_sub_agents_count_as_their_parent() {
    let Some(home) = fake_home("opencode") else { return };
    if !opencode_db(&home) {
        return;
    }
    let found = search_in("needle", &options(&home, &["/w/o"])).unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    // Newest first: the plain session, then the root. The walk is newest
    // first too, so the child's row (the child is newer) comes before the
    // root's own, as in the app.
    assert_eq!(found[0].id, "ses_plain");
    assert_eq!(found[0].title, "the first needle prompt");
    assert_eq!(found[1].id, "ses_root");
    assert_eq!(found[1].title, "Named session");
    assert_eq!(found[1].agent, ChatAgent::Opencode);
    assert_eq!(found[1].file, "opencode.db");
    assert_eq!(found[1].updated_at, "2023-11-14T22:15:00.000Z");
    let lines: Vec<&str> = found[1].lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(lines, vec!["another needle", "a Needle at the root"]);
    assert_eq!(found[1].lines[1].line, 1);
    let _ = std::fs::remove_dir_all(&home);
}

// ── list_chats and read_chat ────────────────────────────────────────────────

const ID_F: &str = "66666666-6666-4666-8666-666666666666";
const ID_G: &str = "77777777-7777-4777-8777-777777777777";

/// 2026-11-10T00:00:00Z and 2026-11-18T00:00:00Z, in ms.
const NOV_10: u64 = 1_794_268_800_000;
const NOV_18: u64 = 1_794_960_000_000;

fn set_mtime(path: &Path, ms: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms)).unwrap();
}

/// A Claude chat with two typed turns, two tool calls (one failed), a
/// meta line, a compacted summary, and one API message written over two
/// lines with the same usage.
fn claude_chat(path: &Path, cwd: &str, title: &str, prompt: &str) {
    let usage = json!({"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100,
                       "cache_creation_input_tokens": 20, "output_tokens_details": {"thinking_tokens": 2}});
    write(
        path,
        &[
            json!({"type": "ai-title", "aiTitle": title}),
            json!({"type": "user", "cwd": cwd, "timestamp": "2026-11-10T09:00:00.000Z", "message": {"content": prompt}}),
            json!({"type": "user", "cwd": cwd, "isMeta": true, "timestamp": "2026-11-10T09:00:00.000Z", "message": {"content": "meta"}}),
            json!({"type": "assistant", "cwd": cwd, "timestamp": "2026-11-10T09:00:01.000Z",
                   "message": {"id": "msg_1", "model": "claude-test", "usage": usage,
                               "content": [{"type": "tool_use", "id": "tu_1", "name": "Bash", "input": {"command": "ls -la", "description": "list"}}]}}),
            json!({"type": "assistant", "cwd": cwd, "timestamp": "2026-11-10T09:00:01.000Z",
                   "message": {"id": "msg_1", "model": "claude-test", "usage": usage,
                               "content": [{"type": "tool_use", "id": "tu_2", "name": "Read", "input": {"file_path": "/w/p/a.rs"}}]}}),
            json!({"type": "user", "cwd": cwd, "timestamp": "2026-11-10T09:00:02.500Z",
                   "message": {"content": [{"type": "tool_result", "tool_use_id": "tu_1", "content": "SECRET OUTPUT"}]}}),
            json!({"type": "user", "cwd": cwd, "timestamp": "2026-11-10T09:00:01.040Z",
                   "message": {"content": [{"type": "tool_result", "tool_use_id": "tu_2", "is_error": true, "content": "nope"}]}}),
            json!({"type": "user", "cwd": cwd, "isCompactSummary": true, "timestamp": "2026-11-10T09:01:00.000Z", "message": {"content": "This session is being continued"}}),
            json!({"type": "user", "cwd": cwd, "timestamp": "2026-11-10T09:02:00.000Z", "message": {"content": "and the second turn"}}),
        ],
    );
}

/// A Codex rollout: two prompts (as events, and as items too), a call and
/// its output 2 s later, the token count.
fn codex_lines(id: &str, cwd: &str, extra: serde_json::Value) -> Vec<serde_json::Value> {
    let mut meta = json!({"id": id, "cwd": cwd, "timestamp": "2026-11-18T08:00:00.000Z"});
    if let (Some(meta), Some(extra)) = (meta.as_object_mut(), extra.as_object()) {
        meta.extend(extra.clone());
    }
    vec![
        json!({"timestamp": "2026-11-18T08:00:00.000Z", "type": "session_meta", "payload": meta}),
        json!({"timestamp": "2026-11-18T08:00:00.000Z", "type": "turn_context", "payload": {"model": "gpt-test"}}),
        json!({"timestamp": "2026-11-18T08:00:01.000Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "codex first prompt"}]}}),
        json!({"timestamp": "2026-11-18T08:00:01.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "codex first prompt"}}),
        json!({"timestamp": "2026-11-18T08:00:02.000Z", "type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"cmd\": [\"rg\", \"x\"]}", "call_id": "c1"}}),
        json!({"timestamp": "2026-11-18T08:00:04.000Z", "type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "SECRET OUTPUT"}}),
        json!({"timestamp": "2026-11-18T08:00:05.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "codex second prompt"}}),
        json!({"timestamp": "2026-11-18T08:00:06.000Z", "type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 300, "cached_input_tokens": 200, "output_tokens": 40, "reasoning_output_tokens": 7}}}}),
    ]
}

/// A fake home with chats of every kind in `/w/p`, and some outside it.
fn chat_home(name: &str) -> Option<PathBuf> {
    let home = fake_home(name)?;
    let live = home.join(".claude/projects/-w-p").join(format!("{ID_A}.jsonl"));
    claude_chat(&live, "/w/p", "Fix the build", "please fix the build");
    set_mtime(&live, NOV_10);
    let archived = home.join(".claude/archived_sessions/-w-p").join(format!("{ID_B}.jsonl"));
    claude_chat(&archived, "/w/p", "Old work", "something archived");
    let outside = home.join(".claude/projects/-w-other").join(format!("{ID_C}.jsonl"));
    claude_chat(&outside, "/w/other", "Not this project", "fix the build elsewhere");

    let rollout = home.join(format!(".codex/sessions/2026/11/18/rollout-2026-11-18T08-00-00-{ID_D}.jsonl"));
    write(&rollout, &codex_lines(ID_D, "/w/p/sub", json!({})));
    set_mtime(&rollout, NOV_18);
    // A thread ID_D spawned: part of ID_D, never a chat of its own.
    write(
        &home.join(format!(".codex/sessions/2026/11/18/rollout-2026-11-18T08-00-09-{ID_F}.jsonl")),
        &codex_lines(ID_F, "/w/p/sub", json!({"session_id": ID_D, "source": {"subagent": {"thread_spawn": {"parent_thread_id": ID_D}}}})),
    );
    // Codex's archive keeps them compressed.
    let text: Vec<String> = codex_lines(ID_E, "/w/p", json!({})).iter().map(ToString::to_string).collect();
    let packed = ruzstd::encoding::compress_to_vec(
        format!("{}\n", text.join("\n")).as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let zst = home.join(format!(".codex/archived_sessions/rollout-2026-11-18T08-00-00-{ID_E}.jsonl.zst"));
    std::fs::create_dir_all(zst.parent().unwrap()).unwrap();
    std::fs::write(&zst, packed).unwrap();
    write(
        &home.join(format!(".codex/archived_sessions/rollout-2026-11-18T08-00-00-{ID_G}.jsonl")),
        &codex_lines(ID_G, "/w/elsewhere", json!({})),
    );
    Some(home)
}

/// OpenCode's database for the chat tests: a live chat with a tool call,
/// an archived one, a sub-agent's and one outside; `false` without sqlite3.
fn opencode_chats(home: &Path) -> bool {
    let dir = home.join(".local/share/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    let sql = r#"CREATE TABLE session_v2 (id TEXT, parent_id TEXT, title TEXT, time_created INTEGER, time_updated INTEGER, time_archived INTEGER, directory TEXT,
           tokens_input INTEGER, tokens_output INTEGER, tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, model TEXT);
         CREATE TABLE session_message (session_id TEXT, seq INTEGER, type TEXT, time_created INTEGER, data TEXT);
         INSERT INTO session_v2 VALUES ('ses_live', NULL, 'New session - 2026-11-18T00:00:00Z', 1794950000000, 1794955000000, NULL, '/w/p', 50, 6, 1, 4, 2, '{"id":"glm-test"}');
         INSERT INTO session_v2 VALUES ('ses_arch', NULL, 'Archived OpenCode', 1794950000000, 1794951000000, 1794952000000, '/w/p', 0, 0, 0, 0, 0, NULL);
         INSERT INTO session_v2 VALUES ('ses_kid', 'ses_live', 'kid', 1794950000000, 1794956000000, NULL, '/w/p', 0, 0, 0, 0, 0, NULL);
         INSERT INTO session_v2 VALUES ('ses_out', NULL, 'Out', 1794950000000, 1794957000000, NULL, '/w/other', 0, 0, 0, 0, 0, NULL);
         INSERT INTO session_message VALUES ('ses_live', 1, 'user', 1794950000000, '{"text": "build the opencode thing"}');
         INSERT INTO session_message VALUES ('ses_live', 2, 'assistant', 1794950001000, '{"model": {"id": "glm-test"}, "content": [{"type": "text", "text": "ok"}, {"type": "tool", "name": "shell", "state": {"status": "error", "input": {"command": "make"}, "content": "SECRET OUTPUT"}, "time": {"created": 1794950001000, "completed": 1794950001250}}]}');
         INSERT INTO session_message VALUES ('ses_kid', 1, 'user', 1794950002000, '{"text": "sub-agent prompt"}');"#;
    Command::new("sqlite3")
        .arg(dir.join("opencode.db"))
        .arg(sql)
        .status()
        .is_ok_and(|status| status.success())
}

fn listed(home: &Path, filter: ChatFilter) -> Vec<ListedChat> {
    super::list::list_chats(&filter, &scope_of(home, &["/w/p"]), 50, true).unwrap().chats
}

fn keys(chats: &[ListedChat]) -> Vec<String> {
    let mut keys: Vec<String> = chats.iter().map(|c| format!("{}:{}", c.agent.name(), c.id)).collect();
    keys.sort();
    keys
}

#[test]
fn list_chats_filters_by_agent_time_text_and_archive() {
    let Some(home) = chat_home("list") else { return };
    let opencode = opencode_chats(&home);
    let with_oc = |mut want: Vec<String>, id: &str| {
        if opencode {
            want.push(format!("opencode:{id}"));
        }
        want.sort();
        want
    };

    // Active chats of the project: never the one outside, never a spawned thread.
    let active = listed(&home, ChatFilter::default());
    assert_eq!(keys(&active), with_oc(vec![format!("claude:{ID_A}"), format!("codex:{ID_D}")], "ses_live"));
    assert!(active.windows(2).all(|pair| pair[0].updated_at >= pair[1].updated_at));
    let claude = active.iter().find(|c| c.id == ID_A).unwrap();
    assert_eq!(claude.title, "Fix the build");
    assert_eq!(claude.turns, Some(2), "a meta line and a compacted summary are no turns");
    assert_eq!(claude.created_at.as_deref(), Some("2026-11-10T09:00:00.000Z"));
    assert_eq!(claude.updated_at, "2026-11-10T00:00:00.000Z");
    assert_eq!(claude.file, format!("projects/-w-p/{ID_A}.jsonl"));
    assert!(!claude.archived);
    let codex = active.iter().find(|c| c.id == ID_D).unwrap();
    assert_eq!(codex.turns, Some(2), "a prompt logged twice counts once");
    assert_eq!(codex.title, "codex first prompt");
    assert_eq!(codex.cwd.as_deref(), Some("/w/p/sub"));
    if opencode {
        let oc = active.iter().find(|c| c.id == "ses_live").unwrap();
        assert_eq!(oc.turns, Some(1));
        assert_eq!(oc.title, "build the opencode thing");
    }

    // By agent.
    let only_codex = listed(&home, ChatFilter { agent: Some(ChatAgent::Codex), ..Default::default() });
    assert_eq!(keys(&only_codex), vec![format!("codex:{ID_D}")]);

    // Archived: Lanework's Claude archive, Codex's (compressed), OpenCode's own.
    let archived = listed(&home, ChatFilter { archived: true, ..Default::default() });
    assert_eq!(keys(&archived), with_oc(vec![format!("claude:{ID_B}"), format!("codex:{ID_E}")], "ses_arch"));
    assert!(archived.iter().all(|c| c.archived));
    let zst = archived.iter().find(|c| c.id == ID_E).unwrap();
    assert_eq!(zst.turns, Some(2));
    assert!(zst.file.starts_with("archived_sessions/rollout-") && zst.file.ends_with(".jsonl.zst"));

    // By text in the title or the first prompt, case ignored.
    let by_title = listed(&home, ChatFilter { matching: Some("BUILD".into()), ..Default::default() });
    assert_eq!(keys(&by_title), with_oc(vec![format!("claude:{ID_A}")], "ses_live"));
    let by_prompt = listed(&home, ChatFilter { matching: Some("please fix".into()), ..Default::default() });
    assert_eq!(keys(&by_prompt), vec![format!("claude:{ID_A}")]);

    // By when they were last written.
    let since = listed(&home, ChatFilter { since: util::parse_when("2026-11-15", false), ..Default::default() });
    assert_eq!(keys(&since), with_oc(vec![format!("codex:{ID_D}")], "ses_live"));
    let until = listed(&home, ChatFilter { until: util::parse_when("2026-11-10", true), ..Default::default() });
    assert_eq!(keys(&until), vec![format!("claude:{ID_A}")]);

    // A limit cuts the list and says so.
    let cut = super::list::list_chats(&ChatFilter::default(), &scope_of(&home, &["/w/p"]), 1, true).unwrap();
    assert_eq!(cut.chats.len(), 1);
    assert!(cut.truncated);
    // A narrower folder: only what runs in it.
    let sub = super::list::list_chats(&ChatFilter::default(), &scope_of(&home, &["/w/p/sub"]), 50, true).unwrap();
    assert_eq!(keys(&sub.chats), vec![format!("codex:{ID_D}")]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn read_chat_sums_up_turns_tool_calls_and_tokens() {
    let Some(home) = chat_home("read") else { return };
    let opencode = opencode_chats(&home);
    let scope = scope_of(&home, &["/w/p"]);
    let read = |id: &str, limit: usize| super::read::read_chat(id, None, &scope, limit);

    let claude = read(ID_A, 100).unwrap();
    assert_eq!(claude.agent, ChatAgent::Claude);
    assert_eq!(claude.model.as_deref(), Some("claude-test"));
    assert_eq!(claude.turn_count, 2);
    assert_eq!(claude.turns[0].prompt, "please fix the build");
    assert_eq!(claude.turns[0].tool_calls, 2);
    assert_eq!(claude.turns[1].tool_calls, 0);
    assert_eq!(claude.tool_call_count, 2);
    let bash = &claude.tool_calls[0];
    assert_eq!((bash.turn, bash.name.as_str(), bash.input.as_deref()), (1, "Bash", Some("ls -la")));
    assert_eq!(bash.duration_ms, Some(1500));
    assert_eq!(bash.error, Some(false));
    assert_eq!(claude.tool_calls[1].duration_ms, Some(40));
    assert_eq!(claude.tool_calls[1].error, Some(true));
    // One API message over two lines: its usage counts once.
    let tokens = claude.tokens.clone().unwrap();
    assert_eq!((tokens.input, tokens.output, tokens.cache_read, tokens.cache_write, tokens.reasoning), (10, 5, 100, 20, 2));
    // Never a tool's output (D9).
    let text = serde_json::to_string(&claude).unwrap();
    assert!(!text.contains("SECRET OUTPUT"));

    let cut = read(ID_A, 1).unwrap();
    assert_eq!((cut.tool_calls.len(), cut.tool_call_count, cut.truncated), (1, 2, true));

    let codex = read(ID_D, 100).unwrap();
    assert_eq!((codex.agent, codex.turn_count), (ChatAgent::Codex, 2));
    assert_eq!(codex.model.as_deref(), Some("gpt-test"));
    assert_eq!(codex.tool_calls[0].name, "shell");
    assert_eq!(codex.tool_calls[0].input.as_deref(), Some("rg x"));
    assert_eq!(codex.tool_calls[0].duration_ms, Some(2000));
    assert_eq!(codex.tool_calls[0].turn, 1);
    let tokens = codex.tokens.clone().unwrap();
    assert_eq!((tokens.input, tokens.cache_read, tokens.output, tokens.reasoning), (300, 200, 40, 7));
    assert!(!serde_json::to_string(&codex).unwrap().contains("SECRET OUTPUT"));

    let zst = read(ID_E, 100).unwrap();
    assert!(zst.archived);
    assert_eq!(zst.turn_count, 2);

    // Outside the project's folders, or a spawned thread: not a chat here (V5).
    for id in [ID_C, ID_F, ID_G] {
        assert_eq!(read(id, 100).unwrap_err().code, KitErrorCode::NotFound, "{id}");
    }
    assert_eq!(read("../../etc/passwd", 100).unwrap_err().code, KitErrorCode::Invalid);

    if opencode {
        let oc = read("ses_live", 100).unwrap();
        assert_eq!((oc.agent, oc.turn_count, oc.tool_call_count), (ChatAgent::Opencode, 1, 1));
        assert_eq!(oc.model.as_deref(), Some("glm-test"));
        let call = &oc.tool_calls[0];
        assert_eq!((call.turn, call.duration_ms, call.error), (1, Some(250), Some(true)));
        assert_eq!(call.input.as_deref(), Some("make"));
        assert_eq!(oc.tokens.clone().unwrap().input, 50);
        assert!(!serde_json::to_string(&oc).unwrap().contains("SECRET OUTPUT"));
        assert_eq!(read("ses_out", 100).unwrap_err().code, KitErrorCode::NotFound);
        assert_eq!(read("ses_kid", 100).unwrap_err().code, KitErrorCode::NotFound);
    }
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn times_read_back() {
    assert_eq!(util::parse_iso("2026-11-10"), Some(NOV_10));
    assert_eq!(util::parse_iso("2026-11-18T00:00:00Z"), Some(NOV_18));
    assert_eq!(util::parse_iso("2023-11-14T22:13:20.123Z"), Some(1_700_000_000_123));
    assert_eq!(util::parse_iso("2023-11-14T23:13:20.1+01:00"), Some(1_700_000_000_100));
    assert_eq!(util::parse_when("2026-11-10", true), Some(NOV_10 + 86_399_999));
    for bad in ["2026-13-01", "yesterday", "2026-11-10T25:00", "2026-11-10Tx", "7y"] {
        assert_eq!(util::parse_when(bad, false), None, "{bad}");
    }
    let week = util::parse_when("1w", false).unwrap();
    assert!(util::now_ms() - week >= 7 * 86_400_000);
    // Every iso8601 reads back.
    for ms in [0, NOV_10 + 1, 1_709_164_800_000] {
        assert_eq!(util::parse_iso(&util::iso8601(ms)), Some(ms));
    }
}
