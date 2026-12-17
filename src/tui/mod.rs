//! Hashbrowny Unified Interactive TUI Suite & TTY Execution Bridge (`src/tui/mod.rs`)
//!
//! Hosts:
//! - `[F1]` `hsb cheatsheet` — Interactive Command Atlas
//! - `[F2]` `hsb files` — Interactive File, Code & Project Commander
//! - `[F3]` `hsb hub` (`hsb control`) — System, Container, Network & Task Mission Control
//! - `[F4]` `hsb --studio` (`Ctrl+P`) — Predictive Studio REPL

pub mod app;
pub mod cheatsheet;
pub mod explorer;
pub mod intellisense;
pub mod mission_control;
pub mod monitor;
pub mod palette;
pub mod search_engine;

use crate::engine::value::{format_records_table, parse_records_from_json_str};
use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::ast::{CommandKind, Program, Statement};
use crate::grammar::{needs_continuation, parse_script};
use crate::tui::app::{render_studio_in_area, StudioApp};
use crate::tui::cheatsheet::{CheatsheetAction, CheatsheetApp, CheatsheetFocus};
use crate::tui::explorer::{ExplorerAction, ExplorerApp, ExplorerFocus};
use crate::tui::intellisense::analyze_input;
use crate::tui::mission_control::{HubInputMode, MissionControlApp};
use crate::tui::palette::PaletteIndex;
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use ratatui::{Frame, Terminal};
use std::io;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiMode {
    Cheatsheet,
    Files,
    Hub,
    Studio,
}

impl TuiMode {
    pub fn key_label(self) -> &'static str {
        match self {
            TuiMode::Cheatsheet => "[F1] Cheatsheet",
            TuiMode::Files => "[F2] Files & Projects",
            TuiMode::Hub => "[F3] Mission Control",
            TuiMode::Studio => "[F4] Predictive Studio",
        }
    }

    pub fn all() -> &'static [TuiMode] {
        &[
            TuiMode::Cheatsheet,
            TuiMode::Files,
            TuiMode::Hub,
            TuiMode::Studio,
        ]
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        Ok(Self)
    }

    fn suspend() -> Result<()> {
        disable_raw_mode()?;
        execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen)?;
        Ok(())
    }

    fn resume() -> Result<()> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        Ok(())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

/// Complete stateful container for the 3-in-1 + Studio TUI suite, preserving session state across mode switches.
pub struct TuiSuiteState {
    pub active_mode: TuiMode,
    pub cheatsheet: CheatsheetApp,
    pub explorer: ExplorerApp,
    pub hub: MissionControlApp,
    pub studio: StudioApp,
    pub palette_index: PaletteIndex,
    pub switcher_rects: Vec<(Rect, TuiMode)>,
    pub exit_rect: Rect,
    pub should_exit: bool,
    pub pending_suspend_cmd: Option<String>,
    pub pending_start_project: bool,
}

impl TuiSuiteState {
    pub fn new(engine: &Engine, initial_mode: TuiMode, open_palette_on_start: bool) -> Self {
        let mut studio = StudioApp::new(open_palette_on_start);
        studio.last_exit_code = engine.last_exit_code;
        Self {
            active_mode: initial_mode,
            cheatsheet: CheatsheetApp::new(),
            explorer: ExplorerApp::new(engine.cwd.clone()),
            hub: MissionControlApp::new(engine),
            studio,
            palette_index: PaletteIndex::build(engine),
            switcher_rects: Vec::new(),
            exit_rect: Rect::default(),
            should_exit: false,
            pending_suspend_cmd: None,
            pending_start_project: false,
        }
    }

    pub fn switch_mode(&mut self, mode: TuiMode, engine: &Engine) {
        self.active_mode = mode;
        match mode {
            TuiMode::Cheatsheet => {}
            TuiMode::Files => {
                if self.explorer.cwd != engine.cwd {
                    self.explorer.cwd = engine.cwd.clone();
                    self.explorer.reload_dir();
                }
            }
            TuiMode::Hub => {
                self.hub.refresh_active_tab(engine);
            }
            TuiMode::Studio => {
                self.palette_index = PaletteIndex::build(engine);
                self.studio.last_exit_code = engine.last_exit_code;
            }
        }
    }

    pub fn render(&mut self, frame: &mut Frame, engine: &Engine) {
        let area = frame.area();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(6)])
            .split(area);

        self.render_top_bar(frame, chunks[0]);

        match self.active_mode {
            TuiMode::Cheatsheet => self.cheatsheet.render(frame, chunks[1]),
            TuiMode::Files => self.explorer.render(frame, chunks[1]),
            TuiMode::Hub => self.hub.render(frame, chunks[1]),
            TuiMode::Studio => {
                let snapshot = analyze_input(&self.studio.input, engine);
                let palette_matches = if self.studio.palette_open {
                    self.palette_index.search(&self.studio.palette_query)
                } else {
                    Vec::new()
                };
                let cwd_label = engine.cwd.to_string_lossy().into_owned();
                let os_name = engine.platform.name();
                render_studio_in_area(
                    frame,
                    chunks[1],
                    &self.studio,
                    &snapshot,
                    &palette_matches,
                    &cwd_label,
                    os_name,
                );
            }
        }
    }

    fn render_top_bar(&mut self, frame: &mut Frame, area: Rect) {
        self.switcher_rects.clear();
        self.exit_rect = Rect::default();

        // Background fill
        frame.render_widget(
            Paragraph::new("").style(Style::default().bg(Color::Rgb(20, 24, 34))),
            area,
        );

        let mut x = area.x + 1;
        for &mode in TuiMode::all() {
            let label = format!(" {} ", mode.key_label());
            let w = label.len() as u16;
            if x + w >= area.x + area.width {
                break;
            }
            let r = Rect {
                x,
                y: area.y,
                width: w,
                height: 1,
            };
            self.switcher_rects.push((r, mode));
            let active = mode == self.active_mode;
            let style = if active {
                Style::default()
                    .bg(Color::Yellow)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .bg(Color::Rgb(35, 42, 58))
                    .fg(Color::White)
            };
            frame.render_widget(Paragraph::new(Span::styled(label, style)), r);
            x += w + 1;
        }

        let exit_label = " [Esc/Ctrl+Q] Exit ";
        let ew = exit_label.len() as u16;
        if x + ew <= area.x + area.width {
            let ex = (area.x + area.width).saturating_sub(ew + 1).max(x);
            self.exit_rect = Rect {
                x: ex,
                y: area.y,
                width: ew,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(Span::styled(
                    exit_label,
                    Style::default()
                        .bg(Color::DarkGray)
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                )),
                self.exit_rect,
            );
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, engine: &mut Engine) {
        let col = mouse.column;
        let row = mouse.row;
        let pt_in = |r: Rect| -> bool {
            r.width > 0
                && r.height > 0
                && col >= r.x
                && col < r.x + r.width
                && row >= r.y
                && row < r.y + r.height
        };

        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            for (r, mode) in self.switcher_rects.clone() {
                if pt_in(r) {
                    self.switch_mode(mode, engine);
                    return;
                }
            }
            if pt_in(self.exit_rect) {
                self.should_exit = true;
                return;
            }
        }

        match self.active_mode {
            TuiMode::Cheatsheet => match self.cheatsheet.handle_mouse(mouse, engine) {
                CheatsheetAction::None => {}
                CheatsheetAction::SendToRepl(cmd) => {
                    self.studio.input = cmd;
                    self.studio.cursor = self.studio.input.chars().count();
                    self.switch_mode(TuiMode::Studio, engine);
                }
                CheatsheetAction::NeedTerminalSuspendRun(cmd) => {
                    self.pending_suspend_cmd = Some(cmd);
                }
            },
            TuiMode::Files => {
                if self.explorer.handle_mouse(mouse, engine)
                    == ExplorerAction::SuspendAndRunStartProject
                {
                    self.pending_start_project = true;
                }
            }
            TuiMode::Hub => self.hub.handle_mouse(mouse, engine),
            TuiMode::Studio => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, engine: &mut Engine) {
        // Universal F1-F4 switching
        match key.code {
            KeyCode::F(1) => {
                self.switch_mode(TuiMode::Cheatsheet, engine);
                return;
            }
            KeyCode::F(2) => {
                self.switch_mode(TuiMode::Files, engine);
                return;
            }
            KeyCode::F(3) => {
                self.switch_mode(TuiMode::Hub, engine);
                return;
            }
            KeyCode::F(4) => {
                self.switch_mode(TuiMode::Studio, engine);
                return;
            }
            _ => {}
        }

        // Ctrl+Q / Ctrl+D exits the TUI suite
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('d'))
        {
            self.should_exit = true;
            return;
        }

        // Ctrl+P switches to Studio & toggles Command Palette
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p') {
            if self.active_mode != TuiMode::Studio {
                self.switch_mode(TuiMode::Studio, engine);
                self.studio.open_palette();
            } else if self.studio.palette_open {
                self.studio.close_palette();
            } else {
                self.palette_index = PaletteIndex::build(engine);
                self.studio.open_palette();
            }
            return;
        }

        match self.active_mode {
            TuiMode::Cheatsheet => {
                if key.code == KeyCode::Esc
                    && !self.cheatsheet.show_suggestions
                    && !matches!(self.cheatsheet.focus, CheatsheetFocus::Param(_))
                {
                    self.should_exit = true;
                    return;
                }
                match self.cheatsheet.handle_key(key, engine) {
                    CheatsheetAction::None => {}
                    CheatsheetAction::SendToRepl(cmd) => {
                        self.studio.input = cmd;
                        self.studio.cursor = self.studio.input.chars().count();
                        self.switch_mode(TuiMode::Studio, engine);
                    }
                    CheatsheetAction::NeedTerminalSuspendRun(cmd) => {
                        self.pending_suspend_cmd = Some(cmd);
                    }
                }
            }
            TuiMode::Files => {
                if key.code == KeyCode::Esc && self.explorer.focus == ExplorerFocus::List {
                    self.should_exit = true;
                    return;
                }
                if self.explorer.handle_key(key, engine)
                    == ExplorerAction::SuspendAndRunStartProject
                {
                    self.pending_start_project = true;
                }
            }
            TuiMode::Hub => {
                if key.code == KeyCode::Esc && self.hub.input_mode == HubInputMode::Normal {
                    self.should_exit = true;
                    return;
                }
                self.hub.handle_key(key, engine);
            }
            TuiMode::Studio => {
                if key.code == KeyCode::Esc
                    && !self.studio.palette_open
                    && self.studio.tab_stops.spans.is_empty()
                {
                    self.should_exit = true;
                    return;
                }
                self.handle_studio_key(key, engine);
            }
        }
    }

    fn handle_studio_key(&mut self, key: KeyEvent, engine: &mut Engine) {
        let snapshot = analyze_input(&self.studio.input, engine);
        let palette_matches = if self.studio.palette_open {
            self.palette_index.search(&self.studio.palette_query)
        } else {
            Vec::new()
        };

        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if self.studio.palette_open {
                self.studio.close_palette();
            } else {
                self.studio.input.clear();
                self.studio.cursor = 0;
                self.studio.tab_stops.clear();
            }
            return;
        }

        if self.studio.palette_open {
            match key.code {
                KeyCode::Esc => self.studio.close_palette(),
                KeyCode::Up => {
                    self.studio.palette_selected = self.studio.palette_selected.saturating_sub(1);
                }
                KeyCode::Down => {
                    if self.studio.palette_selected + 1 < palette_matches.len() {
                        self.studio.palette_selected += 1;
                    }
                }
                KeyCode::Enter => {
                    if let Some(entry) = palette_matches.get(self.studio.palette_selected).copied()
                    {
                        self.studio.insert_palette_entry(entry);
                    } else {
                        self.studio.close_palette();
                    }
                }
                KeyCode::Backspace => self.studio.backspace(),
                KeyCode::Char(c) => self.studio.insert_char(c),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Esc => self.studio.tab_stops.clear(),
            KeyCode::PageUp => {
                self.studio.scroll_from_bottom = self.studio.scroll_from_bottom.saturating_add(5);
            }
            KeyCode::PageDown => {
                self.studio.scroll_from_bottom = self.studio.scroll_from_bottom.saturating_sub(5);
            }
            KeyCode::Up => {
                if !snapshot.dropdown.is_empty() && self.studio.dropdown_selected > 0 {
                    self.studio.dropdown_selected -= 1;
                } else {
                    self.studio.history_up();
                }
            }
            KeyCode::Down => {
                if !snapshot.dropdown.is_empty()
                    && self.studio.dropdown_selected + 1 < snapshot.dropdown.len()
                {
                    self.studio.dropdown_selected += 1;
                } else {
                    self.studio.history_down();
                }
            }
            KeyCode::Left => self.studio.move_left(),
            KeyCode::Right => self.studio.move_right_or_accept_ghost(&snapshot),
            KeyCode::Tab => {
                self.studio.accept_tab(&snapshot);
            }
            KeyCode::BackTab => {
                self.studio.prev_tab_stop();
            }
            KeyCode::Backspace => self.studio.backspace(),
            KeyCode::Enter => {
                let raw = self.studio.input.trim().to_string();
                if raw.is_empty() {
                    return;
                }
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || needs_continuation(&self.studio.input)
                {
                    self.studio.insert_char('\n');
                    return;
                }
                self.studio.history.push(raw.clone());
                self.studio.history_idx = None;
                self.studio.push_command_echo(&raw);
                self.studio.input.clear();
                self.studio.cursor = 0;
                self.studio.tab_stops.clear();

                if raw.eq_ignore_ascii_case("exit") || raw.eq_ignore_ascii_case("quit") {
                    self.should_exit = true;
                    return;
                }
                match parse_script(&raw) {
                    Ok(program) => {
                        if program_needs_raw_tty(&program) {
                            self.pending_suspend_cmd = Some(raw);
                        } else {
                            let (exit_code, should_exit, rendered, is_err) =
                                execute_program_captured(engine, &program);
                            self.studio.last_exit_code = exit_code;
                            if !rendered.is_empty() {
                                self.studio.push_output(&rendered, is_err);
                            }
                            if should_exit {
                                self.should_exit = true;
                            }
                            self.palette_index = PaletteIndex::build(engine);
                        }
                    }
                    Err(e) => {
                        self.studio.push_output(&format!("Syntax error: {}", e), true);
                        self.studio.last_exit_code = 2;
                    }
                }
            }
            KeyCode::Char(c) => self.studio.insert_char(c),
            _ => {}
        }
    }
}

pub fn run_cheatsheet(engine: &mut Engine) -> Result<i32> {
    run_tui_suite(engine, TuiMode::Cheatsheet, false)
}

pub fn run_files(engine: &mut Engine) -> Result<i32> {
    run_tui_suite(engine, TuiMode::Files, false)
}

pub fn run_hub(engine: &mut Engine) -> Result<i32> {
    run_tui_suite(engine, TuiMode::Hub, false)
}

/// Launches the VS Code-style Predictive Studio CLI (`hsb --studio` / `Ctrl+P`),
/// sharing live `Engine` state seamlessly with the standard REPL.
pub fn run_studio(engine: &mut Engine, open_palette_on_start: bool) -> Result<i32> {
    run_tui_suite(engine, TuiMode::Studio, open_palette_on_start)
}

pub fn run_tui_suite(
    engine: &mut Engine,
    initial_mode: TuiMode,
    open_palette_on_start: bool,
) -> Result<i32> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut suite = TuiSuiteState::new(engine, initial_mode, open_palette_on_start);

    loop {
        for note in engine.jobs.poll_and_reap(engine.platform.process_manager()) {
            suite.studio.push_output(&note, false);
        }

        terminal.draw(|f| suite.render(f, engine))?;

        if let Some(cmd) = suite.pending_suspend_cmd.take() {
            if let Ok(program) = parse_script(&cmd) {
                TerminalGuard::suspend()?;
                let exec_res = engine.execute_program(&program);
                TerminalGuard::resume()?;
                terminal.clear()?;
                match exec_res {
                    Ok(code) => suite.studio.last_exit_code = code,
                    Err(e) => {
                        suite.studio.push_output(&format!("Error: {}", e), true);
                        suite.studio.last_exit_code = 1;
                    }
                }
                suite.palette_index = PaletteIndex::build(engine);
            }
            continue;
        }

        if suite.pending_start_project {
            suite.pending_start_project = false;
            TerminalGuard::suspend()?;
            let mut out = io::stdout();
            let res = crate::builders::project::start_project(engine, Some(5000), &mut out);
            TerminalGuard::resume()?;
            terminal.clear()?;
            suite.explorer.status_message = match res {
                Ok(code) => format!("Project process exited ({})", code),
                Err(e) => format!("Start project error: {}", e),
            };
            suite.explorer.reload_dir();
            continue;
        }

        if suite.should_exit {
            return Ok(engine.last_exit_code);
        }

        if !event::poll(Duration::from_millis(100))? {
            continue;
        }

        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                suite.handle_key(key, engine);
            }
            Event::Mouse(mouse) => {
                suite.handle_mouse(mouse, engine);
            }
            _ => {}
        }

        if suite.should_exit {
            return Ok(engine.last_exit_code);
        }
    }
}

pub(crate) fn program_needs_raw_tty(program: &Program) -> bool {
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

/// Executes a parsed `Program` cleanly while capturing stdout/stderr into formatted output text.
pub(crate) fn execute_program_captured(
    engine: &mut Engine,
    program: &Program,
) -> (i32, bool, String, bool) {
    let wants_raw_json = program.statements.iter().any(|s| {
        matches!(
            s,
            Statement::CommandChain(c)
                if matches!(c.first.stages.last().map(|st| &st.kind), Some(CommandKind::FormatAsJson))
        )
    });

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
                let formatted = if trimmed.is_empty() {
                    String::new()
                } else if !wants_raw_json {
                    if let Some(records) = parse_records_from_json_str(trimmed) {
                        format_records_table(&records)
                    } else {
                        trimmed.to_string()
                    }
                } else {
                    trimmed.to_string()
                };

                return match res {
                    Ok(ControlFlowSignal::Exit(code)) => (code, true, formatted, false),
                    Ok(_) => (engine.last_exit_code, false, formatted, false),
                    Err(e) => {
                        let msg = if formatted.is_empty() {
                            format!("Error: {}", e)
                        } else {
                            format!("{}\nError: {}", formatted, e)
                        };
                        (1, false, msg, true)
                    }
                };
            }
        }
    }

    if program.statements.len() == 1 {
        if let Statement::CommandChain(chain) = &program.statements[0] {
            if chain.rest.is_empty() && !chain.in_background {
                match engine.capture_pipeline_output(&chain.first) {
                    Ok(out) => {
                        let trimmed = out.trim();
                        let formatted = if trimmed.is_empty() {
                            String::new()
                        } else if !wants_raw_json {
                            if let Some(records) = parse_records_from_json_str(trimmed) {
                                format_records_table(&records)
                            } else {
                                trimmed.to_string()
                            }
                        } else {
                            trimmed.to_string()
                        };
                        return (engine.last_exit_code, false, formatted, false);
                    }
                    Err(e) => return (1, false, format!("Error: {}", e), true),
                }
            }
        }
    }

    match engine.execute_block(&program.statements) {
        Ok(ControlFlowSignal::Exit(code)) => (code, true, String::new(), false),
        Ok(_) => (engine.last_exit_code, false, String::new(), false),
        Err(e) => (1, false, format!("Error: {}", e), true),
    }
}
