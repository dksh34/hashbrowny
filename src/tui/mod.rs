//! Hashbrowny Studio TUI & TTY Execution Bridge (`src/tui/mod.rs`)

pub mod app;
pub mod intellisense;
pub mod monitor;
pub mod palette;

use crate::engine::value::{format_records_table, parse_records_from_json_str};
use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::ast::{CommandKind, Program, Statement};
use crate::grammar::{needs_continuation, parse_script};
use crate::tui::app::{render_studio, StudioApp};
use crate::tui::intellisense::analyze_input;
use crate::tui::palette::PaletteIndex;
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::time::Duration;

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(Self)
    }

    fn suspend() -> Result<()> {
        disable_raw_mode()?;
        execute!(io::stdout(), LeaveAlternateScreen)?;
        Ok(())
    }

    fn resume() -> Result<()> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

/// Launches the VS Code-style Predictive Studio CLI (`hsb --studio` / `Ctrl+P`),
/// sharing live `Engine` state seamlessly with the standard REPL.
pub fn run_studio(engine: &mut Engine, open_palette_on_start: bool) -> Result<i32> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let mut app = StudioApp::new(open_palette_on_start);
    app.last_exit_code = engine.last_exit_code;

    let mut palette_index = PaletteIndex::build(engine);

    loop {
        // Reap any completed background jobs asynchronously
        for note in engine.jobs.poll_and_reap(engine.platform.process_manager()) {
            app.push_output(&note, false);
        }

        let snapshot = analyze_input(&app.input, engine);
        let palette_matches = if app.palette_open {
            palette_index.search(&app.palette_query)
        } else {
            Vec::new()
        };
        if !palette_matches.is_empty() && app.palette_selected >= palette_matches.len() {
            app.palette_selected = palette_matches.len() - 1;
        }
        if !snapshot.dropdown.is_empty() && app.dropdown_selected >= snapshot.dropdown.len() {
            app.dropdown_selected = snapshot.dropdown.len() - 1;
        }

        let cwd_label = engine.cwd.to_string_lossy().into_owned();
        let os_name = engine.platform.name();

        terminal.draw(|f| {
            render_studio(f, &app, &snapshot, &palette_matches, &cwd_label, os_name);
        })?;

        if !event::poll(Duration::from_millis(100))? {
            continue;
        }

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        // Ctrl+P toggles VS Code-style Command Palette
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p') {
            if app.palette_open {
                app.close_palette();
            } else {
                palette_index = PaletteIndex::build(engine);
                app.open_palette();
            }
            continue;
        }

        // Ctrl+Q / Ctrl+D exits Studio cleanly back to REPL or CLI
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('d'))
        {
            return Ok(engine.last_exit_code);
        }

        // Ctrl+C clears current input or closes palette
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if app.palette_open {
                app.close_palette();
            } else {
                app.input.clear();
                app.cursor = 0;
                app.tab_stops.clear();
            }
            continue;
        }

        if app.palette_open {
            match key.code {
                KeyCode::Esc => app.close_palette(),
                KeyCode::Up => {
                    app.palette_selected = app.palette_selected.saturating_sub(1);
                }
                KeyCode::Down => {
                    if app.palette_selected + 1 < palette_matches.len() {
                        app.palette_selected += 1;
                    }
                }
                KeyCode::Enter => {
                    if let Some(entry) = palette_matches.get(app.palette_selected).copied() {
                        app.insert_palette_entry(entry);
                    } else {
                        app.close_palette();
                    }
                }
                KeyCode::Backspace => app.backspace(),
                KeyCode::Char(c) => app.insert_char(c),
                _ => {}
            }
            continue;
        }

        match key.code {
            KeyCode::Esc => {
                app.tab_stops.clear();
            }
            KeyCode::PageUp => {
                app.scroll_from_bottom = app.scroll_from_bottom.saturating_add(5);
            }
            KeyCode::PageDown => {
                app.scroll_from_bottom = app.scroll_from_bottom.saturating_sub(5);
            }
            KeyCode::Up => {
                if !snapshot.dropdown.is_empty() && app.dropdown_selected > 0 {
                    app.dropdown_selected -= 1;
                } else {
                    app.history_up();
                }
            }
            KeyCode::Down => {
                if !snapshot.dropdown.is_empty()
                    && app.dropdown_selected + 1 < snapshot.dropdown.len()
                {
                    app.dropdown_selected += 1;
                } else {
                    app.history_down();
                }
            }
            KeyCode::Left => app.move_left(),
            KeyCode::Right => app.move_right_or_accept_ghost(&snapshot),
            KeyCode::Tab => {
                app.accept_tab(&snapshot);
            }
            KeyCode::BackTab => {
                app.prev_tab_stop();
            }
            KeyCode::Backspace => app.backspace(),
            KeyCode::Enter => {
                let raw = app.input.trim().to_string();
                if raw.is_empty() {
                    continue;
                }
                if key.modifiers.contains(KeyModifiers::SHIFT) || needs_continuation(&app.input) {
                    app.insert_char('\n');
                    continue;
                }

                app.history.push(raw.clone());
                app.history_idx = None;
                app.push_command_echo(&raw);
                app.input.clear();
                app.cursor = 0;
                app.tab_stops.clear();

                if raw.eq_ignore_ascii_case("exit") || raw.eq_ignore_ascii_case("quit") {
                    return Ok(engine.last_exit_code);
                }

                match parse_script(&raw) {
                    Ok(program) => {
                        if program_needs_raw_tty(&program) {
                            TerminalGuard::suspend()?;
                            let exec_res = engine.execute_program(&program);
                            TerminalGuard::resume()?;
                            terminal.clear()?;
                            match exec_res {
                                Ok(code) => app.last_exit_code = code,
                                Err(e) => {
                                    app.push_output(&format!("Error: {}", e), true);
                                    app.last_exit_code = 1;
                                }
                            }
                        } else {
                            let (exit_code, should_exit) =
                                execute_captured_in_studio(engine, &program, &mut app);
                            app.last_exit_code = exit_code;
                            if should_exit {
                                return Ok(exit_code);
                            }
                        }
                        palette_index = PaletteIndex::build(engine);
                    }
                    Err(e) => {
                        app.push_output(&format!("Syntax error: {}", e), true);
                        app.last_exit_code = 2;
                    }
                }
            }
            KeyCode::Char(c) => app.insert_char(c),
            _ => {}
        }
    }
}

fn program_needs_raw_tty(program: &Program) -> bool {
    const INTERACTIVE_TOOLS: &[&str] = &[
        "nvim", "vim", "vi", "nano", "htop", "btop", "top", "less", "more", "man", "tmux",
        "ssh", "python", "python3", "irb", "node", "fg", "foreground",
    ];

    for stmt in &program.statements {
        if let Statement::CommandChain(chain) = stmt {
            for stage in &chain.first.stages {
                match &stage.kind {
                    CommandKind::Foreground { .. } => return true,
                    CommandKind::External { program, .. } => {
                        if let crate::grammar::ast::Expr::BareWord(w)
                        | crate::grammar::ast::Expr::Var(w)
                        | crate::grammar::ast::Expr::RawString(w) = program
                        {
                            let base = std::path::Path::new(w)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or(w)
                                .to_ascii_lowercase();
                            if INTERACTIVE_TOOLS.contains(&base.as_str()) {
                                return true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    false
}

fn execute_captured_in_studio(
    engine: &mut Engine,
    program: &Program,
    app: &mut StudioApp,
) -> (i32, bool) {
    // Check if the user explicitly asked for raw JSON (`as json`)
    let wants_raw_json = program.statements.iter().any(|s| {
        matches!(
            s,
            Statement::CommandChain(c)
                if matches!(c.first.stages.last().map(|st| &st.kind), Some(CommandKind::FormatAsJson))
        )
    });

    // Capture stdout/stderr cleanly on Unix using a pipe; on non-Unix capture single pipelines directly
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::fd::AsRawFd;

        if let Ok((mut reader, writer)) = os_pipe::pipe() {
            let saved_stdout = unsafe { libc::dup(1) };
            let saved_stderr = unsafe { libc::dup(2) };
            if saved_stdout >= 0 && saved_stderr >= 0 {
                let w_fd = writer.as_raw_fd();
                unsafe {
                    libc::dup2(w_fd, 1);
                    libc::dup2(w_fd, 2);
                }
                drop(writer);

                let reader_handle = std::thread::spawn(move || -> String {
                    let mut buf = String::new();
                    let _ = reader.read_to_string(&mut buf);
                    buf
                });

                let res = engine.execute_block(&program.statements);

                unsafe {
                    libc::dup2(saved_stdout, 1);
                    libc::dup2(saved_stderr, 2);
                    libc::close(saved_stdout);
                    libc::close(saved_stderr);
                }

                let captured = reader_handle.join().unwrap_or_default();
                let trimmed = captured.trim();
                if !trimmed.is_empty() {
                    if !wants_raw_json {
                        if let Some(records) = parse_records_from_json_str(trimmed) {
                            app.push_output(&format_records_table(&records), false);
                        } else {
                            app.push_output(trimmed, false);
                        }
                    } else {
                        app.push_output(trimmed, false);
                    }
                }

                return match res {
                    Ok(ControlFlowSignal::Exit(code)) => (code, true),
                    Ok(_) => (engine.last_exit_code, false),
                    Err(e) => {
                        app.push_output(&format!("Error: {}", e), true);
                        (1, false)
                    }
                };
            }
        }
    }

    // Fallback path (non-Unix or pipe failure)
    if program.statements.len() == 1 {
        if let Statement::CommandChain(chain) = &program.statements[0] {
            if chain.rest.is_empty() && !chain.in_background {
                match engine.capture_pipeline_output(&chain.first) {
                    Ok(out) => {
                        let trimmed = out.trim();
                        if !trimmed.is_empty() {
                            if !wants_raw_json {
                                if let Some(records) = parse_records_from_json_str(trimmed) {
                                    app.push_output(&format_records_table(&records), false);
                                } else {
                                    app.push_output(trimmed, false);
                                }
                            } else {
                                app.push_output(trimmed, false);
                            }
                        }
                        return (engine.last_exit_code, false);
                    }
                    Err(e) => {
                        app.push_output(&format!("Error: {}", e), true);
                        return (1, false);
                    }
                }
            }
        }
    }

    match engine.execute_block(&program.statements) {
        Ok(ControlFlowSignal::Exit(code)) => (code, true),
        Ok(_) => (engine.last_exit_code, false),
        Err(e) => {
            app.push_output(&format!("Error: {}", e), true);
            (1, false)
        }
    }
}
