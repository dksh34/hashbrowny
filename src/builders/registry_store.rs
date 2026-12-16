//! Virtualized Registry & Config Store (`src/builders/registry_store.rs`)
//!
//! - On Windows (when `HSB_REGISTRY_PATH` is unset): uses native Windows Registry (`winreg`).
//! - On Linux & macOS (or whenever `HSB_REGISTRY_PATH` is set for hermetic tests):
//!   persists an atomic JSON store at `~/.config/hsb/registry.db` via write-temp + rename.

use crate::engine::value::{StreamRecord, Value};
use crate::os::OsPlatform;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn override_store_path() -> Option<PathBuf> {
    std::env::var_os("HSB_REGISTRY_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn default_registry_db_path() -> PathBuf {
    if let Some(p) = override_store_path() {
        return p;
    }
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("hsb")
        .join("registry.db")
}

fn use_native_winreg() -> bool {
    cfg!(windows) && override_store_path().is_none()
}

fn use_macos_defaults_for_path(path: &str) -> Option<(String, String)> {
    if !cfg!(target_os = "macos") || override_store_path().is_some() {
        return None;
    }
    let clean = path.strip_prefix("defaults:").unwrap_or(path);
    let is_defaults_domain = path.starts_with("defaults:")
        || clean.starts_with("com.apple.")
        || clean.starts_with("NSGlobalDomain");
    if !is_defaults_domain {
        return None;
    }
    let norm = clean.replace('\\', "/");
    if let Some((dom, key)) = norm.rsplit_once('/') {
        if !dom.is_empty() && !key.is_empty() {
            return Some((dom.to_string(), key.to_string()));
        }
    }
    None
}

fn split_domain_and_value_name(path: &str) -> (String, String) {
    let normalized = path.replace('/', "\\");
    if let Some((dom, key)) = normalized.rsplit_once('\\') {
        if dom.is_empty() {
            ("Software\\Hashbrowny".to_string(), key.to_string())
        } else {
            (dom.to_string(), key.to_string())
        }
    } else {
        ("Software\\Hashbrowny".to_string(), normalized)
    }
}

fn load_store_map() -> Result<BTreeMap<String, serde_json::Value>> {
    let db_path = default_registry_db_path();
    if !db_path.exists() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(&db_path)
        .with_context(|| format!("Failed to read config store '{}'", db_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let map: BTreeMap<String, serde_json::Value> = serde_json::from_str(&raw)
        .with_context(|| format!("Corrupt config store JSON at '{}'", db_path.display()))?;
    Ok(map)
}

fn save_store_map(map: &BTreeMap<String, serde_json::Value>) -> Result<()> {
    let db_path = default_registry_db_path();
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let serialized = serde_json::to_string_pretty(map)?;
    let tmp_path = db_path.with_extension(format!("db.tmp.{}", std::process::id()));
    fs::write(&tmp_path, serialized)?;
    fs::rename(&tmp_path, &db_path)
        .with_context(|| format!("Failed to atomically save '{}'", db_path.display()))?;
    Ok(())
}

pub fn set_config_key(platform: &dyn OsPlatform, path: &str, value: Value) -> Result<()> {
    if use_native_winreg() {
        let (domain, key) = split_domain_and_value_name(path);
        return platform.write_system_setting(&domain, &key, &value.to_string());
    }
    if let Some((domain, key)) = use_macos_defaults_for_path(path) {
        return platform.write_system_setting(&domain, &key, &value.to_string());
    }
    let mut map = load_store_map()?;
    let norm_key = path.replace('\\', "/");
    map.insert(norm_key, value.to_json());
    save_store_map(&map)
}

pub fn read_config_key(platform: &dyn OsPlatform, path: &str) -> Result<Option<Value>> {
    if use_native_winreg() {
        let (domain, key) = split_domain_and_value_name(path);
        return Ok(platform
            .read_system_setting(&domain, &key)?
            .map(Value::String));
    }
    if let Some((domain, key)) = use_macos_defaults_for_path(path) {
        return Ok(platform
            .read_system_setting(&domain, &key)?
            .map(Value::String));
    }
    let map = load_store_map()?;
    let norm_key = path.replace('\\', "/");
    Ok(map.get(&norm_key).map(Value::from_json))
}

pub fn delete_config_key(platform: &dyn OsPlatform, path: &str) -> Result<bool> {
    if use_native_winreg() {
        let (domain, key) = split_domain_and_value_name(path);
        return platform.delete_system_setting(&domain, &key);
    }
    if let Some((domain, key)) = use_macos_defaults_for_path(path) {
        return platform.delete_system_setting(&domain, &key);
    }
    let mut map = load_store_map()?;
    let norm_key = path.replace('\\', "/");
    let removed = map.remove(&norm_key).is_some();
    if removed {
        save_store_map(&map)?;
    }
    Ok(removed)
}

pub fn list_config_keys(prefix: Option<&str>) -> Result<Vec<StreamRecord>> {
    let map = load_store_map()?;
    let norm_prefix = prefix.map(|p| p.replace('\\', "/"));
    let mut records = Vec::new();
    for (k, v) in map {
        if let Some(ref pref) = norm_prefix {
            if !k.starts_with(pref) {
                continue;
            }
        }
        let mut rec = StreamRecord::new();
        rec.insert("key".to_string(), Value::String(k));
        rec.insert("value".to_string(), Value::from_json(&v));
        records.push(rec);
    }
    Ok(records)
}
