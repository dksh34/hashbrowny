//! Native Pure-English Test Runner (`src/engine/testing.rs`, `hsb test`)
//!
//! Discovers `*_test.hsb`, `tests/*.hsb`, or `.hsb` scripts containing `test "..." do ... end`
//! blocks, runs each test case in an isolated cloned subshell, and reports pass/fail timing.

use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::ast::Statement;
use crate::grammar::parse_script;
use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct TestCaseResult {
    pub file: PathBuf,
    pub name: String,
    pub passed: bool,
    pub error: Option<String>,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, Default)]
pub struct TestSuiteSummary {
    pub results: Vec<TestCaseResult>,
    pub passed: usize,
    pub failed: usize,
    pub total_ms: u128,
}

pub fn discover_test_files(target: &Path) -> Result<Vec<PathBuf>> {
    if !target.exists() {
        bail!("Test path '{}' does not exist", target.display());
    }
    if target.is_file() {
        return Ok(vec![target.to_path_buf()]);
    }

    let mut files = BTreeSet::new();
    for entry in WalkDir::new(target).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let is_hsb = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("hsb"));
        if !is_hsb {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let in_tests_dir = path.components().any(|c| c.as_os_str() == "tests");
        if name.ends_with("_test.hsb") || in_tests_dir {
            files.insert(path.to_path_buf());
        } else if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(prog) = parse_script(&raw) {
                if prog
                    .statements
                    .iter()
                    .any(|s| matches!(s, Statement::TestBlock { .. }))
                {
                    files.insert(path.to_path_buf());
                }
            }
        }
    }
    Ok(files.into_iter().collect())
}

pub fn run_test_suite(target: &Path) -> Result<TestSuiteSummary> {
    let suite_start = Instant::now();
    let files = discover_test_files(target)?;
    let mut summary = TestSuiteSummary::default();

    for file in files {
        let raw = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read test file '{}'", file.display()))?;
        let program = parse_script(&raw)
            .with_context(|| format!("Syntax error in test file '{}'", file.display()))?;

        let mut base_engine = Engine::new();
        if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
            base_engine.cwd = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        }

        // Evaluate shared top-level setup (`define ...`, `set ...`, `load ...`) before test blocks
        for stmt in &program.statements {
            if !matches!(stmt, Statement::TestBlock { .. }) {
                base_engine.execute_statement(stmt)?;
            }
        }

        for stmt in &program.statements {
            let Statement::TestBlock { name, body } = stmt else {
                continue;
            };
            let mut tc_engine = base_engine.clone_for_subshell();
            let tc_name = tc_engine
                .eval_arg_single(name)
                .unwrap_or_else(|_| "unnamed test".to_string());
            let started = Instant::now();
            let res = tc_engine.execute_block(body);
            let duration_ms = started.elapsed().as_millis();

            let (passed, error) = match res {
                Ok(ControlFlowSignal::Exit(code)) if code != 0 => {
                    (false, Some(format!("Exited with code {}", code)))
                }
                Ok(_) => (true, None),
                Err(e) => (false, Some(e.to_string())),
            };

            if passed {
                summary.passed += 1;
            } else {
                summary.failed += 1;
            }
            summary.results.push(TestCaseResult {
                file: file.clone(),
                name: tc_name,
                passed,
                error,
                duration_ms,
            });
        }
    }

    summary.total_ms = suite_start.elapsed().as_millis();
    Ok(summary)
}

pub fn format_test_summary(summary: &TestSuiteSummary) -> String {
    let mut out = String::new();
    for tc in &summary.results {
        if tc.passed {
            out.push_str(&format!(
                "  PASS  {} ({}ms)\n",
                tc.name, tc.duration_ms
            ));
        } else {
            out.push_str(&format!(
                "  FAIL  {} ({}ms): {}\n",
                tc.name,
                tc.duration_ms,
                tc.error.as_deref().unwrap_or("unknown failure")
            ));
        }
    }
    out.push_str(&format!(
        "\nTest result: {} passed, {} failed ({}ms)\n",
        summary.passed, summary.failed, summary.total_ms
    ));
    out
}
