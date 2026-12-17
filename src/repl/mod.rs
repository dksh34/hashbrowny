//! Interactive Structured English Shell REPL (`src/repl/mod.rs`)
//!
//! Launches the `hsb >` interactive shell with:
//! - Raw TTY line editing via `rustyline`
//! - Persistent command history at `~/.hsb_history`
//! - Tab-autocompletion for structured English keywords, live variables/functions, and file paths
//! - Multi-line block continuation (`... >`) for control flow & functions
//! - Ctrl+C interruption without killing the shell, Ctrl+Z job suspension, and full TTY handoff
//!   (`tcsetpgrp`) for interactive tools such as `nvim`, `htop`, and `less`.

use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::registry::all_completion_phrases;
use crate::grammar::{needs_continuation, parse_script, ENGLISH_KEYWORDS};
use anyhow::Result;
use rustyline::completion::{Completer, FilenameCompleter, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{
    Cmd, CompletionType, ConditionalEventHandler, Config, Context, Editor, Event, EventContext,
    EventHandler, Helper, KeyEvent, RepeatCount,
};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

struct CtrlPStudioHandler {
    requested: Arc<AtomicBool>,
}

impl ConditionalEventHandler for CtrlPStudioHandler {
    fn handle(
        &self,
        _evt: &Event,
        _n: RepeatCount,
        _positive: bool,
        _ctx: &EventContext<'_>,
    ) -> Option<Cmd> {
        self.requested.store(true, Ordering::SeqCst);
        Some(Cmd::Interrupt)
    }
}

pub struct HashbrownyHelper {
    file_completer: FilenameCompleter,
    dynamic_symbols: Arc<RwLock<Vec<String>>>,
}

impl HashbrownyHelper {
    pub fn new(dynamic_symbols: Arc<RwLock<Vec<String>>>) -> Self {
        Self {
            file_completer: FilenameCompleter::new(),
            dynamic_symbols,
        }
    }
}

impl Completer for HashbrownyHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let prefix = &line[..pos];

        // Find start of current word token (splitting on whitespace and quotes)
        let word_start = prefix
            .rfind(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '{')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let current_token = &prefix[word_start..];

        let mut candidates: Vec<Pair> = Vec::new();

        // 1. File/directory completion (always active when typing paths, quotes, or non-empty tokens)
        if let Ok((f_start, f_pairs)) = self.file_completer.complete(line, pos, ctx) {
            if current_token.contains('/')
                || current_token.starts_with('.')
                || current_token.starts_with('~')
                || prefix.ends_with('"')
            {
                return Ok((f_start, f_pairs));
            }
            // Merge file completions adjusted to `word_start` when starting at the same offset
            if f_start == word_start {
                candidates.extend(f_pairs);
            }
        }

        // 2. Structured English keyword, registry phrase, & live symbol completion
        let lower_tok = current_token.to_ascii_lowercase();
        if !lower_tok.is_empty() {
            for kw in ENGLISH_KEYWORDS.iter().copied().chain(all_completion_phrases()) {
                if kw.starts_with(&lower_tok) {
                    candidates.push(Pair {
                        display: kw.to_string(),
                        replacement: kw.to_string(),
                    });
                }
            }

            // 3. Defined shell variables & user functions
            if let Ok(syms) = self.dynamic_symbols.read() {
                for sym in syms.iter() {
                    if sym.to_ascii_lowercase().starts_with(&lower_tok) {
                        candidates.push(Pair {
                            display: sym.clone(),
                            replacement: sym.clone(),
                        });
                    }
                }
            }
        } else if prefix.trim().is_empty() {
            // At empty prompt, offer top-level English verbs
            for &kw in &[
                "set",
                "show",
                "find text",
                "list files",
                "read file",
                "change directory to",
                "if",
                "for each",
                "while",
                "repeat",
                "try",
                "define function",
                "jobs",
                "foreground",
                "background",
                "load script",
                "on cancel or exit do",
            ] {
                candidates.push(Pair {
                    display: kw.to_string(),
                    replacement: kw.to_string(),
                });
            }
        }

        // Deduplicate preserving order
        let mut seen = std::collections::HashSet::new();
        candidates.retain(|p| seen.insert(p.replacement.clone()));

        Ok((word_start, candidates))
    }
}

impl Hinter for HashbrownyHelper {
    type Hint = String;
}

impl Highlighter for HashbrownyHelper {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(
        &'s self,
        prompt: &'p str,
        default: bool,
    ) -> Cow<'b, str> {
        if default && prompt == "hsb > " {
            Cow::Borrowed("\x1b[1;33mhsb\x1b[0m \x1b[1;32m>\x1b[0m ")
        } else if default && prompt == "... > " {
            Cow::Borrowed("\x1b[2m... >\x1b[0m ")
        } else {
            Cow::Borrowed(prompt)
        }
    }
}

impl Validator for HashbrownyHelper {}
impl Helper for HashbrownyHelper {}

/// Resolves `~/.hsb_history`.
pub fn history_file_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb_history")
}

/// Runs the interactive `hsb >` REPL loop until `exit` or EOF (`Ctrl+D`).
pub fn run_repl(engine: &mut Engine) -> Result<i32> {
    engine.set_interactive(true)?;
    engine.install_signal_handlers()?;

    let dynamic_symbols = Arc::new(RwLock::new(engine.variable_names()));
    let config = Config::builder()
        .history_ignore_space(true)
        .completion_type(CompletionType::List)
        .auto_add_history(false)
        .build();

    let mut rl: Editor<HashbrownyHelper, DefaultHistory> = Editor::with_config(config)?;
    rl.set_helper(Some(HashbrownyHelper::new(dynamic_symbols.clone())));

    let studio_requested = Arc::new(AtomicBool::new(false));
    rl.bind_sequence(
        Event::from(KeyEvent::ctrl('p')),
        EventHandler::Conditional(Box::new(CtrlPStudioHandler {
            requested: studio_requested.clone(),
        })),
    );
    let fix_requested = Arc::new(AtomicBool::new(false));
    rl.bind_sequence(
        Event::from(KeyEvent::ctrl('f')),
        EventHandler::Conditional(Box::new(CtrlPStudioHandler {
            requested: fix_requested.clone(),
        })),
    );

    let hist_path = history_file_path();
    let _ = rl.load_history(&hist_path);

    println!(
        "\x1b[1;33mHashbrowny (hsb)\x1b[0m v{} — Pure Structured English Shell ({})",
        env!("CARGO_PKG_VERSION"),
        engine.platform.name()
    );
    println!("Type structured English commands (e.g. \x1b[36mset x to 10\x1b[0m, \x1b[36mlist files\x1b[0m), press \x1b[36mCtrl+P\x1b[0m for Studio Palette, or \x1b[36mexit\x1b[0m to quit.");

    let mut buffer = String::new();

    loop {
        // Reap any completed background jobs before printing prompt
        if buffer.is_empty() {
            for note in engine
                .jobs
                .poll_and_reap(engine.platform.process_manager())
            {
                println!("{}", note);
            }
            if let Ok(mut syms) = dynamic_symbols.write() {
                *syms = engine.variable_names();
            }
        }

        let prompt = if buffer.is_empty() {
            "hsb > "
        } else {
            "... > "
        };

        match rl.readline(prompt) {
            Ok(line) => {
                if buffer.is_empty() && line.trim().is_empty() {
                    continue;
                }

                if !buffer.is_empty() {
                    buffer.push('\n');
                }
                buffer.push_str(&line);

                if needs_continuation(&buffer) {
                    continue;
                }

                let full_entry = std::mem::take(&mut buffer);
                let _ = rl.add_history_entry(full_entry.as_str());
                let _ = rl.save_history(&hist_path);

                engine.clear_cancel();

                match parse_script(&full_entry) {
                    Ok(program) => match engine.execute_block(&program.statements) {
                        Ok(ControlFlowSignal::Exit(code)) => {
                            engine.last_exit_code = code;
                            let _ = engine.run_exit_trap();
                            let _ = rl.save_history(&hist_path);
                            return Ok(code);
                        }
                        Ok(_) => {
                            if engine.last_exit_code != 0
                                && !full_entry.trim().eq_ignore_ascii_case("fix last error")
                            {
                                engine.last_failed_command = Some(full_entry.clone());
                                if engine.last_error_message.is_none() {
                                    engine.last_error_message = Some(format!(
                                        "Command exited with code {}",
                                        engine.last_exit_code
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            engine.last_failed_command = Some(full_entry.clone());
                            engine.last_error_message = Some(err.to_string());
                            eprintln!("\x1b[1;31mhsb error:\x1b[0m {}", err);
                            engine.last_exit_code = 1;
                        }
                    },
                    Err(err) => {
                        engine.last_failed_command = Some(full_entry.clone());
                        engine.last_error_message = Some(err.to_string());
                        eprintln!("\x1b[1;31mhsb syntax error:\x1b[0m {}", err);
                        engine.last_exit_code = 2;
                    }
                }
            }

            Err(ReadlineError::Interrupted) => {
                if fix_requested.swap(false, Ordering::SeqCst) {
                    buffer.clear();
                    engine.clear_cancel();
                    let advice = crate::builders::doctor::diagnose_last_error(
                        engine.last_failed_command.as_deref(),
                        engine.last_error_message.as_deref(),
                    );
                    println!("\n\x1b[1;36m{}\x1b[0m", advice);
                    continue;
                }
                if studio_requested.swap(false, Ordering::SeqCst) {
                    buffer.clear();
                    engine.clear_cancel();
                    if let Err(err) = crate::tui::run_studio(engine, true) {
                        eprintln!("\x1b[1;31mhsb studio error:\x1b[0m {}", err);
                    }
                    continue;
                }
                // Ctrl+C at prompt: clear multi-line buffer, fire `on cancel` trap if defined, never kill shell!
                buffer.clear();
                engine.clear_cancel();
                println!("^C");
            }

            Err(ReadlineError::Eof) => {
                // Ctrl+D: exit cleanly if buffer is empty
                if !buffer.is_empty() {
                    buffer.clear();
                    println!();
                    continue;
                }
                println!("exit");
                let _ = engine.run_exit_trap();
                let _ = rl.save_history(&hist_path);
                return Ok(engine.last_exit_code);
            }

            Err(err) => {
                eprintln!("hsb: readline error: {}", err);
                break;
            }
        }
    }

    let _ = engine.run_exit_trap();
    let _ = rl.save_history(&hist_path);
    Ok(engine.last_exit_code)
}
