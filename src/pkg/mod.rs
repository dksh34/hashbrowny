//! Built-in Hashbrowny Package & Module Manager (`src/pkg/mod.rs`)
//!
//! Manages reusable `.hsb` modules via `hashbrowny.toml` and `hashbrowny.lock`,
//! installing modules into `~/.hsb/packages/` (overrideable via `HSB_PACKAGES_DIR`
//! for isolated tests) and resolving `load module "<pkg>"`.

pub mod wasm_host;

use crate::builders::archive::{compress_path, extract_archive};
use crate::grammar::parse_script;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageManifest {
    pub package: PackageInfo,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_entry")]
    pub entry: String,
}

fn default_entry() -> String {
    "main.hsb".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageLockfile {
    #[serde(default)]
    pub packages: Vec<LockedPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockedPackage {
    pub name: String,
    pub source: String,
    pub version: String,
    pub resolved_path: String,
    #[serde(default)]
    pub revision: String,
}

pub fn packages_root() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_PACKAGES_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb")
        .join("packages")
}

pub fn registry_root() -> PathBuf {
    if let Some(p) = std::env::var_os("HSB_REGISTRY_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb")
        .join("registry")
}

pub fn init_project(cwd: &Path, name: Option<&str>) -> Result<PathBuf> {
    let manifest_path = cwd.join("hashbrowny.toml");
    if manifest_path.exists() {
        bail!("'hashbrowny.toml' already exists in '{}'", cwd.display());
    }

    let pkg_name = name
        .map(String::from)
        .or_else(|| {
            cwd.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase().replace(' ', "-"))
        })
        .unwrap_or_else(|| "my-hashbrowny-pkg".to_string());

    let manifest = PackageManifest {
        package: PackageInfo {
            name: pkg_name.clone(),
            version: "0.1.0".to_string(),
            description: format!("Hashbrowny module '{}'", pkg_name),
            entry: "main.hsb".to_string(),
        },
        dependencies: BTreeMap::new(),
    };

    fs::write(&manifest_path, toml::to_string_pretty(&manifest)?)?;

    let lock_path = cwd.join("hashbrowny.lock");
    if !lock_path.exists() {
        fs::write(&lock_path, toml::to_string_pretty(&PackageLockfile::default())?)?;
    }

    let entry_path = cwd.join("main.hsb");
    if !entry_path.exists() {
        fs::write(
            &entry_path,
            format!(
                "# {} entry module\ndefine hello with target do\n    show \"Hello from {} -> {{target}}\"\nend\n",
                pkg_name, pkg_name
            ),
        )?;
    }

    Ok(manifest_path)
}

pub fn install_package(cwd: &Path, spec: Option<&str>) -> Result<Vec<String>> {
    let pkg_root = packages_root();
    fs::create_dir_all(&pkg_root)?;

    let mut installed = Vec::new();
    match spec {
        None => {
            let manifest_path = cwd.join("hashbrowny.toml");
            if !manifest_path.is_file() {
                bail!(
                    "No 'hashbrowny.toml' found in '{}'. Run 'hsb init' or specify a package/git URL.",
                    cwd.display()
                );
            }
            let manifest = read_manifest(&manifest_path)?;
            for (dep_name, dep_src) in &manifest.dependencies {
                let target_spec = if dep_src == "*" || dep_src.is_empty() {
                    dep_name.as_str()
                } else {
                    dep_src.as_str()
                };
                let locked = install_single_spec(cwd, &pkg_root, Some(dep_name), target_spec)?;
                upsert_lockfile(cwd, locked.clone())?;
                installed.push(locked.name);
            }
        }
        Some(raw_spec) => {
            let locked = install_single_spec(cwd, &pkg_root, None, raw_spec)?;
            // Record in project manifest if `hashbrowny.toml` exists in cwd
            let manifest_path = cwd.join("hashbrowny.toml");
            if manifest_path.is_file() {
                let mut manifest = read_manifest(&manifest_path)?;
                manifest
                    .dependencies
                    .insert(locked.name.clone(), locked.source.clone());
                fs::write(&manifest_path, toml::to_string_pretty(&manifest)?)?;
                upsert_lockfile(cwd, locked.clone())?;
            }
            installed.push(locked.name);
        }
    }

    Ok(installed)
}

fn install_single_spec(
    cwd: &Path,
    pkg_root: &Path,
    explicit_name: Option<&str>,
    spec: &str,
) -> Result<LockedPackage> {
    let spec_path = Path::new(spec);
    let abs_local = if spec_path.is_absolute() {
        spec_path.to_path_buf()
    } else {
        cwd.join(spec_path)
    };

    // Case 1: Local directory path
    if abs_local.is_dir() {
        let local_manifest = abs_local.join("hashbrowny.toml");
        let (pkg_name, version) = if local_manifest.is_file() {
            let m = read_manifest(&local_manifest)?;
            (
                explicit_name.unwrap_or(&m.package.name).to_string(),
                m.package.version,
            )
        } else {
            let fallback = abs_local
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("module");
            (
                explicit_name.unwrap_or(fallback).to_string(),
                "0.1.0".to_string(),
            )
        };
        let dest = pkg_root.join(&pkg_name);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        copy_dir_filtered(&abs_local, &dest)?;
        return Ok(LockedPackage {
            name: pkg_name,
            source: spec.to_string(),
            version,
            resolved_path: dest.to_string_lossy().into_owned(),
            revision: "local".to_string(),
        });
    }

    // Case 2: Local `.tar.gz` / `.zip` archive file
    if abs_local.is_file()
        && (spec.ends_with(".tar.gz") || spec.ends_with(".tgz") || spec.ends_with(".zip"))
    {
        let temp_extract = pkg_root.join(format!(".tmp-extract-{}", std::process::id()));
        if temp_extract.exists() {
            let _ = fs::remove_dir_all(&temp_extract);
        }
        extract_archive(&abs_local, &temp_extract)?;
        let content_root = find_extracted_root(&temp_extract);
        let (pkg_name, version) = read_name_version_or_default(&content_root, explicit_name, spec);
        let dest = pkg_root.join(&pkg_name);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        copy_dir_filtered(&content_root, &dest)?;
        let _ = fs::remove_dir_all(&temp_extract);
        return Ok(LockedPackage {
            name: pkg_name,
            source: spec.to_string(),
            version,
            resolved_path: dest.to_string_lossy().into_owned(),
            revision: "archive".to_string(),
        });
    }

    // Case 3: Git URL or `owner/repo` GitHub shorthand
    if is_git_spec(spec) {
        let git_url = if spec.contains("://") || spec.starts_with("git@") {
            spec.to_string()
        } else {
            format!("https://github.com/{}.git", spec)
        };
        let raw_name = spec
            .rsplit('/')
            .next()
            .unwrap_or("module")
            .trim_end_matches(".git");
        let pkg_name = explicit_name.unwrap_or(raw_name).to_string();
        let dest = pkg_root.join(&pkg_name);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        let st = Command::new("git")
            .args(["clone", "--depth", "1", &git_url])
            .arg(&dest)
            .status()
            .with_context(|| format!("Failed to invoke git clone for '{}'", git_url))?;
        if !st.success() {
            bail!("git clone '{}' failed with status {}", git_url, st);
        }
        let rev = Command::new("git")
            .current_dir(&dest)
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "HEAD".to_string());
        let (_, version) = read_name_version_or_default(&dest, Some(&pkg_name), &pkg_name);
        return Ok(LockedPackage {
            name: pkg_name,
            source: git_url,
            version,
            resolved_path: dest.to_string_lossy().into_owned(),
            revision: rev,
        });
    }

    // Case 4: Published archive in local registry (`~/.hsb/registry/<name>-*.tar.gz`)
    let reg_dir = registry_root();
    if reg_dir.is_dir() {
        let prefix = format!("{}-", spec);
        let mut candidates: Vec<PathBuf> = fs::read_dir(&reg_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".tar.gz"))
            })
            .collect();
        candidates.sort();
        if let Some(latest_tar) = candidates.pop() {
            let temp_extract = pkg_root.join(format!(".tmp-reg-{}", std::process::id()));
            if temp_extract.exists() {
                let _ = fs::remove_dir_all(&temp_extract);
            }
            extract_archive(&latest_tar, &temp_extract)?;
            let content_root = find_extracted_root(&temp_extract);
            let (pkg_name, version) =
                read_name_version_or_default(&content_root, explicit_name, spec);
            let dest = pkg_root.join(&pkg_name);
            if dest.exists() {
                fs::remove_dir_all(&dest)?;
            }
            copy_dir_filtered(&content_root, &dest)?;
            let _ = fs::remove_dir_all(&temp_extract);
            return Ok(LockedPackage {
                name: pkg_name,
                source: format!("registry:{}", latest_tar.display()),
                version,
                resolved_path: dest.to_string_lossy().into_owned(),
                revision: "registry".to_string(),
            });
        }
    }

    // Case 5: Already present in `~/.hsb/packages/<name>`
    let already = pkg_root.join(spec);
    if already.is_dir() {
        let (pkg_name, version) = read_name_version_or_default(&already, explicit_name, spec);
        return Ok(LockedPackage {
            name: pkg_name,
            source: spec.to_string(),
            version,
            resolved_path: already.to_string_lossy().into_owned(),
            revision: "installed".to_string(),
        });
    }

    bail!(
        "Could not resolve package '{}': not a local path, archive, Git URL, or installed registry module",
        spec
    )
}

pub fn remove_package(cwd: &Path, name: &str) -> Result<()> {
    let manifest_path = cwd.join("hashbrowny.toml");
    if manifest_path.is_file() {
        let mut manifest = read_manifest(&manifest_path)?;
        manifest.dependencies.remove(name);
        fs::write(&manifest_path, toml::to_string_pretty(&manifest)?)?;
    }

    let lock_path = cwd.join("hashbrowny.lock");
    if lock_path.is_file() {
        let mut lock = read_lockfile(&lock_path)?;
        lock.packages.retain(|p| p.name != name);
        fs::write(&lock_path, toml::to_string_pretty(&lock)?)?;
    }

    let installed_dir = packages_root().join(name);
    if installed_dir.exists() {
        fs::remove_dir_all(&installed_dir)?;
    }

    Ok(())
}

pub fn publish_package(cwd: &Path) -> Result<PathBuf> {
    let manifest_path = cwd.join("hashbrowny.toml");
    if !manifest_path.is_file() {
        bail!(
            "Cannot publish: missing 'hashbrowny.toml' in '{}'",
            cwd.display()
        );
    }
    let manifest = read_manifest(&manifest_path)?;
    let entry_path = cwd.join(&manifest.package.entry);
    if !entry_path.is_file() {
        bail!(
            "Package entry script '{}' does not exist",
            entry_path.display()
        );
    }
    if entry_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wasm"))
    {
        wasm_host::validate_wasm_file(&entry_path).with_context(|| {
            format!(
                "Cannot publish '{}': invalid WASM plugin '{}'",
                manifest.package.name, manifest.package.entry
            )
        })?;
    } else {
        let entry_src = fs::read_to_string(&entry_path)?;
        parse_script(&entry_src).with_context(|| {
            format!(
                "Cannot publish '{}': syntax error in '{}'",
                manifest.package.name, manifest.package.entry
            )
        })?;
    }

    let tarball_name = format!("{}-{}.tar.gz", manifest.package.name, manifest.package.version);
    let dist_dir = cwd.join("dist");
    fs::create_dir_all(&dist_dir)?;
    let dist_tar = dist_dir.join(&tarball_name);

    // Stage package cleanly without `dist/` or `target/` or `.git/`
    let stage = dist_dir.join(format!(".stage-{}", manifest.package.name));
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    copy_dir_filtered(cwd, &stage)?;
    compress_path(&stage, &dist_tar)?;
    let _ = fs::remove_dir_all(&stage);

    let reg_dir = registry_root();
    fs::create_dir_all(&reg_dir)?;
    let reg_tar = reg_dir.join(&tarball_name);
    fs::copy(&dist_tar, &reg_tar)?;

    Ok(reg_tar)
}

pub fn resolve_module_entry(cwd: &Path, name: &str) -> Result<PathBuf> {
    // 1. Check local `.hsb_modules/<name>` or `<packages_root>/<name>`
    let candidates = [
        cwd.join(".hsb_modules").join(name),
        packages_root().join(name),
    ];

    for pkg_dir in candidates {
        if !pkg_dir.is_dir() {
            continue;
        }
        let manifest_path = pkg_dir.join("hashbrowny.toml");
        if manifest_path.is_file() {
            if let Ok(m) = read_manifest(&manifest_path) {
                let entry = pkg_dir.join(&m.package.entry);
                if entry.is_file() {
                    return Ok(entry);
                }
            }
        }
        for fallback in [
            "mod.hsb",
            "index.hsb",
            "main.hsb",
            &format!("{}.hsb", name),
            "plugin.wasm",
            &format!("{}.wasm", name),
        ] {
            let p = pkg_dir.join(fallback);
            if p.is_file() {
                return Ok(p);
            }
        }
    }

    bail!(
        "Module '{}' is not installed in '{}'. Install it with `install module \"{}\"` or `hsb install {}`.",
        name,
        packages_root().display(),
        name,
        name
    )
}

/// Lists installed module names from `~/.hsb/packages/`, local `.hsb_modules/`,
/// and `hashbrowny.toml` `[dependencies]` (deduplicated and sorted).
pub fn list_installed_modules(cwd: &Path) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();

    for dir in [packages_root(), cwd.join(".hsb_modules")] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name.starts_with('.') {
                        set.insert(name);
                    }
                }
            }
        }
    }

    let manifest_path = cwd.join("hashbrowny.toml");
    if manifest_path.is_file() {
        if let Ok(manifest) = read_manifest(&manifest_path) {
            for dep in manifest.dependencies.keys() {
                set.insert(dep.clone());
            }
        }
    }

    set.into_iter().collect()
}

pub fn read_manifest(path: &Path) -> Result<PackageManifest> {
    let raw = fs::read_to_string(path)?;
    toml::from_str(&raw).with_context(|| format!("Invalid TOML in '{}'", path.display()))
}

fn read_lockfile(path: &Path) -> Result<PackageLockfile> {
    if !path.exists() {
        return Ok(PackageLockfile::default());
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(PackageLockfile::default());
    }
    toml::from_str(&raw).with_context(|| format!("Invalid lockfile '{}'", path.display()))
}

fn upsert_lockfile(cwd: &Path, entry: LockedPackage) -> Result<()> {
    let lock_path = cwd.join("hashbrowny.lock");
    let mut lock = read_lockfile(&lock_path)?;
    lock.packages.retain(|p| p.name != entry.name);
    lock.packages.push(entry);
    lock.packages.sort_by(|a, b| a.name.cmp(&b.name));
    fs::write(&lock_path, toml::to_string_pretty(&lock)?)?;
    Ok(())
}

fn read_name_version_or_default(
    dir: &Path,
    explicit_name: Option<&str>,
    fallback: &str,
) -> (String, String) {
    let manifest_path = dir.join("hashbrowny.toml");
    if manifest_path.is_file() {
        if let Ok(m) = read_manifest(&manifest_path) {
            return (
                explicit_name.unwrap_or(&m.package.name).to_string(),
                m.package.version,
            );
        }
    }
    (
        explicit_name.unwrap_or(fallback).to_string(),
        "0.1.0".to_string(),
    )
}

fn find_extracted_root(dir: &Path) -> PathBuf {
    if dir.join("hashbrowny.toml").is_file() {
        return dir.to_path_buf();
    }
    if let Ok(mut entries) = fs::read_dir(dir) {
        if let Some(Ok(first)) = entries.next() {
            if entries.next().is_none() && first.path().is_dir() {
                return first.path();
            }
        }
    }
    dir.to_path_buf()
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in WalkDir::new(src).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        name != ".git" && name != "target" && name != "dist"
    }) {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src).unwrap_or(entry.path());
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn is_git_spec(spec: &str) -> bool {
    spec.starts_with("https://")
        || spec.starts_with("http://")
        || spec.starts_with("git@")
        || spec.ends_with(".git")
        || (spec.matches('/').count() == 1
            && !spec.starts_with('.')
            && !spec.starts_with('/')
            && !Path::new(spec).exists())
}
