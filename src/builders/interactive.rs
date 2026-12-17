//! Interactive CLI UI Primitives: Prompts, Selector, Spinner & Progress Bar (`src/builders/interactive.rs`)
//!
//! Powered by pure-Rust `crossterm` when attached to a real terminal TTY, with automatic
//! deterministic stdin/override fallbacks when running inside piped CI scripts or tests.

use crate::engine::value::Value;
use anyhow::{bail, Result};
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn read_line_source(input_override: Option<&Arc<Mutex<Box<dyn BufRead + Send>>>>) -> Result<String> {
    let mut line = String::new();
    if let Some(arc) = input_override {
        let mut guard = arc
            .lock()
            .map_err(|_| anyhow::anyhow!("Interactive input lock poisoned"))?;
        guard.read_line(&mut line)?;
    } else {
        io::stdin().lock().read_line(&mut line)?;
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

pub fn ask_prompt(
    prompt: &str,
    default: Option<&str>,
    secret: bool,
    input_override: Option<&Arc<Mutex<Box<dyn BufRead + Send>>>>,
) -> Result<String> {
    let mut err = io::stderr();
    match (secret, default) {
        (false, Some(def)) => write!(err, "? {} [{}]: ", prompt, def)?,
        _ => write!(err, "? {}: ", prompt)?,
    }
    err.flush()?;

    let answer = if secret && input_override.is_none() && io::stdin().is_terminal() {
        read_masked_secret()?
    } else {
        let raw = read_line_source(input_override)?;
        if secret {
            let _ = writeln!(err);
        }
        raw
    };

    if answer.is_empty() {
        if let Some(def) = default {
            return Ok(def.to_string());
        }
    }
    Ok(answer)
}

fn read_masked_secret() -> Result<String> {
    enable_raw_mode()?;
    let mut buf = String::new();
    let mut err = io::stderr();
    let res = loop {
        match event::read()? {
            Event::Key(key) => {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    let _ = writeln!(err);
                    break Err(anyhow::anyhow!("Secret input cancelled"));
                }
                match key.code {
                    KeyCode::Enter => {
                        let _ = writeln!(err);
                        break Ok(buf);
                    }
                    KeyCode::Backspace => {
                        if !buf.is_empty() {
                            buf.pop();
                            let _ = write!(err, "\x08 \x08");
                            let _ = err.flush();
                        }
                    }
                    KeyCode::Char(c) => {
                        buf.push(c);
                        let _ = write!(err, "*");
                        let _ = err.flush();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    };
    let _ = disable_raw_mode();
    res
}

pub fn confirm_prompt(
    prompt: &str,
    default_yes: bool,
    input_override: Option<&Arc<Mutex<Box<dyn BufRead + Send>>>>,
) -> Result<bool> {
    let mut err = io::stderr();
    let hint = if default_yes { "[Y/n]" } else { "[y/N]" };
    write!(err, "? {} {}: ", prompt, hint)?;
    err.flush()?;

    let raw = read_line_source(input_override)?;
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Ok(default_yes);
    }
    Ok(matches!(trimmed.as_str(), "y" | "yes" | "true" | "1"))
}

pub fn choose_prompt(
    options: &[Value],
    prompt: Option<&str>,
    input_override: Option<&Arc<Mutex<Box<dyn BufRead + Send>>>>,
) -> Result<Value> {
    if options.is_empty() {
        bail!("Cannot choose from an empty list");
    }
    let header = prompt.unwrap_or("Select an option");

    if input_override.is_none() && io::stdin().is_terminal() {
        return interactive_arrow_choose(options, header);
    }

    let mut err = io::stderr();
    writeln!(err, "? {}:", header)?;
    for (idx, opt) in options.iter().enumerate() {
        writeln!(err, "  {}) {}", idx + 1, opt)?;
    }
    write!(err, "Enter choice [1-{}]: ", options.len())?;
    err.flush()?;

    let raw = read_line_source(input_override)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(options[0].clone());
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if num >= 1 && num <= options.len() {
            return Ok(options[num - 1].clone());
        }
    }
    for opt in options {
        if opt.to_string().eq_ignore_ascii_case(trimmed) {
            return Ok(opt.clone());
        }
    }
    bail!("Invalid selection '{}' (expected 1..={})", trimmed, options.len())
}

fn interactive_arrow_choose(options: &[Value], header: &str) -> Result<Value> {
    let mut err = io::stderr();
    writeln!(err, "? {} (Up/Down + Enter):", header)?;
    enable_raw_mode()?;
    let mut idx = 0usize;

    let res = loop {
        for (i, opt) in options.iter().enumerate() {
            let marker = if i == idx { ">" } else { " " };
            let _ = write!(err, "\r  {} {}\r\n", marker, opt);
        }
        let _ = err.flush();

        if let Event::Key(key) = event::read()? {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                break Err(anyhow::anyhow!("Selection cancelled"));
            }
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    idx = if idx == 0 { options.len() - 1 } else { idx - 1 };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    idx = (idx + 1) % options.len();
                }
                KeyCode::Enter => {
                    break Ok(options[idx].clone());
                }
                _ => {}
            }
        }
        // Move cursor back up `options.len()` lines to redraw in place
        let _ = write!(err, "\x1b[{}A", options.len());
    };
    let _ = disable_raw_mode();
    res
}

/// Runs `work()` while rendering a non-blocking animated terminal spinner on stderr.
pub fn run_with_spinner<F, T>(message: &str, work: F) -> T
where
    F: FnOnce() -> T,
{
    let done = Arc::new(AtomicBool::new(false));
    let done_bg = done.clone();
    let msg = message.to_string();
    let is_tty = io::stderr().is_terminal();

    let handle = thread::spawn(move || {
        const FRAMES: &[&str] = &["|", "/", "-", "\\"];
        let mut idx = 0usize;
        let mut err = io::stderr();
        if !is_tty {
            let _ = writeln!(err, "... {}", msg);
        }
        while !done_bg.load(Ordering::Relaxed) {
            if is_tty {
                let _ = write!(err, "\r[{}] {}", FRAMES[idx % FRAMES.len()], msg);
                let _ = err.flush();
                idx += 1;
            }
            thread::sleep(Duration::from_millis(80));
        }
        if is_tty {
            let _ = writeln!(err, "\r[ok] {}", msg);
        }
    });

    let result = work();
    done.store(true, Ordering::Relaxed);
    let _ = handle.join();
    result
}

/// Renders an ASCII progress bar with percentage and estimated remaining seconds on stderr.
pub fn render_progress_bar(label: &str, current: usize, total: usize, start: Instant) {
    let safe_total = total.max(1);
    let clamped = current.min(safe_total);
    let pct = (clamped * 100) / safe_total;
    let width = 20usize;
    let filled = (clamped * width) / safe_total;
    let bar: String = format!(
        "{}{}",
        "#".repeat(filled),
        "-".repeat(width.saturating_sub(filled))
    );

    let elapsed = start.elapsed().as_secs_f64();
    let eta_secs = if clamped > 0 && clamped < safe_total {
        let rate = elapsed / (clamped as f64);
        ((safe_total - clamped) as f64 * rate).round() as u64
    } else {
        0
    };

    let mut err = io::stderr();
    if io::stderr().is_terminal() {
        let _ = write!(
            err,
            "\r[{}] {:>3}% ({}/{}) {} ETA {}s",
            bar, pct, clamped, safe_total, label, eta_secs
        );
        if clamped >= safe_total {
            let _ = writeln!(err);
        }
    } else {
        let _ = writeln!(
            err,
            "[{}] {:>3}% ({}/{}) {} ETA {}s",
            bar, pct, clamped, safe_total, label, eta_secs
        );
    }
    let _ = err.flush();
}
