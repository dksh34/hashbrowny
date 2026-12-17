//! Standalone Single-Binary Bundler (`src/compiler/bundler.rs`, `hsb bundle`)
//!
//! Appends an `EmbeddedBundle` JSON payload + 8-byte little-endian length +
//! `HSBBNDL3` magic footer to a copy of the `hsb` binary so scripts, `hashbrowny.toml`
//! modules, and `.wasm` plugins ship as one standalone zero-dependency executable.

use crate::grammar::ast::Statement;
use crate::grammar::parse_script;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const BUNDLE_MAGIC: &[u8; 8] = b"HSBBNDL3";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddedBundle {
    pub entry_name: String,
    pub entry_source: String,
    #[serde(default)]
    pub modules: BTreeMap<String, BundledModule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundledModule {
    pub entry_file: String,
    pub is_wasm: bool,
    pub bytes: Vec<u8>,
}

/// Bundles `script_path` plus all referenced `load module "<pkg>"` and `hashbrowny.toml`
/// dependencies onto a standalone copy of the running `hsb` executable.
pub fn bundle_script(script_path: &Path, output_binary: &Path) -> Result<PathBuf> {
    let base_exe = std::env::current_exe()
        .context("Cannot locate running hsb executable to construct standalone bundle")?;

    let entry_source = fs::read_to_string(script_path)
        .with_context(|| format!("Failed to read '{}'", script_path.display()))?;
    let program = parse_script(&entry_source)
        .with_context(|| format!("Syntax error in '{}'", script_path.display()))?;

    let cwd = script_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let mut module_names = HashSet::new();
    collect_loaded_modules(&program.statements, &mut module_names);
    let manifest_path = cwd.join("hashbrowny.toml");
    if manifest_path.is_file() {
        if let Ok(m) = crate::pkg::read_manifest(&manifest_path) {
            for dep in m.dependencies.keys() {
                module_names.insert(dep.clone());
            }
        }
    }

    let mut modules = BTreeMap::new();
    for mod_name in module_names {
        if let Ok(entry_path) = crate::pkg::resolve_module_entry(&cwd, &mod_name) {
            let bytes = fs::read(&entry_path).with_context(|| {
                format!(
                    "Failed to read module '{}' entry '{}'",
                    mod_name,
                    entry_path.display()
                )
            })?;
            let is_wasm = entry_path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("wasm"));
            let entry_file = entry_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(if is_wasm { "plugin.wasm" } else { "main.hsb" })
                .to_string();
            modules.insert(
                mod_name,
                BundledModule {
                    entry_file,
                    is_wasm,
                    bytes,
                },
            );
        }
    }

    let bundle = EmbeddedBundle {
        entry_name: script_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("main.hsb")
            .to_string(),
        entry_source,
        modules,
    };

    let payload = serde_json::to_vec(&bundle)?;

    if let Some(parent) = output_binary.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    // Copy base executable (stripping any pre-existing bundle trailer just in case)
    let base_bytes = read_raw_executable_without_bundle(&base_exe)?;
    fs::write(output_binary, &base_bytes)?;

    let mut out_file = OpenOptions::new().append(true).open(output_binary)?;
    out_file.write_all(&payload)?;
    out_file.write_all(&(payload.len() as u64).to_le_bytes())?;
    out_file.write_all(BUNDLE_MAGIC)?;
    out_file.flush()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(output_binary, fs::Permissions::from_mode(0o755));
    }

    Ok(output_binary.to_path_buf())
}

/// Checks whether the currently executing binary carries an appended Hashbrowny bundle.
pub fn read_embedded_bundle_from_current_exe() -> Result<Option<EmbeddedBundle>> {
    let Ok(exe) = std::env::current_exe() else {
        return Ok(None);
    };
    read_embedded_bundle(&exe)
}

/// Reads an embedded bundle trailer from an executable path if present.
pub fn read_embedded_bundle(exe_path: &Path) -> Result<Option<EmbeddedBundle>> {
    let mut f = match File::open(exe_path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let total_len = f.metadata()?.len();
    if total_len < 16 {
        return Ok(None);
    }

    f.seek(SeekFrom::End(-16))?;
    let mut trailer = [0u8; 16];
    f.read_exact(&mut trailer)?;
    if &trailer[8..16] != BUNDLE_MAGIC {
        return Ok(None);
    }

    let payload_len = u64::from_le_bytes(trailer[..8].try_into().unwrap());
    if payload_len > total_len - 16 || payload_len > 128 * 1024 * 1024 {
        return Err(anyhow!("Corrupt embedded bundle size in executable"));
    }

    f.seek(SeekFrom::End(-(16 + payload_len as i64)))?;
    let mut buf = vec![0u8; payload_len as usize];
    f.read_exact(&mut buf)?;
    let bundle: EmbeddedBundle =
        serde_json::from_slice(&buf).context("Failed to deserialize embedded bundle payload")?;
    Ok(Some(bundle))
}

fn read_raw_executable_without_bundle(exe_path: &Path) -> Result<Vec<u8>> {
    let mut data = fs::read(exe_path)?;
    if data.len() >= 16 && &data[data.len() - 8..] == BUNDLE_MAGIC {
        let len_bytes: [u8; 8] = data[data.len() - 16..data.len() - 8].try_into().unwrap();
        let payload_len = u64::from_le_bytes(len_bytes) as usize;
        if payload_len + 16 <= data.len() {
            data.truncate(data.len() - (payload_len + 16));
        }
    }
    Ok(data)
}

fn collect_loaded_modules(stmts: &[Statement], out: &mut HashSet<String>) {
    for stmt in stmts {
        match stmt {
            Statement::LoadModule { name } => {
                if let Some(s) = crate::grammar::ast::expr_literal_string(name) {
                    out.insert(s);
                }
            }
            Statement::If {
                branches,
                else_branch,
            } => {
                for (_, body) in branches {
                    collect_loaded_modules(body, out);
                }
                if let Some(b) = else_branch {
                    collect_loaded_modules(b, out);
                }
            }
            Statement::ForEach { body, .. }
            | Statement::While { body, .. }
            | Statement::Repeat { body, .. }
            | Statement::DefineFunction { body, .. }
            | Statement::OnSignal { body, .. }
            | Statement::TestBlock { body, .. } => collect_loaded_modules(body, out),
            Statement::TryCatch {
                try_body,
                catch_body,
                ..
            } => {
                collect_loaded_modules(try_body, out);
                collect_loaded_modules(catch_body, out);
            }
            Statement::ListenServer { routes, .. } => {
                for r in routes {
                    collect_loaded_modules(&r.body, out);
                }
            }
            _ => {}
        }
    }
}
