//! CLI #2 — `hsb files`: Interactive File, Code & Project Commander (`src/tui/explorer.rs`)
//!
//! Full mouse + keyboard dual-pane workspace combining live file browsing,
//! auto-discovered project switching (`discover_projects`), rich `preview_file`,
//! quick project/devops actions, and an inline pure-English command bar.

use crate::builders::archive::compress_path;
use crate::builders::containers_devops::containerize_project;
use crate::builders::project::{discover_projects, start_project, ProjectInfo};
use crate::builders::snapshots::snapshot_folder;
use crate::builders::universal_os::{hash_file_sha256, preview_file, trash_path};
use crate::engine::Engine;
use crate::grammar::parse_script;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerFocus {
    List,
    Filter,
    CommandBar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerAction {
    None,
    SuspendAndRunStartProject,
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
struct ExplorerLayout {
    filter_box: Rect,
    projects_toggle: Rect,
    breadcrumbs: Vec<(Rect, PathBuf)>,
    list_area: Rect,
    entry_rects: Vec<(Rect, usize)>,
    preview_area: Rect,
    btn_start: Rect,
    btn_containerize: Rect,
    btn_snapshot: Rect,
    btn_compress: Rect,
    btn_trash: Rect,
    btn_hash: Rect,
    command_bar: Rect,
}

/// Interactive File, Code & Project Commander state.
pub struct ExplorerApp {
    pub cwd: PathBuf,
    pub show_projects: bool,
    pub filter: String,
    pub focus: ExplorerFocus,
    pub entries: Vec<FileEntry>,
    pub filtered_entries: Vec<usize>,
    pub projects: Vec<ProjectInfo>,
    pub filtered_projects: Vec<usize>,
    pub selected: usize,
    pub list_scroll: usize,
    pub preview_lines: Vec<String>,
    pub preview_scroll: usize,
    pub command_input: String,
    pub status_message: String,
    layout: ExplorerLayout,
}

impl ExplorerApp {
    pub fn new(cwd: PathBuf) -> Self {
        let mut app = Self {
            cwd,
            show_projects: false,
            filter: String::new(),
            focus: ExplorerFocus::List,
            entries: Vec::new(),
            filtered_entries: Vec::new(),
            projects: Vec::new(),
            filtered_projects: Vec::new(),
            selected: 0,
            list_scroll: 0,
            preview_lines: Vec::new(),
            preview_scroll: 0,
            command_input: String::new(),
            status_message: "Click folders/breadcrumbs or press Enter to open • : to run a command • P for Projects".to_string(),
            layout: ExplorerLayout::default(),
        };
        app.reload_dir();
        app
    }

    pub fn reload_dir(&mut self) {
        self.entries.clear();
        if let Some(parent) = self.cwd.parent() {
            self.entries.push(FileEntry {
                name: "..".to_string(),
                path: parent.to_path_buf(),
                is_dir: true,
                is_parent: true,
                size: 0,
            });
        }
        if let Ok(rd) = fs::read_dir(&self.cwd) {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let item = FileEntry {
                    name,
                    path,
                    is_dir,
                    is_parent: false,
                    size,
                };
                if is_dir {
                    dirs.push(item);
                } else {
                    files.push(item);
                }
            }
            dirs.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            files.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            self.entries.extend(dirs);
            self.entries.extend(files);
        }
        self.apply_filter();
    }

    pub fn reload_projects(&mut self) {
        self.projects = discover_projects(None).unwrap_or_default();
        self.apply_filter();
    }

    pub fn toggle_projects(&mut self) {
        self.show_projects = !self.show_projects;
        self.selected = 0;
        self.list_scroll = 0;
        if self.show_projects {
            self.reload_projects();
            self.status_message = format!("Showing {} discovered workspace projects.", self.filtered_projects.len());
        } else {
            self.reload_dir();
            self.status_message = format!("Browsing {}", self.cwd.display());
        }
    }

    pub fn apply_filter(&mut self) {
        let q = self.filter.trim().to_ascii_lowercase();
        if self.show_projects {
            self.filtered_projects = self
                .projects
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    q.is_empty()
                        || p.name.to_ascii_lowercase().contains(&q)
                        || p.stack.to_ascii_lowercase().contains(&q)
                        || p.path.to_string_lossy().to_ascii_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            let len = self.filtered_projects.len();
            if self.selected >= len {
                self.selected = 0;
            }
        } else {
            self.filtered_entries = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| q.is_empty() || e.is_parent || e.name.to_ascii_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            let len = self.filtered_entries.len();
            if self.selected >= len {
                self.selected = 0;
            }
        }
        self.update_preview();
    }

    pub fn active_item_count(&self) -> usize {
        if self.show_projects {
            self.filtered_projects.len()
        } else {
            self.filtered_entries.len()
        }
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        if self.show_projects {
            self.filtered_projects
                .get(self.selected)
                .and_then(|&idx| self.projects.get(idx))
                .map(|p| p.path.clone())
        } else {
            self.filtered_entries
                .get(self.selected)
                .and_then(|&idx| self.entries.get(idx))
                .map(|e| e.path.clone())
        }
    }

    pub fn selected_is_dir(&self) -> bool {
        if self.show_projects {
            true
        } else {
            self.filtered_entries
                .get(self.selected)
                .and_then(|&idx| self.entries.get(idx))
                .is_some_and(|e| e.is_dir)
        }
    }

    pub fn navigate_to(&mut self, dir: PathBuf, engine: &mut Engine) {
        if dir.is_dir() {
            self.cwd = dir.clone();
            engine.cwd = dir;
            self.show_projects = false;
            self.filter.clear();
            self.selected = 0;
            self.list_scroll = 0;
            self.reload_dir();
            self.status_message = format!("Opened {}", self.cwd.display());
        }
    }

    pub fn open_selected(&mut self, engine: &mut Engine) {
        if self.show_projects {
            if let Some(proj) = self
                .filtered_projects
                .get(self.selected)
                .and_then(|&idx| self.projects.get(idx))
                .cloned()
            {
                self.navigate_to(proj.path, engine);
            }
            return;
        }
        let Some(entry) = self
            .filtered_entries
            .get(self.selected)
            .and_then(|&idx| self.entries.get(idx))
            .cloned()
        else {
            return;
        };
        if entry.is_dir {
            self.navigate_to(entry.path, engine);
        } else {
            self.update_preview();
            self.status_message = format!("Previewing {}", entry.path.display());
        }
    }

    pub fn update_preview(&mut self) {
        self.preview_scroll = 0;
        let Some(target) = self.selected_path() else {
            self.preview_lines = vec!["No item selected.".to_string()];
            return;
        };

        if target.is_dir() {
            let preview_candidate = ["README.md", "Cargo.toml", "package.json", "pyproject.toml"]
                .iter()
                .map(|n| target.join(n))
                .find(|p| p.is_file());
            let mut lines = vec![format!("Directory: {}", target.display()), String::new()];
            if let Ok(rd) = fs::read_dir(&target) {
                let mut names: Vec<String> = rd
                    .flatten()
                    .take(25)
                    .map(|e| {
                        let mark = if e.path().is_dir() { "/" } else { "" };
                        format!("  • {}{}", e.file_name().to_string_lossy(), mark)
                    })
                    .collect();
                names.sort();
                lines.extend(names);
            }
            if let Some(readme) = preview_candidate {
                lines.push(String::new());
                lines.push(format!("--- {} ---", readme.file_name().unwrap_or_default().to_string_lossy()));
                if let Ok(p) = preview_file(&readme, false) {
                    lines.extend(
                        strip_ansi_csi(&p)
                            .lines()
                            .take(35)
                            .map(|l| l.replace('\t', "    ")),
                    );
                }
            }
            self.preview_lines = lines;
        } else {
            match preview_file(&target, false) {
                Ok(rendered) => {
                    self.preview_lines = strip_ansi_csi(&rendered)
                        .lines()
                        .map(|l| l.replace('\t', "    "))
                        .collect();
                }
                Err(e) => {
                    self.preview_lines = vec![format!("Unable to preview {}: {}", target.display(), e)];
                }
            }
        }
    }

    pub fn trigger_start_project(&mut self, engine: &mut Engine) -> ExplorerAction {
        let target_dir = if let Some(p) = self.selected_path() {
            if p.is_dir() { p } else { self.cwd.clone() }
        } else {
            self.cwd.clone()
        };
        engine.cwd = target_dir.clone();
        self.cwd = target_dir.clone();

        if std::env::var("HSB_DRY_PROJECT_START").as_deref() == Ok("1") {
            let mut buf = Vec::new();
            match start_project(engine, Some(5000), &mut buf) {
                Ok(_) => {
                    let msg = String::from_utf8_lossy(&buf).trim().to_string();
                    self.status_message = if msg.is_empty() {
                        format!("Project launch ready on port 5000 in {}", self.cwd.display())
                    } else {
                        msg
                    };
                }
                Err(e) => {
                    self.status_message = format!("Start project error: {}", e);
                }
            }
            ExplorerAction::None
        } else {
            ExplorerAction::SuspendAndRunStartProject
        }
    }

    pub fn trigger_containerize(&mut self) {
        let target_dir = match self.selected_path() {
            Some(p) if p.is_dir() => p,
            _ => self.cwd.clone(),
        };
        match containerize_project(&target_dir, Some(5000), None) {
            Ok(msg) => {
                self.status_message = msg;
                self.reload_dir();
            }
            Err(e) => {
                self.status_message = format!("Containerize failed: {}", e);
            }
        }
    }

    pub fn trigger_snapshot(&mut self) {
        let target_dir = match self.selected_path() {
            Some(p) if p.is_dir() => p,
            _ => self.cwd.clone(),
        };
        let base = target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace");
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let snap_name = format!("{}-{}", base, ts);
        match snapshot_folder(&target_dir, &snap_name) {
            Ok(manifest) => {
                self.status_message = format!(
                    "Snapshot '{}' created ({} files, {} bytes)",
                    manifest.name,
                    manifest.files.len(),
                    manifest.total_bytes
                );
            }
            Err(e) => {
                self.status_message = format!("Snapshot failed: {}", e);
            }
        }
    }

    pub fn trigger_compress(&mut self) {
        let Some(target) = self.selected_path() else {
            return;
        };
        let name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        let dest = self.cwd.join(format!("{}.tar.gz", name));
        match compress_path(&target, &dest) {
            Ok(()) => {
                self.status_message = format!("Compressed to {}", dest.display());
                self.reload_dir();
            }
            Err(e) => {
                self.status_message = format!("Compress failed: {}", e);
            }
        }
    }

    pub fn trigger_trash(&mut self) {
        let Some(target) = self.selected_path() else {
            return;
        };
        if !self.show_projects
            && self
                .filtered_entries
                .get(self.selected)
                .and_then(|&idx| self.entries.get(idx))
                .is_some_and(|e| e.is_parent)
        {
            self.status_message = "Cannot trash '..' parent entry.".to_string();
            return;
        }
        match trash_path(&target) {
            Ok(dest) => {
                self.status_message = format!("Moved to Safe Trash: {}", dest.display());
                self.reload_dir();
            }
            Err(e) => {
                self.status_message = format!("Safe Trash failed: {}", e);
            }
        }
    }

    pub fn trigger_hash(&mut self) {
        let Some(target) = self.selected_path() else {
            return;
        };
        if target.is_dir() {
            self.status_message = format!("Select a file to hash (currently folder: {})", target.display());
            return;
        }
        match hash_file_sha256(&target) {
            Ok(hex) => {
                self.status_message = format!("SHA-256 ({}): {}", target.file_name().unwrap_or_default().to_string_lossy(), hex);
                self.preview_lines.insert(0, format!("SHA-256: {}", hex));
            }
            Err(e) => {
                self.status_message = format!("Hash failed: {}", e);
            }
        }
    }

    pub fn run_inline_command(&mut self, engine: &mut Engine) {
        let cmd = self.command_input.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        engine.cwd = self.cwd.clone();
        match parse_script(&cmd) {
            Ok(program) => {
                let (code, _exit, text, is_err) =
                    crate::tui::execute_program_captured(engine, &program);
                self.cwd = engine.cwd.clone();
                if !text.trim().is_empty() {
                    self.preview_lines = text.lines().map(ToString::to_string).collect();
                    self.preview_scroll = 0;
                }
                self.status_message = if is_err {
                    format!("Command exited {}: {}", code, text.lines().next().unwrap_or(""))
                } else {
                    format!("✓ `{}` (exit {})", cmd, code)
                };
                self.command_input.clear();
                self.reload_dir();
            }
            Err(e) => {
                self.status_message = format!("Syntax error: {}", e);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, engine: &mut Engine) -> ExplorerAction {
        if key.code == KeyCode::Char('/') && self.focus == ExplorerFocus::List {
            self.focus = ExplorerFocus::Filter;
            return ExplorerAction::None;
        }
        if key.code == KeyCode::Char(':') && self.focus == ExplorerFocus::List {
            self.focus = ExplorerFocus::CommandBar;
            return ExplorerAction::None;
        }

        match self.focus {
            ExplorerFocus::Filter => match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    self.focus = ExplorerFocus::List;
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.apply_filter();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.filter.push(c);
                    self.apply_filter();
                }
                _ => {}
            },
            ExplorerFocus::CommandBar => match key.code {
                KeyCode::Esc => {
                    self.focus = ExplorerFocus::List;
                }
                KeyCode::Enter => {
                    self.run_inline_command(engine);
                    self.focus = ExplorerFocus::List;
                }
                KeyCode::Backspace => {
                    self.command_input.pop();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.command_input.push(c);
                }
                _ => {}
            },
            ExplorerFocus::List => match key.code {
                KeyCode::Up => {
                    if self.selected > 0 {
                        self.selected -= 1;
                        self.update_preview();
                    }
                }
                KeyCode::Down => {
                    if self.selected + 1 < self.active_item_count() {
                        self.selected += 1;
                        self.update_preview();
                    }
                }
                KeyCode::PageUp => {
                    self.preview_scroll = self.preview_scroll.saturating_sub(8);
                }
                KeyCode::PageDown => {
                    self.preview_scroll = self.preview_scroll.saturating_add(8);
                }
                KeyCode::Enter => self.open_selected(engine),
                KeyCode::Backspace => {
                    if !self.show_projects {
                        if let Some(p) = self.cwd.parent() {
                            self.navigate_to(p.to_path_buf(), engine);
                        }
                    }
                }
                KeyCode::Char('p') | KeyCode::Char('P') => self.toggle_projects(),
                KeyCode::Char('s') => return self.trigger_start_project(engine),
                KeyCode::Char('c') => self.trigger_containerize(),
                KeyCode::Char('n') => self.trigger_snapshot(),
                KeyCode::Char('z') => self.trigger_compress(),
                KeyCode::Char('x') => self.trigger_trash(),
                KeyCode::Char('h') => self.trigger_hash(),
                _ => {}
            },
        }
        ExplorerAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, engine: &mut Engine) -> ExplorerAction {
        let col = mouse.column;
        let row = mouse.row;
        let pt_in = |r: Rect| -> bool {
            r.width > 0 && r.height > 0 && col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
        };

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if pt_in(self.layout.list_area) {
                    if self.selected > 0 {
                        self.selected -= 1;
                        self.update_preview();
                    }
                } else if pt_in(self.layout.preview_area) {
                    self.preview_scroll = self.preview_scroll.saturating_sub(3);
                }
            }
            MouseEventKind::ScrollDown => {
                if pt_in(self.layout.list_area) {
                    if self.selected + 1 < self.active_item_count() {
                        self.selected += 1;
                        self.update_preview();
                    }
                } else if pt_in(self.layout.preview_area) {
                    self.preview_scroll = self.preview_scroll.saturating_add(3);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if pt_in(self.layout.filter_box) {
                    self.focus = ExplorerFocus::Filter;
                    return ExplorerAction::None;
                }
                if pt_in(self.layout.projects_toggle) {
                    self.toggle_projects();
                    return ExplorerAction::None;
                }
                if pt_in(self.layout.command_bar) {
                    self.focus = ExplorerFocus::CommandBar;
                    return ExplorerAction::None;
                }
                for (r, path) in self.layout.breadcrumbs.clone() {
                    if pt_in(r) {
                        self.navigate_to(path, engine);
                        return ExplorerAction::None;
                    }
                }
                for (r, idx) in self.layout.entry_rects.clone() {
                    if pt_in(r) {
                        self.focus = ExplorerFocus::List;
                        let already_selected = self.selected == idx;
                        self.selected = idx;
                        if already_selected && !self.show_projects {
                            self.open_selected(engine);
                        } else if self.show_projects && already_selected {
                            self.open_selected(engine);
                        } else {
                            self.update_preview();
                        }
                        return ExplorerAction::None;
                    }
                }
                if pt_in(self.layout.btn_start) {
                    return self.trigger_start_project(engine);
                }
                if pt_in(self.layout.btn_containerize) {
                    self.trigger_containerize();
                } else if pt_in(self.layout.btn_snapshot) {
                    self.trigger_snapshot();
                } else if pt_in(self.layout.btn_compress) {
                    self.trigger_compress();
                } else if pt_in(self.layout.btn_trash) {
                    self.trigger_trash();
                } else if pt_in(self.layout.btn_hash) {
                    self.trigger_hash();
                }
            }
            _ => {}
        }
        ExplorerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.layout = ExplorerLayout::default();

        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Filter + Projects toggle
                Constraint::Length(1), // Breadcrumb path bar
                Constraint::Min(8),    // Dual pane (Left tree/projects, Right preview)
                Constraint::Length(1), // Action toolbar
                Constraint::Length(3), // Inline pure-English command bar
                Constraint::Length(1), // Status bar
            ])
            .split(area);

        // 1. Search / Filter + [ Projects ] toggle
        let top_split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(20)])
            .split(vertical[0]);
        self.layout.filter_box = top_split[0];
        self.layout.projects_toggle = top_split[1];

        let filter_border = if self.focus == ExplorerFocus::Filter {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let filter_line = if self.filter.is_empty() {
            Line::from(Span::styled(
                "Press / or click to filter files & projects...",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Line::from(vec![
                Span::styled(&self.filter, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
                Span::styled("_", Style::default().fg(Color::Yellow)),
            ])
        };
        frame.render_widget(
            Paragraph::new(filter_line).block(
                Block::default()
                    .title(" Filter Files & Projects ")
                    .borders(Borders::ALL)
                    .border_style(filter_border),
            ),
            top_split[0],
        );

        let proj_style = if self.show_projects {
            Style::default().bg(Color::Green).fg(Color::Black).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        };
        frame.render_widget(
            Paragraph::new(Span::styled("  [ Projects ]  ", proj_style)).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan)),
            ),
            top_split[1],
        );

        // 2. Clickable Breadcrumbs
        self.render_breadcrumbs(frame, vertical[1]);

        // 3. Dual-Pane Workspace
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(vertical[2]);
        self.render_left_pane(frame, panes[0]);
        self.render_right_preview(frame, panes[1]);

        // 4. Interactive Action Toolbar
        self.render_toolbar(frame, vertical[3]);

        // 5. Inline Pure-English Command Bar
        self.layout.command_bar = vertical[4];
        let cmd_border = if self.focus == ExplorerFocus::CommandBar {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let cmd_text = if self.command_input.is_empty() {
            Line::from(Span::styled(
                "Press : or click to run pure-English command in current folder (e.g. count code lines)",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Line::from(vec![
                Span::styled("hsb> ", Style::default().fg(Color::Cyan)),
                Span::styled(&self.command_input, Style::default().fg(Color::White)),
                Span::styled("_", Style::default().fg(Color::Yellow)),
            ])
        };
        frame.render_widget(
            Paragraph::new(cmd_text).block(
                Block::default()
                    .title(" Inline Command ")
                    .borders(Borders::ALL)
                    .border_style(cmd_border),
            ),
            vertical[4],
        );

        // 6. Status Bar
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" {}", self.status_message),
                Style::default().fg(Color::Gray),
            )),
            vertical[5],
        );
    }

    fn render_breadcrumbs(&mut self, frame: &mut Frame, area: Rect) {
        let mut x = area.x + 1;
        let mut spans = vec![Span::styled(" ", Style::default())];
        let ancestors: Vec<&Path> = self.cwd.ancestors().collect();
        for anc in ancestors.into_iter().rev() {
            let label = anc
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| anc.display().to_string());
            let disp = if label == "/" { "/".to_string() } else { format!("{}/", label) };
            let w = disp.len() as u16;
            if x + w < area.x + area.width {
                self.layout.breadcrumbs.push((
                    Rect {
                        x,
                        y: area.y,
                        width: w,
                        height: 1,
                    },
                    anc.to_path_buf(),
                ));
                x += w;
            }
            spans.push(Span::styled(
                disp,
                Style::default().fg(Color::LightCyan).add_modifier(Modifier::UNDERLINED),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_left_pane(&mut self, frame: &mut Frame, area: Rect) {
        self.layout.list_area = area;
        let title = if self.show_projects {
            format!(" Projects ({}) ", self.filtered_projects.len())
        } else {
            format!(" Files ({}) ", self.filtered_entries.len())
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if self.focus == ExplorerFocus::List {
                Color::Yellow
            } else {
                Color::DarkGray
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let total = self.active_item_count();
        let visible = inner.height.max(1) as usize;
        if self.selected < self.list_scroll {
            self.list_scroll = self.selected;
        } else if self.selected >= self.list_scroll + visible {
            self.list_scroll = self.selected + 1 - visible;
        }

        let mut items = Vec::new();
        for (vis_idx, abs_idx) in (0..total).skip(self.list_scroll).take(visible).enumerate() {
            let row_y = inner.y + vis_idx as u16;
            self.layout.entry_rects.push((
                Rect {
                    x: inner.x,
                    y: row_y,
                    width: inner.width,
                    height: 1,
                },
                abs_idx,
            ));
            let selected = abs_idx == self.selected;
            let bg = if selected { Color::Blue } else { Color::Reset };

            if self.show_projects {
                let p = &self.projects[self.filtered_projects[abs_idx]];
                let line = Line::from(vec![
                    Span::styled(if selected { "▸ " } else { "  " }, Style::default().bg(bg)),
                    Span::styled(
                        p.name.clone(),
                        Style::default().fg(Color::Yellow).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(" [{}] — {}", p.stack, p.path.display()),
                        Style::default().fg(Color::Gray).bg(bg),
                    ),
                ]);
                items.push(ListItem::new(line));
            } else {
                let e = &self.entries[self.filtered_entries[abs_idx]];
                let (label, fg) = if e.is_dir {
                    (
                        if e.is_parent { "..".to_string() } else { format!("{}/", e.name) },
                        Color::LightCyan,
                    )
                } else {
                    (e.name.clone(), Color::White)
                };
                let size_str = if e.is_dir {
                    String::new()
                } else {
                    format!(" ({} B)", e.size)
                };
                items.push(ListItem::new(Line::from(vec![
                    Span::styled(if selected { "▸ " } else { "  " }, Style::default().bg(bg)),
                    Span::styled(label, Style::default().fg(fg).bg(bg)),
                    Span::styled(size_str, Style::default().fg(Color::DarkGray).bg(bg)),
                ])));
            }
        }

        let mut state = ListState::default();
        state.select(Some(self.selected.saturating_sub(self.list_scroll)));
        frame.render_stateful_widget(List::new(items), inner, &mut state);
    }

    fn render_right_preview(&mut self, frame: &mut Frame, area: Rect) {
        self.layout.preview_area = area;
        let title = self
            .selected_path()
            .and_then(|p| p.file_name().map(|n| format!(" Preview: {} ", n.to_string_lossy())))
            .unwrap_or_else(|| " Preview ".to_string());
        let lines: Vec<Line> = self
            .preview_lines
            .iter()
            .skip(self.preview_scroll)
            .map(|l| Line::from(l.as_str()))
            .collect();
        frame.render_widget(
            Paragraph::new(lines)
                .block(
                    Block::default()
                        .title(title)
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan)),
                )
                .wrap(Wrap { trim: false }),
            area,
        );
    }

    fn render_toolbar(&mut self, frame: &mut Frame, area: Rect) {
        let buttons = [
            ("[ Start Project :5000 ]", Color::Green),
            ("[ Containerize ]", Color::Cyan),
            ("[ Snapshot ]", Color::Yellow),
            ("[ Compress ]", Color::Blue),
            ("[ Safe Trash ]", Color::Red),
            ("[ Hash SHA-256 ]", Color::Magenta),
        ];
        let mut x = area.x + 1;
        for (i, &(label, color)) in buttons.iter().enumerate() {
            let w = label.len() as u16;
            if x + w > area.x + area.width {
                break;
            }
            let r = Rect {
                x,
                y: area.y,
                width: w,
                height: 1,
            };
            match i {
                0 => self.layout.btn_start = r,
                1 => self.layout.btn_containerize = r,
                2 => self.layout.btn_snapshot = r,
                3 => self.layout.btn_compress = r,
                4 => self.layout.btn_trash = r,
                5 => self.layout.btn_hash = r,
                _ => {}
            }
            frame.render_widget(
                Paragraph::new(Span::styled(
                    label,
                    Style::default().bg(color).fg(Color::Black).add_modifier(Modifier::BOLD),
                )),
                r,
            );
            x += w + 1;
        }
    }
}

/// Strips ANSI CSI escape sequences so raw `preview_file` strings never desync `ratatui` column counts.
fn strip_ansi_csi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for inner in chars.by_ref() {
                    if ('@'..='~').contains(&inner) {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}
