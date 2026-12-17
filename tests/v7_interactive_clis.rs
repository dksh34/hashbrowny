use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hashbrowny::builders::{power_suite, registry_store, snapshots, universal_os};
use hashbrowny::compiler::{compile_source, TargetShell};
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::tui::cheatsheet::{CheatsheetAction, CheatsheetApp};
use hashbrowny::tui::explorer::ExplorerApp;
use hashbrowny::tui::mission_control::{HubTab, MissionControlApp};
use hashbrowny::tui::search_engine::{AtlasCategory, SearchEngine};
use hashbrowny::tui::{TuiMode, TuiSuiteState};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::fs;
use std::process::Command;
use std::sync::Mutex;
use tempfile::TempDir;

static V7_ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvRestore {
    saved: Vec<(&'static str, Option<String>)>,
}

impl EnvRestore {
    fn set(pairs: &[(&'static str, String)]) -> Self {
        let mut saved = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            saved.push((*k, std::env::var(k).ok()));
            unsafe {
                std::env::set_var(k, v);
            }
        }
        Self { saved }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (k, prev) in &self.saved {
            unsafe {
                match prev {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn key_mod(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn left_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn find_text_coords(terminal: &Terminal<TestBackend>, needle: &str) -> Option<(u16, u16)> {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    for y in 0..area.height {
        let mut row_str = String::with_capacity(area.width as usize);
        for x in 0..area.width {
            row_str.push_str(buf[(x, y)].symbol());
        }
        if let Some(col_byte) = row_str.find(needle) {
            let col_char = row_str[..col_byte].chars().count() as u16;
            return Some((col_char, y));
        }
    }
    None
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..buf.area.height {
        let mut s = String::new();
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        lines.push(s.trim_end().to_string());
    }
    lines.join("\n")
}

#[test]
fn test_v7_search_engine_autocomplete_chips_synonyms_typo_and_history() {
    let _lock = V7_ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let hist_path = tmp.path().join("search_hist.txt");
    let _env = EnvRestore::set(&[(
        "HSB_SEARCH_HISTORY_PATH",
        hist_path.to_string_lossy().into_owned(),
    )]);

    let mut engine = SearchEngine::new();

    // Empty query includes popular quick-discovery chips
    let empty_out = engine.search("", AtlasCategory::All);
    assert!(
        empty_out.results.len() > 80,
        "Expected full CommandSpec catalog in Atlas"
    );
    assert!(!empty_out.suggestions.is_empty());

    // Intent & synonym ranking ("kill port" -> stop process on port)
    let port_out = engine.search("kill port", AtlasCategory::All);
    assert!(
        port_out
            .results
            .iter()
            .take(5)
            .any(|r| r.spec.verb == "stop process on port"),
        "Expected 'stop process on port' in top results for 'kill port'"
    );

    // "unzip" -> extract
    let unzip_out = engine.search("unzip", AtlasCategory::All);
    assert!(
        unzip_out
            .results
            .iter()
            .take(5)
            .any(|r| r.spec.verb == "extract"),
        "Expected 'extract' in top results for 'unzip'"
    );

    // "wifi" -> show wifi password for
    let wifi_out = engine.search("wifi", AtlasCategory::All);
    assert!(
        wifi_out
            .results
            .iter()
            .take(3)
            .any(|r| r.spec.verb.contains("wifi")),
        "Expected wifi command in top results for 'wifi'"
    );

    // Category filter chip narrowing (`cat:devops`)
    let devops_out = engine.search("cat:devops", AtlasCategory::All);
    assert!(!devops_out.results.is_empty());
    assert!(devops_out
        .results
        .iter()
        .all(|r| r.category == AtlasCategory::DevOpsAndDocker));
    assert!(devops_out.results.len() < empty_out.results.len());

    // OS filter chip narrowing (`os:macos` vs `os:windows`)
    let macos_out = engine.search("os:macos", AtlasCategory::All);
    let win_out = engine.search("os:windows", AtlasCategory::All);
    assert!(!macos_out.results.is_empty());
    assert!(!win_out.results.is_empty());
    assert!(macos_out.results.len() < empty_out.results.len());

    // Typo correction ("Did you mean...?")
    let typo_out = engine.search("snaphot", AtlasCategory::All);
    assert!(
        typo_out
            .did_you_mean
            .as_deref()
            .is_some_and(|s| s.contains("snapshot")),
        "Expected 'Did you mean' containing snapshot, got {:?}",
        typo_out.did_you_mean
    );

    // Persistent search history
    engine.record_search("cat:devops container");
    let reloaded = SearchEngine::new();
    assert_eq!(reloaded.history().first().map(String::as_str), Some("cat:devops container"));
    let prefix_out = reloaded.search("cat:dev", AtlasCategory::All);
    assert!(prefix_out
        .suggestions
        .iter()
        .any(|s| s.text == "cat:devops container"));
}

#[test]
fn test_v7_cheatsheet_mouse_categories_search_params_and_run() {
    let _lock = V7_ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let _env = EnvRestore::set(&[(
        "HSB_SEARCH_HISTORY_PATH",
        tmp.path().join("cs_hist.txt").to_string_lossy().into_owned(),
    )]);

    let mut hsb = Engine::new();
    let mut app = CheatsheetApp::new();
    let mut terminal = Terminal::new(TestBackend::new(130, 38)).unwrap();

    terminal
        .draw(|f| app.render(f, f.area()))
        .unwrap();

    // Mouse-click the "Security & Crypto" sidebar category
    let (cx, cy) = find_text_coords(&terminal, "Security & Crypto").expect("sidebar category missing");
    app.handle_mouse(left_click(cx, cy), &mut hsb);
    assert_eq!(app.active_category, AtlasCategory::SecurityAndCrypto);

    // Type "hash text" into search
    for ch in "hash text".chars() {
        app.handle_key(key(KeyCode::Char(ch)), &mut hsb);
    }
    assert_eq!(
        app.selected_result().map(|r| r.spec.verb),
        Some("hash text")
    );

    // Re-render to update param fields & [ Run Command ] coordinates
    terminal
        .draw(|f| app.render(f, f.area()))
        .unwrap();

    // Click `[ Run Command ]` button
    let (rx, ry) = find_text_coords(&terminal, "[ Run Command ]").expect("[ Run Command ] missing");
    let act = app.handle_mouse(left_click(rx + 2, ry), &mut hsb);
    assert_eq!(act, CheatsheetAction::None);
    assert!(
        app.runner_output.len() >= 2,
        "Expected inline runner output, got {:?}",
        app.runner_output
    );
    let joined = app
        .runner_output
        .iter()
        .map(|(l, _)| l.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("hash text"), "Output should echo built command: {}", joined);

    // Verify `[ Send to REPL ]` returns the built command
    let (sx, sy) = find_text_coords(&terminal, "[ Send to REPL ]").expect("[ Send to REPL ] missing");
    let send_act = app.handle_mouse(left_click(sx + 2, sy), &mut hsb);
    assert!(matches!(send_act, CheatsheetAction::SendToRepl(s) if s.contains("hash text")));
}

#[test]
fn test_v7_explorer_navigation_preview_projects_and_toolbar() {
    let _lock = V7_ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let proj_root = tmp.path().join("workspace");
    let app_dir = proj_root.join("alpha-rust");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("Cargo.toml"),
        "[package]\nname = \"alpha-rust\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(app_dir.join("README.md"), "# Alpha Rust Project\nLine 2").unwrap();
    fs::write(app_dir.join("src/main.rs"), "fn main() {}\n").unwrap();

    let trash_dir = tmp.path().join("Trash");
    let snap_dir = tmp.path().join("snaps");
    let _env = EnvRestore::set(&[
        ("HSB_PROJECTS_ROOT", proj_root.to_string_lossy().into_owned()),
        ("HSB_TRASH_DIR", trash_dir.to_string_lossy().into_owned()),
        ("HSB_SNAPSHOTS_DIR", snap_dir.to_string_lossy().into_owned()),
        ("HSB_DRY_PROJECT_START", "1".to_string()),
    ]);

    let mut engine = Engine::new();
    engine.cwd = app_dir.clone();
    let mut app = ExplorerApp::new(app_dir.clone());
    let mut terminal = Terminal::new(TestBackend::new(130, 38)).unwrap();

    // Render initial directory
    terminal.draw(|f| app.render(f, f.area())).unwrap();

    // Toggle `[ Projects ]` via mouse click
    let (px, py) = find_text_coords(&terminal, "[ Projects ]").expect("[ Projects ] toggle missing");
    app.handle_mouse(left_click(px + 2, py), &mut engine);
    assert!(app.show_projects);
    assert!(app.projects.iter().any(|p| p.name == "alpha-rust"));

    // Toggle back to files, select README.md and verify right preview + Hash SHA-256 button
    app.handle_mouse(left_click(px + 2, py), &mut engine);
    assert!(!app.show_projects);

    terminal.draw(|f| app.render(f, f.area())).unwrap();
    let (rx, ry) = find_text_coords(&terminal, "README.md").expect("README.md entry missing");
    app.handle_mouse(left_click(rx, ry), &mut engine);
    let preview_joined = app.preview_lines.join("\n");
    assert!(
        preview_joined.contains("Alpha Rust Project"),
        "Expected README preview, got: {}",
        preview_joined
    );

    // Click `[ Hash SHA-256 ]` toolbar button
    let (hx, hy) = find_text_coords(&terminal, "[ Hash SHA-256 ]").expect("[ Hash SHA-256 ] missing");
    app.handle_mouse(left_click(hx + 2, hy), &mut engine);
    assert!(app.status_message.contains("SHA-256"));

    // Click `[ Snapshot ]` toolbar button
    let (nx, ny) = find_text_coords(&terminal, "[ Snapshot ]").expect("[ Snapshot ] missing");
    app.handle_mouse(left_click(nx + 2, ny), &mut engine);
    assert!(app.status_message.contains("Snapshot"));

    // Inline command execution
    app.command_input = "set x_exp to \"ok\"".to_string();
    app.run_inline_command(&mut engine);
    assert_eq!(engine.get_var("x_exp"), Some(Value::String("ok".to_string())));

    // Click `[ Safe Trash ]` on selected README.md
    app.handle_mouse(left_click(rx, ry), &mut engine);
    terminal.draw(|f| app.render(f, f.area())).unwrap();
    let (tx, ty) = find_text_coords(&terminal, "[ Safe Trash ]").expect("[ Safe Trash ] missing");
    app.handle_mouse(left_click(tx + 2, ty), &mut engine);
    assert!(app.status_message.contains("Moved to Safe Trash"));
}

#[test]
fn test_v7_mission_control_tabs_snapshots_config_and_containers() {
    let _lock = V7_ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let snap_dir = tmp.path().join("snaps");
    let reg_path = tmp.path().join("registry.db");
    let notes_path = tmp.path().join("notes.jsonl");
    let vault_path = tmp.path().join("vault.db");

    // Create hermetic mock docker binary returning JSON stats
    let mock_bin = tmp.path().join("mock_docker.sh");
    fs::write(
        &mock_bin,
        "#!/bin/sh\nif [ \"$1\" = \"stats\" ]; then\n  echo '{\"Name\":\"api-v7\",\"CPUPerc\":\"1.2%\",\"MemUsage\":\"32MiB / 1GiB\",\"NetIO\":\"1kB / 1kB\",\"PIDs\":\"4\"}'\n  exit 0\nfi\necho \"docker ok: $*\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&mock_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_bin, perms).unwrap();
    }

    let _env = EnvRestore::set(&[
        ("HSB_SNAPSHOTS_DIR", snap_dir.to_string_lossy().into_owned()),
        ("HSB_REGISTRY_PATH", reg_path.to_string_lossy().into_owned()),
        ("HSB_NOTES_PATH", notes_path.to_string_lossy().into_owned()),
        ("HSB_VAULT_PATH", vault_path.to_string_lossy().into_owned()),
        ("HSB_CONTAINER_BIN", mock_bin.to_string_lossy().into_owned()),
        ("HSB_VAULT_KEY", "v7-test-key".to_string()),
    ]);

    let engine = Engine::new();
    let mut engine_mut = Engine::new();
    let src_dir = tmp.path().join("snap_src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("data.txt"), "snapshot payload").unwrap();
    snapshots::snapshot_folder(&src_dir, "release-v7").unwrap();
    registry_store::set_config_key(
        engine.platform.as_ref(),
        "ui.theme",
        Value::String("midnight".to_string()),
    )
    .unwrap();
    power_suite::save_note("Deploy at 5pm", Some("ops")).unwrap();
    universal_os::save_secret("github_token", "sec-123").unwrap();

    let mut hub = MissionControlApp::new(&engine);
    let mut terminal = Terminal::new(TestBackend::new(130, 38)).unwrap();
    terminal.draw(|f| hub.render(f, f.area())).unwrap();

    // Tab 0 starts on Processes & Ports
    assert_eq!(hub.active_tab, HubTab::ProcessesAndPorts);
    assert!(hub.rows.iter().any(|r| r.kind == "Process"));

    // Mouse-click Tab 1: Containers & Cluster
    let (t1x, t1y) = find_text_coords(&terminal, "Containers & Cluster").expect("Tab 1 missing");
    hub.handle_mouse(left_click(t1x + 1, t1y), &mut engine_mut);
    assert_eq!(hub.active_tab, HubTab::ContainersAndCluster);
    assert!(hub.rows.iter().any(|r| r.id == "api-v7"));

    // Mouse-click Tab 2: Snapshots & Tasks
    terminal.draw(|f| hub.render(f, f.area())).unwrap();
    let (t2x, t2y) = find_text_coords(&terminal, "Snapshots & Tasks").expect("Tab 2 missing");
    hub.handle_mouse(left_click(t2x + 1, t2y), &mut engine_mut);
    assert_eq!(hub.active_tab, HubTab::SnapshotsAndTasks);
    assert!(hub.rows.iter().any(|r| r.kind == "Snapshot" && r.id == "release-v7"));

    // Mouse-click Tab 3: Vault, Config & Notes
    terminal.draw(|f| hub.render(f, f.area())).unwrap();
    let (t3x, t3y) = find_text_coords(&terminal, "Vault, Config & Notes").expect("Tab 3 missing");
    hub.handle_mouse(left_click(t3x + 1, t3y), &mut engine_mut);
    assert_eq!(hub.active_tab, HubTab::VaultConfigNotes);
    let rendered = {
        terminal.draw(|f| hub.render(f, f.area())).unwrap();
        buffer_text(&terminal)
    };
    assert!(rendered.contains("ui.theme"));
    assert!(rendered.contains("Deploy at 5pm"));
    assert!(rendered.contains("github_token"));
}

#[test]
fn test_v7_unified_switcher_f1_f4_mouse_grammar_and_cli_help() {
    let _lock = V7_ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let _env = EnvRestore::set(&[(
        "HSB_SEARCH_HISTORY_PATH",
        tmp.path().join("suite_hist.txt").to_string_lossy().into_owned(),
    )]);

    let mut engine = Engine::new();
    let mut suite = TuiSuiteState::new(&engine, TuiMode::Cheatsheet, false);
    let mut terminal = Terminal::new(TestBackend::new(130, 38)).unwrap();

    // Preserved state in Cheatsheet before switching
    suite.cheatsheet.set_query("docker");
    terminal.draw(|f| suite.render(f, &engine)).unwrap();

    // Click `[F2] Files & Projects` on the unified top bar
    let (f2x, f2y) = find_text_coords(&terminal, "[F2] Files & Projects").expect("[F2] bar missing");
    suite.handle_mouse(left_click(f2x + 1, f2y), &mut engine);
    assert_eq!(suite.active_mode, TuiMode::Files);

    // Switch via F3 -> Hub, F4 -> Studio, F1 -> Cheatsheet (still holding query "docker")
    suite.handle_key(key(KeyCode::F(3)), &mut engine);
    assert_eq!(suite.active_mode, TuiMode::Hub);

    suite.handle_key(key(KeyCode::F(4)), &mut engine);
    assert_eq!(suite.active_mode, TuiMode::Studio);

    suite.handle_key(key(KeyCode::F(1)), &mut engine);
    assert_eq!(suite.active_mode, TuiMode::Cheatsheet);
    assert_eq!(suite.cheatsheet.query, "docker");

    // Ctrl+Q cleanly sets should_exit
    suite.handle_key(key_mod(KeyCode::Char('q'), KeyModifiers::CONTROL), &mut engine);
    assert!(suite.should_exit);

    // Pure-English launcher parsing & transpilation
    let script = "open cheatsheet\nopen file explorer\nopen mission control\n";
    assert!(parse_script(script).is_ok());
    let bash = compile_source(script, TargetShell::Bash).unwrap();
    assert!(bash.contains("hsb cheatsheet"));
    assert!(bash.contains("hsb files"));
    assert!(bash.contains("hsb hub"));

    let ps1 = compile_source(script, TargetShell::parse("pwsh").unwrap()).unwrap();
    assert!(ps1.contains("hsb cheatsheet"));
    assert!(ps1.contains("hsb files"));
    assert!(ps1.contains("hsb hub"));

    // Verify compiled CLI exposes `cheatsheet`, `files`, `hub`, `control`
    let bin = env!("CARGO_BIN_EXE_hsb");
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("cheatsheet"));
    assert!(stdout.contains("files"));
    assert!(stdout.contains("hub"));

    let ctrl_help = Command::new(bin).args(["control", "--help"]).output().unwrap();
    assert!(ctrl_help.status.success());
}
