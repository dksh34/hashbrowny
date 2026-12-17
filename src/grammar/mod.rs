//! Structured English Grammar & Parser Entrypoints (`src/grammar/mod.rs`)

pub mod ast;
pub mod diagnostics;
pub mod lexer;
pub mod parser;
pub mod registry;

use crate::grammar::ast::Program;
use crate::grammar::diagnostics::parse_script_with_diagnostics;
use crate::grammar::lexer::{tokenize, TokenKind};
use anyhow::{anyhow, Result};

/// Parses a complete `.hsb` script or single/multi-line interactive buffer into an AST [`Program`].
/// Syntax errors include source line snippets, caret (`^^^`) highlighting, and `"Did you mean...?"` hints.
pub fn parse_script(source: &str) -> Result<Program> {
    parse_script_with_diagnostics(source).map_err(|diag| anyhow!("{}", diag.render(source)))
}

/// Inspects a live REPL input buffer to determine if a control-flow / function / trap
/// block is still open (awaiting `end`), or ends with a trailing pipeline `then`.
pub fn needs_continuation(source: &str) -> bool {
    let tokens = match tokenize(source) {
        Ok(t) => t,
        // Unclosed quote on multiline input -> allow continuation if newline wasn't closed
        Err(_) => return false,
    };

    let mut depth: i32 = 0;
    let mut at_stmt_start = true;
    let mut last_sig_word: Option<String> = None;

    for idx in 0..tokens.len() {
        match &tokens[idx].kind {
            TokenKind::Newline => {
                at_stmt_start = true;
            }
            TokenKind::Eof => break,
            TokenKind::Word(w) => {
                let lower = w.to_ascii_lowercase();
                if lexer::is_filler_word(&lower) {
                    continue;
                }
                if at_stmt_start {
                    match lower.as_str() {
                        "if" | "for" | "while" | "repeat" | "try" | "define" | "function"
                        | "listen" | "when" => {
                            depth += 1;
                        }
                        "test" => {
                            if !matches!(tokens.get(idx + 1).map(|t| &t.kind), Some(TokenKind::Word(nw)) if nw.eq_ignore_ascii_case("port")) {
                                depth += 1;
                            }
                        }
                        "on" => {
                            // `on cancel` / `on exit` opens a block; `on error` is inside `try`
                            if let Some(TokenKind::Word(next)) =
                                tokens.get(idx + 1).map(|t| &t.kind)
                            {
                                let nl = next.to_ascii_lowercase();
                                if nl == "cancel" || nl == "exit" || nl == "interrupt" {
                                    depth += 1;
                                }
                            }
                        }
                        "end" => {
                            depth -= 1;
                        }
                        _ => {}
                    }
                    at_stmt_start = false;
                } else if lower == "end" {
                    // Handle single-line `... ; end` or inline `end`
                    let prev_is_end_target = matches!(
                        last_sig_word.as_deref(),
                        Some("end")
                    );
                    if !prev_is_end_target {
                        // check if followed by newline/eof or optional block keyword (`end if`)
                        let next_kind = tokens.get(idx + 1).map(|t| &t.kind);
                        if matches!(
                            next_kind,
                            Some(TokenKind::Newline) | Some(TokenKind::Eof)
                        ) {
                            depth -= 1;
                        }
                    }
                }
                last_sig_word = Some(lower);
            }
            _ => {
                at_stmt_start = false;
                last_sig_word = None;
            }
        }
    }

    if depth > 0 {
        return true;
    }
    matches!(last_sig_word.as_deref(), Some("then"))
}

/// Canonical list of structured English keywords and multi-word idioms for REPL Tab-completion.
pub const ENGLISH_KEYWORDS: &[&str] = &[
    "set",
    "set config key",
    "read config key",
    "delete config key",
    "list config keys",
    "to",
    "append",
    "export",
    "as",
    "as json",
    "as table",
    "from json",
    "show",
    "show open ports",
    "say",
    "print",
    "get processes",
    "where",
    "select",
    "sort by",
    "find text",
    "in",
    "ignoring case",
    "sort lines",
    "in reverse",
    "unique lines",
    "count lines",
    "count words",
    "count bytes",
    "read file",
    "show contents of",
    "first",
    "last",
    "lines of",
    "replace text",
    "with",
    "list files",
    "list scheduled tasks",
    "matching",
    "files matching",
    "output of running",
    "run powershell",
    "change directory to",
    "go to",
    "show current directory",
    "make directory",
    "create file",
    "remove",
    "copy",
    "to clipboard",
    "paste from clipboard",
    "move",
    "compress",
    "extract",
    "fetch json from",
    "download",
    "stop process on port",
    "notify",
    "spotlight search",
    "open app",
    "open url",
    "keep awake for",
    "keep awake while running",
    "query json",
    "set json",
    "get system info",
    "get cpu usage",
    "get memory usage",
    "get disk usage",
    "get drives",
    "link",
    "make",
    "executable",
    "add",
    "to user path",
    "from user path",
    "list path entries",
    "log event",
    "get event logs",
    "save secret",
    "read secret",
    "delete secret",
    "trash",
    "empty trash",
    "preview",
    "run wasm",
    "show details for",
    "compare files",
    "change permissions of",
    "change owner of",
    "find files named",
    "show folder size of",
    "remove duplicate lines",
    "reverse lines",
    "number lines",
    "convert to uppercase",
    "convert to lowercase",
    "split by",
    "taking column",
    "join lines with",
    "check connection to",
    "trace route to",
    "lookup domain",
    "show network interfaces",
    "test port",
    "show current user",
    "show system uptime",
    "show kernel version",
    "set hostname to",
    "how do i",
    "read spreadsheet",
    "save as spreadsheet",
    "read json lines",
    "save as json lines",
    "group by",
    "calculate",
    "create table",
    "insert row",
    "get rows from database",
    "update rows in database",
    "delete rows from database",
    "show repository status",
    "save all changes with message",
    "upload changes",
    "download latest changes",
    "create branch",
    "switch to branch",
    "show commit history",
    "list running containers",
    "list all containers",
    "start container",
    "stop container",
    "show logs for container",
    "list container images",
    "on remote server",
    "on all servers in",
    "watch folder",
    "hash file",
    "hash text",
    "generate secret",
    "ask",
    "ask secret",
    "confirm",
    "choose one from",
    "with spinner",
    "with progress bar",
    "test",
    "assert",
    "schedule",
    "unschedule",
    "wait",
    "seconds",
    "milliseconds",
    "then",
    "saving output to",
    "appending output to",
    "saving errors to",
    "appending errors to",
    "merging errors into output",
    "reading input from",
    "and if that succeeds",
    "or if that fails",
    "in background",
    "jobs",
    "foreground",
    "background",
    "bring job",
    "resume job",
    "kill job",
    "if",
    "else if",
    "else",
    "for each",
    "while",
    "repeat",
    "times",
    "try",
    "on error",
    "define function",
    "call",
    "return",
    "load script",
    "load module",
    "install module",
    "remove module",
    "on cancel or exit do",
    "install package",
    "remove package",
    "search packages for",
    "check status of service",
    "start service",
    "stop service",
    "restart service",
    "please",
    "end",
    "list projects",
    "open project",
    "start project",
    "clean project",
    "count code lines",
    "generate gitignore for",
    "generate readme for",
    "watch and test",
    "serve folder",
    "listen on port",
    "when get",
    "when post",
    "respond with text",
    "respond with json",
    "snapshot folder",
    "restore snapshot",
    "list snapshots",
    "delete snapshot",
    "extract pattern",
    "keep lines matching pattern",
    "replace pattern",
    "run system doctor",
    "repair system setup",
    "fix last error",
    "monitor",
    "benchmark",
    "load test url",
    "encode",
    "decode",
    "generate uuid",
    "show current timestamp",
    "sleep for",
    "convert",
    "show local ip",
    "show public ip",
    "wake device",
    "bookmark folder",
    "jump to",
    "list bookmarks",
    "save note",
    "list notes",
    "search notes for",
    "with docker and launch",
    "run image",
    "containerize project",
    "build image",
    "pull image",
    "push image",
    "restart container",
    "remove container",
    "remove image",
    "prune unused containers and images",
    "execute",
    "inside container",
    "show container stats",
    "start stack",
    "stop stack",
    "restart stack",
    "show stack logs",
    "scale service",
    "generate stack file for",
    "list cluster pods",
    "list cluster services",
    "deploy manifest",
    "scale deployment",
    "show logs for pod",
    "forward port",
    "switch cluster context to",
    "show current cluster context",
    "wait until url",
    "deploy project to server",
    "generate github workflow for",
    "show block devices",
    "show usb devices",
    "show pci devices",
    "show kernel logs",
    "show loaded modules",
    "show battery status",
    "show routing table",
    "show arp table",
    "show active connections",
    "flush dns cache",
    "show wifi password for",
    "create empty file",
    "create temporary file",
    "create temporary folder",
    "resolve full path of",
    "show file type of",
    "show open files",
    "show environment variables",
    "find command",
    "show installed apps",
    "show calendar",
    "show date and time",
    "take screenshot saving to",
    "lock screen",
    "empty recycle bin",
    "generate qr code for",
    "show weather for",
    "convert media",
    "open cheatsheet",
    "open file explorer",
    "open mission control",
];
