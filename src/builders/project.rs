//! Smart Project Autopilot & Auto-Port 5000 (`src/builders/project.rs`)
//!
//! Automatically discovers workspace projects, switches working directories via fuzzy/interactive
//! selection, auto-launches dev servers defaulting to port 5000 (prompting to pick a project when
//! invoked outside a project folder), cleans heavy build caches into Universal Safe Trash, counts
//! code lines by language, generates `.gitignore`/`README.md`, and runs `watch and test`.

use crate::builders::interactive::choose_prompt;
use crate::builders::universal_os::trash_path;
use crate::engine::value::{StreamRecord, Value};
use crate::engine::Engine;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct ProjectInfo {
    pub name: String,
    pub stack: String,
    pub path: PathBuf,
    pub has_git: bool,
}

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".venv",
    "venv",
    "dist",
    ".next",
    ".turbo",
    "__pycache__",
    ".pytest_cache",
];

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

fn workspace_roots(root_override: Option<&Path>) -> Vec<PathBuf> {
    if let Some(dir) = root_override {
        return vec![dir.to_path_buf()];
    }
    if let Ok(env_roots) = std::env::var("HSB_PROJECTS_ROOT") {
        let paths: Vec<PathBuf> = std::env::split_paths(&env_roots)
            .filter(|p| p.is_dir())
            .collect();
        if !paths.is_empty() {
            return paths;
        }
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let candidates = [
        "Projects",
        "projects",
        "Documents",
        "Desktop",
        "dev",
        "code",
        "src",
    ];
    candidates
        .iter()
        .map(|c| home.join(c))
        .filter(|p| p.is_dir())
        .collect()
}

pub fn detect_project_stack(dir: &Path) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    if dir.join("Cargo.toml").is_file() {
        return Some("rust".to_string());
    }
    if dir.join("package.json").is_file() {
        return Some("node".to_string());
    }
    if dir.join("pyproject.toml").is_file()
        || dir.join("requirements.txt").is_file()
        || dir.join("manage.py").is_file()
    {
        return Some("python".to_string());
    }
    if dir.join("go.mod").is_file() {
        return Some("go".to_string());
    }
    if dir.join("hashbrowny.toml").is_file() {
        return Some("hashbrowny".to_string());
    }
    if let Ok(entries) = fs::read_dir(dir) {
        let mut has_hsb = false;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("kicad_pro") {
                        return Some("kicad".to_string());
                    }
                    if ext.eq_ignore_ascii_case("hsb") {
                        has_hsb = true;
                    }
                }
            }
        }
        if has_hsb {
            return Some("hashbrowny".to_string());
        }
    }
    if dir.join("Makefile").is_file() {
        return Some("make".to_string());
    }
    None
}

pub fn discover_projects(root_override: Option<&Path>) -> Result<Vec<ProjectInfo>> {
    let roots = workspace_roots(root_override);
    let mut seen_paths = BTreeSet::new();
    let mut found = Vec::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let walker = WalkDir::new(&root)
            .max_depth(3)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                if e.file_type().is_dir() {
                    let name = e.file_name().to_string_lossy();
                    return !should_skip_dir(&name);
                }
                true
            });

        for entry in walker.flatten() {
            if !entry.file_type().is_dir() {
                continue;
            }
            let dir = entry.path();
            if let Some(stack) = detect_project_stack(dir) {
                let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                if !seen_paths.insert(canon.clone()) {
                    continue;
                }
                let name = canon
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("project")
                    .to_string();
                let has_git = canon.join(".git").exists();
                found.push(ProjectInfo {
                    name,
                    stack,
                    path: canon,
                    has_git,
                });
            }
        }
    }

    found.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(found)
}

pub fn list_projects_records(root_override: Option<&Path>) -> Result<Vec<StreamRecord>> {
    let projects = discover_projects(root_override)?;
    Ok(projects
        .into_iter()
        .map(|p| {
            let mut rec = StreamRecord::new();
            rec.insert("name".to_string(), Value::String(p.name));
            rec.insert("stack".to_string(), Value::String(p.stack));
            rec.insert("path".to_string(), Value::String(p.path.display().to_string()));
            rec.insert("has_git".to_string(), Value::Bool(p.has_git));
            rec
        })
        .collect())
}

pub fn resolve_or_select_project(engine: &Engine, target: Option<&str>) -> Result<PathBuf> {
    if let Some(raw) = target {
        let candidate = PathBuf::from(raw);
        let direct = if candidate.is_absolute() {
            candidate
        } else {
            engine.cwd.join(&candidate)
        };
        if direct.is_dir() {
            return Ok(fs::canonicalize(&direct).unwrap_or(direct));
        }

        let projects = discover_projects(None)?;
        let needle = raw.trim().to_ascii_lowercase();
        if let Some(exact) = projects
            .iter()
            .find(|p| p.name.to_ascii_lowercase() == needle)
        {
            return Ok(exact.path.clone());
        }
        if let Some(partial) = projects
            .iter()
            .find(|p| p.name.to_ascii_lowercase().contains(&needle))
        {
            return Ok(partial.path.clone());
        }
        bail!("Project '{}' not found in workspace", raw);
    }

    let projects = discover_projects(None)?;
    if projects.is_empty() {
        bail!("No projects found under workspace folders (set HSB_PROJECTS_ROOT or open a project directory)");
    }

    let options: Vec<Value> = projects
        .iter()
        .map(|p| Value::String(format!("{} [{}] — {}", p.name, p.stack, p.path.display())))
        .collect();

    let picked = choose_prompt(
        &options,
        Some("Select a project"),
        engine.input_override.as_ref(),
    )?;
    let picked_str = picked.to_string();
    if let Some(idx) = options.iter().position(|o| o.to_string() == picked_str) {
        return Ok(projects[idx].path.clone());
    }
    if let Some((_, p)) = picked_str.rsplit_once(" — ") {
        let pb = PathBuf::from(p.trim());
        if pb.is_dir() {
            return Ok(pb);
        }
    }
    bail!("Failed to resolve selected project '{}'", picked_str)
}

pub fn open_project(engine: &mut Engine, target: Option<&str>) -> Result<PathBuf> {
    let dest = resolve_or_select_project(engine, target)?;
    let canon = fs::canonicalize(&dest).unwrap_or(dest);
    std::env::set_current_dir(&canon)
        .with_context(|| format!("Failed to enter project '{}'", canon.display()))?;
    engine.cwd = canon.clone();
    Ok(canon)
}

pub fn start_project(
    engine: &mut Engine,
    port: Option<u16>,
    stdout: &mut dyn Write,
) -> Result<i32> {
    let port = port.unwrap_or(5000);

    // If cwd is not a recognized project directory, auto-prompt and switch into one seamlessly.
    if detect_project_stack(&engine.cwd).is_none() {
        let chosen = open_project(engine, None)?;
        let _ = writeln!(stdout, "Switched to project '{}'", chosen.display());
    }

    let stack = detect_project_stack(&engine.cwd)
        .ok_or_else(|| anyhow!("No recognized project found in '{}'", engine.cwd.display()))?;
    let proj_name = engine
        .cwd
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();

    let port_str = port.to_string();
    let (program, args) = plan_project_launch(&engine.cwd, &stack, &port_str)?;

    let _ = writeln!(
        stdout,
        "Starting {} project '{}' on port {} ({} {})",
        stack,
        proj_name,
        port,
        program,
        args.join(" ")
    );

    if std::env::var("HSB_DRY_PROJECT_START")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        let _ = writeln!(
            stdout,
            "PORT={} FLASK_RUN_PORT={} UVICORN_PORT={} APP_PORT={}",
            port_str, port_str, port_str, port_str
        );
        return Ok(0);
    }

    let status = Command::new(&program)
        .args(&args)
        .current_dir(&engine.cwd)
        .env("PORT", &port_str)
        .env("FLASK_RUN_PORT", &port_str)
        .env("UVICORN_PORT", &port_str)
        .env("APP_PORT", &port_str)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("Failed to start project command '{}'", program))?;

    Ok(status.code().unwrap_or(1))
}

fn plan_project_launch(cwd: &Path, stack: &str, port_str: &str) -> Result<(String, Vec<String>)> {
    match stack {
        "hashbrowny" => {
            let exe = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "hsb".to_string());
            if cwd.join("main.hsb").is_file() {
                Ok((exe, vec!["main.hsb".to_string()]))
            } else {
                Ok((
                    exe,
                    vec![
                        "playground".to_string(),
                        "--port".to_string(),
                        port_str.to_string(),
                    ],
                ))
            }
        }
        "node" => {
            let pkg_raw = fs::read_to_string(cwd.join("package.json")).unwrap_or_default();
            let parsed: serde_json::Value =
                serde_json::from_str(&pkg_raw).unwrap_or(serde_json::Value::Null);
            let scripts = parsed.get("scripts").and_then(|s| s.as_object());
            let dev_cmd = scripts
                .and_then(|s| s.get("dev"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let has_dev = !dev_cmd.is_empty();
            let has_start = scripts.and_then(|s| s.get("start")).is_some();

            let script_name = if has_dev {
                "dev"
            } else if has_start {
                "start"
            } else {
                "dev"
            };

            let mut args = vec!["run".to_string(), script_name.to_string()];
            let lower = dev_cmd.to_ascii_lowercase();
            if (lower.contains("vite") || lower.contains("next"))
                && !lower.contains("--port")
                && !lower.contains(" -p")
            {
                args.push("--".to_string());
                args.push("--port".to_string());
                args.push(port_str.to_string());
            }
            let npm_bin = if cfg!(windows) { "npm.cmd" } else { "npm" };
            Ok((npm_bin.to_string(), args))
        }
        "python" => {
            let py_bin = if cfg!(windows) { "python" } else { "python3" };
            if cwd.join("manage.py").is_file() {
                Ok((
                    py_bin.to_string(),
                    vec![
                        "manage.py".to_string(),
                        "runserver".to_string(),
                        format!("0.0.0.0:{}", port_str),
                    ],
                ))
            } else if cwd.join("app.py").is_file() {
                Ok((py_bin.to_string(), vec!["app.py".to_string()]))
            } else if cwd.join("main.py").is_file() {
                Ok((py_bin.to_string(), vec!["main.py".to_string()]))
            } else {
                Ok((
                    py_bin.to_string(),
                    vec![
                        "-m".to_string(),
                        "http.server".to_string(),
                        port_str.to_string(),
                    ],
                ))
            }
        }
        "rust" => Ok(("cargo".to_string(), vec!["run".to_string()])),
        "go" => Ok(("go".to_string(), vec!["run".to_string(), ".".to_string()])),
        _ => Ok(("make".to_string(), vec![])),
    }
}

pub fn clean_project(cwd: &Path) -> Result<(usize, u64)> {
    const CLEAN_TARGETS: &[&str] = &[
        "target",
        "node_modules",
        "__pycache__",
        ".pytest_cache",
        "dist",
        ".next",
        ".turbo",
    ];
    let mut cleaned = 0usize;
    let mut total_bytes = 0u64;

    for name in CLEAN_TARGETS {
        let p = cwd.join(name);
        if p.exists() {
            let size = dir_byte_size(&p);
            trash_path(&p)?;
            cleaned += 1;
            total_bytes += size;
        }
    }
    Ok((cleaned, total_bytes))
}

fn dir_byte_size(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut idx = 0usize;
    while v >= 1024.0 && idx + 1 < UNITS.len() {
        v /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.2} {}", v, UNITS[idx])
    }
}

pub fn count_code_lines(dir: &Path) -> Result<Vec<StreamRecord>> {
    if !dir.exists() {
        bail!("Directory '{}' does not exist", dir.display());
    }
    #[derive(Default)]
    struct LangStats {
        files: i64,
        lines: i64,
        blank_lines: i64,
    }

    let mut by_lang: BTreeMap<&'static str, LangStats> = BTreeMap::new();
    let walker = WalkDir::new(dir).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        if e.file_type().is_dir() {
            let name = e.file_name().to_string_lossy();
            return !should_skip_dir(&name);
        }
        true
    });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(lang) = classify_language(entry.path()) else {
            continue;
        };
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        if bytes.iter().take(512).any(|&b| b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let stats = by_lang.entry(lang).or_default();
        stats.files += 1;
        for line in text.lines() {
            if line.trim().is_empty() {
                stats.blank_lines += 1;
            } else {
                stats.lines += 1;
            }
        }
    }

    let mut rows: Vec<(String, LangStats)> = by_lang
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    rows.sort_by(|a, b| b.1.lines.cmp(&a.1.lines).then_with(|| a.0.cmp(&b.0)));

    Ok(rows
        .into_iter()
        .map(|(lang, st)| {
            let mut rec = StreamRecord::new();
            rec.insert("language".to_string(), Value::String(lang));
            rec.insert("files".to_string(), Value::Int(st.files));
            rec.insert("lines".to_string(), Value::Int(st.lines));
            rec.insert("blank_lines".to_string(), Value::Int(st.blank_lines));
            rec
        })
        .collect())
}

fn classify_language(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("Rust"),
        "hsb" => Some("Hashbrowny"),
        "py" | "pyw" => Some("Python"),
        "js" | "mjs" | "cjs" => Some("JavaScript"),
        "ts" | "mts" => Some("TypeScript"),
        "tsx" => Some("TSX"),
        "jsx" => Some("JSX"),
        "go" => Some("Go"),
        "c" | "h" => Some("C"),
        "cpp" | "cc" | "cxx" | "hpp" => Some("C++"),
        "java" => Some("Java"),
        "sh" | "bash" | "zsh" => Some("Shell"),
        "ps1" => Some("PowerShell"),
        "html" | "htm" => Some("HTML"),
        "css" | "scss" => Some("CSS"),
        "json" => Some("JSON"),
        "toml" => Some("TOML"),
        "yaml" | "yml" => Some("YAML"),
        "md" => Some("Markdown"),
        "sql" => Some("SQL"),
        _ => None,
    }
}

pub fn generate_gitignore(cwd: &Path, stack: &str) -> Result<PathBuf> {
    let lower = stack.trim().to_ascii_lowercase();
    let content = match lower.as_str() {
        "rust" | "rs" => "/target/\n**/*.rs.bk\nCargo.lock\n.DS_Store\n",
        "node" | "js" | "ts" | "javascript" | "typescript" => {
            "node_modules/\ndist/\n.next/\n.turbo/\n.env\n*.log\n.DS_Store\n"
        }
        "python" | "py" => {
            "__pycache__/\n*.py[cod]\n.venv/\nvenv/\n.pytest_cache/\ndist/\nbuild/\n.env\n"
        }
        "go" | "golang" => "bin/\n*.exe\n*.test\n*.out\nvendor/\n.env\n",
        "kicad" => "*-backups/\n*.lck\n*.bak\n_autosave-*\nfp-info-cache\n",
        _ => "# Hashbrowny project ignores\n*.log\n.env\ntarget/\n.hsb_cache/\n",
    };
    let dest = cwd.join(".gitignore");
    fs::write(&dest, content)?;
    Ok(dest)
}

pub fn generate_readme(cwd: &Path, project_name: &str) -> Result<PathBuf> {
    let stack = detect_project_stack(cwd).unwrap_or_else(|| "general".to_string());
    let run_hint = match stack.as_str() {
        "rust" => "cargo run",
        "node" => "npm install && npm run dev",
        "python" => "python3 -m venv .venv && pip install -r requirements.txt",
        "go" => "go run .",
        _ => "hsb main.hsb",
    };
    let content = format!(
        "# {}\n\nA `{}` project managed with Hashbrowny (`hsb`).\n\n## Quick Start\n\n```sh\nhsb -c \"start project on port 5000\"\n# or directly:\n{}\n```\n",
        project_name, stack, run_hint
    );
    let dest = cwd.join("README.md");
    fs::write(&dest, content)?;
    Ok(dest)
}

pub fn watch_and_test(
    engine: &mut Engine,
    dir: &Path,
    stdout: &mut dyn Write,
) -> Result<i32> {
    if !dir.is_dir() {
        bail!("Directory '{}' does not exist", dir.display());
    }
    let stack = detect_project_stack(dir).unwrap_or_else(|| "hashbrowny".to_string());
    let max_events = std::env::var("HSB_WATCH_MAX_EVENTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX);
    let poll_ms = std::env::var("HSB_WATCH_INTERVAL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(200)
        .max(25);

    let mut prev_state = snapshot_file_mtimes(dir);
    let mut events = 0usize;
    let mut last_code = 0i32;

    let _ = writeln!(
        stdout,
        "Watching '{}' ({}) for changes and auto-running tests...",
        dir.display(),
        stack
    );

    loop {
        if engine.is_cancelled() || events >= max_events {
            break;
        }
        std::thread::sleep(Duration::from_millis(poll_ms));
        if engine.is_cancelled() {
            break;
        }
        let next_state = snapshot_file_mtimes(dir);
        if next_state != prev_state {
            prev_state = next_state;
            events += 1;
            last_code = run_project_tests_once(dir, &stack, stdout)?;
        }
    }
    Ok(last_code)
}

fn run_project_tests_once(dir: &Path, stack: &str, stdout: &mut dyn Write) -> Result<i32> {
    if stack == "hashbrowny" {
        let suite = crate::engine::testing::run_test_suite(dir)?;
        let _ = writeln!(stdout, "{}", crate::engine::testing::format_test_summary(&suite));
        return Ok(if suite.failed > 0 { 1 } else { 0 });
    }
    let (prog, args): (&str, &[&str]) = match stack {
        "rust" => ("cargo", &["test"]),
        "node" => (if cfg!(windows) { "npm.cmd" } else { "npm" }, &["test"]),
        "python" => ("pytest", &[]),
        "go" => ("go", &["test", "./..."]),
        _ => ("make", &["test"]),
    };
    let out = Command::new(prog)
        .args(args)
        .current_dir(dir)
        .output()
        .with_context(|| format!("Failed to invoke test runner '{}'", prog))?;
    let _ = stdout.write_all(&out.stdout);
    let _ = stdout.write_all(&out.stderr);
    Ok(out.status.code().unwrap_or(1))
}

fn snapshot_file_mtimes(dir: &Path) -> BTreeMap<PathBuf, (u64, u128)> {
    let mut map = BTreeMap::new();
    let walker = WalkDir::new(dir).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        if e.file_type().is_dir() {
            let name = e.file_name().to_string_lossy();
            return !should_skip_dir(&name);
        }
        true
    });
    for entry in walker.flatten() {
        if entry.file_type().is_file() {
            if let Ok(meta) = entry.metadata() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                map.insert(entry.path().to_path_buf(), (meta.len(), mtime));
            }
        }
    }
    map
}
