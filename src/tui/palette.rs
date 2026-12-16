//! VS Code-Style Fuzzy Command Palette & Template Tab-Stops (`src/tui/palette.rs`)
//!
//! Indexes every `CommandSpec` from `grammar::registry::global_registry()`,
//! user-defined functions (`define ...`), and installed `hashbrowny.toml` / `~/.hsb/packages/`
//! modules. Selecting an entry inserts its structured English template and tracks
//! interactive `Tab` / `Shift+Tab` `<placeholder>` tab-stops.

use crate::engine::Engine;
use crate::grammar::registry::{global_registry, CommandCategory};
use crate::pkg::list_installed_modules;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub verb: String,
    pub badge: String,
    pub syntax: String,
    pub description: String,
    pub category: CommandCategory,
    pub is_dynamic: bool,
}

impl PaletteEntry {
    pub fn category_badge(cat: CommandCategory) -> &'static str {
        match cat {
            CommandCategory::Core => "Core",
            CommandCategory::TextStream => "Text",
            CommandCategory::ObjectPipeline => "Objects",
            CommandCategory::Filesystem => "Filesystem",
            CommandCategory::JobControl => "Jobs",
            CommandCategory::SystemBuilder => "Builders",
            CommandCategory::PackageManager => "Packages",
            CommandCategory::Interop => "Interop",
            CommandCategory::LegacyShim => "Shims",
            CommandCategory::ControlFlow => "Control",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PaletteIndex {
    entries: Vec<PaletteEntry>,
}

impl PaletteIndex {
    pub fn build(engine: &Engine) -> Self {
        let mut entries = Vec::new();

        // 1. All static grammar registry commands
        for spec in global_registry() {
            let badge = if spec.verb.contains("powershell") {
                "Windows".to_string()
            } else if matches!(spec.verb, "mdfind" | "defaults" | "caffeinate" | "say" | "open") {
                "macOS/Shim".to_string()
            } else {
                PaletteEntry::category_badge(spec.category).to_string()
            };
            entries.push(PaletteEntry {
                verb: spec.verb.to_string(),
                badge,
                syntax: spec.syntax.to_string(),
                description: spec.description.to_string(),
                category: spec.category,
                is_dynamic: false,
            });
        }

        // 2. User-defined Hashbrowny functions in active Engine scope
        for (fn_name, params) in engine.function_signatures() {
            let syntax = if params.is_empty() {
                format!("call {}", fn_name)
            } else {
                let param_list: Vec<String> =
                    params.iter().map(|p| format!("<{}>", p)).collect();
                format!("call {} with {}", fn_name, param_list.join(", "))
            };
            entries.push(PaletteEntry {
                verb: format!("call {}", fn_name),
                badge: "User Fn".to_string(),
                syntax,
                description: format!("User-defined function `{}`", fn_name),
                category: CommandCategory::ControlFlow,
                is_dynamic: true,
            });
        }

        // 3. Installed Hashbrowny modules (~/.hsb/packages & hashbrowny.toml)
        for mod_name in list_installed_modules(&engine.cwd) {
            entries.push(PaletteEntry {
                verb: format!("load module \"{}\"", mod_name),
                badge: "Module".to_string(),
                syntax: format!("load module \"{}\"", mod_name),
                description: format!("Load installed Hashbrowny module `{}`", mod_name),
                category: CommandCategory::PackageManager,
                is_dynamic: true,
            });
        }

        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[PaletteEntry] {
        &self.entries
    }

    /// Fuzzy-searches entries across verb, syntax, badge, and description, sorted best-first.
    pub fn search(&self, query: &str) -> Vec<&PaletteEntry> {
        let q = query.trim();
        if q.is_empty() {
            return self.entries.iter().collect();
        }

        let mut scored: Vec<(i32, &PaletteEntry)> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let verb_score = fuzzy_score(q, &entry.verb).map(|s| s + 40);
                let badge_score = fuzzy_score(q, &entry.badge).map(|s| s + 15);
                let syntax_score = fuzzy_score(q, &entry.syntax).map(|s| s + 10);
                let desc_score = fuzzy_score(q, &entry.description);
                let best = [verb_score, badge_score, syntax_score, desc_score]
                    .into_iter()
                    .flatten()
                    .max()?;
                Some((best, entry))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.verb.cmp(&b.1.verb)));
        scored.into_iter().map(|(_, e)| e).collect()
    }
}

/// Fast subsequence fuzzy scorer with prefix, consecutive-character, and word-boundary bonuses.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.to_ascii_lowercase().chars().collect();
    if q_chars.is_empty() {
        return Some(0);
    }
    let c_chars: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
    if q_chars.len() > c_chars.len() {
        return None;
    }

    let mut qi = 0usize;
    let mut score: i32 = 0;
    let mut consecutive: i32 = 0;
    let mut first_match_idx: Option<usize> = None;

    for (ci, &ch) in c_chars.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            if first_match_idx.is_none() {
                first_match_idx = Some(ci);
            }
            score += 10;
            if consecutive > 0 {
                score += consecutive * 6;
            }
            if ci == 0
                || matches!(
                    c_chars[ci - 1],
                    ' ' | '_' | '-' | '/' | '.' | '"' | '<' | ':'
                )
            {
                score += 12;
            }
            consecutive += 1;
            qi += 1;
        } else {
            consecutive = 0;
        }
    }

    if qi != q_chars.len() {
        return None;
    }

    if first_match_idx == Some(0) {
        score += 20;
    }
    // Slight preference for tighter candidates
    score -= (c_chars.len() as i32 - q_chars.len() as i32).min(25);
    Some(score)
}

/// Tracks `<placeholder>` tab-stops inside an inserted command template.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabStopState {
    /// Byte spans `(start, end)` inclusive of `<...>` in the current input buffer.
    pub spans: Vec<(usize, usize)>,
    pub active: usize,
}

impl TabStopState {
    /// Extracts primary template branch (splitting on `" | "`) and indexes all `<...>` spans.
    pub fn from_template(syntax: &str) -> (String, Self) {
        let primary = syntax
            .split(" | ")
            .next()
            .unwrap_or(syntax)
            .trim()
            .to_string();

        let spans = find_placeholder_spans(&primary);
        (
            primary,
            Self {
                spans,
                active: 0,
            },
        )
    }

    pub fn is_active(&self) -> bool {
        !self.spans.is_empty() && self.active < self.spans.len()
    }

    pub fn clear(&mut self) {
        self.spans.clear();
        self.active = 0;
    }

    pub fn active_span(&self) -> Option<(usize, usize)> {
        self.spans.get(self.active).copied()
    }

    pub fn next(&mut self) -> Option<(usize, usize)> {
        if self.spans.is_empty() {
            return None;
        }
        self.active = (self.active + 1) % self.spans.len();
        self.active_span()
    }

    pub fn prev(&mut self) -> Option<(usize, usize)> {
        if self.spans.is_empty() {
            return None;
        }
        if self.active == 0 {
            self.active = self.spans.len() - 1;
        } else {
            self.active -= 1;
        }
        self.active_span()
    }

    /// Replaces the currently active `<placeholder>` span inside `buffer` with `replacement`,
    /// shifts all downstream spans, removes the completed stop, and returns the updated cursor byte offset.
    pub fn replace_active(&mut self, buffer: &mut String, replacement: &str) -> Option<usize> {
        let (start, end) = self.active_span()?;
        if end > buffer.len() || start > end {
            self.clear();
            return None;
        }
        let old_len = end - start;
        buffer.replace_range(start..end, replacement);
        let delta = replacement.len() as isize - old_len as isize;

        self.spans.remove(self.active);
        for (s, e) in self.spans.iter_mut().skip(self.active) {
            *s = (*s as isize + delta).max(0) as usize;
            *e = (*e as isize + delta).max(0) as usize;
        }
        if self.active >= self.spans.len() {
            self.active = 0;
        }
        Some(start + replacement.len())
    }
}

fn find_placeholder_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel_end) = text[i + 1..].find('>') {
                let end = i + 1 + rel_end + 1;
                spans.push((i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    spans
}
