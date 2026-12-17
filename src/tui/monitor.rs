//! Live Auto-Refreshing Terminal Dashboard (`src/tui/monitor.rs`)
//!
//! Renders `monitor "<hsb_pipeline>" [every <N> seconds]` using pure-Rust `ratatui` + `crossterm`.
//! Supports deterministic headless rendering via `HSB_MONITOR_MAX_TICKS` for CI verification.

use crate::engine::Engine;
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{Backend, CrosstermBackend, TestBackend};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::io::{self, IsTerminal, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct MonitorGuard;

impl MonitorGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(Self)
    }
}

impl Drop for MonitorGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

struct SharedCapture(Arc<Mutex<Vec<u8>>>);

impl Write for SharedCapture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Ok(mut guard) = self.0.lock() {
            guard.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn run_monitor(
    engine: &mut Engine,
    pipeline_cmd: &str,
    interval_secs: u64,
    stdout: &mut dyn Write,
) -> Result<i32> {
    let max_ticks = std::env::var("HSB_MONITOR_MAX_TICKS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());

    if max_ticks.is_some() || !io::stdout().is_terminal() {
        let ticks = max_ticks.unwrap_or(1).max(1);
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend)?;
        return run_monitor_loop(
            engine,
            pipeline_cmd,
            interval_secs,
            ticks,
            false,
            &mut terminal,
            stdout,
        );
    }

    let _guard = MonitorGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    run_monitor_loop(
        engine,
        pipeline_cmd,
        interval_secs,
        usize::MAX,
        true,
        &mut terminal,
        &mut io::sink(),
    )
}

fn run_monitor_loop<B: Backend>(
    engine: &mut Engine,
    pipeline_cmd: &str,
    interval_secs: u64,
    max_ticks: usize,
    interactive_events: bool,
    terminal: &mut Terminal<B>,
    summary_out: &mut dyn Write,
) -> Result<i32> {
    let mut last_code = 0i32;
    let sleep_dur = if interactive_events {
        Duration::from_secs(interval_secs.max(1))
    } else {
        Duration::from_millis((interval_secs * 1000).min(20))
    };

    for tick in 1..=max_ticks {
        if engine.is_cancelled() {
            break;
        }
        let t0 = Instant::now();
        let (code, captured) = sample_pipeline(engine, pipeline_cmd);
        last_code = code;
        let elapsed_ms = t0.elapsed().as_millis();

        terminal.draw(|f| {
            draw_monitor_frame(
                f,
                pipeline_cmd,
                interval_secs,
                tick,
                code,
                elapsed_ms,
                &captured,
            );
        })?;

        if !interactive_events && tick == max_ticks {
            let _ = writeln!(
                summary_out,
                "[monitor] ticks={} command=\"{}\" status={} ({}ms)",
                tick, pipeline_cmd, code, elapsed_ms
            );
            if !captured.trim().is_empty() {
                let _ = writeln!(summary_out, "{}", captured.trim_end());
            }
        }

        if tick >= max_ticks {
            break;
        }

        if interactive_events {
            let deadline = Instant::now() + sleep_dur;
            while Instant::now() < deadline {
                if engine.is_cancelled() {
                    return Ok(last_code);
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                let wait = rem.min(Duration::from_millis(100));
                if event::poll(wait)? {
                    if let Event::Key(key) = event::read()? {
                        if key.kind == KeyEventKind::Press {
                            let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL)
                                && key.code == KeyCode::Char('c');
                            if ctrl_c || key.code == KeyCode::Esc || key.code == KeyCode::Char('q')
                            {
                                return Ok(last_code);
                            }
                        }
                    }
                }
            }
        } else if !sleep_dur.is_zero() {
            std::thread::sleep(sleep_dur);
        }
    }

    Ok(last_code)
}

fn sample_pipeline(engine: &Engine, pipeline_cmd: &str) -> (i32, String) {
    let mut sub = engine.clone_for_subshell();
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer: Box<dyn Write + Send> = Box::new(SharedCapture(buf.clone()));
    sub.output_override = Some(Arc::new(Mutex::new(writer)));

    let code = match sub.eval_source(pipeline_cmd) {
        Ok(c) => c,
        Err(e) => {
            if let Ok(mut g) = buf.lock() {
                let _ = writeln!(&mut *g, "Error: {}", e);
            }
            1
        }
    };
    let text = buf
        .lock()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    (code, text)
}

fn draw_monitor_frame(
    f: &mut Frame<'_>,
    pipeline_cmd: &str,
    interval_secs: u64,
    tick: usize,
    exit_code: i32,
    elapsed_ms: u128,
    body: &str,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(3),
        ])
        .split(f.area());

    let status_color = if exit_code == 0 {
        Color::Green
    } else {
        Color::Red
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " Hashbrowny Monitor ",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "| cmd: {} | every {}s | tick #{} | exit={} ({}ms)",
            pipeline_cmd, interval_secs, tick, exit_code, elapsed_ms
        )),
    ]))
    .style(Style::default().fg(status_color))
    .block(Block::default().borders(Borders::ALL).title("Telemetry"));
    f.render_widget(header, chunks[0]);

    let body_widget = Paragraph::new(body.to_string())
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::ALL).title("Live Output"));
    f.render_widget(body_widget, chunks[1]);

    let footer = Paragraph::new("Controls: q / Esc / Ctrl+C to stop monitoring")
        .style(Style::default().fg(Color::Cyan))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(footer, chunks[2]);
}
