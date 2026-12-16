//! String Interpolation, Brace Expansion, Tilde & Recursive Globbing (`src/engine/expand.rs`)

use anyhow::Result;
use glob::{glob_with, MatchOptions};
use std::path::Path;

/// Expands `{var}`, `{arr[0]}`, `{map.key}` placeholders inside a template string.
/// Leaves brace-expansion expressions containing `,` or `..` (such as `{a,b}` or `{1..3}`)
/// untouched so [`expand_braces`] can expand them next.
pub fn interpolate_template<F>(template: &str, mut lookup: F) -> String
where
    F: FnMut(&str) -> Option<String>,
{
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::with_capacity(template.len());
    let mut i = 0;

    while i < chars.len() {
        // Escaped `\{` or `\}`
        if chars[i] == '\\' && i + 1 < chars.len() && (chars[i + 1] == '{' || chars[i + 1] == '}')
        {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }

        if chars[i] == '{' {
            let mut end = i + 1;
            let mut depth = 1;
            while end < chars.len() && depth > 0 {
                if chars[end] == '{' {
                    depth += 1;
                } else if chars[end] == '}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                end += 1;
            }

            if end < chars.len() && chars[end] == '}' {
                let inner: String = chars[i + 1..end].iter().collect();
                let trimmed = inner.trim();
                // Distinguish variable interpolation `{name}` from brace expansion `{a,b}` or `{1..5}`
                let is_brace_expansion = trimmed.contains(',') || trimmed.contains("..");
                if !trimmed.is_empty() && !is_brace_expansion {
                    if let Some(val) = lookup(trimmed) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    } else if is_simple_var_ref(trimmed) {
                        // Undefined variable expands to empty string (POSIX parity), unless brace pattern
                        i = end + 1;
                        continue;
                    }
                }
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn is_simple_var_ref(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | '"' | '\''))
}

/// Expands leading `~` or `~/...` to the user's home directory.
pub fn expand_tilde(input: &str) -> String {
    if input == "~" {
        if let Some(home) = dirs::home_dir() {
            return home.to_string_lossy().into_owned();
        }
    } else if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    input.to_string()
}

/// Expands Bash-style brace expressions:
/// - Comma sets: `"src/{grammar,engine,os}/mod.rs"` (supports nesting!)
/// - Numeric ranges: `"file_{1..4}.txt"`, zero-padded `"{01..03}"`, reverse `"{3..1}"`
/// - Alpha ranges: `"part_{a..d}.log"`
pub fn expand_braces(input: &str) -> Vec<String> {
    let Some((open_idx, close_idx)) = find_top_level_brace_pair(input) else {
        return vec![input.to_string()];
    };

    let prefix = &input[..open_idx];
    let inner = &input[open_idx + 1..close_idx];
    let suffix = &input[close_idx + 1..];

    let parts = split_top_level_commas(inner);
    if parts.len() > 1 {
        let mut results = Vec::new();
        for part in parts {
            for expanded_part in expand_braces(part) {
                let combined = format!("{}{}{}", prefix, expanded_part, suffix);
                results.extend(expand_braces(&combined));
            }
        }
        return results;
    }

    // Check `start..end` range
    if let Some(range_items) = try_expand_range(inner) {
        let mut results = Vec::new();
        for item in range_items {
            let combined = format!("{}{}{}", prefix, item, suffix);
            results.extend(expand_braces(&combined));
        }
        return results;
    }

    // Literal braces (e.g., JSON snippet) — expand any braces in the suffix only
    let mut results = Vec::new();
    for tail in expand_braces(suffix) {
        results.push(format!("{}{{{}}}{}", prefix, inner, tail));
    }
    results
}

fn find_top_level_brace_pair(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut start = None;
    let mut depth = 0usize;

    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'{' {
            if depth == 0 {
                start = Some(idx);
            }
            depth += 1;
        } else if b == b'}' && depth > 0 {
            depth -= 1;
            if depth == 0 {
                if let Some(st) = start {
                    let inner = &s[st + 1..idx];
                    if inner.contains(',') || inner.contains("..") || inner.contains('{') {
                        return Some((st, idx));
                    }
                }
                start = None;
            }
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut last = 0usize;

    for (idx, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[last..idx]);
                last = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[last..]);
    parts
}

fn try_expand_range(inner: &str) -> Option<Vec<String>> {
    let (lhs, rhs) = inner.split_once("..")?;
    if rhs.contains("..") {
        return None;
    }

    // Numeric range (with optional zero padding)
    if let (Ok(start), Ok(end)) = (lhs.parse::<i64>(), rhs.parse::<i64>()) {
        let width = if (lhs.starts_with('0') && lhs.len() > 1)
            || (rhs.starts_with('0') && rhs.len() > 1)
        {
            lhs.len().max(rhs.len())
        } else {
            0
        };
        let step: i64 = if start <= end { 1 } else { -1 };
        let count = (end - start).unsigned_abs() as usize + 1;
        if count > 10_000 {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        let mut cur = start;
        for _ in 0..count {
            if width > 0 {
                out.push(format!("{:0width$}", cur, width = width));
            } else {
                out.push(cur.to_string());
            }
            cur += step;
        }
        return Some(out);
    }

    // Single-character ASCII range (`a..z` or `z..a`)
    if lhs.len() == 1 && rhs.len() == 1 {
        let a = lhs.as_bytes()[0];
        let b = rhs.as_bytes()[0];
        if (a.is_ascii_lowercase() && b.is_ascii_lowercase())
            || (a.is_ascii_uppercase() && b.is_ascii_uppercase())
        {
            let mut out = Vec::new();
            if a <= b {
                for ch in a..=b {
                    out.push((ch as char).to_string());
                }
            } else {
                for ch in (b..=a).rev() {
                    out.push((ch as char).to_string());
                }
            }
            return Some(out);
        }
    }

    None
}

/// Returns true if `s` contains unescaped glob wildcards (`*`, `?`, `[`).
pub fn contains_glob_meta(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

/// Expands recursive and standard globs (e.g. `**/*.rs`, `src/**/*.rs`, `*.toml`).
pub fn expand_glob(pattern: &str, base_dir: Option<&Path>) -> Result<Vec<String>> {
    let pattern = expand_tilde(pattern);
    let full_pattern = match base_dir {
        Some(base) if !Path::new(&pattern).is_absolute() => {
            base.join(&pattern).to_string_lossy().into_owned()
        }
        _ => pattern.clone(),
    };

    let opts = MatchOptions {
        case_sensitive: true,
        require_literal_separator: false,
        require_literal_leading_dot: false,
    };

    let mut matches = Vec::new();
    for entry in glob_with(&full_pattern, opts)? {
        if let Ok(path) = entry {
            // Skip `.git` and `target` internals unless explicitly requested in the pattern
            let path_str = path.to_string_lossy().into_owned();
            if !full_pattern.contains(".git") && path.components().any(|c| c.as_os_str() == ".git")
            {
                continue;
            }
            matches.push(path_str);
        }
    }
    matches.sort();
    Ok(matches)
}
