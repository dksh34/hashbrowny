//! Runtime Value Representation (`src/engine/value.rs`)

use crate::grammar::ast::{BinaryOp, CompareOp};
use anyhow::{bail, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type StreamRecord = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
    Null,
}

impl Value {
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::String(s) => !s.is_empty() && s != "false" && s != "0",
            Value::Int(n) => *n != 0,
            Value::Float(f) => *f != 0.0,
            Value::Bool(b) => *b,
            Value::List(v) => !v.is_empty(),
            Value::Map(m) => !m.is_empty(),
            Value::Null => false,
        }
    }

    pub fn as_int(&self) -> Result<i64> {
        match self {
            Value::Int(n) => Ok(*n),
            Value::Float(f) => Ok(*f as i64),
            Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
            Value::String(s) => s
                .trim()
                .parse::<i64>()
                .map_err(|_| anyhow::anyhow!("Cannot convert '{}' to integer", s)),
            other => bail!("Cannot convert {} to integer", other),
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Int(n) => Some(*n as f64),
            Value::Float(f) => Some(*f),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn length(&self) -> usize {
        match self {
            Value::String(s) => s.chars().count(),
            Value::List(l) => l.len(),
            Value::Map(m) => m.len(),
            Value::Null => 0,
            _ => self.to_string().len(),
        }
    }

    pub fn index(&self, idx: &Value) -> Result<Value> {
        match self {
            Value::List(items) => {
                let i = idx.as_int()?;
                let resolved = if i < 0 {
                    (items.len() as i64) + i
                } else {
                    i
                };
                if resolved < 0 || (resolved as usize) >= items.len() {
                    Ok(Value::Null)
                } else {
                    Ok(items[resolved as usize].clone())
                }
            }
            Value::Map(map) => {
                let k = idx.to_string();
                Ok(map.get(&k).cloned().unwrap_or(Value::Null))
            }
            Value::String(s) => {
                let i = idx.as_int()?;
                let chars: Vec<char> = s.chars().collect();
                let resolved = if i < 0 {
                    (chars.len() as i64) + i
                } else {
                    i
                };
                if resolved < 0 || (resolved as usize) >= chars.len() {
                    Ok(Value::Null)
                } else {
                    Ok(Value::String(chars[resolved as usize].to_string()))
                }
            }
            other => bail!("Cannot index into value '{}'", other),
        }
    }

    pub fn into_items(self) -> Vec<(Option<String>, Value)> {
        match self {
            Value::List(v) => v.into_iter().map(|x| (None, x)).collect(),
            Value::Map(m) => m
                .into_iter()
                .map(|(k, v)| (Some(k), v))
                .collect(),
            Value::String(s) => {
                if s.is_empty() {
                    Vec::new()
                } else if s.contains('\n') {
                    s.lines()
                        .map(|l| (None, Value::String(l.to_string())))
                        .collect()
                } else {
                    vec![(None, Value::String(s))]
                }
            }
            Value::Null => Vec::new(),
            other => vec![(None, other)],
        }
    }

    pub fn binary_op(&self, op: BinaryOp, right: &Value) -> Result<Value> {
        match (self, right) {
            (Value::Int(a), Value::Int(b)) => match op {
                BinaryOp::Add => Ok(Value::Int(a.wrapping_add(*b))),
                BinaryOp::Sub => Ok(Value::Int(a.wrapping_sub(*b))),
                BinaryOp::Mul => Ok(Value::Int(a.wrapping_mul(*b))),
                BinaryOp::Div => {
                    if *b == 0 {
                        bail!("Division by zero");
                    }
                    Ok(Value::Int(a / b))
                }
                BinaryOp::Mod => {
                    if *b == 0 {
                        bail!("Modulo by zero");
                    }
                    Ok(Value::Int(a % b))
                }
            },
            (Value::List(a), Value::List(b)) if op == BinaryOp::Add => {
                let mut out = a.clone();
                out.extend(b.iter().cloned());
                Ok(Value::List(out))
            }
            _ => {
                if op == BinaryOp::Add
                    && (matches!(self, Value::String(_)) || matches!(right, Value::String(_)))
                {
                    // Check if both are numeric strings? No, if at least one is explicitly String and not numeric op, check float fallback only for non-Add or if both parse as numbers?
                    // In scripting languages: `"port: " + 8080` -> `"port: 8080"`, whereas `set x to "10"; x + 5` -> if string isn't pure number, concat!
                    if let (Ok(ai), Ok(bi)) = (self.as_int(), right.as_int()) {
                        if !matches!(self, Value::String(_)) || !matches!(right, Value::String(_)) {
                            // Keep string concat if either is non-numeric string; if one is String("10") and Int(5), let's see:
                            let s_is_num = match self {
                                Value::String(s) => s.trim().parse::<i64>().is_ok(),
                                _ => true,
                            };
                            let r_is_num = match right {
                                Value::String(s) => s.trim().parse::<i64>().is_ok(),
                                _ => true,
                            };
                            if s_is_num && r_is_num {
                                return Ok(Value::Int(ai + bi));
                            }
                        }
                    }
                    return Ok(Value::String(format!("{}{}", self, right)));
                }

                if let (Some(af), Some(bf)) = (self.as_float(), right.as_float()) {
                    let res = match op {
                        BinaryOp::Add => af + bf,
                        BinaryOp::Sub => af - bf,
                        BinaryOp::Mul => af * bf,
                        BinaryOp::Div => {
                            if bf == 0.0 {
                                bail!("Division by zero");
                            }
                            af / bf
                        }
                        BinaryOp::Mod => {
                            if bf == 0.0 {
                                bail!("Modulo by zero");
                            }
                            af % bf
                        }
                    };
                    // Return Int if both were int-like and exact
                    if res.fract() == 0.0
                        && !matches!(self, Value::Float(_))
                        && !matches!(right, Value::Float(_))
                    {
                        return Ok(Value::Int(res as i64));
                    }
                    return Ok(Value::Float(res));
                }

                bail!(
                    "Unsupported arithmetic operation {:?} between '{}' and '{}'",
                    op,
                    self,
                    right
                )
            }
        }
    }

    pub fn compare(&self, op: CompareOp, right: &Value) -> bool {
        match op {
            CompareOp::Contains => match self {
                Value::List(items) => items
                    .iter()
                    .any(|item| item.compare(CompareOp::Eq, right)),
                Value::Map(map) => map.contains_key(&right.to_string()),
                _ => self.to_string().contains(&right.to_string()),
            },
            CompareOp::StartsWith => self.to_string().starts_with(&right.to_string()),
            CompareOp::EndsWith => self.to_string().ends_with(&right.to_string()),
            CompareOp::Eq => {
                if let (Some(a), Some(b)) = (self.as_comparable_number(), right.as_comparable_number()) {
                    if !matches!(self, Value::Bool(_)) && !matches!(right, Value::Bool(_)) {
                        return (a - b).abs() < f64::EPSILON;
                    }
                }
                match (self, right) {
                    (Value::List(a), Value::List(b)) => a == b,
                    (Value::Map(a), Value::Map(b)) => a == b,
                    (Value::Null, Value::Null) => true,
                    (Value::Null, _) | (_, Value::Null) => false,
                    _ => self.to_string() == right.to_string(),
                }
            }
            CompareOp::NotEq => !self.compare(CompareOp::Eq, right),
            CompareOp::Gt | CompareOp::Gte | CompareOp::Lt | CompareOp::Lte => {
                if let (Some(a), Some(b)) = (self.as_comparable_number(), right.as_comparable_number()) {
                    match op {
                        CompareOp::Gt => a > b,
                        CompareOp::Gte => a >= b,
                        CompareOp::Lt => a < b,
                        CompareOp::Lte => a <= b,
                        _ => unreachable!(),
                    }
                } else {
                    let a = self.to_string();
                    let b = right.to_string();
                    match op {
                        CompareOp::Gt => a > b,
                        CompareOp::Gte => a >= b,
                        CompareOp::Lt => a < b,
                        CompareOp::Lte => a <= b,
                        _ => unreachable!(),
                    }
                }
            }
        }
    }

    /// Resolves numeric values OR human-readable byte sizes (`"500mb"`, `"1.5gb"`, `"256kb"`).
    pub fn as_comparable_number(&self) -> Option<f64> {
        if let Some(f) = self.as_float() {
            return Some(f);
        }
        if let Value::String(s) = self {
            if let Some(bytes) = parse_byte_size(s) {
                return Some(bytes as f64);
            }
        }
        None
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::String(s) => serde_json::Value::String(s.clone()),
            Value::Int(n) => serde_json::Value::Number((*n).into()),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Null => serde_json::Value::Null,
            Value::List(items) => {
                serde_json::Value::Array(items.iter().map(Value::to_json).collect())
            }
            Value::Map(map) => {
                let mut obj = serde_json::Map::new();
                for (k, v) in map {
                    obj.insert(k.clone(), v.to_json());
                }
                serde_json::Value::Object(obj)
            }
        }
    }

    pub fn from_json(j: &serde_json::Value) -> Value {
        match j {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else if let Some(u) = n.as_u64() {
                    if u <= i64::MAX as u64 {
                        Value::Int(u as i64)
                    } else {
                        Value::Float(u as f64)
                    }
                } else {
                    Value::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            serde_json::Value::String(s) => Value::String(s.clone()),
            serde_json::Value::Array(arr) => {
                Value::List(arr.iter().map(Value::from_json).collect())
            }
            serde_json::Value::Object(obj) => {
                let mut map = BTreeMap::new();
                for (k, v) in obj {
                    map.insert(k.clone(), Value::from_json(v));
                }
                Value::Map(map)
            }
        }
    }
}

/// Parses human-readable byte sizes such as `"500mb"`, `"1.5gb"`, `"256kb"`, `"1024b"`, `"2tb"`.
pub fn parse_byte_size(input: &str) -> Option<u64> {
    let trimmed = input.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    if split_idx == 0 || split_idx == trimmed.len() {
        return None;
    }
    let num_str = &trimmed[..split_idx];
    let unit = trimmed[split_idx..].trim();
    let num: f64 = num_str.parse().ok()?;
    let mult: f64 = match unit {
        "b" | "bytes" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    if num.is_sign_negative() {
        return None;
    }
    Some((num * mult) as u64)
}

pub fn records_to_json_pretty(records: &[StreamRecord]) -> String {
    let arr: Vec<serde_json::Value> = records
        .iter()
        .map(|rec| {
            let mut obj = serde_json::Map::new();
            for (k, v) in rec {
                obj.insert(k.clone(), v.to_json());
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_string())
}

pub fn parse_records_from_json_str(s: &str) -> Option<Vec<StreamRecord>> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return json_value_to_records(&val);
    }
    // Fallback: newline-delimited JSON objects (NDJSON)
    let mut recs = Vec::new();
    for line in trimmed.lines() {
        let lt = line.trim();
        if lt.is_empty() {
            continue;
        }
        let val: serde_json::Value = serde_json::from_str(lt).ok()?;
        let mut batch = json_value_to_records(&val)?;
        recs.append(&mut batch);
    }
    if recs.is_empty() {
        None
    } else {
        Some(recs)
    }
}

pub fn json_value_to_records(val: &serde_json::Value) -> Option<Vec<StreamRecord>> {
    match val {
        serde_json::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match Value::from_json(item) {
                    Value::Map(m) => out.push(m),
                    other => {
                        let mut rec = StreamRecord::new();
                        rec.insert("value".to_string(), other);
                        out.push(rec);
                    }
                }
            }
            Some(out)
        }
        serde_json::Value::Object(_) => {
            if let Value::Map(m) = Value::from_json(val) {
                Some(vec![m])
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn format_records_table(records: &[StreamRecord]) -> String {
    if records.is_empty() {
        return "(empty)\n".to_string();
    }
    // Preserve deterministic column ordering (common priority fields first, then alphabetical)
    let mut all_cols: BTreeSet<String> = BTreeSet::new();
    for rec in records {
        for k in rec.keys() {
            all_cols.insert(k.clone());
        }
    }
    let priority = ["pid", "name", "port", "protocol", "address", "process", "state", "memory"];
    let mut cols: Vec<String> = Vec::new();
    for p in priority {
        if all_cols.remove(p) {
            cols.push(p.to_string());
        }
    }
    cols.extend(all_cols);

    let mut widths: Vec<usize> = cols.iter().map(|c| c.len()).collect();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(records.len());
    for rec in records {
        let mut row = Vec::with_capacity(cols.len());
        for (idx, col) in cols.iter().enumerate() {
            let cell = rec.get(col).map(|v| v.to_string()).unwrap_or_default();
            if cell.len() > widths[idx] {
                widths[idx] = cell.len();
            }
            row.push(cell);
        }
        rows.push(row);
    }

    let mut out = String::new();
    for (idx, col) in cols.iter().enumerate() {
        if idx > 0 {
            out.push_str("  ");
        }
        out.push_str(&format!("{:<width$}", col, width = widths[idx]));
    }
    out.push('\n');

    for (idx, w) in widths.iter().enumerate() {
        if idx > 0 {
            out.push_str("  ");
        }
        out.push_str(&"-".repeat(*w));
    }
    out.push('\n');

    for row in rows {
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str("  ");
            }
            out.push_str(&format!("{:<width$}", cell, width = widths[idx]));
        }
        out.push('\n');
    }
    out
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::String(s) => write!(f, "{}", s),
            Value::Int(n) => write!(f, "{}", n),
            Value::Float(fl) => write!(f, "{}", fl),
            Value::Bool(b) => write!(f, "{}", b),
            Value::Null => write!(f, ""),
            Value::List(items) => {
                let parts: Vec<String> = items.iter().map(|v| v.to_string()).collect();
                write!(f, "[{}]", parts.join(", "))
            }
            Value::Map(map) => {
                let parts: Vec<String> = map
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect();
                write!(f, "{{{}}}", parts.join(", "))
            }
        }
    }
}
