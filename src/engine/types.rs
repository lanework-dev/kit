//! The kit's contract in Rust: its tools, their limits, the answers they
//! give and the error every failure is. Mirrors
//! `packages/protocol/src/tools/kit.ts` (`contract/kit.json`) and
//! `electron/kit/errors.ts`.
//!
//! NOTE: Every path an answer carries is relative to the folder searched,
//! `/`-separated. Ranges are `[start, end)` UTF-16 offsets.

use serde::Serialize;
use serde_json::{json, Value};
use std::fmt;
use std::path::PathBuf;

// ── Tools and limits ────────────────────────────────────────────────────────

/// A kit tool, as the socket, the MCP server and `lwk` name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    FindFiles,
    SearchText,
    SearchStructural,
    ListFiles,
    SearchChats,
    ListChats,
    ReadChat,
    ArchiveChats,
    RestoreChats,
    ReadImage,
}

impl Tool {
    /// Every tool, in the order `tools/list` advertises them.
    pub const ALL: [Tool; 10] = [
        Tool::FindFiles,
        Tool::SearchText,
        Tool::SearchStructural,
        Tool::ListFiles,
        Tool::SearchChats,
        Tool::ListChats,
        Tool::ReadChat,
        Tool::ArchiveChats,
        Tool::RestoreChats,
        Tool::ReadImage,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::FindFiles => "find_files",
            Tool::SearchText => "search_text",
            Tool::SearchStructural => "search_structural",
            Tool::ListFiles => "list_files",
            Tool::SearchChats => "search_chats",
            Tool::ListChats => "list_chats",
            Tool::ReadChat => "read_chat",
            Tool::ArchiveChats => "archive_chats",
            Tool::RestoreChats => "restore_chats",
            Tool::ReadImage => "read_image",
        }
    }

    pub fn parse(name: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|tool| tool.name() == name)
    }

    /// Whether the tool changes anything: archive_chats and restore_chats,
    /// which act only through the Lanework app (`manage.rs`).
    pub fn mutates(self) -> bool {
        matches!(self, Tool::ArchiveChats | Tool::RestoreChats)
    }

    /// Its `limit`: `KIT_TOOL_LIMITS[tool]`.
    pub fn limits(self) -> Limit {
        match self {
            Tool::FindFiles => FIND_FILES_LIMIT,
            Tool::SearchText => SEARCH_TEXT_LIMIT,
            Tool::SearchStructural => SEARCH_STRUCTURAL_LIMIT,
            Tool::ListFiles => LIST_FILES_LIMIT,
            Tool::SearchChats => SEARCH_CHATS_LIMIT,
            Tool::ListChats => LIST_CHATS_LIMIT,
            Tool::ReadChat => READ_CHAT_LIMIT,
            Tool::ArchiveChats | Tool::RestoreChats => MANAGE_CHATS_LIMIT,
            Tool::ReadImage => READ_IMAGE_MAX_EDGE,
        }
    }
}

/// A tool's `limit`: what it is when omitted, and the most it may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub default: usize,
    pub max: usize,
}

pub const FIND_FILES_LIMIT: Limit = Limit { default: 50, max: 200 };
pub const SEARCH_TEXT_LIMIT: Limit = Limit { default: 50, max: 200 };
pub const SEARCH_STRUCTURAL_LIMIT: Limit = Limit { default: 50, max: 200 };
pub const LIST_FILES_LIMIT: Limit = Limit {
    default: 1000,
    max: 50_000,
};
pub const SEARCH_CHATS_LIMIT: Limit = Limit { default: 20, max: 50 };
/// list_chats: chats answered.
pub const LIST_CHATS_LIMIT: Limit = Limit { default: 50, max: 200 };
/// read_chat: tool calls listed (D9: never their output).
pub const READ_CHAT_LIMIT: Limit = Limit { default: 100, max: 200 };
/// archive_chats / restore_chats: chats one call may act on.
pub const MANAGE_CHATS_LIMIT: Limit = Limit { default: 50, max: 100 };
/// read_image: `max_edge`, the longest side of the picture answered, in px.
pub const READ_IMAGE_MAX_EDGE: Limit = Limit { default: 1_024, max: 4_096 };
/// The most `ids` archive_chats and restore_chats take.
pub const CHAT_IDS_MAX: usize = 100;

/// The longest query or pattern taken, in UTF-16 units (JS `length`).
pub const QUERY_MAX: usize = 1_000;
/// The most globs one search takes.
pub const GLOBS_MAX: usize = 50;
/// The longest glob taken, in UTF-16 units.
pub const GLOB_MAX: usize = 500;
/// The longest folder path taken, in UTF-16 units.
pub const FOLDER_MAX: usize = 4_096;
/// `max_lines` (search_text, search_structural): the most matching lines
/// over all files answered.
pub const MAX_LINES: Limit = Limit {
    default: 2_000,
    max: 2_000,
};

/// Languages a structural pattern can be written in (`STRUCTURAL_LANGS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralLang {
    Ts,
    Tsx,
    Js,
    Jsx,
    Json,
    Css,
    Html,
    Python,
    Rust,
    Go,
}

impl StructuralLang {
    pub const ALL: [StructuralLang; 10] = [
        StructuralLang::Ts,
        StructuralLang::Tsx,
        StructuralLang::Js,
        StructuralLang::Jsx,
        StructuralLang::Json,
        StructuralLang::Css,
        StructuralLang::Html,
        StructuralLang::Python,
        StructuralLang::Rust,
        StructuralLang::Go,
    ];

    pub fn name(self) -> &'static str {
        match self {
            StructuralLang::Ts => "ts",
            StructuralLang::Tsx => "tsx",
            StructuralLang::Js => "js",
            StructuralLang::Jsx => "jsx",
            StructuralLang::Json => "json",
            StructuralLang::Css => "css",
            StructuralLang::Html => "html",
            StructuralLang::Python => "python",
            StructuralLang::Rust => "rust",
            StructuralLang::Go => "go",
        }
    }

    pub fn parse(name: &str) -> Option<StructuralLang> {
        StructuralLang::ALL
            .into_iter()
            .find(|lang| lang.name() == name)
    }
}

// ── Inputs the engines take (already checked by the dispatcher) ────────────

/// `find_files`'s input beyond the folder and query, checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindOptions {
    /// The most files answered.
    pub limit: usize,
    /// Rank files with uncommitted changes and recently committed files
    /// higher (the `git` input). Read once the ranking lands in find.rs.
    pub git: bool,
}

/// `search_text`'s input, checked.
// Read once the stub streams land (text.rs, sessions/, mcp/).
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct TextOptions {
    pub query: String,
    /// `query` is a regex (ripgrep's syntax); a literal otherwise.
    pub regex: bool,
    /// Match case; None (omitted) means ignore case.
    pub case_sensitive: Option<bool>,
    /// ripgrep globs; a leading `!` excludes.
    pub globs: Vec<String>,
    /// The most files answered.
    pub max_files: usize,
    /// The most matching lines answered, over all files.
    pub max_lines: usize,
}

/// `search_structural`'s input beyond the folder, checked.
#[derive(Debug, Clone)]
pub struct StructuralOptions {
    pub pattern: String,
    /// The pattern's language; each file's own when None.
    pub lang: Option<StructuralLang>,
    /// ripgrep globs; a leading `!` excludes.
    pub globs: Vec<String>,
    /// The most files answered.
    pub max_files: usize,
    /// The most matching lines answered, over all files.
    pub max_lines: usize,
}

/// Which chats the chat tools may reach, and where the agents keep them.
#[derive(Debug, Clone)]
pub struct ChatScope {
    /// Only chats run in one of these folders or inside one, as given and
    /// as real paths (a transcript keeps the folder as the CLI saw it).
    pub folders: Vec<String>,
    /// The home folder the agents' transcripts are under.
    pub home: PathBuf,
}

/// `list_chats`' filters (and archive_chats' and restore_chats'), checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatFilter {
    /// Only this agent's chats.
    pub agent: Option<ChatAgent>,
    /// Only chats last written at or after this time (ms since 1970).
    pub since: Option<u64>,
    /// Only chats last written at or before this time (ms since 1970).
    pub until: Option<u64>,
    /// A literal, case ignored, found in the title or the first prompt.
    pub matching: Option<String>,
    /// Archived chats instead of active ones.
    pub archived: bool,
}

impl ChatFilter {
    /// Whether any filter but `archived` is set.
    pub fn narrows(&self) -> bool {
        self.agent.is_some() || self.since.is_some() || self.until.is_some() || self.matching.is_some()
    }
}

// ── Answers ─────────────────────────────────────────────────────────────────

/// A tool's answer, and a note for the caller when the tool changed what
/// it was asked (search_structural's pattern fix). The note goes beside the
/// answer: top-level `note` in `--json` and MCP answers, beside `result` in
/// `lwk serve`'s, on stderr for the CLI.
#[derive(Debug, Clone, PartialEq)]
pub struct Answered {
    pub result: Value,
    pub note: Option<String>,
}

/// search_structural's matches, and the note when the pattern was fixed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructuralAnswer {
    pub files: Vec<FileMatch>,
    pub note: Option<String>,
}

/// `[start, end)` UTF-16 offsets.
pub type Range = [usize; 2];

/// A file whose path matches a fuzzy query.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileHit {
    /// Relative to the searched folder, `/`-separated.
    pub path: String,
    /// Higher is a better match. Only comparable within one answer.
    pub score: f64,
    /// The matched characters, offsets into `path`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ranges: Option<Vec<Range>>,
}

/// One matching line.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MatchLine {
    /// 1-based line number.
    pub line: u64,
    /// The line, without its newline; a very long line is cut to a window
    /// around its first match.
    pub text: String,
    /// Each match, offsets into `text`.
    pub ranges: Vec<Range>,
}

/// A file with matches.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileMatch {
    /// Relative to the searched folder, `/`-separated.
    pub path: String,
    pub lines: Vec<MatchLine>,
    /// The search stopped in or right after this file (a match or file
    /// limit, or the timeout): there may be more here or after it.
    pub truncated: bool,
}

/// The agents whose chats the chat tools read.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum ChatAgent {
    Claude,
    Codex,
    Opencode,
}

impl ChatAgent {
    pub const ALL: [ChatAgent; 3] = [ChatAgent::Claude, ChatAgent::Codex, ChatAgent::Opencode];

    pub fn name(self) -> &'static str {
        match self {
            ChatAgent::Claude => "claude",
            ChatAgent::Codex => "codex",
            ChatAgent::Opencode => "opencode",
        }
    }

    pub fn parse(name: &str) -> Option<ChatAgent> {
        ChatAgent::ALL.into_iter().find(|agent| agent.name() == name)
    }
}

/// A chat with matches (`search_chats`).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMatch {
    pub agent: ChatAgent,
    pub id: String,
    /// The chat's title, or its first prompt.
    pub title: String,
    /// When the chat was last written, ISO 8601.
    pub updated_at: String,
    /// The transcript, relative to the agent's own folder.
    pub file: String,
    pub lines: Vec<MatchLine>,
}

/// One chat as `list_chats` answers it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListedChat {
    pub agent: ChatAgent,
    pub id: String,
    /// The chat's title, or its first prompt.
    pub title: String,
    /// When the chat began, ISO 8601; null when the transcript does not say.
    pub created_at: Option<String>,
    /// When the chat was last written, ISO 8601.
    pub updated_at: String,
    /// Prompts the person typed; null when not counted (out of time, or an
    /// older OpenCode database).
    pub turns: Option<u64>,
    pub archived: bool,
    /// The folder the chat ran in.
    pub cwd: Option<String>,
    /// The transcript, relative to the agent's own folder.
    pub file: String,
}

/// `list_chats`' answer.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ChatList {
    /// Newest first.
    pub chats: Vec<ListedChat>,
    /// More chats matched than `limit`.
    pub truncated: bool,
}

/// One prompt of a chat (`read_chat`).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurn {
    /// When it was sent, ISO 8601, when the transcript says.
    pub at: Option<String>,
    /// The prompt, one line, cut short.
    pub prompt: String,
    /// Tool calls made in answer to it.
    pub tool_calls: u64,
}

/// One tool call of a chat (`read_chat`): never its output (D9).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatToolCall {
    /// The turn it answered, 1-based; 0 before the first prompt.
    pub turn: u64,
    pub name: String,
    /// Its input, one line, cut short.
    pub input: Option<String>,
    /// When it was called, ISO 8601.
    pub at: Option<String>,
    /// From the call to its result; null when it has none.
    pub duration_ms: Option<u64>,
    /// Whether it failed, when the agent says.
    pub error: Option<bool>,
}

/// A chat's token use, as its agent reports it.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatTokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
}

/// `read_chat`'s answer: a compact summary, never the outputs (D9).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub agent: ChatAgent,
    pub id: String,
    pub title: String,
    pub cwd: Option<String>,
    /// The model last answering.
    pub model: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: String,
    pub archived: bool,
    pub file: String,
    /// Prompts the person typed, all of them.
    pub turn_count: u64,
    /// The first [`CHAT_TURNS_MAX`] of them.
    pub turns: Vec<ChatTurn>,
    /// Tool calls made, all of them.
    pub tool_call_count: u64,
    /// The first `limit` of them, in order.
    pub tool_calls: Vec<ChatToolCall>,
    pub tokens: Option<ChatTokens>,
    /// `turns` or `toolCalls` was cut.
    pub truncated: bool,
}

/// The most turns `read_chat` lists.
pub const CHAT_TURNS_MAX: usize = 100;

/// `list_files`'s answer.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct FileListing {
    /// Relative to the folder, `/`-separated, sorted.
    pub files: Vec<String>,
    /// More files were there than `limit`, or the listing ran out of time.
    pub truncated: bool,
}

// ── Errors ──────────────────────────────────────────────────────────────────

/// Why a kit call failed (`KitErrorCode`).
///
/// - `invalid`: the params are wrong.
/// - `scope`: the folder is outside the allowed roots.
/// - `not_found`: the folder does not exist.
/// - `unavailable`: a tool this one needs is missing here.
/// - `timeout`: the search ran out of time before any match.
/// - `aborted`: the caller went away.
/// - `cancelled`: the caller cancelled this call (`lwk serve` only).
/// - `busy`: too many calls at once (the socket only).
/// - `disabled`: the Lanework app's switch for this is off (Chat
///   management, for archive_chats and restore_chats).
/// - `internal`: anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KitErrorCode {
    Invalid,
    Scope,
    NotFound,
    Unavailable,
    Timeout,
    Aborted,
    Cancelled,
    Busy,
    Disabled,
    Internal,
}

impl KitErrorCode {
    pub const ALL: [KitErrorCode; 10] = [
        KitErrorCode::Invalid,
        KitErrorCode::Scope,
        KitErrorCode::NotFound,
        KitErrorCode::Unavailable,
        KitErrorCode::Timeout,
        KitErrorCode::Aborted,
        KitErrorCode::Cancelled,
        KitErrorCode::Busy,
        KitErrorCode::Disabled,
        KitErrorCode::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            KitErrorCode::Invalid => "invalid",
            KitErrorCode::Scope => "scope",
            KitErrorCode::NotFound => "not_found",
            KitErrorCode::Unavailable => "unavailable",
            KitErrorCode::Timeout => "timeout",
            KitErrorCode::Aborted => "aborted",
            KitErrorCode::Cancelled => "cancelled",
            KitErrorCode::Busy => "busy",
            KitErrorCode::Disabled => "disabled",
            KitErrorCode::Internal => "internal",
        }
    }

    pub fn parse(code: &str) -> Option<KitErrorCode> {
        KitErrorCode::ALL
            .into_iter()
            .find(|known| known.as_str() == code)
    }
}

/// A failed kit call: a code and a message for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitError {
    pub code: KitErrorCode,
    pub message: String,
}

impl KitError {
    pub fn new(code: KitErrorCode, message: impl Into<String>) -> KitError {
        KitError {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> KitError {
        KitError::new(KitErrorCode::Invalid, message)
    }

    pub fn scope(message: impl Into<String>) -> KitError {
        KitError::new(KitErrorCode::Scope, message)
    }

    pub fn not_found(message: impl Into<String>) -> KitError {
        KitError::new(KitErrorCode::NotFound, message)
    }

    #[allow(dead_code)] // used by text.rs and mcp/ once they land
    pub fn timeout() -> KitError {
        KitError::new(
            KitErrorCode::Timeout,
            "The search took too long. Try a narrower query or folder.",
        )
    }

    pub fn internal(message: impl Into<String>) -> KitError {
        KitError::new(KitErrorCode::Internal, message)
    }

    /// `lwk`'s exit code for this failure: 2, as for any usage, scope or
    /// other error (0 is found, 1 nothing found).
    pub fn exit_code(&self) -> i32 {
        2
    }

    /// The error as the socket and the MCP server send it.
    #[allow(dead_code)] // used by mcp/ once it lands
    pub fn to_json(&self) -> Value {
        json!({ "code": self.code.as_str(), "message": self.message })
    }
}

impl fmt::Display for KitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for KitError {}

impl From<std::io::Error> for KitError {
    fn from(error: std::io::Error) -> KitError {
        KitError::internal(error.to_string())
    }
}
