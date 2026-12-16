//! Phase 4 Integration Tests: VS Code-Style Predictive CLI, Command Palette,
//! Ghost-Text IntelliSense, Tab-Stops, Syntax Highlighting, and Headless TestBackend Rendering

use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::pkg::{init_project, install_package};
use hashbrowny::tui::app::{parse_ansi_line, render_studio, StudioApp};
use hashbrowny::tui::intellisense::{
    analyze_input, highlight_input_spans, CompletionKind, SyntaxStatus,
};
use hashbrowny::tui::palette::{fuzzy_score, PaletteIndex, TabStopState};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::fs;
use std::sync::Mutex;
use tempfile::tempdir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn test_command_palette_fuzzy_search_and_dynamic_indexing() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let pkg_store = dir.path().join("pkgs");
    std::env::set_var("HSB_PACKAGES_DIR", &pkg_store);

    // Create and install a local module so PaletteIndex indexes it dynamically
    let mod_dir = dir.path().join("cool-helpers");
    fs::create_dir_all(&mod_dir).unwrap();
    init_project(&mod_dir, Some("cool-helpers")).unwrap();

    let app_dir = dir.path().join("app");
    fs::create_dir_all(&app_dir).unwrap();
    install_package(&app_dir, Some(mod_dir.to_str().unwrap())).unwrap();

    let mut engine = Engine::new();
    engine.cwd = app_dir;
    engine
        .eval_source(
            r#"
            define deploy_service with target, env do
                show "deploying {target}"
            end
        "#,
        )
        .unwrap();

    let index = PaletteIndex::build(&engine);
    assert!(index.len() >= 70);

    // Subsequence fuzzy match (`sptsr` -> `spotlight search`)
    assert!(fuzzy_score("sptsr", "spotlight search").is_some());
    let spot_hits = index.search("sptlgt");
    assert!(spot_hits.iter().any(|e| e.verb == "spotlight search"));

    // Dynamic user function & installed module indexed
    let fn_hits = index.search("deploy_service");
    assert!(fn_hits
        .iter()
        .any(|e| e.badge == "User Fn" && e.syntax.contains("<target>, <env>")));

    let mod_hits = index.search("cool-helpers");
    assert!(mod_hits
        .iter()
        .any(|e| e.badge == "Module" && e.verb.contains("cool-helpers")));

    std::env::remove_var("HSB_PACKAGES_DIR");
}

#[test]
fn test_template_tab_stops_and_replacement() {
    let (tmpl, mut stops) = TabStopState::from_template(r#"notify "<title>" with "<message>""#);
    assert_eq!(tmpl, r#"notify "<title>" with "<message>""#);
    assert_eq!(stops.spans.len(), 2);
    assert_eq!(stops.active_span(), Some((8, 15))); // <title>

    // Jump forward and back
    assert_eq!(stops.next(), Some((23, 32))); // <message>
    assert_eq!(stops.prev(), Some((8, 15))); // <title>

    // Replace active `<title>` and verify `<message>` span shifts accurately
    let mut buf = tmpl;
    let cursor_after = stops.replace_active(&mut buf, "Deploy").unwrap();
    assert_eq!(buf, r#"notify "Deploy" with "<message>""#);
    assert_eq!(cursor_after, 14);
    assert_eq!(stops.spans.len(), 1);
    let (m_start, m_end) = stops.active_span().unwrap();
    assert_eq!(&buf[m_start..m_end], "<message>");

    // Replace second placeholder
    stops.replace_active(&mut buf, "Done!").unwrap();
    assert_eq!(buf, r#"notify "Deploy" with "Done!""#);
    assert!(!stops.is_active());
}

#[test]
fn test_ghost_text_multi_stage_and_parameter_completions() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let reg_file = dir.path().join("reg.db");
    let pkg_store = dir.path().join("pkgs");
    fs::write(dir.path().join("alpha_report.hsb"), "show 1").unwrap();
    fs::create_dir_all(dir.path().join("logs")).unwrap();
    std::env::set_var("HSB_REGISTRY_PATH", &reg_file);
    std::env::set_var("HSB_PACKAGES_DIR", &pkg_store);

    let mod_dir = dir.path().join("net-kit");
    fs::create_dir_all(&mod_dir).unwrap();
    init_project(&mod_dir, Some("net-kit")).unwrap();
    install_package(dir.path(), Some(mod_dir.to_str().unwrap())).unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();
    engine
        .eval_source(
            r#"
            set server_host to "127.0.0.1"
            set config key "ui/theme" to "golden"
        "#,
        )
        .unwrap();

    // 1. Verb ghost text before completion
    let snap_verb = analyze_input("spotl", &engine);
    assert_eq!(snap_verb.ghost_text.as_deref(), Some("ight search"));

    // 2. Multi-stage `then` pipeline prediction
    let snap_pipe = analyze_input("get processes then whe", &engine);
    assert_eq!(snap_pipe.ghost_text.as_deref(), Some("re"));
    let snap_pipe_open = analyze_input("get processes then ", &engine);
    assert_eq!(snap_pipe_open.syntax_status, SyntaxStatus::IncompleteBlock);
    let snap_err = analyze_input("set x to", &engine);
    assert!(matches!(snap_err.syntax_status, SyntaxStatus::SyntaxError(_)));

    // 3. FilePath live completion
    let snap_file = analyze_input("read file \"alpha", &engine);
    assert!(snap_file
        .dropdown
        .iter()
        .any(|c| c.kind == CompletionKind::FilePath && c.label == "alpha_report.hsb"));

    // 4. ConfigKey live completion
    let snap_cfg = analyze_input("read config key \"ui/", &engine);
    assert!(snap_cfg
        .dropdown
        .iter()
        .any(|c| c.kind == CompletionKind::ConfigKey && c.label == "ui/theme"));

    // 5. ModuleName live completion
    let snap_mod = analyze_input("load module \"net", &engine);
    assert!(snap_mod
        .dropdown
        .iter()
        .any(|c| c.kind == CompletionKind::ModuleName && c.label == "net-kit"));

    // 6. Variable interpolation completion inside `{...`
    let snap_var = analyze_input("show \"host={serv", &engine);
    assert_eq!(snap_var.ghost_text.as_deref(), Some("er_host}"));
    assert!(snap_var
        .dropdown
        .iter()
        .any(|c| c.kind == CompletionKind::Variable && c.label == "server_host"));

    // 7. Cross-OS hint & live parser status
    let snap_notify = analyze_input(r#"notify "Hi" with "World""#, &engine);
    assert_eq!(snap_notify.syntax_status, SyntaxStatus::Valid);
    assert!(snap_notify.cross_os_hint.contains("notify-send"));
    assert!(snap_notify.cross_os_hint.contains("osascript"));

    std::env::remove_var("HSB_REGISTRY_PATH");
    std::env::remove_var("HSB_PACKAGES_DIR");
}

#[test]
fn test_syntax_highlighting_and_headless_ratatui_rendering() {
    let spans = highlight_input_spans(r#"notify "Build {status}" with "ok" then show 500mb"#);
    let reconstructed: String = spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(
        reconstructed,
        r#"notify "Build {status}" with "ok" then show 500mb"#
    );

    let ansi_line = parse_ansi_line("\x1b[32mPASS\x1b[0m all checks");
    assert_eq!(ansi_line.spans[0].content, "PASS");

    let mut engine = Engine::new();
    engine.set_var("status".to_string(), Value::String("green".to_string()));

    let mut app = StudioApp::new(false);
    app.input = "spotl".to_string();
    app.cursor = app.input.len();
    app.push_command_echo("show 42");
    app.push_output("42", false);

    let snapshot = analyze_input(&app.input, &engine);
    let palette_index = PaletteIndex::build(&engine);

    // 1. Render main Studio view with inline ghost text
    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            render_studio(f, &app, &snapshot, &[], "/tmp/demo", "linux");
        })
        .unwrap();

    let buf_str = buffer_to_string(terminal.backend().buffer());
    assert!(buf_str.contains("Hashbrowny Studio (hsb)"));
    assert!(buf_str.contains("hsb > spotlight search"));
    assert!(buf_str.contains("Output Stream"));

    // 2. Open `Ctrl+P` Command Palette overlay and render
    app.open_palette();
    app.palette_query = "notify".to_string();
    let matches = palette_index.search(&app.palette_query);

    terminal
        .draw(|f| {
            render_studio(f, &app, &snapshot, &matches, "/tmp/demo", "linux");
        })
        .unwrap();

    let palette_buf_str = buffer_to_string(terminal.backend().buffer());
    assert!(palette_buf_str.contains("Command Palette"));
    assert!(palette_buf_str.contains("notify"));
    assert!(palette_buf_str.contains("[Builders"));
}

fn buffer_to_string(buf: &ratatui::buffer::Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}
