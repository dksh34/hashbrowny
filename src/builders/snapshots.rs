//! Content-Addressed Time-Travel Folder Snapshots (`src/builders/snapshots.rs`)
//!
//! Stores deduplicated SHA-256 blobs in `<root>/blobs/` and snapshot manifests in
//! `<root>/manifests/<name>.json`. Respects `HSB_SNAPSHOTS_DIR` env override.

use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotEntry {
    pub rel_path: String,
    pub sha256: String,
    pub size: u64,
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub name: String,
    pub created_at: u64,
    pub source_dir: String,
    pub total_bytes: u64,
    pub files: Vec<SnapshotEntry>,
}

pub fn snapshots_root() -> PathBuf {
    if let Ok(custom) = std::env::var("HSB_SNAPSHOTS_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb")
        .join("snapshots")
}

fn validate_snapshot_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        bail!("Invalid snapshot name '{}'", name);
    }
    Ok(trimmed.to_string())
}

fn blobs_dir(root: &Path) -> PathBuf {
    root.join("blobs")
}

fn manifests_dir(root: &Path) -> PathBuf {
    root.join("manifests")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn snapshot_folder(dir: &Path, name: &str) -> Result<SnapshotManifest> {
    if !dir.is_dir() {
        bail!("Snapshot source '{}' is not a directory", dir.display());
    }
    let clean_name = validate_snapshot_name(name)?;
    let root = snapshots_root();
    let bdir = blobs_dir(&root);
    let mdir = manifests_dir(&root);
    fs::create_dir_all(&bdir)?;
    fs::create_dir_all(&mdir)?;

    let mut entries = Vec::new();
    let mut total_bytes = 0u64;

    let walker = WalkDir::new(dir).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        !(e.file_type().is_dir() && e.file_name().to_string_lossy() == ".git")
    });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(dir)
            .with_context(|| "Failed to compute relative path in snapshot")?;
        let rel_posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let data = fs::read(entry.path())
            .with_context(|| format!("Failed to read '{}'", entry.path().display()))?;
        let digest = sha256_hex(&data);
        let blob_path = bdir.join(&digest);
        if !blob_path.exists() {
            fs::write(&blob_path, &data)?;
        }

        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(entry.path())
                .map(|m| (m.permissions().mode() & 0o111) != 0)
                .unwrap_or(false)
        };
        #[cfg(not(unix))]
        let executable = false;

        let size = data.len() as u64;
        total_bytes += size;
        entries.push(SnapshotEntry {
            rel_path: rel_posix,
            sha256: digest,
            size,
            executable,
        });
    }

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let manifest = SnapshotManifest {
        name: clean_name.clone(),
        created_at,
        source_dir: dir.display().to_string(),
        total_bytes,
        files: entries,
    };

    let manifest_path = mdir.join(format!("{}.json", clean_name));
    let json = serde_json::to_string_pretty(&manifest)?;
    fs::write(&manifest_path, json)?;
    Ok(manifest)
}

pub fn restore_snapshot(name: &str, target_dir: &Path) -> Result<usize> {
    let clean_name = validate_snapshot_name(name)?;
    let root = snapshots_root();
    let bdir = blobs_dir(&root);
    let manifest_path = manifests_dir(&root).join(format!("{}.json", clean_name));
    if !manifest_path.is_file() {
        bail!("Snapshot '{}' not found", clean_name);
    }

    let raw = fs::read_to_string(&manifest_path)?;
    let manifest: SnapshotManifest = serde_json::from_str(&raw)?;

    // Verify all referenced blobs exist before mutating target_dir.
    for entry in &manifest.files {
        let bp = bdir.join(&entry.sha256);
        if !bp.is_file() {
            return Err(anyhow!(
                "Snapshot '{}' is corrupt: missing blob '{}'",
                clean_name,
                entry.sha256
            ));
        }
    }

    fs::create_dir_all(target_dir)?;
    for entry in &manifest.files {
        let mut dest = target_dir.to_path_buf();
        for seg in entry.rel_path.split('/').filter(|s| !s.is_empty() && *s != "..") {
            dest.push(seg);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = fs::read(bdir.join(&entry.sha256))?;
        fs::write(&dest, &data)?;
        #[cfg(unix)]
        if entry.executable {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o755));
        }
    }

    Ok(manifest.files.len())
}

pub fn list_snapshots() -> Result<Vec<StreamRecord>> {
    let root = snapshots_root();
    let mdir = manifests_dir(&root);
    if !mdir.is_dir() {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for entry in fs::read_dir(&mdir)?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(m) = serde_json::from_str::<SnapshotManifest>(&raw) {
                let mut rec = StreamRecord::new();
                rec.insert("name".to_string(), Value::String(m.name));
                rec.insert("created_at".to_string(), Value::Int(m.created_at as i64));
                rec.insert("files".to_string(), Value::Int(m.files.len() as i64));
                rec.insert("total_bytes".to_string(), Value::Int(m.total_bytes as i64));
                rows.push(rec);
            }
        }
    }
    rows.sort_by(|a, b| {
        let an = a.get("name").map(|v| v.to_string()).unwrap_or_default();
        let bn = b.get("name").map(|v| v.to_string()).unwrap_or_default();
        an.cmp(&bn)
    });
    Ok(rows)
}

pub fn delete_snapshot(name: &str) -> Result<usize> {
    let clean_name = validate_snapshot_name(name)?;
    let root = snapshots_root();
    let mdir = manifests_dir(&root);
    let bdir = blobs_dir(&root);
    let target = mdir.join(format!("{}.json", clean_name));
    if !target.is_file() {
        bail!("Snapshot '{}' does not exist", clean_name);
    }
    fs::remove_file(&target)?;

    let mut referenced = HashSet::new();
    if mdir.is_dir() {
        for entry in fs::read_dir(&mdir)?.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(m) = serde_json::from_str::<SnapshotManifest>(&raw) {
                    for f in m.files {
                        referenced.insert(f.sha256);
                    }
                }
            }
        }
    }

    let mut removed_blobs = 0usize;
    if bdir.is_dir() {
        for entry in fs::read_dir(&bdir)?.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if !referenced.contains(&fname) && entry.path().is_file() {
                if fs::remove_file(entry.path()).is_ok() {
                    removed_blobs += 1;
                }
            }
        }
    }
    Ok(removed_blobs)
}
