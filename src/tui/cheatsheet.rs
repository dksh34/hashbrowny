//! CLI #1 — `hsb cheatsheet`: Interactive Command Atlas (`src/tui/cheatsheet.rs`)
//!
//! Full mouse + keyboard interactive command discovery and live runner backed
//! by `SearchEngine` and `global_registry()`.

use crate::engine::Engine;
use crate::grammar::parse_script;
use crate::grammar::registry::{CommandSpec, ParamType};
use crate::tui::search_engine::{
    AtlasCategory, RankedCommand, SearchEngine, SearchOutput, SearchSuggestion,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap,
};
use ratatui::Frame;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheatsheetFocus {
    Search,
    Categories,
    Commands,
    Param(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheatsheetAction {
    None,
    SendToRepl(String),
    NeedTerminalSuspendRun(String),
}

#[derive(Debug, Clone, Default)]
struct CheatsheetLayout {
    search_box: Rect,
    did_you_mean_rect: Option<Rect>,
    suggestion_rects: Vec<(Rect, String)>,
    category_rects: Vec<(Rect, AtlasCategory)>,
    list_area: Rect,
    card_rects: Vec<(Rect, usize)>,
    param_rects: Vec<(Rect, usize)>,
    btn_run: Rect,
    btn_repl: Rect,
    btn_copy: Rect,
}

#[derive(Debug, Clone)]
pub struct ParamField {
    pub placeholder: String,
    pub label: String,
    pub value: String,
    pub type_label: String,
}

/// Interactive Command Atlas state.
pub struct CheatsheetApp {
    pub search_engine: SearchEngine,
    pub query: String,
    pub active_category: AtlasCategory,
    pub focus: CheatsheetFocus,
    pub show_suggestions: bool,
    pub selected_suggestion: usize,
    pub selected_cmd: usize,
    pub scroll_offset: usize,
    pub category_counts: Vec<(AtlasCategory, usize)>,
    pub output: SearchOutput,
    pub param_fields: Vec<ParamField>,
    pub runner_output: Vec<(String, bool)>,
    pub status_banner: String,
    layout: CheatsheetLayout,
}

impl Default for CheatsheetApp {
    fn default() -> Self {
        Self::new()
    }
}

impl CheatsheetApp {
    pub fn new() -> Self {
        let search_engine = SearchEngine::new();
        let active_category = AtlasCategory::All;
        let output = search_engine.search("", active_category);
        let category_counts = search_engine.category_counts(output.parsed.os_chip.as_deref());
        let mut app = Self {
            search_engine,
            query: String::new(),
            active_category,
            focus: CheatsheetFocus::Search,
            show_suggestions: false,
            selected_suggestion: 0,
            selected_cmd: 0,
            scroll_offset: 0,
            category_counts,
            output,
            param_fields: Vec::new(),
            runner_output: Vec::new(),
            status_banner: "Click or press / to search • Click categories/cards • Edit parameters & click [ Run Command ]".to_string(),
            layout: CheatsheetLayout::default(),
        };
        app.sync_params_for_selected();
        app
    }

    pub fn set_query(&mut self, q: impl Into<String>) {
        self.query = q.into();
        self.refresh_search();
    }

    pub fn select_category(&mut self, cat: AtlasCategory) {
        self.active_category = cat;
        self.selected_cmd = 0;
        self.scroll_offset = 0;
        self.refresh_search();
    }

    pub fn refresh_search(&mut self) {
        self.output = self.search_engine.search(&self.query, self.active_category);
        self.category_counts = self
            .search_engine
            .category_counts(self.output.parsed.os_chip.as_deref());
        if self.selected_cmd >= self.output.results.len() {
            self.selected_cmd = 0;
        }
        self.selected_suggestion = 0;
        self.sync_params_for_selected();
    }

    pub fn selected_result(&self) -> Option<&RankedCommand> {
        self.output.results.get(self.selected_cmd)
    }

    pub fn sync_params_for_selected(&mut self) {
        self.param_fields.clear();
        let Some(item) = self.output.results.get(self.selected_cmd) else {
            return;
        };
        let placeholders = extract_placeholders(item.spec.syntax);
        for (i, ph) in placeholders.into_iter().enumerate() {
            let p_spec = item.spec.params.get(i);
            let type_label = p_spec
                .map(|p| p.param_type.label().to_string())
                .unwrap_or_else(|| "Text".to_string());
            let label = p_spec
                .map(|p| p.name.to_string())
                .unwrap_or_else(|| ph.trim_matches(|c| c == '<' || c == '>').to_string());
            let default_val = default_example_value(&ph, p_spec.map(|p| p.param_type));
            self.param_fields.push(ParamField {
                placeholder: ph,
                label,
                value: default_val,
                type_label,
            });
        }
    }

    pub fn built_command(&self) -> String {
        let Some(item) = self.selected_result() else {
            return String::new();
        };
        build_command_from_values(item.spec.syntax, &self.param_fields)
    }

    pub fn example_command(spec: &CommandSpec) -> String {
        let placeholders = extract_placeholders(spec.syntax);
        let fields: Vec<ParamField> = placeholders
            .into_iter()
            .enumerate()
            .map(|(i, ph)| {
                let p_spec = spec.params.get(i);
                ParamField {
                    value: default_example_value(&ph, p_spec.map(|p| p.param_type)),
                    placeholder: ph,
                    label: String::new(),
                    type_label: String::new(),
                }
            })
            .collect();
        build_command_from_values(spec.syntax, &fields)
    }

    pub fn run_selected_command(&mut self, engine: &mut Engine) -> CheatsheetAction {
        let cmd = self.built_command();
        if cmd.trim().is_empty() {
            return CheatsheetAction::None;
        }
        if !self.query.trim().is_empty() {
            self.search_engine.record_search(&self.query);
        }
        self.runner_output.clear();
        self.runner_output.push((format!("$ {}", cmd), false));

        match parse_script(&cmd) {
            Ok(program) => {
                if crate::tui::program_needs_raw_tty(&program) {
                    return CheatsheetAction::NeedTerminalSuspendRun(cmd);
                }
                let (code, _exit, text, is_err) =
                    crate::tui::execute_program_captured(engine, &program);
                if text.trim().is_empty() {
                    self.runner_output
                        .push((format!("✓ Completed (exit {})", code), code != 0));
                } else {
                    for line in text.lines() {
                        self.runner_output.push((line.to_string(), is_err));
                    }
                }
                self.status_banner = format!("Executed `{}` (exit {})", cmd, code);
            }
            Err(e) => {
                self.runner_output.push((format!("Parse error: {}", e), true));
                self.status_banner = "Command could not be parsed—check parameter values.".to_string();
            }
        }
        CheatsheetAction::None
    }

    pub fn copy_selected_command(&mut self) {
        let cmd = self.built_command();
        if cmd.is_empty() {
            return;
        }
        match crate::builders::clipboard::copy_to_clipboard(&cmd) {
            Ok(()) => {
                self.status_banner = format!("Copied to clipboard: {}", cmd);
            }
            Err(e) => {
                self.status_banner = format!("Clipboard unavailable ({}) — `{}`", e, cmd);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, engine: &mut Engine) -> CheatsheetAction {
        // Shortcut '/' always jumps to search unless actively editing a param
        if key.code == KeyCode::Char('/') && !matches!(self.focus, CheatsheetFocus::Param(_)) {
            self.focus = CheatsheetFocus::Search;
            self.show_suggestions = true;
            return CheatsheetAction::None;
        }

        match self.focus.clone() {
            CheatsheetFocus::Search => match key.code {
                KeyCode::Esc => {
                    if self.show_suggestions {
                        self.show_suggestions = false;
                    } else {
                        self.focus = CheatsheetFocus::Commands;
                    }
                }
                KeyCode::Down => {
                    if self.show_suggestions && !self.output.suggestions.is_empty() {
                        if self.selected_suggestion + 1 < self.output.suggestions.len() {
                            self.selected_suggestion += 1;
                        }
                    } else if self.selected_cmd + 1 < self.output.results.len() {
                        self.selected_cmd += 1;
                        self.sync_params_for_selected();
                    }
                }
                KeyCode::Up => {
                    if self.show_suggestions && self.selected_suggestion > 0 {
                        self.selected_suggestion -= 1;
                    } else if self.selected_cmd > 0 {
                        self.selected_cmd -= 1;
                        self.sync_params_for_selected();
                    }
                }
                KeyCode::Tab => {
                    if let Some(s) = self.output.suggestions.get(self.selected_suggestion) {
                        let accepted = s.text.clone();
                        self.query = accepted.clone();
                        self.search_engine.record_search(&accepted);
                        self.show_suggestions = false;
                        self.refresh_search();
                    } else if !self.param_fields.is_empty() {
                        self.focus = CheatsheetFocus::Param(0);
                    }
                }
                KeyCode::Enter => {
                    if !self.query.trim().is_empty() {
                        self.search_engine.record_search(&self.query);
                    }
                    self.show_suggestions = false;
                    if !self.param_fields.is_empty() {
                        self.focus = CheatsheetFocus::Param(0);
                    } else {
                        return self.run_selected_command(engine);
                    }
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.query.push(c);
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                _ => {}
            },
            CheatsheetFocus::Categories => match key.code {
                KeyCode::Up => {
                    let cats = AtlasCategory::all();
                    let pos = cats.iter().position(|c| *c == self.active_category).unwrap_or(0);
                    let next = pos.saturating_sub(1);
                    self.select_category(cats[next]);
                }
                KeyCode::Down => {
                    let cats = AtlasCategory::all();
                    let pos = cats.iter().position(|c| *c == self.active_category).unwrap_or(0);
                    let next = (pos + 1).min(cats.len() - 1);
                    self.select_category(cats[next]);
                }
                KeyCode::Right | KeyCode::Enter | KeyCode::Tab => {
                    self.focus = CheatsheetFocus::Commands;
                }
                KeyCode::Esc => {
                    self.focus = CheatsheetFocus::Search;
                }
                KeyCode::Backspace => {
                    self.focus = CheatsheetFocus::Search;
                    self.query.pop();
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.focus = CheatsheetFocus::Search;
                    self.query.push(c);
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                _ => {}
            },
            CheatsheetFocus::Commands => match key.code {
                KeyCode::Up => {
                    if self.selected_cmd > 0 {
                        self.selected_cmd -= 1;
                        self.sync_params_for_selected();
                    }
                }
                KeyCode::Down => {
                    if self.selected_cmd + 1 < self.output.results.len() {
                        self.selected_cmd += 1;
                        self.sync_params_for_selected();
                    }
                }
                KeyCode::Left => {
                    self.focus = CheatsheetFocus::Categories;
                }
                KeyCode::Right | KeyCode::Tab => {
                    if !self.param_fields.is_empty() {
                        self.focus = CheatsheetFocus::Param(0);
                    }
                }
                KeyCode::Enter => {
                    return self.run_selected_command(engine);
                }
                KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return CheatsheetAction::SendToRepl(self.built_command());
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.copy_selected_command();
                }
                KeyCode::Backspace => {
                    self.focus = CheatsheetFocus::Search;
                    self.query.pop();
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.focus = CheatsheetFocus::Search;
                    self.query.push(c);
                    self.show_suggestions = true;
                    self.refresh_search();
                }
                _ => {}
            },
            CheatsheetFocus::Param(idx) => match key.code {
                KeyCode::Esc => {
                    self.focus = CheatsheetFocus::Commands;
                }
                KeyCode::Tab | KeyCode::Down => {
                    if idx + 1 < self.param_fields.len() {
                        self.focus = CheatsheetFocus::Param(idx + 1);
                    } else {
                        self.focus = CheatsheetFocus::Commands;
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if idx > 0 {
                        self.focus = CheatsheetFocus::Param(idx - 1);
                    } else {
                        self.focus = CheatsheetFocus::Search;
                    }
                }
                KeyCode::Enter => {
                    return self.run_selected_command(engine);
                }
                KeyCode::Backspace => {
                    if let Some(field) = self.param_fields.get_mut(idx) {
                        field.value.pop();
                    }
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if let Some(field) = self.param_fields.get_mut(idx) {
                        field.value.push(c);
                    }
                }
                _ => {}
            },
        }
        CheatsheetAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, engine: &mut Engine) -> CheatsheetAction {
        let col = mouse.column;
        let row = mouse.row;
        let pt_in = |r: Rect| -> bool {
            r.width > 0 && r.height > 0 && col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
        };

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if pt_in(self.layout.list_area) {
                    if self.selected_cmd > 0 {
                        self.selected_cmd = self.selected_cmd.saturating_sub(1);
                        self.sync_params_for_selected();
                    }
                }
            }
            MouseEventKind::ScrollDown => {
                if pt_in(self.layout.list_area) && self.selected_cmd + 1 < self.output.results.len() {
                    self.selected_cmd += 1;
                    self.sync_params_for_selected();
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // 1. Suggestion dropdown click
                for (r, suggestion) in self.layout.suggestion_rects.clone() {
                    if pt_in(r) {
                        self.query = suggestion.clone();
                        self.search_engine.record_search(&suggestion);
                        self.show_suggestions = false;
                        self.focus = CheatsheetFocus::Search;
                        self.refresh_search();
                        return CheatsheetAction::None;
                    }
                }

                // 2. Did you mean click
                if let (Some(r), Some(dym)) =
                    (self.layout.did_you_mean_rect, self.output.did_you_mean.clone())
                {
                    if pt_in(r) {
                        self.query = dym.clone();
                        self.search_engine.record_search(&dym);
                        self.show_suggestions = false;
                        self.refresh_search();
                        return CheatsheetAction::None;
                    }
                }

                // 3. Search box click
                if pt_in(self.layout.search_box) {
                    self.focus = CheatsheetFocus::Search;
                    self.show_suggestions = true;
                    return CheatsheetAction::None;
                }

                // 4. Category sidebar click
                for (r, cat) in self.layout.category_rects.clone() {
                    if pt_in(r) {
                        self.focus = CheatsheetFocus::Categories;
                        self.show_suggestions = false;
                        self.select_category(cat);
                        return CheatsheetAction::None;
                    }
                }

                // 5. Command card click
                for (r, idx) in self.layout.card_rects.clone() {
                    if pt_in(r) {
                        self.focus = CheatsheetFocus::Commands;
                        self.show_suggestions = false;
                        self.selected_cmd = idx;
                        self.sync_params_for_selected();
                        return CheatsheetAction::None;
                    }
                }

                // 6. Editable parameter field click
                for (r, idx) in self.layout.param_rects.clone() {
                    if pt_in(r) {
                        self.show_suggestions = false;
                        self.focus = CheatsheetFocus::Param(idx);
                        return CheatsheetAction::None;
                    }
                }

                // 7. Action buttons
                if pt_in(self.layout.btn_run) {
                    self.show_suggestions = false;
                    return self.run_selected_command(engine);
                }
                if pt_in(self.layout.btn_repl) {
                    self.show_suggestions = false;
                    let cmd = self.built_command();
                    if !cmd.is_empty() {
                        return CheatsheetAction::SendToRepl(cmd);
                    }
                }
                if pt_in(self.layout.btn_copy) {
                    self.show_suggestions = false;
                    self.copy_selected_command();
                }
            }
            _ => {}
        }
        CheatsheetAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.layout = CheatsheetLayout::default();

        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Search bar
                Constraint::Length(1), // Did you mean / filter chip status
                Constraint::Min(8),    // 3-column workspace
                Constraint::Length(1), // Status bar
            ])
            .split(area);

        self.layout.search_box = vertical[0];

        // 1. Search Bar
        let search_border = if self.focus == CheatsheetFocus::Search {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let search_title = format!(
            " 🔍 Search Command Atlas ({} matches) — try `cat:devops`, `os:macos`, `kill port`, `docker` ",
            self.output.results.len()
        );
        let search_text = if self.query.is_empty() {
            Line::from(vec![
                Span::styled(
                    "Type to search pure-English commands, synonyms, or filter chips...",
                    Style::default().fg(Color::DarkGray),
                ),
            ])
        } else {
            Line::from(vec![
                Span::styled(&self.query, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
                Span::styled("_", Style::default().fg(Color::Yellow)),
            ])
        };
        frame.render_widget(
            Paragraph::new(search_text).block(
                Block::default()
                    .title(search_title)
                    .borders(Borders::ALL)
                    .border_style(search_border),
            ),
            vertical[0],
        );

        // 2. Did-you-mean / active filter chips row
        if let Some(dym) = &self.output.did_you_mean {
            let msg = format!(" Did you mean: \"{}\" ? (click to apply)", dym);
            self.layout.did_you_mean_rect = Some(vertical[1]);
            frame.render_widget(
                Paragraph::new(Line::from(vec![Span::styled(
                    msg,
                    Style::default()
                        .fg(Color::LightYellow)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                )])),
                vertical[1],
            );
        } else {
            let mut spans = vec![Span::styled(" Chips: ", Style::default().fg(Color::DarkGray))];
            if let Some(cat) = self.output.parsed.category_chip {
                spans.push(Span::styled(
                    format!("[cat:{}] ", cat.filter_slug()),
                    Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                ));
            }
            if let Some(os) = &self.output.parsed.os_chip {
                spans.push(Span::styled(
                    format!("[os:{}] ", os),
                    Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
                ));
            }
            if self.output.parsed.category_chip.is_none() && self.output.parsed.os_chip.is_none() {
                spans.push(Span::styled(
                    "cat:files  cat:devops  cat:data  cat:network  os:linux  os:windows  os:macos",
                    Style::default().fg(Color::DarkGray),
                ));
            }
            frame.render_widget(Paragraph::new(Line::from(spans)), vertical[1]);
        }

        // 3. Three-Column Body: Sidebar | Command Cards | Right Inspector & Live Runner
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(27),
                Constraint::Percentage(38),
                Constraint::Min(34),
            ])
            .split(vertical[2]);

        self.render_sidebar(frame, columns[0]);
        self.render_command_list(frame, columns[1]);
        self.render_inspector(frame, columns[2]);

        // 4. Footer Status
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {}", self.status_banner),
                Style::default().fg(Color::Gray),
            ))),
            vertical[3],
        );

        // 5. Optional Live Autocomplete Dropdown overlay directly below search box
        if self.show_suggestions && !self.output.suggestions.is_empty() && vertical[2].height > 4 {
            let count = self.output.suggestions.len().min(7) as u16;
            let drop_rect = Rect {
                x: vertical[0].x + 1,
                y: vertical[0].y + 3,
                width: vertical[0].width.saturating_sub(2).min(68),
                height: count + 2,
            };
            frame.render_widget(Clear, drop_rect);
            let block = Block::default()
                .title(" Autocomplete & Recent Searches (Tab/Click to apply, Esc to close) ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan));
            let inner = block.inner(drop_rect);
            frame.render_widget(block, drop_rect);

            let items: Vec<ListItem> = self
                .output
                .suggestions
                .iter()
                .take(count as usize)
                .enumerate()
                .map(|(i, s)| {
                    let row_y = inner.y + i as u16;
                    self.layout.suggestion_rects.push((
                        Rect {
                            x: inner.x,
                            y: row_y,
                            width: inner.width,
                            height: 1,
                        },
                        s.text.clone(),
                    ));
                    render_suggestion_item(s, i == self.selected_suggestion)
                })
                .collect();
            frame.render_widget(List::new(items), inner);
        }
    }

    fn render_sidebar(&mut self, frame: &mut Frame, area: Rect) {
        let border = if self.focus == CheatsheetFocus::Categories {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let block = Block::default()
            .title(" Categories ")
            .borders(Borders::ALL)
            .border_style(border);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let items: Vec<ListItem> = self
            .category_counts
            .iter()
            .enumerate()
            .map(|(i, &(cat, cnt))| {
                let row_y = inner.y + i as u16;
                if row_y < inner.y + inner.height {
                    self.layout.category_rects.push((
                        Rect {
                            x: inner.x,
                            y: row_y,
                            width: inner.width,
                            height: 1,
                        },
                        cat,
                    ));
                }
                let active = cat == self.active_category;
                let style = if active {
                    Style::default()
                        .bg(Color::Blue)
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(if active { "▸ " } else { "  " }, style),
                    Span::styled(format!("{:<20}", cat.label()), style),
                    Span::styled(format!(" {:>3}", cnt), style),
                ]))
            })
            .collect();
        frame.render_widget(List::new(items), inner);
    }

    fn render_command_list(&mut self, frame: &mut Frame, area: Rect) {
        self.layout.list_area = area;
        let border = if self.focus == CheatsheetFocus::Commands {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let block = Block::default()
            .title(format!(" Commands ({}) ", self.output.results.len()))
            .borders(Borders::ALL)
            .border_style(border);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if self.output.results.is_empty() {
            frame.render_widget(
                Paragraph::new("No matching commands found. Clear search or try `cat:devops`.")
                    .style(Style::default().fg(Color::DarkGray))
                    .wrap(Wrap { trim: true }),
                inner,
            );
            return;
        }

        // Each card occupies 2 lines so mouse hit rects align deterministically
        let card_height = 2usize;
        let visible_cards = (inner.height as usize / card_height).max(1);
        if self.selected_cmd < self.scroll_offset {
            self.scroll_offset = self.selected_cmd;
        } else if self.selected_cmd >= self.scroll_offset + visible_cards {
            self.scroll_offset = self.selected_cmd + 1 - visible_cards;
        }

        let mut list_items = Vec::new();
        for (vis_idx, (abs_idx, item)) in self
            .output
            .results
            .iter()
            .enumerate()
            .skip(self.scroll_offset)
            .take(visible_cards)
            .enumerate()
        {
            let selected = abs_idx == self.selected_cmd;
            let row_y = inner.y + (vis_idx * card_height) as u16;
            self.layout.card_rects.push((
                Rect {
                    x: inner.x,
                    y: row_y,
                    width: inner.width,
                    height: card_height as u16,
                },
                abs_idx,
            ));

            let bg = if selected { Color::Rgb(32, 48, 72) } else { Color::Reset };
            let title_style = Style::default()
                .fg(if selected { Color::Yellow } else { Color::White })
                .bg(bg)
                .add_modifier(Modifier::BOLD);
            let badge_style = Style::default().fg(Color::Cyan).bg(bg);
            let desc_style = Style::default()
                .fg(if selected { Color::Gray } else { Color::DarkGray })
                .bg(bg);

            let line1 = Line::from(vec![
                Span::styled(if selected { "▸ " } else { "  " }, title_style),
                Span::styled(item.spec.verb, title_style),
                Span::styled(format!("  [{}]", item.category.label()), badge_style),
            ]);
            let desc_trim: String = item.spec.description.chars().take(inner.width.saturating_sub(4) as usize).collect();
            let line2 = Line::from(vec![Span::styled(format!("   {}", desc_trim), desc_style)]);
            list_items.push(ListItem::new(vec![line1, line2]));
        }

        let mut state = ListState::default();
        state.select(Some(self.selected_cmd.saturating_sub(self.scroll_offset)));
        frame.render_stateful_widget(List::new(list_items), inner, &mut state);
    }

    fn render_inspector(&mut self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .title(" Inspector & Live Runner ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let Some(selected) = self.output.results.get(self.selected_cmd).cloned() else {
            frame.render_widget(
                Paragraph::new("Select a command from the middle pane."),
                inner,
            );
            return;
        };

        let spec = selected.spec;
        let built = self.built_command();
        let example = Self::example_command(spec);

        let mut y = inner.y;
        let push_line = |f: &mut Frame, y_ref: &mut u16, line: Line<'static>| {
            if *y_ref < inner.y + inner.height {
                f.render_widget(
                    Paragraph::new(line),
                    Rect {
                        x: inner.x,
                        y: *y_ref,
                        width: inner.width,
                        height: 1,
                    },
                );
                *y_ref += 1;
            }
        };

        push_line(
            frame,
            &mut y,
            Line::from(vec![
                Span::styled("Syntax: ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::styled(spec.syntax.to_string(), Style::default().fg(Color::White)),
            ]),
        );
        push_line(
            frame,
            &mut y,
            Line::from(vec![
                Span::styled("Example: ", Style::default().fg(Color::Green)),
                Span::styled(example, Style::default().fg(Color::Gray)),
            ]),
        );
        push_line(
            frame,
            &mut y,
            Line::from(vec![
                Span::styled("Linux: ", Style::default().fg(Color::LightCyan)),
                Span::raw(selected.cross_os.linux.to_string()),
                Span::styled(" | Win: ", Style::default().fg(Color::LightBlue)),
                Span::raw(selected.cross_os.windows.to_string()),
                Span::styled(" | macOS: ", Style::default().fg(Color::LightMagenta)),
                Span::raw(selected.cross_os.macos.to_string()),
            ]),
        );
        push_line(
            frame,
            &mut y,
            Line::from(Span::styled(
                spec.description.to_string(),
                Style::default().fg(Color::Gray),
            )),
        );

        // Editable placeholder parameters
        if !self.param_fields.is_empty() {
            push_line(
                frame,
                &mut y,
                Line::from(Span::styled(
                    "Parameters (click a field to edit):",
                    Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                )),
            );
            for (idx, field) in self.param_fields.iter().enumerate() {
                if y >= inner.y + inner.height.saturating_sub(4) {
                    break;
                }
                let focused = self.focus == CheatsheetFocus::Param(idx);
                let row_rect = Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                };
                self.layout.param_rects.push((row_rect, idx));
                let bg = if focused { Color::Rgb(40, 50, 75) } else { Color::Reset };
                let cursor = if focused { "_" } else { "" };
                push_line(
                    frame,
                    &mut y,
                    Line::from(vec![
                        Span::styled(
                            format!(" {} [{}]: ", field.label, field.type_label),
                            Style::default().fg(Color::Yellow).bg(bg),
                        ),
                        Span::styled(
                            format!("{}{}", field.value, cursor),
                            Style::default()
                                .fg(Color::White)
                                .bg(bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                );
            }
        }

        // Built command preview
        push_line(
            frame,
            &mut y,
            Line::from(vec![
                Span::styled("Preview: ", Style::default().fg(Color::LightGreen)),
                Span::styled(built, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
            ]),
        );

        // Clickable Action Buttons Row
        if y < inner.y + inner.height {
            let btn_row = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            };
            let run_w = 17.min(btn_row.width);
            let repl_w = 18.min(btn_row.width.saturating_sub(run_w + 1));
            let copy_w = 10.min(btn_row.width.saturating_sub(run_w + repl_w + 2));

            self.layout.btn_run = Rect {
                x: btn_row.x,
                y: btn_row.y,
                width: run_w,
                height: 1,
            };
            self.layout.btn_repl = Rect {
                x: btn_row.x + run_w + 1,
                y: btn_row.y,
                width: repl_w,
                height: 1,
            };
            self.layout.btn_copy = Rect {
                x: btn_row.x + run_w + repl_w + 2,
                y: btn_row.y,
                width: copy_w,
                height: 1,
            };

            frame.render_widget(
                Paragraph::new(Span::styled(
                    "[ Run Command ]",
                    Style::default()
                        .bg(Color::Green)
                        .fg(Color::Black)
                        .add_modifier(Modifier::BOLD),
                )),
                self.layout.btn_run,
            );
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "[ Send to REPL ]",
                    Style::default()
                        .bg(Color::Cyan)
                        .fg(Color::Black)
                        .add_modifier(Modifier::BOLD),
                )),
                self.layout.btn_repl,
            );
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "[ Copy ]",
                    Style::default()
                        .bg(Color::DarkGray)
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                )),
                self.layout.btn_copy,
            );
            y += 1;
        }

        // Live Output Area
        if y < inner.y + inner.height {
            let out_rect = Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: (inner.y + inner.height).saturating_sub(y),
            };
            let out_lines: Vec<Line> = if self.runner_output.is_empty() {
                vec![Line::from(Span::styled(
                    "Output from [ Run Command ] appears here.",
                    Style::default().fg(Color::DarkGray),
                ))]
            } else {
                self.runner_output
                    .iter()
                    .map(|(line, is_err)| {
                        Line::from(Span::styled(
                            line.as_str(),
                            Style::default().fg(if *is_err { Color::Red } else { Color::LightGreen }),
                        ))
                    })
                    .collect()
            };
            frame.render_widget(
                Paragraph::new(out_lines)
                    .block(Block::default().title(" Live Output ").borders(Borders::TOP))
                    .wrap(Wrap { trim: false }),
                out_rect,
            );
        }
    }
}

fn render_suggestion_item(s: &SearchSuggestion, selected: bool) -> ListItem<'static> {
    let bg = if selected { Color::Blue } else { Color::Reset };
    ListItem::new(Line::from(vec![
        Span::styled(
            format!(" [{:<7}] ", s.badge),
            Style::default().fg(Color::Cyan).bg(bg),
        ),
        Span::styled(
            s.text.clone(),
            Style::default()
                .fg(Color::White)
                .bg(bg)
                .add_modifier(if selected { Modifier::BOLD } else { Modifier::empty() }),
        ),
    ]))
}

pub fn extract_placeholders(syntax: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = syntax;
    while let Some(start) = rest.find('<') {
        let after = &rest[start..];
        if let Some(end) = after.find('>') {
            let token = after[..=end].to_string();
            if !out.contains(&token) {
                out.push(token);
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    out
}

fn default_example_value(placeholder: &str, ptype: Option<ParamType>) -> String {
    let lower = placeholder.to_ascii_lowercase();
    if lower.contains("port") || lower == "<n>" || lower == "<count>" || lower == "<replicas>" {
        return "5000".to_string();
    }
    if lower.contains("url") {
        return "https://example.com".to_string();
    }
    if lower.contains("title") {
        return "Hashbrowny".to_string();
    }
    if lower.contains("message") || lower.contains("msg") || lower.contains("text") {
        return "hello world".to_string();
    }
    if lower.contains("city") {
        return "San Francisco".to_string();
    }
    if lower.contains("host") || lower.contains("domain") {
        return "example.com".to_string();
    }
    match ptype {
        Some(ParamType::DirPath) => ".".to_string(),
        Some(ParamType::FilePath) => "README.md".to_string(),
        Some(ParamType::Port) => "5000".to_string(),
        Some(ParamType::Number) => "5".to_string(),
        Some(ParamType::Url) => "https://example.com".to_string(),
        _ => placeholder
            .trim_matches(|c| c == '<' || c == '>')
            .to_string(),
    }
}

pub fn build_command_from_values(syntax: &str, fields: &[ParamField]) -> String {
    // Strip optional `[...]` brackets cleanly while substituting placeholders
    let mut s = syntax.to_string();
    for f in fields {
        s = s.replace(&f.placeholder, &f.value);
    }
    // Unwrap `[clause]` to `clause` for a complete runnable example
    s = s.replace(['[', ']'], "");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
