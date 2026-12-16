//! Runtime Value Representation (`src/engine/value.rs`)

use crate::grammar::ast::{BinaryOp, CompareOp};
use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::fmt;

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
                if let (Some(a), Some(b)) = (self.as_float(), right.as_float()) {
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
                if let (Some(a), Some(b)) = (self.as_float(), right.as_float()) {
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
