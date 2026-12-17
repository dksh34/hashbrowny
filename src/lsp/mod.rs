//! Built-in Zero-C-Dependency JSON-RPC Language Server (`hsb lsp`, `src/lsp/mod.rs`)
//!
//! Powered directly by `src/grammar/diagnostics.rs`, `src/grammar/parser.rs`, and
//! `global_registry()` so VS Code, Cursor, and Neovim get live diagnostics, hover
//! documentation, document symbols (`define ...`), and predictive completions.

use crate::grammar::ast::Statement;
use crate::grammar::diagnostics::parse_script_with_diagnostics;
use crate::grammar::registry::{global_registry, predict_next_tokens};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Write};

/// Runs the Hashbrowny Language Server over `stdin` / `stdout`.
pub fn run_lsp_stdio() -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve_lsp(reader, writer)
}

/// Runs the JSON-RPC 2.0 LSP message loop over arbitrary `BufRead` / `Write` streams
/// (enables deterministic end-to-end integration testing).
pub fn serve_lsp<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> Result<()> {
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown_requested = false;

    while let Some(msg) = read_lsp_message(&mut reader)? {
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": 1,
                        "hoverProvider": true,
                        "documentSymbolProvider": true,
                        "completionProvider": {
                            "resolveProvider": false,
                            "triggerCharacters": [" ", "\""]
                        }
                    },
                    "serverInfo": {
                        "name": "hashbrowny-lsp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                if let Some(req_id) = id {
                    write_lsp_response(&mut writer, req_id, result)?;
                }
            }

            "initialized" => {}

            "textDocument/didOpen" => {
                if let Some(td) = params.get("textDocument") {
                    let uri = td
                        .get("uri")
                        .and_then(|u| u.as_str())
                        .unwrap_or("")
                        .to_string();
                    let text = td
                        .get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string();
                    docs.insert(uri.clone(), text.clone());
                    publish_diagnostics(&mut writer, &uri, &text)?;
                }
            }

            "textDocument/didChange" => {
                let uri = params
                    .get("textDocument")
                    .and_then(|td| td.get("uri"))
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(text) = params
                    .get("contentChanges")
                    .and_then(|c| c.as_array())
                    .and_then(|arr| arr.last())
                    .and_then(|item| item.get("text"))
                    .and_then(|t| t.as_str())
                {
                    let owned = text.to_string();
                    docs.insert(uri.clone(), owned.clone());
                    publish_diagnostics(&mut writer, &uri, &owned)?;
                }
            }

            "textDocument/didClose" => {
                if let Some(uri) = params
                    .get("textDocument")
                    .and_then(|td| td.get("uri"))
                    .and_then(|u| u.as_str())
                {
                    docs.remove(uri);
                }
            }

            "textDocument/hover" => {
                let result = handle_hover(&docs, &params);
                if let Some(req_id) = id {
                    write_lsp_response(&mut writer, req_id, result)?;
                }
            }

            "textDocument/documentSymbol" => {
                let result = handle_document_symbols(&docs, &params);
                if let Some(req_id) = id {
                    write_lsp_response(&mut writer, req_id, result)?;
                }
            }

            "textDocument/completion" => {
                let result = handle_completion(&docs, &params);
                if let Some(req_id) = id {
                    write_lsp_response(&mut writer, req_id, result)?;
                }
            }

            "shutdown" => {
                shutdown_requested = true;
                if let Some(req_id) = id {
                    write_lsp_response(&mut writer, req_id, Value::Null)?;
                }
            }

            "exit" => {
                break;
            }

            _ => {
                if let Some(req_id) = id {
                    if shutdown_requested {
                        write_lsp_error(&mut writer, req_id, -32600, "Server is shutting down")?;
                    } else {
                        write_lsp_response(&mut writer, req_id, Value::Null)?;
                    }
                }
            }
        }
    }

    Ok(())
}

pub fn read_lsp_message<R: BufRead>(reader: &mut R) -> Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("Content-Length") {
                content_length = Some(
                    v.trim()
                        .parse::<usize>()
                        .map_err(|_| anyhow!("Invalid LSP Content-Length '{}'", v.trim()))?,
                );
            }
        }
    }

    let len = content_length.ok_or_else(|| anyhow!("Missing LSP Content-Length header"))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let parsed: Value = serde_json::from_slice(&buf)?;
    Ok(Some(parsed))
}

pub fn write_lsp_message<W: Write>(writer: &mut W, payload: &Value) -> Result<()> {
    let body = serde_json::to_string(payload)?;
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()?;
    Ok(())
}

fn write_lsp_response<W: Write>(writer: &mut W, id: Value, result: Value) -> Result<()> {
    write_lsp_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }),
    )
}

fn write_lsp_error<W: Write>(writer: &mut W, id: Value, code: i32, message: &str) -> Result<()> {
    write_lsp_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    )
}

fn publish_diagnostics<W: Write>(writer: &mut W, uri: &str, text: &str) -> Result<()> {
    let diags = match parse_script_with_diagnostics(text) {
        Ok(_) => Vec::new(),
        Err(diag) => {
            let line0 = diag.line.saturating_sub(1);
            let col0 = diag.col.saturating_sub(1);
            let msg = match diag.suggestion {
                Some(ref s) => format!("{}\nDid you mean: `{}`?", diag.message, s),
                None => diag.message.clone(),
            };
            vec![json!({
                "range": {
                    "start": { "line": line0, "character": col0 },
                    "end": { "line": line0, "character": col0 + diag.length.max(1) }
                },
                "severity": 1,
                "source": "hashbrowny",
                "message": msg
            })]
        }
    };

    write_lsp_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": uri,
                "diagnostics": diags
            }
        }),
    )
}

fn handle_hover(docs: &HashMap<String, String>, params: &Value) -> Value {
    let Some((line_text, char_idx)) = extract_line_and_col(docs, params) else {
        return Value::Null;
    };

    let trimmed = line_text.trim().to_ascii_lowercase();
    // Try longest matching command verb first
    let mut best: Option<&crate::grammar::registry::CommandSpec> = None;
    for spec in global_registry() {
        if trimmed.starts_with(spec.verb) && best.is_none_or(|b| spec.verb.len() > b.verb.len()) {
            best = Some(spec);
        }
    }

    // Fallback: match the word right under cursor
    if best.is_none() {
        let word = word_at_col(line_text, char_idx).to_ascii_lowercase();
        best = global_registry()
            .iter()
            .find(|s| s.verb == word || s.verb.split_whitespace().next() == Some(word.as_str()));
    }

    match best {
        Some(spec) => json!({
            "contents": {
                "kind": "markdown",
                "value": format!(
                    "**{}** (`{:?}`)\n\n```hsb\n{}\n```\n\n{}",
                    spec.verb, spec.category, spec.syntax, spec.description
                )
            }
        }),
        None => Value::Null,
    }
}

fn handle_document_symbols(docs: &HashMap<String, String>, params: &Value) -> Value {
    let uri = params
        .get("textDocument")
        .and_then(|td| td.get("uri"))
        .and_then(|u| u.as_str())
        .unwrap_or("");
    let Some(text) = docs.get(uri) else {
        return json!([]);
    };

    let mut symbols = Vec::new();
    if let Ok(prog) = parse_script_with_diagnostics(text) {
        for stmt in &prog.statements {
            if let Statement::DefineFunction { name, params, .. } = stmt {
                let line0 = find_define_line(text, name).unwrap_or(0);
                symbols.push(json!({
                    "name": name,
                    "detail": format!("define {}({})", name, params.join(", ")),
                    "kind": 12,
                    "range": {
                        "start": { "line": line0, "character": 0 },
                        "end": { "line": line0, "character": name.len() + 16 }
                    },
                    "selectionRange": {
                        "start": { "line": line0, "character": 0 },
                        "end": { "line": line0, "character": name.len() + 16 }
                    }
                }));
            }
        }
    }
    Value::Array(symbols)
}

fn handle_completion(docs: &HashMap<String, String>, params: &Value) -> Value {
    let line_prefix = extract_line_and_col(docs, params)
        .map(|(line, col)| {
            let byte_col = line
                .char_indices()
                .nth(col)
                .map(|(idx, _)| idx)
                .unwrap_or(line.len());
            line[..byte_col].to_string()
        })
        .unwrap_or_default();

    let predictions = predict_next_tokens(&line_prefix);
    let mut items: Vec<Value> = predictions
        .into_iter()
        .map(|p| {
            json!({
                "label": p.token,
                "kind": 14,
                "detail": format!("{:?}", p.category),
                "documentation": p.hint
            })
        })
        .collect();

    if items.is_empty() {
        for spec in global_registry() {
            items.push(json!({
                "label": spec.verb,
                "kind": 3,
                "detail": spec.syntax,
                "documentation": spec.description
            }));
        }
    }

    json!({
        "isIncomplete": false,
        "items": items
    })
}

fn extract_line_and_col<'a>(
    docs: &'a HashMap<String, String>,
    params: &Value,
) -> Option<(&'a str, usize)> {
    let uri = params
        .get("textDocument")
        .and_then(|td| td.get("uri"))
        .and_then(|u| u.as_str())?;
    let text = docs.get(uri)?;
    let line_idx = params
        .get("position")
        .and_then(|p| p.get("line"))
        .and_then(|l| l.as_u64())? as usize;
    let col_idx = params
        .get("position")
        .and_then(|p| p.get("character"))
        .and_then(|c| c.as_u64())
        .unwrap_or(0) as usize;
    let line_text = text.lines().nth(line_idx)?;
    Some((line_text, col_idx))
}

fn word_at_col(line: &str, col: usize) -> &str {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    if chars.is_empty() {
        return "";
    }
    let idx = col.min(chars.len().saturating_sub(1));
    let mut start = idx;
    while start > 0 && !chars[start - 1].1.is_whitespace() {
        start -= 1;
    }
    let mut end = idx;
    while end < chars.len() && !chars[end].1.is_whitespace() {
        end += 1;
    }
    let start_byte = chars[start].0;
    let end_byte = if end < chars.len() {
        chars[end].0
    } else {
        line.len()
    };
    &line[start_byte..end_byte]
}

fn find_define_line(text: &str, fn_name: &str) -> Option<usize> {
    for (idx, line) in text.lines().enumerate() {
        let lower = line.trim().to_ascii_lowercase();
        if (lower.starts_with("define ") || lower.starts_with("function "))
            && line.contains(fn_name)
        {
            return Some(idx);
        }
    }
    None
}
