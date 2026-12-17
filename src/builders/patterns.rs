//! Zero-Symbol Pure-English Pattern Builder & Extractor (`src/builders/patterns.rs`)
//!
//! Compiles plain-English pattern descriptions (e.g. `digits`, `number`, `word`,
//! `letters`, `whitespace`, `email`, `ip`, `url`, `date`, `any`) into deterministic
//! pure-Rust matchers without exposing cryptic regular expression punctuation.

use crate::engine::value::{StreamRecord, Value};
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

pub fn compile_english_pattern(desc: &str) -> Result<Regex> {
    if desc.trim().is_empty() {
        bail!("Pattern description cannot be empty");
    }

    let chars: Vec<char> = desc.chars().collect();
    let mut i = 0usize;
    let mut out = String::new();

    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let lower = token.to_ascii_lowercase();
            match lower.as_str() {
                "digits" | "digit" => out.push_str("[0-9]+"),
                "number" => out.push_str(r"-?[0-9]+(?:\.[0-9]+)?"),
                "word" => out.push_str("[A-Za-z0-9_]+"),
                "letters" | "letter" => out.push_str("[A-Za-z]+"),
                "whitespace" => {
                    if out.ends_with(' ') {
                        out.pop();
                    }
                    out.push_str(r"\s+");
                    if i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }
                }
                "email" => out.push_str(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"),
                "ip" => out.push_str(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b"),
                "url" => out.push_str(r#"https?://[^\s"'<>]+"#),
                "date" => out.push_str(r"[0-9]{4}-[0-9]{2}-[0-9]{2}"),
                "any" => {
                    if i >= chars.len() {
                        out.push_str(".+");
                    } else {
                        out.push_str(".+?");
                    }
                }
                _ => out.push_str(&regex::escape(&token)),
            }
        } else {
            let mut tmp = [0u8; 4];
            let s = chars[i].encode_utf8(&mut tmp);
            out.push_str(&regex::escape(s));
            i += 1;
        }
    }

    Regex::new(&out).with_context(|| format!("Failed to compile English pattern '{}'", desc))
}

pub fn extract_pattern_from_text(
    pattern: &str,
    field_name: &str,
    text: &str,
) -> Result<Vec<StreamRecord>> {
    let re = compile_english_pattern(pattern)?;
    let key = if field_name.trim().is_empty() {
        "match".to_string()
    } else {
        field_name.trim().to_string()
    };

    let mut records = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        for m in re.find_iter(line) {
            let mut rec = StreamRecord::new();
            rec.insert("line".to_string(), Value::Int((idx + 1) as i64));
            rec.insert(key.clone(), Value::String(m.as_str().to_string()));
            records.push(rec);
        }
    }
    Ok(records)
}

pub fn extract_pattern_from_file(
    pattern: &str,
    field_name: &str,
    path: &Path,
) -> Result<Vec<StreamRecord>> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("Failed to read '{}'", path.display()))?;
    extract_pattern_from_text(pattern, field_name, &content)
}

pub fn keep_lines_matching(
    pattern: &str,
    reader: Box<dyn Read>,
    writer: &mut dyn Write,
) -> i32 {
    let re = match compile_english_pattern(pattern) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("hsb: {}", e);
            return 1;
        }
    };
    let buf = BufReader::new(reader);
    for line in buf.lines().map_while(Result::ok) {
        if re.is_match(&line) {
            let _ = writeln!(writer, "{}", line);
        }
    }
    let _ = writer.flush();
    0
}

pub fn replace_pattern_stream(
    pattern: &str,
    replacement: &str,
    reader: Box<dyn Read>,
    writer: &mut dyn Write,
) -> i32 {
    let re = match compile_english_pattern(pattern) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("hsb: {}", e);
            return 1;
        }
    };
    let buf = BufReader::new(reader);
    for line in buf.lines().map_while(Result::ok) {
        let replaced = re.replace_all(&line, replacement);
        let _ = writeln!(writer, "{}", replaced);
    }
    let _ = writer.flush();
    0
}
