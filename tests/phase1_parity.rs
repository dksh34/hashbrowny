//! End-to-End Phase 1 (Linux/POSIX Bash Parity) Integration Tests

use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::{needs_continuation, parse_script};
use std::fs;
use tempfile::tempdir;

#[test]
fn test_variables_fillers_arrays_maps_and_interpolation() {
    let mut engine = Engine::new();
    let script = r#"
        please set the x to 10
        set y to x + 25
        set items to ["alpha", "beta"]
        append "gamma" to the items
        set item 1 of items to "BETA"
        set config to {"host": "127.0.0.1", "port": 8080}
        set key "port" in config to 9090
        set summary to "{config.host}:{config[port]} -> {items[1]} ({y})"
    "#;
    let code = engine.eval_source(script).expect("script should succeed");
    assert_eq!(code, 0);
    assert_eq!(
        engine.get_var("summary"),
        Some(Value::String("127.0.0.1:9090 -> BETA (35)".to_string()))
    );
    assert_eq!(
        engine.eval_source("set n to length of items").unwrap(),
        0
    );
    assert_eq!(engine.get_var("n"), Some(Value::Int(3)));
}

#[test]
fn test_streaming_pipeline_and_redirections() {
    let dir = tempdir().unwrap();
    let log_path = dir.path().join("app.log");
    let out_path = dir.path().join("out.txt");
    let err_path = dir.path().join("err.txt");

    fs::write(
        &log_path,
        "info: boot ok\nerror: zeta crash\nwarn: disk 80%\nerror: alpha timeout\nerror: beta io\n",
    )
    .unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    // Canonical user prompt example with optional filler words + stream append
    let code = engine
        .eval_source(
            r#"
            please find the text "error" in "app.log" then sort the lines saving the output to "out.txt"
            show "---done---" appending output to "out.txt"
        "#,
        )
        .unwrap();
    assert_eq!(code, 0);

    let result = fs::read_to_string(&out_path).unwrap();
    assert_eq!(
        result,
        "error: alpha timeout\nerror: beta io\nerror: zeta crash\n---done---\n"
    );

    // Test mixed builtin -> external binary (`tr`) -> builtin pipeline
    let mixed_out = dir.path().join("mixed.txt");
    let code = engine
        .eval_source(&format!(
            r#"
            find text "error" in "app.log" then tr "a-z" "A-Z" then first 2 lines saving output to "{}"
        "#,
            mixed_out.display()
        ))
        .unwrap();
    assert_eq!(code, 0);
    let mixed_content = fs::read_to_string(&mixed_out).unwrap();
    assert_eq!(mixed_content, "ERROR: ZETA CRASH\nERROR: ALPHA TIMEOUT\n");

    // Test stderr redirection (`saving errors to`) and `merging errors into output`
    let _ = engine
        .eval_source(&format!(
            r#"read file "nonexistent_file.xyz" saving errors to "{}""#,
            err_path.display()
        ))
        .unwrap();
    let err_text = fs::read_to_string(&err_path).unwrap();
    assert!(err_text.contains("cannot read"));

    let merged_path = dir.path().join("merged.txt");
    let _ = engine
        .eval_source(&format!(
            r#"sh -c "echo out_line; echo err_line >&2" saving output to "{}" merging errors into output"#,
            merged_path.display()
        ))
        .unwrap();
    let merged_text = fs::read_to_string(&merged_path).unwrap();
    assert!(merged_text.contains("out_line"));
    assert!(merged_text.contains("err_line"));
}

#[test]
fn test_short_circuit_chains_and_exit_codes() {
    let dir = tempdir().unwrap();
    let marker = dir.path().join("chain.txt");

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        sh -c "exit 0" and if that succeeds show "ok1" saving output to "{0}"
        sh -c "exit 1" and if that succeeds show "should_not_run" appending output to "{0}"
        sh -c "exit 1" or if that fails show "recovered" appending output to "{0}"
        sh -c "exit 42"
        set captured_code to last exit code
    "#,
        marker.display()
    );
    engine.eval_source(&script).unwrap();

    let content = fs::read_to_string(&marker).unwrap();
    assert_eq!(content, "ok1\nrecovered\n");
    assert_eq!(engine.get_var("captured_code"), Some(Value::Int(42)));
}

#[test]
fn test_brace_expansion_recursive_globs_env_export_and_cmd_subst() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("nested/sub")).unwrap();
    fs::write(dir.path().join("a.rs"), "// a").unwrap();
    fs::write(dir.path().join("nested/b.rs"), "// b").unwrap();
    fs::write(dir.path().join("nested/sub/c.rs"), "// c").unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = r#"
        export HSB_TEST_TOKEN as " crisp_hashbrowny "
        set env_echo to output of running "sh -c 'printf %s \"$HSB_TEST_TOKEN\"'"
        set braced to "item_{1..3}"
        set rs_files to files matching "**/*.rs"
        set rs_count to length of rs_files
    "#;
    engine.eval_source(script).unwrap();

    assert_eq!(
        engine.get_var("env_echo"),
        Some(Value::String(" crisp_hashbrowny ".to_string()))
    );
    assert_eq!(
        engine.get_var("braced"),
        Some(Value::List(vec![
            Value::String("item_1".to_string()),
            Value::String("item_2".to_string()),
            Value::String("item_3".to_string()),
        ]))
    );
    assert_eq!(engine.get_var("rs_count"), Some(Value::Int(3)));
}

#[test]
fn test_control_flow_functions_sourcing_and_traps() {
    let dir = tempdir().unwrap();
    let helper_path = dir.path().join("helper.hsb");
    let trap_out = dir.path().join("trap.txt");

    fs::write(
        &helper_path,
        r#"
        define multiply_add with a, b, c do
            return (a * b) + c
        end
    "#,
    )
    .unwrap();

    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        on cancel or exit do
            show "cleanup_ran" saving output to "{}"
        end

        load script "helper.hsb"
        set calc to output of call multiply_add with 6, 7, 2

        set total to 0
        for each n in [1, 2, 3, 4] do
            if n equals 3 then
                set total to total + 30
            else if n is greater than 3 then
                set total to total + 40
            else
                set total to total + n
            end
        end

        set counter to 0
        while counter is less than 3 do
            set counter to counter + 1
        end

        set rep to 0
        repeat 4 times do
            set rep to rep + 5
        end

        set caught_flag to "no"
        try
            sh -c "exit 9"
        on error as err_msg do
            set caught_flag to err_msg
        end
    "#,
        trap_out.display()
    );

    engine.eval_source(&script).unwrap();
    engine.run_exit_trap().unwrap();

    assert_eq!(engine.get_var("calc"), Some(Value::String("44".to_string())));
    assert_eq!(engine.get_var("total"), Some(Value::Int(73)));
    assert_eq!(engine.get_var("counter"), Some(Value::Int(3)));
    assert_eq!(engine.get_var("rep"), Some(Value::Int(20)));
    assert_eq!(
        engine.get_var("caught_flag"),
        Some(Value::String("Command failed with exit code 9".to_string()))
    );
    assert_eq!(fs::read_to_string(&trap_out).unwrap().trim(), "cleanup_ran");
}

#[test]
fn test_background_jobs_and_repl_continuation() {
    assert!(needs_continuation("if x equals 10 then\n  show x"));
    assert!(!needs_continuation("if x equals 10 then\n  show x\nend"));
    assert!(needs_continuation("find text \"a\" in \"b\" then"));

    let dir = tempdir().unwrap();
    let bg_file = dir.path().join("bg.txt");
    let mut engine = Engine::new();
    engine.cwd = dir.path().to_path_buf();

    let script = format!(
        r#"
        sh -c "sleep 0.05 && printf done > '{}'" in background
        wait 150 milliseconds
        jobs
    "#,
        bg_file.display()
    );
    assert!(parse_script(&script).is_ok());
    engine.eval_source(&script).unwrap();
    assert_eq!(fs::read_to_string(&bg_file).unwrap(), "done");
}
