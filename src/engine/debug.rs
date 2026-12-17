//! Dry-Run Simulator, Execution Tracer & Interactive Step Debugger (`src/engine/debug.rs`)

use crate::engine::value::Value;
use crate::grammar::ast::{CommandChain, CommandKind, Pipeline, Statement};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Normal,
    DryRun,
    Trace,
    StepDebug,
}

#[derive(Debug, Clone)]
pub struct DebugState {
    pub mode: ExecutionMode,
    pub step_count: usize,
    pub trace_log: Vec<String>,
    pub dry_run_plan: Vec<String>,
    pub continue_running: bool,
}

impl Default for DebugState {
    fn default() -> Self {
        Self::new(ExecutionMode::Normal)
    }
}

impl DebugState {
    pub fn new(mode: ExecutionMode) -> Self {
        Self {
            mode,
            step_count: 0,
            trace_log: Vec::new(),
            dry_run_plan: Vec::new(),
            continue_running: false,
        }
    }

    pub fn record_trace(&mut self, msg: &str) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let entry = format!("[trace {} step={}] {}", now_ms, self.step_count, msg);
        eprintln!("{}", entry);
        self.trace_log.push(entry);
    }

    pub fn record_dry_run(&mut self, msg: &str) {
        let entry = format!("[DRY-RUN] {}", msg);
        println!("{}", entry);
        self.dry_run_plan.push(entry);
    }
}

pub enum DebugPromptAction {
    Step,
    Continue,
    Quit,
}

/// Interactive step-debugger prompt supporting `step`/`s`, `next`/`n`, `print <var>`/`p <var>`,
/// `vars`/`v`, `continue`/`c`, and `quit`/`q`.
pub fn prompt_debug_step<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    step_num: usize,
    stmt_summary: &str,
    vars: &BTreeMap<String, Value>,
) -> io::Result<DebugPromptAction> {
    writeln!(writer, "[debug #{}] Next: {}", step_num, stmt_summary)?;
    loop {
        write!(writer, "(hsb debug) ")?;
        writer.flush()?;
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(DebugPromptAction::Continue);
        }
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() || lower == "s" || lower == "step" || lower == "n" || lower == "next"
        {
            return Ok(DebugPromptAction::Step);
        }
        if lower == "c" || lower == "continue" {
            return Ok(DebugPromptAction::Continue);
        }
        if lower == "q" || lower == "quit" || lower == "exit" {
            return Ok(DebugPromptAction::Quit);
        }
        if lower == "v" || lower == "vars" {
            if vars.is_empty() {
                writeln!(writer, "(no variables in scope)")?;
            } else {
                for (k, v) in vars {
                    writeln!(writer, "  {} = {}", k, v)?;
                }
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("print ")
            .or_else(|| trimmed.strip_prefix("p "))
        {
            let name = rest.trim();
            match vars.get(name) {
                Some(v) => writeln!(writer, "  {} = {}", name, v)?,
                None => writeln!(writer, "  {} = <undefined>", name)?,
            }
            continue;
        }
        writeln!(
            writer,
            "Commands: step (s), next (n), print <var> (p), vars (v), continue (c), quit (q)"
        )?;
    }
}

/// Human-readable one-line summary of an AST [`Statement`] for trace/dry-run/debugger UIs.
pub fn describe_statement(stmt: &Statement) -> String {
    match stmt {
        Statement::SetVar { name, .. } => format!("set {} to <expr>", name),
        Statement::SetIndex { target, .. } => format!("set {}[<idx>] to <expr>", target),
        Statement::AppendList { target, .. } => format!("append <expr> to {}", target),
        Statement::ExportEnv { name, .. } => format!("export {} as <expr>", name),
        Statement::LoadScript { .. } => "load script <path>".to_string(),
        Statement::LoadModule { .. } => "load module <name>".to_string(),
        Statement::SetConfigKey { .. } => "set config key <key> to <val>".to_string(),
        Statement::DeleteConfigKey { .. } => "delete config key <key>".to_string(),
        Statement::If { .. } => "if <condition> ... end".to_string(),
        Statement::ForEach { item_var, .. } => format!("for each {} in <iterable>", item_var),
        Statement::While { .. } => "while <condition> ... end".to_string(),
        Statement::Repeat { .. } => "repeat <N> times ... end".to_string(),
        Statement::TryCatch { .. } => "try ... on error ... end".to_string(),
        Statement::DefineFunction { name, params, .. } => {
            format!("define function {} ({})", name, params.join(", "))
        }
        Statement::OnSignal { .. } => "on cancel or exit do ... end".to_string(),
        Statement::Return(_) => "return <expr>".to_string(),
        Statement::Exit(_) => "exit <code?>".to_string(),
        Statement::Break => "break".to_string(),
        Statement::Continue => "continue".to_string(),
        Statement::AskPrompt { target_var, .. } => format!("ask ... saving to {}", target_var),
        Statement::ConfirmPrompt { target_var, .. } => {
            format!("confirm ... saving to {}", target_var)
        }
        Statement::ChoosePrompt { target_var, .. } => {
            format!("choose ... saving to {}", target_var)
        }
        Statement::WithSpinner { .. } => "with spinner ... run ...".to_string(),
        Statement::TestBlock { .. } => "test \"...\" do ... end".to_string(),
        Statement::Assert { .. } => "assert <condition>".to_string(),
        Statement::ListenServer { routes, .. } => {
            format!("listen ({} route(s)) do ... end", routes.len())
        }
        Statement::HttpRespond { kind, .. } => format!("respond with {:?} <expr>", kind),
        Statement::CommandChain(chain) => describe_chain(chain),
    }
}

pub fn describe_chain(chain: &CommandChain) -> String {
    let mut s = describe_pipeline(&chain.first);
    for (op, p) in &chain.rest {
        let kw = match op {
            crate::grammar::ast::ChainOp::AndIfSucceeds => "and if that succeeds",
            crate::grammar::ast::ChainOp::OrIfFails => "or if that fails",
        };
        s.push_str(&format!(" {} {}", kw, describe_pipeline(p)));
    }
    if chain.in_background {
        s.push_str(" in background");
    }
    s
}

pub fn describe_pipeline(pipe: &Pipeline) -> String {
    pipe.stages
        .iter()
        .map(|st| format!("{:?}", st.kind))
        .collect::<Vec<_>>()
        .join(" then ")
}

/// Returns `true` if executing a [`CommandChain`] mutates files, OS state, processes,
/// network resources, registry, vault, or spawns external commands in `--dry-run` mode.
pub fn pipeline_is_mutating(pipeline: &Pipeline) -> bool {
    pipeline.stages.iter().any(|s| {
        is_mutating_command(&s.kind)
            || s.redirections.iter().any(|r| {
                matches!(
                    r,
                    crate::grammar::ast::Redirection::SaveOutput(_)
                        | crate::grammar::ast::Redirection::AppendOutput(_)
                        | crate::grammar::ast::Redirection::SaveErrors(_)
                        | crate::grammar::ast::Redirection::AppendErrors(_)
                )
            })
    })
}

pub fn is_mutating_command(kind: &CommandKind) -> bool {
    matches!(
        kind,
        CommandKind::MakeDirectory { .. }
            | CommandKind::CreateFile { .. }
            | CommandKind::RemovePath { .. }
            | CommandKind::CopyPath { .. }
            | CommandKind::MovePath { .. }
            | CommandKind::PackageOp { .. }
            | CommandKind::ModuleOp { .. }
            | CommandKind::ServiceOp { .. }
            | CommandKind::StopProcessOnPort { .. }
            | CommandKind::ScheduleTask { .. }
            | CommandKind::UnscheduleTask { .. }
            | CommandKind::DownloadFile { .. }
            | CommandKind::CompressArchive { .. }
            | CommandKind::ExtractArchive { .. }
            | CommandKind::CopyToClipboard { .. }
            | CommandKind::Notify { .. }
            | CommandKind::OpenApp { .. }
            | CommandKind::OpenUrl { .. }
            | CommandKind::KeepAwakeFor { .. }
            | CommandKind::KeepAwakeWhile { .. }
            | CommandKind::RunPowerShell { .. }
            | CommandKind::KillJob { .. }
            | CommandKind::SetStructured { .. }
            | CommandKind::LinkPath { .. }
            | CommandKind::MakeExecutable { .. }
            | CommandKind::AddToUserPath { .. }
            | CommandKind::RemoveFromUserPath { .. }
            | CommandKind::LogEvent { .. }
            | CommandKind::SaveSecret { .. }
            | CommandKind::DeleteSecret { .. }
            | CommandKind::TrashPath { .. }
            | CommandKind::EmptyTrash
            | CommandKind::RunWasm { .. }
            | CommandKind::ChangePermissions { .. }
            | CommandKind::ChangeOwner { .. }
            | CommandKind::SetHostname { .. }
            | CommandKind::SaveSpreadsheet { .. }
            | CommandKind::SaveJsonLines { .. }
            | CommandKind::DbCreateTable { .. }
            | CommandKind::DbInsertRow { .. }
            | CommandKind::DbUpdateRows { .. }
            | CommandKind::DbDeleteRows { .. }
            | CommandKind::GitSaveAll { .. }
            | CommandKind::GitUpload
            | CommandKind::GitDownload
            | CommandKind::GitCreateBranch { .. }
            | CommandKind::GitSwitchBranch { .. }
            | CommandKind::StartContainer { .. }
            | CommandKind::StopContainer { .. }
            | CommandKind::RemoteRun { .. }
            | CommandKind::RemoteFleetRun { .. }
            | CommandKind::RemoteSend { .. }
            | CommandKind::RemoteFetch { .. }
            | CommandKind::WatchFolder { .. }
            | CommandKind::OpenProject { .. }
            | CommandKind::StartProject { .. }
            | CommandKind::CleanProject
            | CommandKind::GenerateGitignore { .. }
            | CommandKind::GenerateReadme { .. }
            | CommandKind::WatchAndTest { .. }
            | CommandKind::ServeFolder { .. }
            | CommandKind::SnapshotFolder { .. }
            | CommandKind::RestoreSnapshot { .. }
            | CommandKind::DeleteSnapshot { .. }
            | CommandKind::RunDoctor { fix: true }
            | CommandKind::WakeDevice { .. }
            | CommandKind::BookmarkFolder { .. }
            | CommandKind::JumpToBookmark { .. }
            | CommandKind::SaveNote { .. }
            | CommandKind::DockerInstallAndLaunch { .. }
            | CommandKind::DockerRunImage { .. }
            | CommandKind::ContainerizeProject { .. }
            | CommandKind::DockerBuildImage { .. }
            | CommandKind::DockerPullImage { .. }
            | CommandKind::DockerPushImage { .. }
            | CommandKind::DockerRestartContainer { .. }
            | CommandKind::DockerRemoveContainer { .. }
            | CommandKind::DockerRemoveImage { .. }
            | CommandKind::DockerPrune
            | CommandKind::DockerExec { .. }
            | CommandKind::ComposeStart { .. }
            | CommandKind::ComposeStop { .. }
            | CommandKind::ComposeRestart { .. }
            | CommandKind::ComposeScale { .. }
            | CommandKind::ComposeGenerate { .. }
            | CommandKind::K8sDeployManifest { .. }
            | CommandKind::K8sScaleDeployment { .. }
            | CommandKind::K8sPortForward { .. }
            | CommandKind::K8sSwitchContext { .. }
            | CommandKind::DeployProjectToServer { .. }
            | CommandKind::GenerateGithubWorkflow { .. }
            | CommandKind::FlushDnsCache
            | CommandKind::CreateEmptyFile { .. }
            | CommandKind::CreateTempFile
            | CommandKind::CreateTempFolder
            | CommandKind::TakeScreenshot { .. }
            | CommandKind::LockScreen
            | CommandKind::ConvertMedia { .. }
            | CommandKind::External { .. }
    )
}
