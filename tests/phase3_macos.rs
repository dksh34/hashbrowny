//! Phase 3 Integration Tests: macOS Backend, Cross-OS Desktop Builders,
//! Legacy macOS Shims, Grammar Introspection, and macOS Packaging Assets

use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::registry::{find_command, global_registry, predict_next_tokens, ParamType};
use hashbrowny::os::macos::{
    parse_launchctl_list, parse_macos_ps_output, HomebrewPackageManager, MacOsPlatform,
};
use hashbrowny::os::{OsFamily, OsPlatform};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn write_mock_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    fs::write(&p, format!("#!/usr/bin/env bash\nset -e\n{}\n", body)).unwrap();
    let mut perms = fs::metadata(&p).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&p, perms).unwrap();
    p
}

#[test]
fn test_macos_ps_and_launchctl_parsers() {
    let ps_raw = "\
  1     1  12456 Ss   /sbin/launchd
 412   412 512000 R    /Applications/Google Chrome.app/Contents/MacOS/Google Chrome
 901   901   4096 S    /opt/homebrew/bin/hsb
";
    let procs = parse_macos_ps_output(ps_raw);
    assert_eq!(procs.len(), 3);
    assert_eq!(procs[0].pid, 1);
    assert_eq!(procs[0].name, "launchd");
    assert_eq!(procs[0].memory_bytes, 12456 * 1024);

    assert_eq!(procs[1].pid, 412);
    assert_eq!(procs[1].name, "Google Chrome");
    assert_eq!(procs[1].memory_bytes, 512000 * 1024);

    let launch_raw = "\
PID\tStatus\tLabel
442\t0\tcom.apple.Finder
-\t0\tsh.hashbrowny.nightly
";
    let st_active = parse_launchctl_list(launch_raw, "com.apple.Finder");
    assert!(st_active.active);
    assert!(st_active.state_description.contains("442"));

    let st_idle = parse_launchctl_list(launch_raw, "sh.hashbrowny.nightly");
    assert!(!st_idle.active);
    assert!(st_idle.state_description.contains("inactive"));
}

#[test]
fn test_macos_platform_mocked_brew_launchctl_defaults_and_ps() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let log_file = dir.path().join("mock_calls.log");

    let mock_ps = write_mock_script(
        dir.path(),
        "mock-ps",
        "printf '  100   100  20480 S    /usr/local/bin/hsb\\n'",
    );
    let mock_brew = write_mock_script(
        dir.path(),
        "mock-brew",
        &format!(
            "echo \"brew $*\" >> \"{}\"\nif [ \"$1\" = \"search\" ]; then echo 'ripgrep'; fi\nif [ \"$1\" = \"list\" ]; then echo 'ripgrep 14.1.0'; fi",
            log_file.display()
        ),
    );
    let mock_launchctl = write_mock_script(
        dir.path(),
        "mock-launchctl",
        &format!(
            "echo \"launchctl $*\" >> \"{}\"\nif [ \"$1\" = \"print\" ]; then echo 'state = running'; fi\nif [ \"$1\" = \"list\" ]; then printf 'PID\\tStatus\\tLabel\\n123\\t0\\tsh.hashbrowny.agent\\n'; fi",
            log_file.display()
        ),
    );
    let mock_defaults = write_mock_script(
        dir.path(),
        "mock-defaults",
        &format!(
            "echo \"defaults $*\" >> \"{}\"\nif [ \"$1\" = \"read\" ]; then echo '1'; fi",
            log_file.display()
        ),
    );

    std::env::set_var("HSB_PS_BIN", &mock_ps);
    std::env::set_var("HSB_BREW_BIN", &mock_brew);
    std::env::set_var("HSB_LAUNCHCTL_BIN", &mock_launchctl);
    std::env::set_var("HSB_DEFAULTS_BIN", &mock_defaults);

    let plat = MacOsPlatform::new();
    assert_eq!(plat.family(), OsFamily::MacOs);
    assert_eq!(plat.name(), "macos");

    // Process list
    let procs = plat.process_manager().list_processes().unwrap();
    assert_eq!(procs.len(), 1);
    assert_eq!(procs[0].name, "hsb");
    assert_eq!(procs[0].memory_bytes, 20480 * 1024);

    // Homebrew
    assert_eq!(plat.package_manager().backend_name(), "brew");
    assert_eq!(plat.package_manager().install("ripgrep").unwrap(), 0);
    assert_eq!(plat.package_manager().remove("ripgrep").unwrap(), 0);
    assert!(plat.package_manager().search("rip").unwrap().contains("ripgrep"));
    let brew = HomebrewPackageManager;
    assert_eq!(brew.update().unwrap(), 0);
    assert_eq!(brew.upgrade(Some("ripgrep")).unwrap(), 0);
    assert_eq!(brew.list().unwrap(), vec!["ripgrep 14.1.0".to_string()]);

    // Launchd
    assert_eq!(plat.service_manager().backend_name(), "launchd");
    let svc_st = plat.service_manager().status("sh.hashbrowny.agent").unwrap();
    assert!(svc_st.active);
    assert_eq!(plat.service_manager().start("sh.hashbrowny.agent").unwrap(), 0);
    assert_eq!(plat.service_manager().restart("sh.hashbrowny.agent").unwrap(), 0);
    assert_eq!(plat.service_manager().stop("sh.hashbrowny.agent").unwrap(), 0);

    // Defaults (typed write + read + delete)
    plat.write_system_setting("com.apple.dock", "autohide", "true")
        .unwrap();
    plat.write_system_setting("com.apple.dock", "tilesize", "48")
        .unwrap();
    plat.write_system_setting("com.apple.dock", "orientation", "left")
        .unwrap();
    assert_eq!(
        plat.read_system_setting("com.apple.dock", "autohide").unwrap(),
        Some("1".to_string())
    );
    assert!(plat
        .delete_system_setting("com.apple.dock", "autohide")
        .unwrap());

    let log_text = fs::read_to_string(&log_file).unwrap();
    assert!(log_text.contains("brew install ripgrep"));
    assert!(log_text.contains("defaults write com.apple.dock autohide -bool true"));
    assert!(log_text.contains("defaults write com.apple.dock tilesize -int 48"));
    assert!(log_text.contains("defaults write com.apple.dock orientation -string left"));
    assert!(log_text.contains("defaults delete com.apple.dock autohide"));
    assert!(log_text.contains("launchctl kickstart -k"));
    assert!(log_text.contains("launchctl bootout"));

    std::env::remove_var("HSB_PS_BIN");
    std::env::remove_var("HSB_BREW_BIN");
    std::env::remove_var("HSB_LAUNCHCTL_BIN");
    std::env::remove_var("HSB_DEFAULTS_BIN");
}

#[test]
fn test_cross_os_desktop_builders_and_pipelines() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let notify_log = dir.path().join("notify.jsonl");
    let open_log = dir.path().join("open.jsonl");
    let awake_marker = dir.path().join("awake_done.txt");
    let search_dir = dir.path().join("workspace");
    fs::create_dir_all(search_dir.join("sub")).unwrap();
    fs::write(search_dir.join("app_config.hsb"), "show 1").unwrap();
    fs::write(search_dir.join("sub/other_config.txt"), "cfg").unwrap();
    fs::write(search_dir.join("notes.md"), "readme").unwrap();

    std::env::set_var("HSB_NOTIFY_LOG", &notify_log);
    std::env::set_var("HSB_OPEN_LOG", &open_log);
    std::env::set_var("HSB_SPOTLIGHT_FALLBACK", "1");
    std::env::set_var("HSB_AWAKE_DRY_RUN", "1");

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        notify "Build Complete" with "Hashbrowny Phase 3 passed"
        open app "Terminal"
        open url "https://hashbrowny.sh"
        keep awake for 10 milliseconds
        keep awake while running "printf ok > '{awake}'"
        set hits to output of spotlight search "config" in "workspace" then sort by name then select name, path
        set hit_count to length of hits
        set first_hit to hits[0][name]
    "#,
        awake = awake_marker.display()
    );
    engine.eval_source(&script).unwrap();

    assert_eq!(engine.get_var("hit_count"), Some(Value::Int(2)));
    assert_eq!(
        engine.get_var("first_hit"),
        Some(Value::String("app_config.hsb".to_string()))
    );
    assert_eq!(fs::read_to_string(&awake_marker).unwrap(), "ok");

    let nlog = fs::read_to_string(&notify_log).unwrap();
    assert!(nlog.contains("Build Complete"));
    assert!(nlog.contains("Hashbrowny Phase 3 passed"));

    let olog = fs::read_to_string(&open_log).unwrap();
    assert!(olog.contains("\"kind\":\"app\""));
    assert!(olog.contains("\"target\":\"Terminal\""));
    assert!(olog.contains("\"kind\":\"url\""));
    assert!(olog.contains("https://hashbrowny.sh"));

    std::env::remove_var("HSB_NOTIFY_LOG");
    std::env::remove_var("HSB_OPEN_LOG");
    std::env::remove_var("HSB_SPOTLIGHT_FALLBACK");
    std::env::remove_var("HSB_AWAKE_DRY_RUN");
}

#[test]
fn test_macos_legacy_shims() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempdir().unwrap();
    let reg_file = dir.path().join("reg.db");
    let open_log = dir.path().join("open_shim.jsonl");
    let caffeinate_marker = dir.path().join("caff.txt");
    let search_dir = dir.path().join("files");
    fs::create_dir_all(&search_dir).unwrap();
    fs::write(search_dir.join("target_report.pdf"), "pdf").unwrap();

    std::env::set_var("HSB_REGISTRY_PATH", &reg_file);
    std::env::set_var("HSB_OPEN_LOG", &open_log);
    std::env::set_var("HSB_SPOTLIGHT_FALLBACK", "1");
    std::env::set_var("HSB_AWAKE_DRY_RUN", "1");
    std::env::set_var("HSB_FORCE_SHIMS", "1");

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        defaults write com.apple.dock autohide -bool true
        set dock_val to output of defaults read com.apple.dock autohide
        set found_md to output of mdfind -onlyin "{sdir}" report
        set spoken to output of run say "hello macos"
        open -a Safari
        caffeinate "printf awake > '{caff}'"
    "#,
        sdir = search_dir.display(),
        caff = caffeinate_marker.display()
    );
    engine.eval_source(&script).unwrap();

    assert_eq!(engine.get_var("dock_val"), Some(Value::String("true".to_string())));
    assert!(engine
        .get_var("found_md")
        .unwrap()
        .to_string()
        .contains("target_report.pdf"));
    assert_eq!(
        engine.get_var("spoken"),
        Some(Value::String("hello macos".to_string()))
    );
    assert_eq!(fs::read_to_string(&caffeinate_marker).unwrap(), "awake");
    assert!(fs::read_to_string(&open_log).unwrap().contains("Safari"));

    std::env::remove_var("HSB_REGISTRY_PATH");
    std::env::remove_var("HSB_OPEN_LOG");
    std::env::remove_var("HSB_SPOTLIGHT_FALLBACK");
    std::env::remove_var("HSB_AWAKE_DRY_RUN");
    std::env::remove_var("HSB_FORCE_SHIMS");
}

#[test]
fn test_phase3_registry_and_macos_packaging_scripts() {
    let reg = global_registry();
    assert!(reg.len() >= 70);

    let spot = find_command("spotlight search").expect("spotlight search registered");
    assert_eq!(spot.params[0].param_type, ParamType::String);

    let open_url_spec = find_command("open url").expect("open url registered");
    assert_eq!(open_url_spec.params[0].param_type, ParamType::Url);

    let awake_preds = predict_next_tokens("keep awake ");
    assert!(awake_preds.iter().any(|p| p.token == "for"));
    assert!(awake_preds.iter().any(|p| p.token == "while running"));

    // Validate Info.plist & macOS shell scripts syntax
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plist = fs::read_to_string(manifest_dir.join("installers/macos/Info.plist")).unwrap();
    assert!(plist.contains("sh.hashbrowny.hsb"));
    assert!(plist.contains("hashbrowny-launcher"));
    assert!(plist.contains("<string>hsb</string>"));

    for script_name in [
        "installers/macos/hashbrowny-launcher.sh",
        "installers/macos/build-macos-bundle.sh",
        "installers/macos/build-pkg-dmg.sh",
        "installers/macos/install.sh",
    ] {
        let st = Command::new("bash")
            .arg("-n")
            .arg(manifest_dir.join(script_name))
            .status()
            .unwrap();
        assert!(st.success(), "bash -n failed for {}", script_name);
    }
}
