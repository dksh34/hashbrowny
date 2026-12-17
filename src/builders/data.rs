//! Pure-English Spreadsheets, Aggregations & SQLite Database Engine (`src/builders/data.rs`)
//!
//! Zero raw SQL strings or external C bindings:
//! - RFC-4180 CSV & JSONL readers/writers with automatic scalar inference
//! - Object pipeline `group by` and `calculate sum|average|minimum|maximum|count` transforms
//! - Pure-English SQLite CRUD backed by `sqlite3 -json` (or `HSB_SQLITE_BIN`) with strict
//!   identifier validation and parameterized literal escaping.

use crate::engine::value::{parse_records_from_json_str, StreamRecord, Value};
use crate::grammar::ast::CompareOp;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFunc {
    Sum,
    Average,
    Minimum,
    Maximum,
    Count,
}

impl AggFunc {
    pub fn as_str(self) -> &'static str {
        match self {
            AggFunc::Sum => "sum",
            AggFunc::Average => "average",
            AggFunc::Minimum => "minimum",
            AggFunc::Maximum => "maximum",
            AggFunc::Count => "count",
        }
    }
}

// ============================================================================
// 1. RFC-4180 CSV & JSONL Spreadsheets
// ============================================================================

pub fn read_spreadsheet(path: &Path) -> Result<Vec<StreamRecord>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read spreadsheet '{}'", path.display()))?;
    let rows = parse_csv_rows(&raw)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let headers = &rows[0];
    let mut records = Vec::with_capacity(rows.len().saturating_sub(1));
    for row in rows.iter().skip(1) {
        let mut rec = StreamRecord::new();
        for (idx, h) in headers.iter().enumerate() {
            let cell = row.get(idx).map(String::as_str).unwrap_or("");
            rec.insert(h.clone(), infer_scalar(cell));
        }
        records.push(rec);
    }
    Ok(records)
}

pub fn save_as_spreadsheet(records: &[StreamRecord], path: &Path) -> Result<usize> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut cols_set = BTreeSet::new();
    for r in records {
        for k in r.keys() {
            cols_set.insert(k.clone());
        }
    }
    let headers: Vec<String> = cols_set.into_iter().collect();

    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("Failed to write spreadsheet '{}'", path.display()))?;

    if !headers.is_empty() {
        let hdr_line: Vec<String> = headers.iter().map(|h| escape_csv_cell(h)).collect();
        writeln!(f, "{}", hdr_line.join(","))?;
    }

    for rec in records {
        let row: Vec<String> = headers
            .iter()
            .map(|h| {
                let val_str = rec.get(h).map(|v| v.to_string()).unwrap_or_default();
                escape_csv_cell(&val_str)
            })
            .collect();
        writeln!(f, "{}", row.join(","))?;
    }
    Ok(records.len())
}

pub fn read_json_lines(path: &Path) -> Result<Vec<StreamRecord>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read JSON lines file '{}'", path.display()))?;
    let mut records = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let jv: serde_json::Value = serde_json::from_str(trimmed)
            .with_context(|| format!("Invalid JSON on line {} of '{}'", idx + 1, path.display()))?;
        match jv {
            serde_json::Value::Object(obj) => {
                let mut rec = StreamRecord::new();
                for (k, v) in obj {
                    rec.insert(k, Value::from_json(&v));
                }
                records.push(rec);
            }
            other => {
                let mut rec = StreamRecord::new();
                rec.insert("value".to_string(), Value::from_json(&other));
                records.push(rec);
            }
        }
    }
    Ok(records)
}

pub fn save_as_json_lines(records: &[StreamRecord], path: &Path) -> Result<usize> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("Failed to write JSON lines '{}'", path.display()))?;

    for rec in records {
        let obj: serde_json::Map<String, serde_json::Value> = rec
            .iter()
            .map(|(k, v)| (k.clone(), v.to_json()))
            .collect();
        writeln!(f, "{}", serde_json::to_string(&serde_json::Value::Object(obj))?)?;
    }
    Ok(records.len())
}

fn parse_csv_rows(raw: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut cur_row = Vec::new();
    let mut cur_field = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if in_quotes {
            if c == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    cur_field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                continue;
            }
            cur_field.push(c);
            i += 1;
            continue;
        }

        match c {
            '"' if cur_field.is_empty() => {
                in_quotes = true;
                i += 1;
            }
            ',' => {
                cur_row.push(std::mem::take(&mut cur_field));
                i += 1;
            }
            '\r' => {
                if i + 1 < chars.len() && chars[i + 1] == '\n' {
                    i += 1;
                }
                cur_row.push(std::mem::take(&mut cur_field));
                rows.push(std::mem::take(&mut cur_row));
                i += 1;
            }
            '\n' => {
                cur_row.push(std::mem::take(&mut cur_field));
                rows.push(std::mem::take(&mut cur_row));
                i += 1;
            }
            other => {
                cur_field.push(other);
                i += 1;
            }
        }
    }

    if in_quotes {
        bail!("Unterminated quoted CSV field");
    }
    if !cur_field.is_empty() || !cur_row.is_empty() {
        cur_row.push(cur_field);
        rows.push(cur_row);
    }
    Ok(rows)
}

fn escape_csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn infer_scalar(raw: &str) -> Value {
    let t = raw.trim();
    if t.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if t.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if let Ok(i) = t.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(f) = t.parse::<f64>() {
        return Value::Float(f);
    }
    Value::String(raw.to_string())
}

// ============================================================================
// 2. Object Pipeline Aggregations (`group by`, `calculate ...`)
// ============================================================================

pub fn group_records_by(records: &[StreamRecord], field: &str) -> Vec<StreamRecord> {
    let mut order: Vec<String> = Vec::new();
    let mut buckets: BTreeMap<String, Vec<StreamRecord>> = BTreeMap::new();

    for rec in records {
        let key = rec
            .get(field)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string());
        if !buckets.contains_key(&key) {
            order.push(key.clone());
        }
        buckets.entry(key).or_default().push(rec.clone());
    }

    order
        .into_iter()
        .map(|key| {
            let group_items = buckets.remove(&key).unwrap_or_default();
            let count = group_items.len() as i64;
            let val_list: Vec<Value> = group_items.into_iter().map(Value::Map).collect();
            let mut out = StreamRecord::new();
            out.insert(field.to_string(), infer_scalar(&key));
            out.insert("count".to_string(), Value::Int(count));
            out.insert("items".to_string(), Value::List(val_list));
            out
        })
        .collect()
}

pub fn calculate_aggregation(
    records: &[StreamRecord],
    func: AggFunc,
    field: &str,
    group_by: Option<&str>,
) -> Vec<StreamRecord> {
    match group_by {
        Some(gfield) => {
            let mut order: Vec<String> = Vec::new();
            let mut buckets: BTreeMap<String, Vec<&StreamRecord>> = BTreeMap::new();
            for rec in records {
                let gval = rec
                    .get(gfield)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string());
                if !buckets.contains_key(&gval) {
                    order.push(gval.clone());
                }
                buckets.entry(gval).or_default().push(rec);
            }
            order
                .into_iter()
                .map(|gval| {
                    let grp = buckets.remove(&gval).unwrap_or_default();
                    let mut out = compute_bucket_agg(&grp, func, field);
                    out.insert(gfield.to_string(), infer_scalar(&gval));
                    out
                })
                .collect()
        }
        None => {
            let all: Vec<&StreamRecord> = records.iter().collect();
            vec![compute_bucket_agg(&all, func, field)]
        }
    }
}

fn compute_bucket_agg(rows: &[&StreamRecord], func: AggFunc, field: &str) -> StreamRecord {
    let nums: Vec<f64> = rows
        .iter()
        .filter_map(|r| r.get(field).and_then(|v| v.as_comparable_number()))
        .collect();
    let count = if matches!(func, AggFunc::Count) {
        rows.iter()
            .filter(|r| r.get(field).is_some_and(|v| !matches!(v, Value::Null)))
            .count() as i64
    } else {
        nums.len() as i64
    };

    let result_val = match func {
        AggFunc::Count => Value::Int(count),
        AggFunc::Sum => {
            let s: f64 = nums.iter().sum();
            number_to_value(s)
        }
        AggFunc::Average => {
            if nums.is_empty() {
                Value::Float(0.0)
            } else {
                let avg = nums.iter().sum::<f64>() / (nums.len() as f64);
                Value::Float((avg * 10000.0).round() / 10000.0)
            }
        }
        AggFunc::Minimum => nums
            .iter()
            .copied()
            .reduce(f64::min)
            .map(number_to_value)
            .unwrap_or(Value::Null),
        AggFunc::Maximum => nums
            .iter()
            .copied()
            .reduce(f64::max)
            .map(number_to_value)
            .unwrap_or(Value::Null),
    };

    let mut rec = StreamRecord::new();
    rec.insert("metric".to_string(), Value::String(func.as_str().to_string()));
    rec.insert("field".to_string(), Value::String(field.to_string()));
    rec.insert("value".to_string(), result_val);
    rec.insert("count".to_string(), Value::Int(count));
    rec
}

fn number_to_value(n: f64) -> Value {
    if n.fract() == 0.0 && n >= (i64::MIN as f64) && n <= (i64::MAX as f64) {
        Value::Int(n as i64)
    } else {
        Value::Float(n)
    }
}

// ============================================================================
// 3. Pure-English SQLite Engine (Zero Raw SQL Strings Required)
// ============================================================================

fn sqlite_bin() -> String {
    std::env::var("HSB_SQLITE_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "sqlite3.exe".to_string()
            } else {
                "sqlite3".to_string()
            }
        })
}

fn sanitize_ident(ident: &str) -> Result<&str> {
    let trimmed = ident.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        || trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        bail!(
            "Invalid database identifier '{}': only letters, digits, and underscores are allowed",
            ident
        );
    }
    Ok(trimmed)
}

fn sql_literal(val: &Value) -> String {
    match val {
        Value::Null => "NULL".to_string(),
        Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

fn build_sql_where(filter: Option<(&str, CompareOp, &Value)>) -> Result<String> {
    let Some((col_raw, op, val)) = filter else {
        return Ok(String::new());
    };
    let col = sanitize_ident(col_raw)?;
    let lit = sql_literal(val);
    let clause = match op {
        CompareOp::Eq => format!("\"{}\" = {}", col, lit),
        CompareOp::NotEq => format!("\"{}\" != {}", col, lit),
        CompareOp::Gt => format!("\"{}\" > {}", col, lit),
        CompareOp::Gte => format!("\"{}\" >= {}", col, lit),
        CompareOp::Lt => format!("\"{}\" < {}", col, lit),
        CompareOp::Lte => format!("\"{}\" <= {}", col, lit),
        CompareOp::Contains => {
            let escaped = val.to_string().replace('\'', "''").replace('%', "\\%");
            format!("\"{}\" LIKE '%{}%' ESCAPE '\\'", col, escaped)
        }
        CompareOp::StartsWith => {
            let escaped = val.to_string().replace('\'', "''").replace('%', "\\%");
            format!("\"{}\" LIKE '{}%' ESCAPE '\\'", col, escaped)
        }
        CompareOp::EndsWith => {
            let escaped = val.to_string().replace('\'', "''").replace('%', "\\%");
            format!("\"{}\" LIKE '%{}' ESCAPE '\\'", col, escaped)
        }
    };
    Ok(format!(" WHERE {}", clause))
}

fn run_sqlite(db_path: &Path, sql: &str, json_output: bool) -> Result<String> {
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let bin = sqlite_bin();
    let mut cmd = Command::new(&bin);
    if json_output {
        cmd.arg("-json");
    }
    cmd.arg(db_path).arg(sql);

    let out = cmd.output().with_context(|| {
        format!(
            "Failed to execute '{}' for database '{}'. Ensure SQLite CLI (`sqlite3`) is installed.",
            bin,
            db_path.display()
        )
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("Database operation failed: {}", err));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn db_create_table(db_path: &Path, table: &str, columns: &[String]) -> Result<()> {
    let tbl = sanitize_ident(table)?;
    if columns.is_empty() {
        bail!("Cannot create table '{}' with zero columns", tbl);
    }
    let mut col_defs = Vec::with_capacity(columns.len());
    for raw_col in columns {
        let mut parts = raw_col.split_whitespace();
        let name = sanitize_ident(parts.next().unwrap_or(""))?;
        let col_type = match parts.next().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("int" | "integer" | "whole") => "INTEGER",
            Some("float" | "real" | "number" | "decimal") => "REAL",
            Some("bool" | "boolean") => "INTEGER",
            _ => "TEXT",
        };
        col_defs.push(format!("\"{}\" {}", name, col_type));
    }
    let stmt = format!("CREATE TABLE IF NOT EXISTS \"{}\" ({});", tbl, col_defs.join(", "));
    run_sqlite(db_path, &stmt, false)?;
    Ok(())
}

pub fn db_insert_row(db_path: &Path, table: &str, row: &BTreeMap<String, Value>) -> Result<()> {
    let tbl = sanitize_ident(table)?;
    if row.is_empty() {
        bail!("Cannot insert an empty row into '{}'", tbl);
    }
    let mut cols = Vec::with_capacity(row.len());
    let mut vals = Vec::with_capacity(row.len());
    for (k, v) in row {
        let safe_k = sanitize_ident(k)?;
        cols.push(format!("\"{}\"", safe_k));
        vals.push(sql_literal(v));
    }
    let stmt = format!(
        "INSERT INTO \"{}\" ({}) VALUES ({});",
        tbl,
        cols.join(", "),
        vals.join(", ")
    );
    run_sqlite(db_path, &stmt, false)?;
    Ok(())
}

pub fn db_get_rows(db_path: &Path, table: &str) -> Result<Vec<StreamRecord>> {
    let tbl = sanitize_ident(table)?;
    let stmt = format!("SELECT * FROM \"{}\";", tbl);
    let out = run_sqlite(db_path, &stmt, true)?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_records_from_json_str(trimmed).unwrap_or_default())
}

pub fn db_update_rows(
    db_path: &Path,
    table: &str,
    col: &str,
    val: &Value,
    filter: Option<(&str, CompareOp, &Value)>,
) -> Result<()> {
    let tbl = sanitize_ident(table)?;
    let safe_col = sanitize_ident(col)?;
    let where_clause = build_sql_where(filter)?;
    let stmt = format!(
        "UPDATE \"{}\" SET \"{}\" = {}{};",
        tbl,
        safe_col,
        sql_literal(val),
        where_clause
    );
    run_sqlite(db_path, &stmt, false)?;
    Ok(())
}

pub fn db_delete_rows(
    db_path: &Path,
    table: &str,
    filter: Option<(&str, CompareOp, &Value)>,
) -> Result<()> {
    let tbl = sanitize_ident(table)?;
    let where_clause = build_sql_where(filter)?;
    let stmt = format!("DELETE FROM \"{}\"{};", tbl, where_clause);
    run_sqlite(db_path, &stmt, false)?;
    Ok(())
}
