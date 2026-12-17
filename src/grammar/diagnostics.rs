//! Rich Compiler Diagnostics & "Did You Mean...?" Suggestions (`src/grammar/diagnostics.rs`)

use crate::grammar::ast::Program;
use crate::grammar::lexer::tokenize;
use crate::grammar::parser::Parser;
use crate::grammar::registry::global_registry;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 1-based line number
    pub line: usize,
    /// 1-based column number
    pub col: usize,
    /// Approximate token span length (>= 1)
    pub length: usize,
    pub message: String,
    pub suggestion: Option<String>,
}

impl Diagnostic {
    pub fn render(&self, source: &str) -> String {
        format_caret_error(
            source,
            self.line,
            self.col,
            &self.message,
            self.suggestion.as_deref(),
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Error at line {}, col {}: {}",
            self.line, self.col, self.message
        )?;
        if let Some(ref sug) = self.suggestion {
            write!(f, " (Did you mean: {}?)", sug)?;
        }
        Ok(())
    }
}

impl std::error::Error for Diagnostic {}

/// Extracts `(line, col)` from lexer/parser error messages such as `... at line 3, col 12`.
pub fn extract_line_col(err_msg: &str) -> Option<(usize, usize)> {
    let idx = err_msg.find("line ")?;
    let after_line = &err_msg[idx + 5..];
    let line_digits: String = after_line
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let line = line_digits.parse::<usize>().ok()?;

    let col = if let Some(col_idx) = after_line.find("col ") {
        let after_col = &after_line[col_idx + 4..];
        let col_digits: String = after_col
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        col_digits.parse::<usize>().unwrap_or(1)
    } else {
        1
    };

    Some((line.max(1), col.max(1)))
}

/// Computes fuzzy command suggestions from `global_registry()` for typos in English verbs.
pub fn suggest_command(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let words: Vec<String> = trimmed
        .split_whitespace()
        .take(3)
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return None;
    }

    let one_word = words[0].as_str();
    let two_words = if words.len() >= 2 {
        Some(format!("{} {}", words[0], words[1]))
    } else {
        None
    };
    let three_words = if words.len() >= 3 {
        Some(format!("{} {} {}", words[0], words[1], words[2]))
    } else {
        None
    };

    let mut best: Option<(usize, &'static str)> = None;
    for spec in global_registry() {
        let verb = spec.verb;
        let verb_words = verb.split_whitespace().count();
        let candidate = match verb_words {
            1 => one_word,
            2 => two_words.as_deref().unwrap_or(one_word),
            _ => three_words
                .as_deref()
                .or(two_words.as_deref())
                .unwrap_or(one_word),
        };

        let dist = levenshtein(candidate, verb);
        let threshold = (verb.len() / 2).clamp(1, 4);
        if dist <= threshold {
            if best.is_none_or(|(b_dist, _)| dist < b_dist) {
                best = Some((dist, spec.syntax));
            }
        }
    }

    best.map(|(_, syntax)| syntax.to_string())
}

/// Renders a multi-line compiler diagnostic with line numbers, `^` caret underline,
/// and optional fuzzy `"Did you mean...?"` suggestion.
pub fn format_caret_error(
    source: &str,
    line: usize,
    col: usize,
    message: &str,
    suggestion: Option<&str>,
) -> String {
    let line_num = line.max(1);
    let col_num = col.max(1);
    let lines: Vec<&str> = source.lines().collect();
    let snippet = lines
        .get(line_num.saturating_sub(1))
        .copied()
        .unwrap_or("");

    let num_width = line_num.to_string().len().max(2);
    let spaces = " ".repeat(col_num.saturating_sub(1));

    let mut out = format!(
        "Error at line {}, col {}: {}\n",
        line_num, col_num, message
    );
    if !snippet.is_empty() {
        out.push_str(&format!(
            "  {:>width$} | {}\n",
            line_num,
            snippet,
            width = num_width
        ));
        out.push_str(&format!(
            "  {:>width$} | {}^^^\n",
            "",
            spaces,
            width = num_width
        ));
    }
    if let Some(sug) = suggestion {
        out.push_str(&format!("Did you mean: `{}`?", sug));
    }
    out.trim_end().to_string()
}

/// Parses `.hsb` source code, returning structured [`Diagnostic`] metadata on syntax errors.
pub fn parse_script_with_diagnostics(source: &str) -> Result<Program, Diagnostic> {
    let tokens = match tokenize(source) {
        Ok(t) => t,
        Err(e) => {
            let msg = e.to_string();
            let (line, col) = extract_line_col(&msg).unwrap_or((1, 1));
            let line_text = source
                .lines()
                .nth(line.saturating_sub(1))
                .unwrap_or("");
            let suggestion = suggest_command(line_text);
            return Err(Diagnostic {
                line,
                col,
                length: 3,
                message: msg,
                suggestion,
            });
        }
    };

    let mut parser = Parser::new(tokens);
    match parser.parse_program() {
        Ok(prog) => Ok(prog),
        Err(e) => {
            let msg = e.to_string();
            let (line, col) = extract_line_col(&msg).unwrap_or((1, 1));
            let line_text = source
                .lines()
                .nth(line.saturating_sub(1))
                .unwrap_or("");
            let suggestion = suggest_command(line_text);
            Err(Diagnostic {
                line,
                col,
                length: 3,
                message: msg,
                suggestion,
            })
        }
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0; b_chars.len() + 1];

    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}
