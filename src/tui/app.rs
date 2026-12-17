//! Studio TUI Application State & Ratatui Renderer (`src/tui/app.rs`)

use crate::tui::intellisense::{
    highlight_input_spans, IntelliSenseSnapshot, SyntaxStatus,
};
use crate::tui::palette::{PaletteEntry, TabStopState};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    pub text: String,
    pub is_error: bool,
    pub is_command: bool,
}

pub struct StudioApp {
    pub input: String,
    pub cursor: usize,
    pub tab_stops: TabStopState,
    pub output: Vec<OutputLine>,
    pub scroll_from_bottom: usize,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub dropdown_selected: usize,
    pub last_exit_code: i32,
}

impl Default for StudioApp {
    fn default() -> Self {
        Self::new(false)
    }
}

impl StudioApp {
    pub fn new(open_palette_on_start: bool) -> Self {
        Self {
            input: String::new(),
            cursor: 0,
            tab_stops: TabStopState::default(),
            output: vec![
                OutputLine {
                    text: format!(
                        "Hashbrowny Studio v{} — Predictive Structured English CLI",
                        env!("CARGO_PKG_VERSION")
                    ),
                    is_error: false,
                    is_command: false,
                },
                OutputLine {
                    text: "Press Ctrl+P for Command Palette, Tab/Right to accept completions, Ctrl+Q to return to standard REPL.".to_string(),
                    is_error: false,
                    is_command: false,
                },
            ],
            scroll_from_bottom: 0,
            history: Vec::new(),
            history_idx: None,
            palette_open: open_palette_on_start,
            palette_query: String::new(),
            palette_selected: 0,
            dropdown_selected: 0,
            last_exit_code: 0,
        }
    }

    pub fn open_palette(&mut self) {
        self.palette_open = true;
        self.palette_query.clear();
        self.palette_selected = 0;
    }

    pub fn close_palette(&mut self) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
    }

    pub fn insert_palette_entry(&mut self, entry: &PaletteEntry) {
        let (template, stops) = TabStopState::from_template(&entry.syntax);
        self.input = template;
        self.tab_stops = stops;
        self.cursor = self
            .tab_stops
            .active_span()
            .map(|(s, _)| s)
            .unwrap_or(self.input.len());
        self.dropdown_selected = 0;
        self.close_palette();
    }

    pub fn push_output(&mut self, text: &str, is_error: bool) {
        for line in text.lines() {
            self.output.push(OutputLine {
                text: line.to_string(),
                is_error,
                is_command: false,
            });
        }
        if self.output.len() > 2000 {
            let drain_count = self.output.len() - 2000;
            self.output.drain(0..drain_count);
        }
        self.scroll_from_bottom = 0;
    }

    pub fn push_command_echo(&mut self, cmd: &str) {
        self.output.push(OutputLine {
            text: format!("hsb > {}", cmd),
            is_error: false,
            is_command: true,
        });
        self.scroll_from_bottom = 0;
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.palette_open {
            self.palette_query.push(ch);
            self.palette_selected = 0;
            return;
        }

        if let Some((start, end)) = self.tab_stops.active_span() {
            if self.cursor >= start && self.cursor <= end && ch != '<' {
                if let Some(new_cur) = self.tab_stops.replace_active(&mut self.input, &ch.to_string()) {
                    self.cursor = new_cur;
                    self.dropdown_selected = 0;
                    return;
                }
            }
        }

        if self.cursor <= self.input.len() {
            self.input.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
        self.dropdown_selected = 0;
    }

    pub fn backspace(&mut self) {
        if self.palette_open {
            self.palette_query.pop();
            self.palette_selected = 0;
            return;
        }
        if self.cursor == 0 || self.input.is_empty() {
            return;
        }
        if let Some(prev_idx) = self.input[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
        {
            self.input.remove(prev_idx);
            self.cursor = prev_idx;
            self.tab_stops.clear();
            self.dropdown_selected = 0;
        }
    }

    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some(prev_idx) = self.input[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
        {
            self.cursor = prev_idx;
        }
    }

    pub fn move_right_or_accept_ghost(&mut self, snapshot: &IntelliSenseSnapshot) {
        if self.cursor < self.input.len() {
            if let Some(next_ch) = self.input[self.cursor..].chars().next() {
                self.cursor += next_ch.len_utf8();
            }
            return;
        }
        if let Some(ref ghost) = snapshot.ghost_text {
            self.input.push_str(ghost);
            self.cursor = self.input.len();
            self.dropdown_selected = 0;
        }
    }

    pub fn accept_tab(&mut self, snapshot: &IntelliSenseSnapshot) -> bool {
        if self.tab_stops.is_active() {
            if let Some((s, e)) = self.tab_stops.active_span() {
                // If cursor is not at this stop yet, jump to it; otherwise replace or advance
                if self.cursor < s || self.cursor > e {
                    self.cursor = s;
                    return true;
                }
            }
            if let Some(item) = snapshot.dropdown.get(self.dropdown_selected) {
                if let Some(new_cur) = self.tab_stops.replace_active(&mut self.input, &item.label) {
                    self.cursor = new_cur;
                    return true;
                }
            }
            if let Some((next_s, _)) = self.tab_stops.next() {
                self.cursor = next_s;
                return true;
            }
        }

        if self.cursor == self.input.len() {
            if let Some(item) = snapshot.dropdown.get(self.dropdown_selected) {
                if !item.insert_text.is_empty() {
                    self.input.push_str(&item.insert_text);
                    self.cursor = self.input.len();
                    self.dropdown_selected = 0;
                    return true;
                }
            }
            if let Some(ref ghost) = snapshot.ghost_text {
                self.input.push_str(ghost);
                self.cursor = self.input.len();
                self.dropdown_selected = 0;
                return true;
            }
        }

        false
    }

    pub fn prev_tab_stop(&mut self) -> bool {
        if self.tab_stops.is_active() {
            if let Some((s, _)) = self.tab_stops.prev() {
                self.cursor = s;
                return true;
            }
        }
        false
    }

    pub fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        self.input = self.history[next_idx].clone();
        self.cursor = self.input.len();
        self.tab_stops.clear();
    }

    pub fn history_down(&mut self) {
        let Some(curr) = self.history_idx else {
            return;
        };
        if curr + 1 >= self.history.len() {
            self.history_idx = None;
            self.input.clear();
            self.cursor = 0;
        } else {
            let next_idx = curr + 1;
            self.history_idx = Some(next_idx);
            self.input = self.history[next_idx].clone();
            self.cursor = self.input.len();
        }
        self.tab_stops.clear();
    }
}

/// Renders the entire VS Code-style Predictive Studio TUI frame.
pub fn render_studio(
    frame: &mut Frame,
    app: &StudioApp,
    snapshot: &IntelliSenseSnapshot,
    palette_matches: &[&PaletteEntry],
    cwd_label: &str,
    os_name: &str,
) {
    render_studio_in_area(
        frame,
        frame.area(),
        app,
        snapshot,
        palette_matches,
        cwd_label,
        os_name,
    );
}

/// Renders the VS Code-style Predictive Studio UI inside a sub-rectangle (used under the v7 switcher bar).
pub fn render_studio_in_area(
    frame: &mut Frame,
    area: Rect,
    app: &StudioApp,
    snapshot: &IntelliSenseSnapshot,
    palette_matches: &[&PaletteEntry],
    cwd_label: &str,
    os_name: &str,
) {
    let dropdown_height = if !app.palette_open && !snapshot.dropdown.is_empty() {
        (snapshot.dropdown.len().min(6) + 2) as u16
    } else {
        0
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),               // Header
            Constraint::Min(4),                  // Output viewport
            Constraint::Length(dropdown_height), // IntelliSense dropdown
            Constraint::Length(3),               // Input bar
            Constraint::Length(1),               // Footer bar
        ])
        .split(area);

    // 1. Header bar
    let (status_label, status_color) = match &snapshot.syntax_status {
        SyntaxStatus::Empty => ("READY", Color::DarkGray),
        SyntaxStatus::Valid => ("VALID", Color::Green),
        SyntaxStatus::IncompleteBlock => ("... BLOCK", Color::Yellow),
        SyntaxStatus::SyntaxError(_) => ("SYNTAX", Color::Red),
    };

    let header = Line::from(vec![
        Span::styled(
            " Hashbrowny Studio (hsb) ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("[{}]", os_name),
            Style::default().fg(Color::Cyan),
        ),
        Span::raw(" "),
        Span::styled(cwd_label, Style::default().fg(Color::Gray)),
        Span::raw("  "),
        Span::styled(
            format!(" {} ", status_label),
            Style::default()
                .fg(Color::Black)
                .bg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  exit:{}", app.last_exit_code)),
    ]);
    frame.render_widget(Paragraph::new(header), chunks[0]);

    // 2. Scrollable Output Viewport
    let view_inner_height = chunks[1].height.saturating_sub(2) as usize;
    let total_lines = app.output.len();
    let max_scroll = total_lines.saturating_sub(view_inner_height);
    let clamped_scroll = app.scroll_from_bottom.min(max_scroll);
    let end_idx = total_lines.saturating_sub(clamped_scroll);
    let start_idx = end_idx.saturating_sub(view_inner_height);

    let visible_lines: Vec<Line<'static>> = app.output[start_idx..end_idx]
        .iter()
        .map(|entry| {
            if entry.is_command {
                Line::from(Span::styled(
                    entry.text.clone(),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ))
            } else if entry.is_error {
                Line::from(Span::styled(
                    entry.text.clone(),
                    Style::default().fg(Color::Red),
                ))
            } else {
                parse_ansi_line(&entry.text)
            }
        })
        .collect();

    let output_widget = Paragraph::new(visible_lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Output Stream (PgUp/PgDn to scroll) "),
        )
        .wrap(Wrap { trim: false });
    frame.render_widget(output_widget, chunks[1]);

    // 3. Context-Aware IntelliSense Dropdown
    if dropdown_height > 0 {
        let items: Vec<ListItem<'static>> = snapshot
            .dropdown
            .iter()
            .take(6)
            .enumerate()
            .map(|(idx, item)| {
                let selected = idx == app.dropdown_selected;
                let style = if selected {
                    Style::default()
                        .bg(Color::DarkGray)
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("[{:^4}] ", item.kind.label()),
                        Style::default().fg(Color::Cyan),
                    ),
                    Span::styled(item.label.clone(), style),
                    Span::styled(
                        format!("  {}", item.detail),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect();
        let dd_block = List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" IntelliSense Suggestions "),
        );
        frame.render_widget(dd_block, chunks[2]);
    }

    // 4. Input Bar with Real-Time Syntax Highlighting & Dimmed Ghost Text
    let mut input_spans = vec![Span::styled(
        "hsb > ",
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
    )];
    input_spans.extend(highlight_input_spans(&app.input));
    if app.cursor == app.input.len() {
        if let Some(ref ghost) = snapshot.ghost_text {
            input_spans.push(Span::styled(
                ghost.clone(),
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
    }

    let input_title = if app.tab_stops.is_active() {
        format!(
            " Command Input (Tab/Shift+Tab placeholder {}/{}) ",
            app.tab_stops.active + 1,
            app.tab_stops.spans.len()
        )
    } else {
        " Command Input (Ctrl+P Palette) ".to_string()
    };

    let input_widget = Paragraph::new(Line::from(input_spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .title(input_title),
    );
    frame.render_widget(input_widget, chunks[3]);

    // 5. Contextual Cross-OS Footer Bar
    let footer_text = if let SyntaxStatus::SyntaxError(ref err) = snapshot.syntax_status {
        format!("{} | Parse: {}", snapshot.cross_os_hint, err)
    } else {
        snapshot.cross_os_hint.clone()
    };
    let footer = Paragraph::new(Line::from(Span::styled(
        footer_text,
        Style::default().fg(Color::Cyan),
    )));
    frame.render_widget(footer, chunks[4]);

    // 6. Centered `Ctrl+P` Fuzzy Command Palette Overlay
    if app.palette_open {
        let popup_area = centered_rect(82, 70, area);
        frame.render_widget(Clear, popup_area);

        let popup_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(4)])
            .split(popup_area);

        let search_line = Line::from(vec![
            Span::styled(
                "> ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(app.palette_query.clone()),
        ]);
        let search_box = Paragraph::new(search_line).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow))
                .title(" Command Palette (Ctrl+P | Enter insert | Esc close) "),
        );
        frame.render_widget(search_box, popup_chunks[0]);

        let max_rows = popup_chunks[1].height.saturating_sub(2) as usize;
        let list_items: Vec<ListItem<'static>> = palette_matches
            .iter()
            .take(max_rows.max(1))
            .enumerate()
            .map(|(idx, entry)| {
                let is_sel = idx == app.palette_selected;
                let row_style = if is_sel {
                    Style::default()
                        .bg(Color::Blue)
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("[{:<10}] ", entry.badge),
                        Style::default().fg(Color::Yellow),
                    ),
                    Span::styled(format!("{:<24} ", entry.verb), row_style),
                    Span::styled(
                        entry.syntax.clone(),
                        if is_sel {
                            row_style
                        } else {
                            Style::default().fg(Color::Cyan)
                        },
                    ),
                ]))
            })
            .collect();

        let results_list = List::new(list_items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" {} Commands ", palette_matches.len())),
        );
        frame.render_widget(results_list, popup_chunks[1]);

        let q_chars = app.palette_query.chars().count() as u16;
        frame.set_cursor_position((
            popup_chunks[0].x + 3 + q_chars,
            popup_chunks[0].y + 1,
        ));
    } else {
        let prefix_chars = app.input[..app.cursor.min(app.input.len())].chars().count() as u16;
        frame.set_cursor_position((chunks[3].x + 7 + prefix_chars, chunks[3].y + 1));
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

/// Lightweight ANSI SGR parser preserving foreground colors for viewport lines.
pub fn parse_ansi_line(input: &str) -> Line<'static> {
    if !input.contains('\x1b') {
        return Line::from(input.to_string());
    }

    let mut spans = Vec::new();
    let mut style = Style::default();
    let mut rest = input;

    while let Some(esc_pos) = rest.find('\x1b') {
        if esc_pos > 0 {
            spans.push(Span::styled(rest[..esc_pos].to_string(), style));
        }
        let after_esc = &rest[esc_pos + 1..];
        if let Some(stripped) = after_esc.strip_prefix('[') {
            if let Some(m_pos) = stripped.find('m') {
                let codes = &stripped[..m_pos];
                for code_str in codes.split(';') {
                    match code_str.parse::<u16>().unwrap_or(0) {
                        0 => style = Style::default(),
                        1 => style = style.add_modifier(Modifier::BOLD),
                        30 => style = style.fg(Color::Black),
                        31 => style = style.fg(Color::Red),
                        32 => style = style.fg(Color::Green),
                        33 => style = style.fg(Color::Yellow),
                        34 => style = style.fg(Color::Blue),
                        35 => style = style.fg(Color::Magenta),
                        36 => style = style.fg(Color::Cyan),
                        37 => style = style.fg(Color::White),
                        90 => style = style.fg(Color::DarkGray),
                        91 => style = style.fg(Color::LightRed),
                        92 => style = style.fg(Color::LightGreen),
                        93 => style = style.fg(Color::LightYellow),
                        94 => style = style.fg(Color::LightBlue),
                        95 => style = style.fg(Color::LightMagenta),
                        96 => style = style.fg(Color::LightCyan),
                        _ => {}
                    }
                }
                rest = &stripped[m_pos + 1..];
                continue;
            }
        }
        spans.push(Span::styled("\x1b".to_string(), style));
        rest = after_esc;
    }

    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_string(), style));
    }
    Line::from(spans)
}
