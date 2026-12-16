//! Structured English Lexer (`src/grammar/lexer.rs`)
//!
//! Tokenizes `.hsb` scripts and interactive lines while keeping track of line/column
//! positions and preserving paths, globs (`**/*.rs`), brace patterns (`a_{1..3}.txt`),
//! flags (`-la`), interpolated strings (`"hello {name}"`), and punctuation.

use anyhow::{bail, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// Identifier or English keyword or bare path/flag/glob word
    Word(String),
    /// Double-quoted string (supports `{var}` interpolation)
    DoubleString(String),
    /// Single-quoted literal string (no interpolation)
    SingleString(String),
    Int(i64),
    Float(f64),
    LBracket, // [
    RBracket, // ]
    LBrace,   // {
    RBrace,   // }
    LParen,   // (
    RParen,   // )
    Comma,    // ,
    Colon,    // :
    Plus,     // +
    Minus,    // - (standalone operator; `-la` or `-1` handled contextually)
    Star,     // * (standalone operator; `**/*.rs` is lexed as a Word)
    Slash,    // / (standalone operator; `/usr/bin` is lexed as a Word)
    Percent,  // %
    EqEq,     // ==
    BangEq,   // !=
    GtEq,     // >=
    LtEq,     // <=
    Gt,       // >
    Lt,       // <
    Newline,  // \n or ;
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub col: usize,
}

/// Optional English filler words that can be skipped in command/clause positions.
pub fn is_filler_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "the" | "a" | "an" | "please"
    )
}

pub fn tokenize(input: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1usize;
    let mut col = 1usize;

    while i < chars.len() {
        let c = chars[i];

        // Horizontal whitespace
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            col += 1;
            continue;
        }

        // Line continuation `\` followed by newline
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            i += 2;
            line += 1;
            col = 1;
            continue;
        }

        // Comments: `# ...`
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // Statement terminators: newline or semicolon
        if c == '\n' || c == ';' {
            tokens.push(Token {
                kind: TokenKind::Newline,
                line,
                col,
            });
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            i += 1;
            continue;
        }

        // Double-quoted string
        if c == '"' {
            let start_line = line;
            let start_col = col;
            i += 1;
            col += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    match next {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        '{' => {
                            s.push('\\');
                            s.push('{');
                        }
                        '}' => {
                            s.push('\\');
                            s.push('}');
                        }
                        other => {
                            s.push('\\');
                            s.push(other);
                        }
                    }
                    i += 2;
                    col += 2;
                    continue;
                }
                if ch == '"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if ch == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                s.push(ch);
                i += 1;
            }
            if !closed {
                bail!(
                    "Unterminated double-quoted string starting at line {}, col {}",
                    start_line,
                    start_col
                );
            }
            tokens.push(Token {
                kind: TokenKind::DoubleString(s),
                line: start_line,
                col: start_col,
            });
            continue;
        }

        // Single-quoted raw string
        if c == '\'' {
            let start_line = line;
            let start_col = col;
            i += 1;
            col += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\'' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if ch == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                s.push(ch);
                i += 1;
            }
            if !closed {
                bail!(
                    "Unterminated single-quoted string starting at line {}, col {}",
                    start_line,
                    start_col
                );
            }
            tokens.push(Token {
                kind: TokenKind::SingleString(s),
                line: start_line,
                col: start_col,
            });
            continue;
        }

        // Two-character comparison operators
        if i + 1 < chars.len() {
            let pair = (c, chars[i + 1]);
            let matched = match pair {
                ('=', '=') => Some(TokenKind::EqEq),
                ('!', '=') => Some(TokenKind::BangEq),
                ('>', '=') => Some(TokenKind::GtEq),
                ('<', '=') => Some(TokenKind::LtEq),
                _ => None,
            };
            if let Some(kind) = matched {
                tokens.push(Token { kind, line, col });
                i += 2;
                col += 2;
                continue;
            }
        }

        // Single-character delimiters & standalone operators
        // Note: `/`, `*`, `-` can begin paths/globs/flags (`/usr/bin`, `**/*.rs`, `-la`)
        // when immediately followed by path/word characters without whitespace!
        match c {
            '[' => {
                tokens.push(Token {
                    kind: TokenKind::LBracket,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            ']' => {
                tokens.push(Token {
                    kind: TokenKind::RBracket,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '{' => {
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '}' => {
                tokens.push(Token {
                    kind: TokenKind::RBrace,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            ')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            ',' => {
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            ':' => {
                tokens.push(Token {
                    kind: TokenKind::Colon,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '+' => {
                tokens.push(Token {
                    kind: TokenKind::Plus,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '%' => {
                tokens.push(Token {
                    kind: TokenKind::Percent,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '>' => {
                tokens.push(Token {
                    kind: TokenKind::Gt,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '<' => {
                tokens.push(Token {
                    kind: TokenKind::Lt,
                    line,
                    col,
                });
                i += 1;
                col += 1;
                continue;
            }
            '-' => {
                let next = chars.get(i + 1).copied();
                if matches!(next, None | Some(' ') | Some('\t') | Some('\n') | Some('\r')) {
                    tokens.push(Token {
                        kind: TokenKind::Minus,
                        line,
                        col,
                    });
                    i += 1;
                    col += 1;
                    continue;
                }
            }
            '*' => {
                let next = chars.get(i + 1).copied();
                if matches!(next, None | Some(' ') | Some('\t') | Some('\n') | Some('\r')) {
                    tokens.push(Token {
                        kind: TokenKind::Star,
                        line,
                        col,
                    });
                    i += 1;
                    col += 1;
                    continue;
                }
            }
            '/' => {
                let next = chars.get(i + 1).copied();
                if matches!(next, None | Some(' ') | Some('\t') | Some('\n') | Some('\r')) {
                    tokens.push(Token {
                        kind: TokenKind::Slash,
                        line,
                        col,
                    });
                    i += 1;
                    col += 1;
                    continue;
                }
            }
            _ => {}
        }

        // Numbers (integers or floats, optionally negative like `-42`)
        if c.is_ascii_digit()
            || (c == '-' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit()))
        {
            let start_col = col;
            let start_i = i;
            if c == '-' {
                i += 1;
                col += 1;
            }
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
                col += 1;
            }
            let mut is_float = false;
            if i + 1 < chars.len()
                && chars[i] == '.'
                && chars[i + 1].is_ascii_digit()
                // Make sure it's not `1..3` brace range!
                && chars.get(i + 1) != Some(&'.')
            {
                is_float = true;
                i += 1;
                col += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
            }
            // If immediately followed by path/word chars (e.g. `2>&1` or `127.0.0.1` or `01_init.hsb`), lex as Word!
            if i < chars.len() && is_word_continue_char(chars[i]) {
                while i < chars.len() && is_word_continue_char(chars[i]) {
                    if chars[i] == '{' {
                        // consume inline brace expansion inside bare word e.g. `file_{1..3}.txt`
                        while i < chars.len() && chars[i] != '}' && !chars[i].is_whitespace() {
                            i += 1;
                            col += 1;
                        }
                        if i < chars.len() && chars[i] == '}' {
                            i += 1;
                            col += 1;
                        }
                    } else {
                        i += 1;
                        col += 1;
                    }
                }
                let s: String = chars[start_i..i].iter().collect();
                tokens.push(Token {
                    kind: TokenKind::Word(s),
                    line,
                    col: start_col,
                });
                continue;
            }

            let num_str: String = chars[start_i..i].iter().collect();
            if is_float {
                let val: f64 = num_str.parse()?;
                tokens.push(Token {
                    kind: TokenKind::Float(val),
                    line,
                    col: start_col,
                });
            } else {
                let val: i64 = num_str.parse()?;
                tokens.push(Token {
                    kind: TokenKind::Int(val),
                    line,
                    col: start_col,
                });
            }
            continue;
        }

        // Words, identifiers, bare paths (`./foo/bar.txt`, `**/*.rs`), inline brace words (`src/{a,b}.rs`), flags (`--help`)
        let start_col = col;
        let mut word = String::new();
        while i < chars.len() {
            let ch = chars[i];
            // Inline brace group attached directly to a word (`file_{1..3}.txt` or `src/{os,engine}/mod.rs`)
            if ch == '{' && !word.is_empty() {
                word.push(ch);
                i += 1;
                col += 1;
                while i < chars.len() && chars[i] != '}' && chars[i] != '\n' {
                    word.push(chars[i]);
                    i += 1;
                    col += 1;
                }
                if i < chars.len() && chars[i] == '}' {
                    word.push('}');
                    i += 1;
                    col += 1;
                }
                continue;
            }
            if is_word_continue_char(ch) {
                word.push(ch);
                i += 1;
                col += 1;
            } else {
                break;
            }
        }

        if word.is_empty() {
            bail!(
                "Unexpected character '{}' at line {}, col {}",
                c,
                line,
                col
            );
        }

        // Support `note: ...` pure-English line comment!
        if word.eq_ignore_ascii_case("note") && chars.get(i) == Some(&':') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        tokens.push(Token {
            kind: TokenKind::Word(word),
            line,
            col: start_col,
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        line,
        col,
    });
    Ok(tokens)
}

fn is_word_continue_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || matches!(
            ch,
            '_' | '-' | '.' | '/' | '*' | '?' | '~' | '=' | '@' | '$' | '+'
        )
}
