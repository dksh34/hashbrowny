//! Live Ghost-Text IntelliSense, Parameter Completion, & Syntax Highlighting (`src/tui/intellisense.rs`)

use crate::builders::registry_store::list_config_keys;
use crate::engine::value::parse_byte_size;
use crate::engine::Engine;
use crate::grammar::registry::{global_registry, predict_next_tokens, CommandSpec, ParamType};
use crate::grammar::{needs_continuation, parse_script};
use crate::pkg::list_installed_modules;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxStatus {
    Empty,
    Valid,
    IncompleteBlock,
    SyntaxError(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    FilePath,
    DirPath,
    ConfigKey,
    ModuleName,
    Variable,
    Function,
}

impl CompletionKind {
    pub fn label(&self) -> &'static str {
        match self {
            CompletionKind::Keyword => "kw",
            CompletionKind::FilePath => "file",
            CompletionKind::DirPath => "dir",
            CompletionKind::ConfigKey => "cfg",
            CompletionKind::ModuleName => "mod",
            CompletionKind::Variable => "var",
            CompletionKind::Function => "fn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub detail: String,
    pub kind: CompletionKind,
}

#[derive(Debug, Clone)]
pub struct IntelliSenseSnapshot {
    pub ghost_text: Option<String>,
    pub dropdown: Vec<CompletionItem>,
    pub active_command: Option<&'static CommandSpec>,
    pub cross_os_hint: String,
    pub syntax_status: SyntaxStatus,
}

pub fn analyze_input(input: &str, engine: &Engine) -> IntelliSenseSnapshot {
    let syntax_status = evaluate_syntax(input);
    let active_stage = input.rsplit(" then ").next().unwrap_or(input);
    let trimmed_stage = active_stage.trim_start();
    let lower_stage = trimmed_stage.to_ascii_lowercase();

    // Match longest active CommandSpec from registry
    let mut active_command: Option<&'static CommandSpec> = None;
    for spec in global_registry() {
        if lower_stage == spec.verb || lower_stage.starts_with(&format!("{} ", spec.verb)) {
            if active_command.is_none_or(|b| spec.verb.len() > b.verb.len()) {
                active_command = Some(spec);
            }
        }
    }

    let predictions = predict_next_tokens(input);
    let mut dropdown: Vec<CompletionItem> = Vec::new();
    let mut ghost_text: Option<String> = None;

    // Detect if cursor is inside `{var` interpolation
    if let Some(var_prefix) = open_interpolation_prefix(active_stage) {
        let vp_lower = var_prefix.to_ascii_lowercase();
        for name in engine.variable_names() {
            if vp_lower.is_empty() || name.to_ascii_lowercase().starts_with(&vp_lower) {
                if ghost_text.is_none() && !vp_lower.is_empty() && name.len() > var_prefix.len() {
                    ghost_text = Some(format!("{}}}", &name[var_prefix.len()..]));
                }
                dropdown.push(CompletionItem {
                    label: name.clone(),
                    insert_text: format!("{}}}", &name[var_prefix.len().min(name.len())..]),
                    detail: "variable".to_string(),
                    kind: CompletionKind::Variable,
                });
            }
        }
        return IntelliSenseSnapshot {
            ghost_text,
            dropdown,
            active_command,
            cross_os_hint: build_cross_os_hint(active_command, engine.platform.name()),
            syntax_status,
        };
    }

    // Current partial token at end of stage (strip leading quote when completing paths/keys/modules)
    let trailing_space = active_stage.ends_with(' ');
    let current_raw_tok = if trailing_space {
        ""
    } else {
        active_stage
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("")
    };
    let in_quotes = current_raw_tok.starts_with('"') || current_raw_tok.starts_with('\'');
    let current_clean_tok = current_raw_tok.trim_matches(|c| c == '"' || c == '\'');

    // Case A: Still typing or starting a command verb (no active_command yet)
    if active_command.is_none() {
        if !trimmed_stage.is_empty() {
            for pred in &predictions {
                if let Some(suffix) = suffix_ci(&pred.token, trimmed_stage) {
                    if ghost_text.is_none() && !suffix.is_empty() {
                        ghost_text = Some(suffix.to_string());
                    }
                    dropdown.push(CompletionItem {
                        label: pred.token.clone(),
                        insert_text: suffix.to_string(),
                        detail: pred.hint.clone(),
                        kind: CompletionKind::Keyword,
                    });
                }
            }
            // Also offer user-defined functions
            for (fn_name, params) in engine.function_signatures() {
                if fn_name.to_ascii_lowercase().starts_with(&lower_stage) {
                    let full = if params.is_empty() {
                        fn_name.clone()
                    } else {
                        format!("{} ", fn_name)
                    };
                    if let Some(suffix) = suffix_ci(&full, trimmed_stage) {
                        if ghost_text.is_none() && !suffix.is_empty() {
                            ghost_text = Some(suffix.to_string());
                        }
                        dropdown.push(CompletionItem {
                            label: fn_name,
                            insert_text: suffix.to_string(),
                            detail: format!("user fn ({})", params.join(", ")),
                            kind: CompletionKind::Function,
                        });
                    }
                }
            }
        }
    } else if let Some(spec) = active_command {
        // Case B: Inside an active command — combine parameter-aware completions + next-token predictions
        let after_verb = trimmed_stage[spec.verb.len()..].trim_start();
        let expected_param = infer_expected_param(spec, after_verb);

        match expected_param {
            Some(ParamType::FilePath) | Some(ParamType::ArchivePath) => {
                collect_fs_completions(&engine.cwd, current_clean_tok, in_quotes, false, &mut dropdown);
            }
            Some(ParamType::DirPath) => {
                collect_fs_completions(&engine.cwd, current_clean_tok, in_quotes, true, &mut dropdown);
            }
            Some(ParamType::ConfigKey) => {
                if let Ok(records) = list_config_keys(None) {
                    let q_lower = current_clean_tok.to_ascii_lowercase();
                    for rec in records {
                        if let Some(k_val) = rec.get("key") {
                            let k = k_val.to_string();
                            if q_lower.is_empty() || k.to_ascii_lowercase().starts_with(&q_lower) {
                                let suffix = if in_quotes {
                                    format!("{}\"", &k[current_clean_tok.len().min(k.len())..])
                                } else {
                                    format!("\"{}\"", k)
                                };
                                dropdown.push(CompletionItem {
                                    label: k,
                                    insert_text: suffix,
                                    detail: rec
                                        .get("value")
                                        .map(|v| format!("= {}", v))
                                        .unwrap_or_default(),
                                    kind: CompletionKind::ConfigKey,
                                });
                            }
                        }
                    }
                }
            }
            Some(ParamType::ModuleName) => {
                let q_lower = current_clean_tok.to_ascii_lowercase();
                for m in list_installed_modules(&engine.cwd) {
                    if q_lower.is_empty() || m.to_ascii_lowercase().starts_with(&q_lower) {
                        let suffix = if in_quotes {
                            format!("{}\"", &m[current_clean_tok.len().min(m.len())..])
                        } else {
                            format!("\"{}\"", m)
                        };
                        dropdown.push(CompletionItem {
                            label: m,
                            insert_text: suffix,
                            detail: "installed module".to_string(),
                            kind: CompletionKind::ModuleName,
                        });
                    }
                }
            }
            Some(ParamType::VarName) | Some(ParamType::Expression) => {
                let q_lower = current_clean_tok.to_ascii_lowercase();
                for v in engine.variable_names() {
                    if q_lower.is_empty() || v.to_ascii_lowercase().starts_with(&q_lower) {
                        let rem = &v[current_clean_tok.len().min(v.len())..];
                        dropdown.push(CompletionItem {
                            label: v,
                            insert_text: rem.to_string(),
                            detail: "in scope".to_string(),
                            kind: CompletionKind::Variable,
                        });
                    }
                }
            }
            _ => {}
        }

        // Add next-token keyword predictions
        for pred in &predictions {
            if trailing_space || pred.token.to_ascii_lowercase().starts_with(&current_clean_tok.to_ascii_lowercase()) {
                let insert = if trailing_space {
                    pred.token.clone()
                } else {
                    pred.token[current_clean_tok.len().min(pred.token.len())..].to_string()
                };
                if !dropdown.iter().any(|d| d.label == pred.token) {
                    dropdown.push(CompletionItem {
                        label: pred.token.clone(),
                        insert_text: insert,
                        detail: pred.hint.clone(),
                        kind: CompletionKind::Keyword,
                    });
                }
            }
        }

        // Derive inline ghost text from top dropdown candidate
        if let Some(first) = dropdown.first() {
            if !first.insert_text.is_empty() && (trailing_space || !current_clean_tok.is_empty()) {
                ghost_text = Some(first.insert_text.clone());
            }
        }
    }

    dropdown.truncate(10);

    IntelliSenseSnapshot {
        ghost_text,
        dropdown,
        active_command,
        cross_os_hint: build_cross_os_hint(active_command, engine.platform.name()),
        syntax_status,
    }
}

fn evaluate_syntax(input: &str) -> SyntaxStatus {
    if input.trim().is_empty() {
        return SyntaxStatus::Empty;
    }
    if needs_continuation(input) {
        return SyntaxStatus::IncompleteBlock;
    }
    match parse_script(input) {
        Ok(_) => SyntaxStatus::Valid,
        Err(e) => SyntaxStatus::SyntaxError(e.to_string()),
    }
}

fn open_interpolation_prefix(stage: &str) -> Option<&str> {
    let last_open = stage.rfind('{')?;
    let after = &stage[last_open + 1..];
    if after.contains('}') || after.contains(',') || after.contains("..") {
        None
    } else {
        Some(after)
    }
}

fn suffix_ci<'a>(candidate: &'a str, typed: &str) -> Option<&'a str> {
    if candidate.len() < typed.len() {
        return None;
    }
    let prefix = &candidate[..typed.len()];
    if prefix.eq_ignore_ascii_case(typed) {
        Some(&candidate[typed.len()..])
    } else {
        None
    }
}

fn infer_expected_param(spec: &CommandSpec, after_verb: &str) -> Option<ParamType> {
    if spec.params.is_empty() {
        return None;
    }
    let lower = after_verb.to_ascii_lowercase();
    for param in spec.params.iter().rev() {
        if let Some(kw) = param.keyword_prefix {
            if lower.contains(&format!("{} ", kw)) || lower == kw {
                return Some(param.param_type);
            }
        }
    }
    // Otherwise check if first positional param has not been completed yet
    if after_verb.is_empty() || !after_verb.contains(' ') || after_verb.ends_with('"') {
        return Some(spec.params[0].param_type);
    }
    spec.params.last().map(|p| p.param_type)
}

fn collect_fs_completions(
    cwd: &Path,
    partial: &str,
    in_quotes: bool,
    dirs_only: bool,
    out: &mut Vec<CompletionItem>,
) {
    let (dir_prefix, file_prefix) = match partial.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, partial),
    };
    let search_dir = match dir_prefix {
        Some(d) if Path::new(d).is_absolute() => Path::new(d).to_path_buf(),
        Some(d) => cwd.join(d),
        None => cwd.to_path_buf(),
    };
    let Ok(entries) = fs::read_dir(&search_dir) else {
        return;
    };
    let fp_lower = file_prefix.to_ascii_lowercase();
    let mut items: Vec<(bool, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.path().is_dir();
            if dirs_only && !is_dir {
                return None;
            }
            if !fp_lower.is_empty() && !name.to_ascii_lowercase().starts_with(&fp_lower) {
                return None;
            }
            if fp_lower.is_empty() && name.starts_with('.') {
                return None;
            }
            Some((is_dir, name))
        })
        .collect();
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    for (is_dir, name) in items {
        let display = if is_dir {
            format!("{}/", name)
        } else {
            name.clone()
        };
        let suffix_part = &display[file_prefix.len().min(display.len())..];
        let insert_text = if in_quotes && !is_dir {
            format!("{}\"", suffix_part)
        } else if !in_quotes && partial.is_empty() {
            format!("\"{}\"", display)
        } else {
            suffix_part.to_string()
        };
        out.push(CompletionItem {
            label: display,
            insert_text,
            detail: if is_dir { "directory" } else { "file" }.to_string(),
            kind: if is_dir {
                CompletionKind::DirPath
            } else {
                CompletionKind::FilePath
            },
        });
    }
}

pub fn build_cross_os_hint(active: Option<&'static CommandSpec>, host_os: &str) -> String {
    let Some(spec) = active else {
        return format!(
            "Host: {} | Ctrl+P Palette | Tab/Right Accept Ghost/Stop | Ctrl+Q Exit Studio",
            host_os
        );
    };

    let mapping = match spec.verb {
        "notify" => Some("Linux notify-send | macOS osascript | Windows Toast"),
        "spotlight search" | "mdfind" => {
            Some("Linux plocate/WalkDir | macOS mdfind | Windows WalkDir")
        }
        "open app" | "open url" | "open" => {
            Some("Linux gtk-launch/xdg-open | macOS open -a | Windows Start-Process")
        }
        "keep awake" | "caffeinate" => {
            Some("Linux systemd-inhibit | macOS caffeinate | Windows SetThreadExecutionState")
        }
        "set config key" | "read config key" | "delete config key" | "defaults" => {
            Some("Linux ~/.config/hsb/registry.db | macOS defaults/registry | Windows winreg")
        }
        "schedule" | "list scheduled tasks" | "unschedule" => {
            Some("Linux systemd-user/cron | macOS launchd | Windows schtasks")
        }
        "copy" | "paste from clipboard" | "pbcopy" | "pbpaste" | "clip" => {
            Some("Linux wl-copy/xclip | macOS pbcopy/pbpaste | Windows clip.exe/Get-Clipboard")
        }
        "get processes" => {
            Some("Linux /proc/<pid>/status | macOS ps RSS | Windows ToolHelp32+WorkingSet")
        }
        "show open ports" | "stop process on port" => {
            Some("Linux /proc/net/* | macOS lsof | Windows netstat -ano")
        }
        "install package" => Some("Linux apt/dnf/pacman | macOS brew | Windows winget"),
        "start service" | "stop service" => {
            Some("Linux systemd | macOS launchctl | Windows SCM/sc.exe")
        }
        "run powershell" => Some("Cross-OS pwsh / Windows powershell.exe -> JSON Object Stream"),
        _ => None,
    };

    match mapping {
        Some(m) => format!("Cross-OS Builder [{}]: {}", spec.verb, m),
        None => format!("Syntax: {} — {}", spec.syntax, spec.description),
    }
}

/// Tokenizes and syntax-highlights an input line into styled `ratatui::text::Span`s,
/// preserving exact character fidelity for cursor placement.
pub fn highlight_input_spans(input: &str) -> Vec<Span<'static>> {
    if input.is_empty() {
        return Vec::new();
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        // Comment `# ...`
        if ch == '#' {
            let rest: String = chars[i..].iter().collect();
            spans.push(Span::styled(rest, Style::default().fg(Color::DarkGray)));
            break;
        }

        // Double-quoted string with `{var}` interpolation highlight
        if ch == '"' {
            let mut j = i + 1;
            let mut cur = String::from("\"");
            while j < chars.len() {
                if chars[j] == '\\' && j + 1 < chars.len() {
                    cur.push(chars[j]);
                    cur.push(chars[j + 1]);
                    j += 2;
                    continue;
                }
                if chars[j] == '{' {
                    if !cur.is_empty() {
                        spans.push(Span::styled(
                            std::mem::take(&mut cur),
                            Style::default().fg(Color::Green),
                        ));
                    }
                    let mut k = j;
                    let mut interp = String::new();
                    while k < chars.len() {
                        interp.push(chars[k]);
                        if chars[k] == '}' {
                            k += 1;
                            break;
                        }
                        k += 1;
                    }
                    spans.push(Span::styled(
                        interp,
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    ));
                    j = k;
                    continue;
                }
                cur.push(chars[j]);
                if chars[j] == '"' {
                    j += 1;
                    break;
                }
                j += 1;
            }
            if !cur.is_empty() {
                spans.push(Span::styled(cur, Style::default().fg(Color::Green)));
            }
            i = j;
            continue;
        }

        // Single-quoted literal string
        if ch == '\'' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '\'' {
                j += 1;
            }
            if j < chars.len() {
                j += 1;
            }
            let s: String = chars[i..j].iter().collect();
            spans.push(Span::styled(s, Style::default().fg(Color::Green)));
            i = j;
            continue;
        }

        // Whitespace
        if ch.is_whitespace() {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let ws: String = chars[i..j].iter().collect();
            spans.push(Span::raw(ws));
            i = j;
            continue;
        }

        // `<placeholder>` tab-stop token
        if ch == '<' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '>') {
                let end = i + 1 + rel_end + 1;
                let ph: String = chars[i..end].iter().collect();
                spans.push(Span::styled(
                    ph,
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
                i = end;
                continue;
            }
        }

        // Word / number / punctuation run
        let mut j = i + 1;
        while j < chars.len() && !chars[j].is_whitespace() && !matches!(chars[j], '"' | '\'' | '#') {
            j += 1;
        }
        let word: String = chars[i..j].iter().collect();
        let lower = word.to_ascii_lowercase();

        let style = if lower == "then" {
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD)
        } else if matches!(
            lower.as_str(),
            "if" | "else"
                | "for"
                | "each"
                | "while"
                | "repeat"
                | "times"
                | "try"
                | "on"
                | "error"
                | "define"
                | "function"
                | "do"
                | "end"
                | "return"
                | "exit"
                | "break"
                | "continue"
        ) {
            Style::default()
                .fg(Color::LightBlue)
                .add_modifier(Modifier::BOLD)
        } else if matches!(
            lower.as_str(),
            "set"
                | "show"
                | "say"
                | "print"
                | "find"
                | "sort"
                | "unique"
                | "count"
                | "read"
                | "first"
                | "last"
                | "replace"
                | "list"
                | "get"
                | "where"
                | "select"
                | "from"
                | "as"
                | "change"
                | "go"
                | "make"
                | "create"
                | "remove"
                | "delete"
                | "copy"
                | "paste"
                | "move"
                | "schedule"
                | "unschedule"
                | "fetch"
                | "download"
                | "compress"
                | "extract"
                | "notify"
                | "spotlight"
                | "open"
                | "keep"
                | "awake"
                | "install"
                | "load"
                | "export"
                | "run"
                | "call"
                | "jobs"
                | "foreground"
                | "background"
                | "kill"
                | "stop"
                | "start"
                | "restart"
        ) {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if matches!(
            lower.as_str(),
            "to" | "in" | "of" | "with" | "by" | "equals" | "is" | "greater" | "less" | "than"
                | "and" | "or" | "not" | "saving" | "appending" | "merging" | "into" | "output"
                | "errors" | "please" | "the" | "a" | "an"
        ) {
            Style::default().fg(Color::Blue)
        } else if word.parse::<f64>().is_ok() || parse_byte_size(&word).is_some() {
            Style::default().fg(Color::LightYellow)
        } else {
            Style::default().fg(Color::White)
        };

        spans.push(Span::styled(word, style));
        i = j;
    }

    spans
}
