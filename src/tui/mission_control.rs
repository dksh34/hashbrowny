//! CLI #3 — `hsb hub` (alias `hsb control`): Mission Control TUI (`src/tui/mission_control.rs`)
//!
//! Four mouse-clickable tabs combining live Processes & Ports, Containers & Cluster,
//! SHA-256 Snapshots & Scheduled Tasks, and Vault/Config/Notes browsing & actions.

use crate::builders::{
    containers_devops, devops, k8s_devops, network, power_suite, registry_store, scheduler,
    snapshots, universal_os,
};
use crate::engine::value::StreamRecord;
use crate::engine::Engine;
use crate::grammar::parse_script;
use crate::os::OsSignal;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubTab {
    ProcessesAndPorts = 0,
    ContainersAndCluster = 1,
    SnapshotsAndTasks = 2,
    VaultConfigNotes = 3,
}

impl HubTab {
    pub fn all() -> &'static [HubTab] {
        &[
            HubTab::ProcessesAndPorts,
            HubTab::ContainersAndCluster,
            HubTab::SnapshotsAndTasks,
            HubTab::VaultConfigNotes,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            HubTab::ProcessesAndPorts => "Processes & Ports",
            HubTab::ContainersAndCluster => "Containers & Cluster",
            HubTab::SnapshotsAndTasks => "Snapshots & Tasks",
            HubTab::VaultConfigNotes => "Vault, Config & Notes",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubInputMode {
    Normal,
    Search,
    AddConfig,
    AddNote,
}

#[derive(Debug, Clone)]
pub struct HubRow {
    pub kind: String,
    pub primary: String,
    pub secondary: String,
    pub id: String,
    pub extra: Option<String>,
    pub numeric_id: Option<u32>,
}

#[derive(Debug, Clone, Default)]
struct HubLayout {
    tab_rects: Vec<(Rect, HubTab)>,
    search_box: Rect,
    table_area: Rect,
    row_rects: Vec<(Rect, usize)>,
    action_rects: Vec<(Rect, String)>,
}

/// Interactive System, Container, Network & Task Mission Control state.
pub struct MissionControlApp {
    pub active_tab: HubTab,
    pub input_mode: HubInputMode,
    pub search_query: String,
    pub add_buffer: String,
    pub rows: Vec<HubRow>,
    pub filtered_indices: Vec<usize>,
    pub selected: usize,
    pub scroll_offset: usize,
    pub detail_lines: Vec<String>,
    pub status_message: String,
    layout: HubLayout,
}

impl MissionControlApp {
    pub fn new(engine: &Engine) -> Self {
        let mut app = Self {
            active_tab: HubTab::ProcessesAndPorts,
            input_mode: HubInputMode::Normal,
            search_query: String::new(),
            add_buffer: String::new(),
            rows: Vec::new(),
            filtered_indices: Vec::new(),
            selected: 0,
            scroll_offset: 0,
            detail_lines: vec!["Select a row and click an action button above.".to_string()],
            status_message: "Click tabs or rows • Press / to search • r to refresh".to_string(),
            layout: HubLayout::default(),
        };
        app.refresh_active_tab(engine);
        app
    }

    pub fn switch_tab(&mut self, tab: HubTab, engine: &Engine) {
        self.active_tab = tab;
        self.selected = 0;
        self.scroll_offset = 0;
        self.input_mode = HubInputMode::Normal;
        self.refresh_active_tab(engine);
    }

    pub fn refresh_active_tab(&mut self, engine: &Engine) {
        self.rows.clear();
        match self.active_tab {
            HubTab::ProcessesAndPorts => {
                if let Ok(ports) = network::list_open_ports() {
                    for p in ports {
                        let port = rec_str(&p, "port");
                        let proto = rec_str(&p, "protocol");
                        let proc_name = rec_str(&p, "process");
                        let addr = rec_str(&p, "address");
                        let pid = p.get("pid").and_then(|v| match v {
                            crate::engine::value::Value::Int(n) => Some(*n as u32),
                            _ => None,
                        });
                        if let Ok(port_num) = port.parse::<u16>() {
                            self.rows.push(HubRow {
                                kind: "Port".to_string(),
                                primary: format!(":{} ({})", port, proto),
                                secondary: format!("{} @ {}", proc_name, addr),
                                id: port,
                                extra: Some(proc_name),
                                numeric_id: Some(port_num as u32),
                            });
                            let _ = pid;
                        }
                    }
                }
                if let Ok(procs) = engine.platform.process_manager().list_processes() {
                    for proc in procs.into_iter().take(120) {
                        let mem_mb = proc.memory_bytes as f64 / (1024.0 * 1024.0);
                        self.rows.push(HubRow {
                            kind: "Process".to_string(),
                            primary: format!("{} (PID {})", proc.name, proc.pid),
                            secondary: format!("{} • {:.1} MB", proc.state, mem_mb),
                            id: proc.pid.to_string(),
                            extra: Some(proc.name),
                            numeric_id: Some(proc.pid),
                        });
                    }
                }
            }
            HubTab::ContainersAndCluster => {
                let mut seen_containers = false;
                if let Ok(stats) = containers_devops::show_container_stats() {
                    for c in stats {
                        let name = rec_str(&c, "name");
                        if !name.is_empty() {
                            seen_containers = true;
                            self.rows.push(HubRow {
                                kind: "Container".to_string(),
                                primary: name.clone(),
                                secondary: format!(
                                    "CPU {} | Mem {}",
                                    rec_str(&c, "cpu"),
                                    rec_str(&c, "memory")
                                ),
                                id: name,
                                extra: Some("running".to_string()),
                                numeric_id: None,
                            });
                        }
                    }
                }
                if !seen_containers {
                    if let Ok(containers) = devops::list_containers(true) {
                        for c in containers {
                            let name = rec_str(&c, "name");
                            self.rows.push(HubRow {
                                kind: "Container".to_string(),
                                primary: name.clone(),
                                secondary: format!(
                                    "{} • {}",
                                    rec_str(&c, "image"),
                                    rec_str(&c, "status")
                                ),
                                id: name,
                                extra: Some(rec_str(&c, "status")),
                                numeric_id: None,
                            });
                        }
                    }
                }
                if let Ok(pods) = k8s_devops::list_cluster_pods(None) {
                    for pod in pods {
                        let name = rec_str(&pod, "name");
                        let ns = rec_str(&pod, "namespace");
                        self.rows.push(HubRow {
                            kind: "K8s Pod".to_string(),
                            primary: format!("{}/{}", ns, name),
                            secondary: format!(
                                "status={} restarts={}",
                                rec_str(&pod, "status"),
                                rec_str(&pod, "restarts")
                            ),
                            id: name,
                            extra: Some(ns),
                            numeric_id: None,
                        });
                    }
                }
            }
            HubTab::SnapshotsAndTasks => {
                if let Ok(snaps) = snapshots::list_snapshots() {
                    for s in snaps {
                        let name = rec_str(&s, "name");
                        self.rows.push(HubRow {
                            kind: "Snapshot".to_string(),
                            primary: name.clone(),
                            secondary: format!(
                                "{} files • {} bytes • {}",
                                rec_str(&s, "files"),
                                rec_str(&s, "total_bytes"),
                                rec_str(&s, "created_at")
                            ),
                            id: name,
                            extra: None,
                            numeric_id: None,
                        });
                    }
                }
                if let Ok(tasks) = scheduler::list_scheduled_tasks() {
                    for t in tasks {
                        let name = rec_str(&t, "name");
                        let cmd = rec_str(&t, "command");
                        let sched = rec_str(&t, "schedule");
                        self.rows.push(HubRow {
                            kind: "Task".to_string(),
                            primary: name.clone(),
                            secondary: format!("{} — {}", sched, cmd),
                            id: name,
                            extra: Some(cmd),
                            numeric_id: None,
                        });
                    }
                }
            }
            HubTab::VaultConfigNotes => {
                if let Ok(keys) = registry_store::list_config_keys(None) {
                    for k in keys {
                        let key = rec_str(&k, "key");
                        let val = rec_str(&k, "value");
                        self.rows.push(HubRow {
                            kind: "Config".to_string(),
                            primary: key.clone(),
                            secondary: format!("= {}", val),
                            id: key,
                            extra: Some(val),
                            numeric_id: None,
                        });
                    }
                }
                if let Ok(notes) = power_suite::list_notes(None) {
                    for n in notes {
                        let text = rec_str(&n, "text");
                        let tag = rec_str(&n, "tag");
                        self.rows.push(HubRow {
                            kind: "Note".to_string(),
                            primary: text.clone(),
                            secondary: if tag.is_empty() {
                                rec_str(&n, "created_at")
                            } else {
                                format!("#{} • {}", tag, rec_str(&n, "created_at"))
                            },
                            id: text,
                            extra: Some(tag),
                            numeric_id: None,
                        });
                    }
                }
                if let Ok(secret_keys) = universal_os::list_secret_keys() {
                    for k in secret_keys {
                        self.rows.push(HubRow {
                            kind: "Secret".to_string(),
                            primary: k.clone(),
                            secondary: "[Encrypted AEAD Secret Key]".to_string(),
                            id: k,
                            extra: None,
                            numeric_id: None,
                        });
                    }
                }
            }
        }
        self.apply_filter();
    }

    pub fn apply_filter(&mut self) {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.filtered_indices = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                q.is_empty()
                    || r.kind.to_ascii_lowercase().contains(&q)
                    || r.primary.to_ascii_lowercase().contains(&q)
                    || r.secondary.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        if self.selected >= self.filtered_indices.len() {
            self.selected = 0;
        }
    }

    pub fn selected_row(&self) -> Option<&HubRow> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&idx| self.rows.get(idx))
    }

    pub fn trigger_action(&mut self, action_id: &str, engine: &mut Engine) {
        let selected = self.selected_row().cloned();
        match action_id {
            "Refresh" => {
                self.refresh_active_tab(engine);
                self.status_message = format!("Refreshed {} ({} items)", self.active_tab.label(), self.rows.len());
            }
            "Kill Process" => {
                if let Some(row) = selected.filter(|r| r.kind == "Process") {
                    if let Some(pid) = row.numeric_id {
                        match engine.platform.process_manager().send_signal(
                            pid,
                            false,
                            OsSignal::Terminate,
                        ) {
                            Ok(()) => {
                                self.status_message = format!("Sent SIGTERM to PID {}", pid);
                                self.refresh_active_tab(engine);
                            }
                            Err(e) => {
                                self.status_message = format!("Kill Process error: {}", e);
                            }
                        }
                    }
                } else {
                    self.status_message = "Select a Process row to kill.".to_string();
                }
            }
            "Free Port" => {
                if let Some(row) = selected.filter(|r| r.kind == "Port") {
                    if let Some(port) = row.numeric_id {
                        match network::stop_process_on_port(
                            port as u16,
                            engine.platform.process_manager(),
                        ) {
                            Ok(pids) => {
                                self.status_message =
                                    format!("Freed port {} (stopped PIDs {:?})", port, pids);
                                self.refresh_active_tab(engine);
                            }
                            Err(e) => {
                                self.status_message = format!("Free Port error: {}", e);
                            }
                        }
                    }
                } else {
                    self.status_message = "Select a Port row to free.".to_string();
                }
            }
            "Start" => {
                if let Some(row) = selected.filter(|r| r.kind == "Container") {
                    self.status_message = devops::start_container(&row.id)
                        .unwrap_or_else(|e| format!("Start failed: {}", e));
                    self.refresh_active_tab(engine);
                }
            }
            "Stop" => {
                if let Some(row) = selected.filter(|r| r.kind == "Container") {
                    self.status_message = devops::stop_container(&row.id)
                        .unwrap_or_else(|e| format!("Stop failed: {}", e));
                    self.refresh_active_tab(engine);
                }
            }
            "Restart" => {
                if let Some(row) = selected.filter(|r| r.kind == "Container") {
                    self.status_message = containers_devops::restart_container(&row.id)
                        .unwrap_or_else(|e| format!("Restart failed: {}", e));
                    self.refresh_active_tab(engine);
                }
            }
            "Logs" => {
                if let Some(row) = selected {
                    let res = if row.kind == "K8s Pod" {
                        k8s_devops::pod_logs(&row.id, row.extra.as_deref(), Some(40))
                    } else {
                        devops::container_logs(&row.id)
                    };
                    match res {
                        Ok(logs) => {
                            self.detail_lines = logs.lines().map(ToString::to_string).collect();
                            self.status_message = format!("Loaded logs for {}", row.id);
                        }
                        Err(e) => {
                            self.status_message = format!("Logs failed: {}", e);
                        }
                    }
                }
            }
            "Restore Snapshot" => {
                if let Some(row) = selected.filter(|r| r.kind == "Snapshot") {
                    match snapshots::restore_snapshot(&row.id, &engine.cwd) {
                        Ok(count) => {
                            self.status_message =
                                format!("Restored snapshot '{}' ({} files) to {}", row.id, count, engine.cwd.display());
                        }
                        Err(e) => {
                            self.status_message = format!("Restore failed: {}", e);
                        }
                    }
                } else {
                    self.status_message = "Select a Snapshot row to restore.".to_string();
                }
            }
            "Delete" => {
                if let Some(row) = selected {
                    let res = match row.kind.as_str() {
                        "Snapshot" => snapshots::delete_snapshot(&row.id)
                            .map(|_| format!("Deleted snapshot '{}'", row.id)),
                        "Task" => scheduler::unschedule_task(&row.id)
                            .map(|_| format!("Unscheduled '{}'", row.id)),
                        "Config" => registry_store::delete_config_key(engine.platform.as_ref(), &row.id)
                            .map(|_| format!("Deleted config key '{}'", row.id)),
                        "Secret" => universal_os::delete_secret(&row.id)
                            .map(|_| format!("Deleted secret '{}'", row.id)),
                        _ => Ok("Delete not supported for this row type.".to_string()),
                    };
                    match res {
                        Ok(msg) => {
                            self.status_message = msg;
                            self.refresh_active_tab(engine);
                        }
                        Err(e) => {
                            self.status_message = format!("Delete failed: {}", e);
                        }
                    }
                }
            }
            "Run Now" => {
                if let Some(row) = selected {
                    if row.kind == "Task" {
                        if let Some(cmd) = row.extra {
                            match parse_script(&cmd) {
                                Ok(program) => {
                                    let (code, _, out, _) =
                                        crate::tui::execute_program_captured(engine, &program);
                                    self.detail_lines =
                                        out.lines().map(ToString::to_string).collect();
                                    self.status_message =
                                        format!("Ran task '{}' (exit {})", row.id, code);
                                }
                                Err(e) => {
                                    self.status_message = format!("Task parse error: {}", e);
                                }
                            }
                        }
                    } else if row.kind == "Snapshot" {
                        self.detail_lines = vec![
                            format!("Snapshot: {}", row.id),
                            row.secondary,
                            format!("Target restore directory: {}", engine.cwd.display()),
                        ];
                    }
                }
            }
            "+ Add Config" => {
                self.input_mode = HubInputMode::AddConfig;
                self.add_buffer.clear();
                self.status_message = "Type `key=value` and press Enter to save config key.".to_string();
            }
            "+ Add Note" => {
                self.input_mode = HubInputMode::AddNote;
                self.add_buffer.clear();
                self.status_message = "Type note text and press Enter to save.".to_string();
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, engine: &mut Engine) {
        if key.code == KeyCode::Char('/') && self.input_mode == HubInputMode::Normal {
            self.input_mode = HubInputMode::Search;
            return;
        }

        match self.input_mode {
            HubInputMode::Search => match key.code {
                KeyCode::Esc | KeyCode::Enter => self.input_mode = HubInputMode::Normal,
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.apply_filter();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search_query.push(c);
                    self.apply_filter();
                }
                _ => {}
            },
            HubInputMode::AddConfig | HubInputMode::AddNote => match key.code {
                KeyCode::Esc => {
                    self.input_mode = HubInputMode::Normal;
                    self.add_buffer.clear();
                }
                KeyCode::Enter => {
                    let raw = self.add_buffer.trim().to_string();
                    if self.input_mode == HubInputMode::AddConfig {
                        if let Some((k, v)) = raw.split_once('=') {
                            let val = crate::engine::value::Value::String(v.trim().to_string());
                            match registry_store::set_config_key(
                                engine.platform.as_ref(),
                                k.trim(),
                                val,
                            ) {
                                Ok(()) => {
                                    self.status_message = format!("Saved config '{}'", k.trim());
                                    self.refresh_active_tab(engine);
                                }
                                Err(e) => {
                                    self.status_message = format!("Save config error: {}", e);
                                }
                            }
                        } else {
                            self.status_message = "Use `key=value` format.".to_string();
                        }
                    } else if !raw.is_empty() {
                        match power_suite::save_note(&raw, Some("hub")) {
                            Ok(()) => {
                                self.status_message = format!("Saved note: {}", raw);
                                self.refresh_active_tab(engine);
                            }
                            Err(e) => {
                                self.status_message = format!("Save note error: {}", e);
                            }
                        }
                    }
                    self.add_buffer.clear();
                    self.input_mode = HubInputMode::Normal;
                }
                KeyCode::Backspace => {
                    self.add_buffer.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.add_buffer.push(c);
                }
                _ => {}
            },
            HubInputMode::Normal => match key.code {
                KeyCode::Tab => {
                    let next = match self.active_tab {
                        HubTab::ProcessesAndPorts => HubTab::ContainersAndCluster,
                        HubTab::ContainersAndCluster => HubTab::SnapshotsAndTasks,
                        HubTab::SnapshotsAndTasks => HubTab::VaultConfigNotes,
                        HubTab::VaultConfigNotes => HubTab::ProcessesAndPorts,
                    };
                    self.switch_tab(next, engine);
                }
                KeyCode::Up => {
                    if self.selected > 0 {
                        self.selected -= 1;
                    }
                }
                KeyCode::Down => {
                    if self.selected + 1 < self.filtered_indices.len() {
                        self.selected += 1;
                    }
                }
                KeyCode::Char('r') => {
                    self.refresh_active_tab(engine);
                    self.status_message = "Refreshed.".to_string();
                }
                _ => {}
            },
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, engine: &mut Engine) {
        let col = mouse.column;
        let row = mouse.row;
        let pt_in = |r: Rect| -> bool {
            r.width > 0 && r.height > 0 && col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
        };

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if pt_in(self.layout.table_area) && self.selected > 0 {
                    self.selected -= 1;
                }
            }
            MouseEventKind::ScrollDown => {
                if pt_in(self.layout.table_area) && self.selected + 1 < self.filtered_indices.len() {
                    self.selected += 1;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                for (r, tab) in self.layout.tab_rects.clone() {
                    if pt_in(r) {
                        self.switch_tab(tab, engine);
                        return;
                    }
                }
                if pt_in(self.layout.search_box) {
                    self.input_mode = HubInputMode::Search;
                    return;
                }
                for (r, idx) in self.layout.row_rects.clone() {
                    if pt_in(r) {
                        self.selected = idx;
                        if let Some(sel) = self.selected_row().cloned() {
                            self.detail_lines = vec![
                                format!("[{}] {}", sel.kind, sel.primary),
                                sel.secondary,
                            ];
                        }
                        return;
                    }
                }
                for (r, act) in self.layout.action_rects.clone() {
                    if pt_in(r) {
                        self.trigger_action(&act, engine);
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.layout = HubLayout::default();

        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Sub-tabs bar
                Constraint::Length(3), // Search / Add input bar
                Constraint::Length(1), // Action buttons bar
                Constraint::Min(7),    // Rows list
                Constraint::Length(4), // Detail / log strip
                Constraint::Length(1), // Status bar
            ])
            .split(area);

        // 1. Sub-Tabs Bar
        let mut x = vertical[0].x + 1;
        for tab in HubTab::all() {
            let label = format!(" {} ", tab.label());
            let w = label.len() as u16;
            if x + w > vertical[0].x + vertical[0].width {
                break;
            }
            let r = Rect {
                x,
                y: vertical[0].y,
                width: w,
                height: 1,
            };
            self.layout.tab_rects.push((r, *tab));
            let active = *tab == self.active_tab;
            let style = if active {
                Style::default().bg(Color::Cyan).fg(Color::Black).add_modifier(Modifier::BOLD)
            } else {
                Style::default().bg(Color::DarkGray).fg(Color::White)
            };
            frame.render_widget(Paragraph::new(Span::styled(label, style)), r);
            x += w + 1;
        }

        // 2. Search / Add Input Bar
        self.layout.search_box = vertical[1];
        let (box_title, box_text, box_color) = match self.input_mode {
            HubInputMode::AddConfig => (
                " Add Config (`key=value`, Enter to save, Esc to cancel) ",
                format!("{}_", self.add_buffer),
                Color::Green,
            ),
            HubInputMode::AddNote => (
                " Add Note (Enter to save, Esc to cancel) ",
                format!("{}_", self.add_buffer),
                Color::Green,
            ),
            HubInputMode::Search => (
                " 🔍 Filter Current Tab ",
                format!("{}_", self.search_query),
                Color::Yellow,
            ),
            HubInputMode::Normal => (
                " 🔍 Search (press / or click to filter) ",
                if self.search_query.is_empty() {
                    "Type / to filter items in this tab...".to_string()
                } else {
                    self.search_query.clone()
                },
                Color::DarkGray,
            ),
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                box_text,
                Style::default().fg(if self.input_mode == HubInputMode::Normal && self.search_query.is_empty() {
                    Color::DarkGray
                } else {
                    Color::White
                }),
            ))
            .block(
                Block::default()
                    .title(box_title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(box_color)),
            ),
            vertical[1],
        );

        // 3. Action Buttons Row
        let actions: &[(&str, Color)] = match self.active_tab {
            HubTab::ProcessesAndPorts => &[
                ("Kill Process", Color::Red),
                ("Free Port", Color::Yellow),
                ("Refresh", Color::Cyan),
            ],
            HubTab::ContainersAndCluster => &[
                ("Start", Color::Green),
                ("Stop", Color::Red),
                ("Restart", Color::Yellow),
                ("Logs", Color::Cyan),
                ("Refresh", Color::Gray),
            ],
            HubTab::SnapshotsAndTasks => &[
                ("Restore Snapshot", Color::Green),
                ("Delete", Color::Red),
                ("Run Now", Color::Cyan),
                ("Refresh", Color::Gray),
            ],
            HubTab::VaultConfigNotes => &[
                ("+ Add Config", Color::Green),
                ("+ Add Note", Color::Cyan),
                ("Delete", Color::Red),
                ("Refresh", Color::Gray),
            ],
        };
        let mut bx = vertical[2].x + 1;
        for &(act, color) in actions {
            let label = format!("[ {} ]", act);
            let w = label.len() as u16;
            if bx + w > vertical[2].x + vertical[2].width {
                break;
            }
            let r = Rect {
                x: bx,
                y: vertical[2].y,
                width: w,
                height: 1,
            };
            self.layout.action_rects.push((r, act.to_string()));
            frame.render_widget(
                Paragraph::new(Span::styled(
                    label,
                    Style::default().bg(color).fg(Color::Black).add_modifier(Modifier::BOLD),
                )),
                r,
            );
            bx += w + 1;
        }

        // 4. Table / List Area
        self.layout.table_area = vertical[3];
        let list_block = Block::default()
            .title(format!(
                " {} ({} items) ",
                self.active_tab.label(),
                self.filtered_indices.len()
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan));
        let inner = list_block.inner(vertical[3]);
        frame.render_widget(list_block, vertical[3]);

        let visible = inner.height.max(1) as usize;
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + visible {
            self.scroll_offset = self.selected + 1 - visible;
        }

        let items: Vec<ListItem> = self
            .filtered_indices
            .iter()
            .enumerate()
            .skip(self.scroll_offset)
            .take(visible)
            .enumerate()
            .map(|(vis_idx, (abs_idx, &row_idx))| {
                let r = &self.rows[row_idx];
                let row_y = inner.y + vis_idx as u16;
                self.layout.row_rects.push((
                    Rect {
                        x: inner.x,
                        y: row_y,
                        width: inner.width,
                        height: 1,
                    },
                    abs_idx,
                ));
                let sel = abs_idx == self.selected;
                let bg = if sel { Color::Blue } else { Color::Reset };
                ListItem::new(Line::from(vec![
                    Span::styled(if sel { "▸ " } else { "  " }, Style::default().bg(bg)),
                    Span::styled(
                        format!("[{:<9}] ", r.kind),
                        Style::default().fg(Color::Cyan).bg(bg),
                    ),
                    Span::styled(
                        format!("{:<28} ", r.primary),
                        Style::default()
                            .fg(Color::White)
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(r.secondary.clone(), Style::default().fg(Color::Gray).bg(bg)),
                ]))
            })
            .collect();

        let mut list_state = ListState::default();
        list_state.select(Some(self.selected.saturating_sub(self.scroll_offset)));
        frame.render_stateful_widget(List::new(items), inner, &mut list_state);

        // 5. Detail Strip
        let det_lines: Vec<Line> = self
            .detail_lines
            .iter()
            .map(|l| Line::from(Span::styled(l.as_str(), Style::default().fg(Color::LightCyan))))
            .collect();
        frame.render_widget(
            Paragraph::new(det_lines)
                .block(Block::default().title(" Details / Logs ").borders(Borders::ALL))
                .wrap(Wrap { trim: true }),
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
}

fn rec_str(rec: &StreamRecord, key: &str) -> String {
    rec.get(key)
        .map(|v| match v {
            crate::engine::value::Value::String(s) => s.clone(),
            crate::engine::value::Value::Int(n) => n.to_string(),
            crate::engine::value::Value::Float(f) => format!("{:.2}", f),
            crate::engine::value::Value::Bool(b) => b.to_string(),
            crate::engine::value::Value::Null => String::new(),
            other => format!("{}", other),
        })
        .unwrap_or_default()
}
