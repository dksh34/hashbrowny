//! Real OS-Level Streaming Pipeline Executor (`src/engine/pipeline.rs`)
//!
//! Connects N pipeline stages (`cmd1 then cmd2 then cmd3`) using kernel file-descriptor
//! pipes (`os_pipe::pipe()`), mixing:
//! - Built-in pure English commands (running concurrently on dedicated OS threads)
//! - User-defined Hashbrowny functions
//! - External OS binaries (spawned in a shared POSIX process group `pgid` with
//!   `tcsetpgrp` foreground TTY handoff for interactive programs like `nvim` or `htop`).

use crate::builders::scheduler::ScheduleSpec;
use crate::builders::PowerShellOutput;
use crate::engine::builtins::PreparedBuiltin;
use crate::engine::jobs::JobStatus;
use crate::engine::value::{
    format_records_table, json_value_to_records, parse_records_from_json_str,
    records_to_json_pretty, StreamRecord, Value,
};
use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::ast::{
    AggFunc, ChainOp, CommandChain, CommandKind, CompareOp, ModuleAction, PackageAction, Pipeline,
    Redirection, ServiceAction, SingleCommand,
};
use crate::os::{OsSignal, WaitOutcome};
use anyhow::{Context, Result};
use os_pipe::{pipe, PipeReader, PipeWriter};
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

enum ResolvedRedirs {
    Streams {
        stdin_file: Option<File>,
        stdout_file: Option<File>,
        stderr_file: Option<File>,
        merge_err_to_out: bool,
    },
}

enum ObjectStageOp {
    Where {
        field: String,
        op: CompareOp,
        value: Value,
    },
    Select {
        fields: Vec<String>,
    },
    SortBy {
        field: String,
        reverse: bool,
    },
    First {
        count: usize,
    },
    Last {
        count: usize,
    },
    Count,
    AsJson,
    AsTable,
    FromJson,
    CopyToClipboard,
    GroupBy {
        field: String,
    },
    Calculate {
        func: AggFunc,
        field: String,
        group_by: Option<String>,
    },
    SaveSpreadsheet(PathBuf),
    SaveJsonLines(PathBuf),
    ExtractPatternText {
        pattern: String,
        field: String,
    },
}

enum StagePlan {
    StreamingBuiltin(PreparedBuiltin),
    ObjectSource(Vec<StreamRecord>),
    ObjectTransform(ObjectStageOp),
    RawText(String),
    Shim {
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
    OmniBridge {
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
    External {
        program: String,
        args: Vec<String>,
    },
    WasmPlugin {
        path: PathBuf,
        input_fallback: Vec<u8>,
        allowed_env: std::collections::HashMap<String, String>,
    },
    UserFunction {
        name: String,
        args: Vec<Value>,
    },
    /// Stateful shell command (`cd`, `jobs`, `fg`, `bg`, `kill job`, package/service/module ops)
    Stateful(CommandKind),
}

impl StagePlan {
    fn emits_objects(&self) -> bool {
        match self {
            StagePlan::ObjectSource(_) => true,
            StagePlan::ObjectTransform(op) => !matches!(
                op,
                ObjectStageOp::AsTable
                    | ObjectStageOp::Count
                    | ObjectStageOp::CopyToClipboard
                    | ObjectStageOp::SaveSpreadsheet(_)
                    | ObjectStageOp::SaveJsonLines(_)
            ),
            _ => false,
        }
    }
}

enum InputEndpoint {
    Inherit,
    Pipe(PipeReader),
    File(File),
}

impl InputEndpoint {
    fn into_stdio(self) -> Stdio {
        match self {
            InputEndpoint::Inherit => Stdio::inherit(),
            InputEndpoint::Pipe(r) => Stdio::from(r),
            InputEndpoint::File(f) => Stdio::from(f),
        }
    }

    fn into_reader(self) -> Box<dyn Read + Send> {
        match self {
            InputEndpoint::Inherit => Box::new(io::stdin()),
            InputEndpoint::Pipe(r) => Box::new(r),
            InputEndpoint::File(f) => Box::new(f),
        }
    }
}

enum OutputEndpoint {
    InheritStdout,
    InheritStderr,
    Pipe(PipeWriter),
    File(File),
    Shared(Arc<Mutex<Box<dyn Write + Send>>>),
}

pub(crate) struct SharedWriter(pub(crate) Arc<Mutex<Box<dyn Write + Send>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| io::Error::other("output lock poisoned"))?;
        guard.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| io::Error::other("output lock poisoned"))?;
        guard.flush()
    }
}

impl OutputEndpoint {
    fn try_clone(&self) -> Result<Self> {
        Ok(match self {
            OutputEndpoint::InheritStdout => OutputEndpoint::InheritStdout,
            OutputEndpoint::InheritStderr => OutputEndpoint::InheritStderr,
            OutputEndpoint::Pipe(w) => OutputEndpoint::Pipe(w.try_clone()?),
            OutputEndpoint::File(f) => OutputEndpoint::File(f.try_clone()?),
            OutputEndpoint::Shared(arc) => OutputEndpoint::Shared(arc.clone()),
        })
    }

    fn into_stdio(self) -> Result<Stdio> {
        Ok(match self {
            OutputEndpoint::InheritStdout | OutputEndpoint::InheritStderr => Stdio::inherit(),
            OutputEndpoint::Pipe(w) => Stdio::from(w),
            OutputEndpoint::File(f) => Stdio::from(f),
            OutputEndpoint::Shared(arc) => {
                let (mut r, w) = pipe()?;
                thread::spawn(move || {
                    let mut writer = SharedWriter(arc);
                    let _ = io::copy(&mut r, &mut writer);
                    let _ = writer.flush();
                });
                Stdio::from(w)
            }
        })
    }

    fn into_writer(self) -> Box<dyn Write + Send> {
        match self {
            OutputEndpoint::InheritStdout => Box::new(io::stdout()),
            OutputEndpoint::InheritStderr => Box::new(io::stderr()),
            OutputEndpoint::Pipe(w) => Box::new(w),
            OutputEndpoint::File(f) => Box::new(f),
            OutputEndpoint::Shared(arc) => Box::new(SharedWriter(arc)),
        }
    }
}

impl Engine {
    /// Executes a `CommandChain` (`pipe1 [and if that succeeds / or if that fails pipe2]* [in background]`).
    pub fn execute_command_chain(&mut self, chain: &CommandChain) -> Result<i32> {
        if chain.in_background && chain.rest.is_empty() {
            return self.execute_pipeline(&chain.first, true, None);
        }

        if chain.in_background && !chain.rest.is_empty() {
            let chain_clone = chain.clone();
            let mut sub = self.clone_for_subshell();
            let summary = crate::engine::debug::describe_chain(chain);
            let handle = thread::spawn(move || {
                sub.execute_command_chain_foreground(&chain_clone)
                    .unwrap_or(1)
            });
            let job_id = self.jobs.add_job(
                0,
                Vec::new(),
                summary.clone(),
                JobStatus::Running,
                vec![handle],
            );
            println!("[{}] 0 ({})", job_id, summary);
            self.last_exit_code = 0;
            return Ok(0);
        }

        self.execute_command_chain_foreground(chain)
    }

    fn execute_command_chain_foreground(&mut self, chain: &CommandChain) -> Result<i32> {
        let mut status = self.execute_pipeline(&chain.first, false, None)?;
        self.last_exit_code = status;

        for (op, next_pipe) in &chain.rest {
            if self.is_cancelled() {
                break;
            }
            match op {
                ChainOp::AndIfSucceeds => {
                    if status == 0 {
                        status = self.execute_pipeline(next_pipe, false, None)?;
                        self.last_exit_code = status;
                    }
                }
                ChainOp::OrIfFails => {
                    if status != 0 {
                        status = self.execute_pipeline(next_pipe, false, None)?;
                        self.last_exit_code = status;
                    }
                }
            }
        }

        Ok(status)
    }

    /// Captures stdout of a [`Pipeline`] for `output of running "..."` command substitution.
    pub fn capture_pipeline_output(&mut self, pipeline: &Pipeline) -> Result<String> {
        let (mut reader, writer) = pipe().context("Failed to create capture pipe")?;
        let reader_handle = thread::spawn(move || -> io::Result<String> {
            let mut s = String::new();
            reader.read_to_string(&mut s)?;
            Ok(s)
        });

        let code = self.execute_pipeline(pipeline, false, Some(writer))?;
        self.last_exit_code = code;

        let mut captured = reader_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Command substitution reader panicked"))??;

        while captured.ends_with('\n') || captured.ends_with('\r') {
            captured.pop();
        }
        Ok(captured)
    }

    /// Captures stdout of a [`Pipeline`] as a structured [`Value`] (list/map) when the
    /// pipeline produces structured objects, falling back to `Value::String` for text.
    pub fn capture_pipeline_value(&mut self, pipeline: &Pipeline) -> Result<Value> {
        let raw = self.capture_pipeline_output(pipeline)?;
        if pipeline_returns_structured_objects(pipeline) {
            if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(raw.trim()) {
                return Ok(Value::from_json(&json_val));
            }
        }
        Ok(Value::String(raw))
    }

    /// Executes an N-stage [`Pipeline`] connected via OS-level `os_pipe::pipe()`.
    pub fn execute_pipeline(
        &mut self,
        pipeline: &Pipeline,
        in_background: bool,
        capture_stdout: Option<PipeWriter>,
    ) -> Result<i32> {
        let num_stages = pipeline.stages.len();
        if num_stages == 0 {
            return Ok(0);
        }

        // Fast path: 1-stage stateful shell command (`cd`, `jobs`, `fg`, `bg`, `kill`, package/service)
        if num_stages == 1 && !in_background && capture_stdout.is_none() {
            if self.is_stateful_command(&pipeline.stages[0].kind) {
                let code = self.execute_stateful_single(&pipeline.stages[0])?;
                self.last_exit_code = code;
                return Ok(code);
            }
        }

        // Pre-resolve stage plans and redirections
        let mut plans = Vec::with_capacity(num_stages);
        let mut prev_emits_objects = false;
        for stage in &pipeline.stages {
            let plan = self.prepare_stage_plan(&stage.kind, prev_emits_objects)?;
            prev_emits_objects = plan.emits_objects();
            let redir = self.resolve_redirections(&stage.redirections)?;
            plans.push((plan, redir));
        }

        let tty_stdout = io::stdout().is_terminal() && capture_stdout.is_none();

        // Create N-1 OS pipes connecting stage `i` stdout -> stage `i+1` stdin
        let mut next_input: Option<PipeReader> = None;
        let mut child_pids: Vec<u32> = Vec::new();
        let mut pipeline_pgid: u32 = 0;
        let mut worker_threads: Vec<JoinHandle<i32>> = Vec::new();
        let mut sync_exit_code: Option<i32> = None;
        let summary = summarize_pipeline(pipeline);

        for (idx, (plan, ResolvedRedirs::Streams {
            stdin_file,
            stdout_file,
            stderr_file,
            merge_err_to_out,
        })) in plans.into_iter().enumerate()
        {
            let is_last = idx + 1 == num_stages;

            // Determine stdin endpoint
            let prev_pipe = next_input.take();
            let stdin_has_source = stdin_file.is_some() || prev_pipe.is_some();
            let stdin_ep = if let Some(f) = stdin_file {
                InputEndpoint::File(f)
            } else if let Some(r) = prev_pipe {
                InputEndpoint::Pipe(r)
            } else {
                InputEndpoint::Inherit
            };

            let stdout_has_file = stdout_file.is_some();

            // Determine stdout endpoint
            let stdout_ep = if !is_last {
                let (r, w) = pipe().context("Failed to create OS pipeline pipe")?;
                next_input = Some(r);
                if let Some(f) = stdout_file {
                    // Stage explicitly redirected its output to a file; `r` sees EOF immediately
                    OutputEndpoint::File(f)
                } else {
                    OutputEndpoint::Pipe(w)
                }
            } else if let Some(f) = stdout_file {
                OutputEndpoint::File(f)
            } else if let Some(ref cap) = capture_stdout {
                OutputEndpoint::Pipe(cap.try_clone()?)
            } else if let Some(ref shared) = self.output_override {
                OutputEndpoint::Shared(shared.clone())
            } else {
                OutputEndpoint::InheritStdout
            };

            // Determine stderr endpoint
            let stderr_ep = if merge_err_to_out {
                stdout_ep.try_clone()?
            } else if let Some(f) = stderr_file {
                OutputEndpoint::File(f)
            } else {
                OutputEndpoint::InheritStderr
            };

            match plan {
                StagePlan::StreamingBuiltin(prepared) => {
                    let r = stdin_ep.into_reader();
                    let w = stdout_ep.into_writer();
                    let e = stderr_ep.into_writer();
                    let cancel = self.cancel_flag.clone();
                    let handle = thread::spawn(move || prepared.execute(r, w, e, cancel));
                    worker_threads.push(handle);
                }

                StagePlan::ObjectSource(records) => {
                    let mut w = stdout_ep.into_writer();
                    let format_table = is_last && !stdout_has_file && tty_stdout;
                    let handle = thread::spawn(move || {
                        let rendered = if format_table {
                            format_records_table(&records)
                        } else {
                            format!("{}\n", records_to_json_pretty(&records))
                        };
                        let _ = w.write_all(rendered.as_bytes());
                        let _ = w.flush();
                        0
                    });
                    worker_threads.push(handle);
                }

                StagePlan::ObjectTransform(op) => {
                    let r = stdin_ep.into_reader();
                    let w = stdout_ep.into_writer();
                    let e = stderr_ep.into_writer();
                    let format_table_default = is_last && !stdout_has_file && tty_stdout;
                    let handle = thread::spawn(move || {
                        execute_object_transform(op, r, w, e, format_table_default)
                    });
                    worker_threads.push(handle);
                }

                StagePlan::RawText(text) => {
                    let mut w = stdout_ep.into_writer();
                    let handle = thread::spawn(move || {
                        if !text.is_empty() {
                            let _ = writeln!(w, "{}", text);
                            let _ = w.flush();
                        }
                        0
                    });
                    worker_threads.push(handle);
                }

                StagePlan::Shim { program, args, cwd } => {
                    let r = stdin_ep.into_reader();
                    let w = stdout_ep.into_writer();
                    let e = stderr_ep.into_writer();
                    let handle = thread::spawn(move || {
                        crate::builders::shims::execute_shim(&program, &args, &cwd, r, w, e)
                    });
                    worker_threads.push(handle);
                }

                StagePlan::OmniBridge { program, args, cwd } => {
                    let r = stdin_ep.into_reader();
                    let w = stdout_ep.into_writer();
                    let e = stderr_ep.into_writer();
                    let handle = thread::spawn(move || {
                        crate::builders::omni_bridge::execute_omni_bridge(
                            &program, &args, &cwd, r, w, e,
                        )
                    });
                    worker_threads.push(handle);
                }

                StagePlan::External { program, args } => {
                    let mut cmd = Command::new(&program);
                    cmd.args(&args);
                    cmd.current_dir(&self.cwd);
                    cmd.stdin(stdin_ep.into_stdio());

                    // Handle `2>&1` onto inherited stdout properly for external commands
                    if merge_err_to_out && matches!(stdout_ep, OutputEndpoint::InheritStdout) {
                        cmd.stdout(Stdio::inherit());
                        #[cfg(unix)]
                        {
                            use std::os::fd::{AsRawFd, FromRawFd};
                            let dup_fd = unsafe { libc::dup(io::stdout().as_raw_fd()) };
                            if dup_fd >= 0 {
                                let dup_stdio = unsafe { Stdio::from_raw_fd(dup_fd) };
                                cmd.stderr(dup_stdio);
                            } else {
                                cmd.stderr(Stdio::inherit());
                            }
                        }
                        #[cfg(not(unix))]
                        {
                            cmd.stderr(Stdio::inherit());
                        }
                    } else {
                        cmd.stdout(stdout_ep.into_stdio()?);
                        cmd.stderr(stderr_ep.into_stdio()?);
                    }

                    // Configure POSIX process group & restore default job-control signal handlers
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::CommandExt;
                        let target_pgid = pipeline_pgid as i32;
                        unsafe {
                            cmd.pre_exec(move || {
                                // Place all processes of this pipeline into the same process group
                                let pg = if target_pgid == 0 { 0 } else { target_pgid };
                                let _ = libc::setpgid(0, pg);

                                // Restore default signal dispositions so Ctrl+C / Ctrl+Z work cleanly
                                // inside children (including interactive tools like nvim & htop).
                                libc::signal(libc::SIGINT, libc::SIG_DFL);
                                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                                libc::signal(libc::SIGTSTP, libc::SIG_DFL);
                                libc::signal(libc::SIGTTIN, libc::SIG_DFL);
                                libc::signal(libc::SIGTTOU, libc::SIG_DFL);
                                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                                Ok(())
                            });
                        }
                    }

                    match cmd.spawn() {
                        Ok(child) => {
                            let pid = child.id();
                            #[cfg(unix)]
                            {
                                let pg = if pipeline_pgid == 0 { pid } else { pipeline_pgid };
                                let _ = nix::unistd::setpgid(
                                    nix::unistd::Pid::from_raw(pid as i32),
                                    nix::unistd::Pid::from_raw(pg as i32),
                                );
                                if pipeline_pgid == 0 {
                                    pipeline_pgid = pid;
                                }
                            }
                            #[cfg(not(unix))]
                            {
                                if pipeline_pgid == 0 {
                                    pipeline_pgid = pid;
                                }
                            }
                            let _ = self
                                .platform
                                .process_manager()
                                .register_child_in_job(pipeline_pgid, pid);
                            // Drop `Child` handle WITHOUT closing or waiting so our OS `ProcessManager`
                            // (`waitpid` with `WUNTRACED`) owns job waiting & `Ctrl+Z` suspension!
                            std::mem::forget(child);
                            child_pids.push(pid);
                        }
                        Err(e) => {
                            let mut err_writer = io::stderr();
                            let _ = writeln!(
                                err_writer,
                                "hsb: command '{}' failed to start: {}",
                                program, e
                            );
                            if let Some(sug) =
                                crate::grammar::diagnostics::suggest_command(&program)
                            {
                                let _ = writeln!(err_writer, "Did you mean: `{}`?", sug);
                            }
                            sync_exit_code = Some(127);
                        }
                    }
                }

                StagePlan::WasmPlugin {
                    path,
                    input_fallback,
                    allowed_env,
                } => {
                    let mut r = stdin_ep.into_reader();
                    let mut w = stdout_ep.into_writer();
                    let mut e = stderr_ep.into_writer();
                    let handle = thread::spawn(move || {
                        let input_bytes = if stdin_has_source {
                            let mut buf = Vec::new();
                            if let Err(err) = r.read_to_end(&mut buf) {
                                let _ = writeln!(e, "hsb: failed reading input for WASM: {}", err);
                                return 1;
                            }
                            buf
                        } else {
                            input_fallback
                        };
                        match crate::pkg::wasm_host::run_wasm_file(
                            &path,
                            &input_bytes,
                            allowed_env,
                        ) {
                            Ok(res) => {
                                for log_line in res.logs {
                                    let _ = writeln!(e, "[wasm] {}", log_line);
                                }
                                let _ = w.write_all(&res.output);
                                let _ = w.flush();
                                res.exit_code
                            }
                            Err(err) => {
                                let _ = writeln!(e, "hsb: wasm plugin error: {}", err);
                                1
                            }
                        }
                    });
                    worker_threads.push(handle);
                }

                StagePlan::UserFunction { name, args } => {
                    let out_writer = stdout_ep.into_writer();
                    let shared = Arc::new(Mutex::new(out_writer));
                    let mut sub = self.clone_for_subshell();
                    sub.output_override = Some(shared.clone());
                    let handle = thread::spawn(move || {
                        let code = match sub.invoke_user_function_shared(&name, args, &shared) {
                            Ok(c) => c,
                            Err(e) => {
                                eprintln!("hsb: function '{}' error: {}", name, e);
                                1
                            }
                        };
                        if let Ok(mut guard) = shared.lock() {
                            let _ = guard.flush();
                        }
                        code
                    });
                    worker_threads.push(handle);
                }

                StagePlan::Stateful(kind) => {
                    let mut out_writer = stdout_ep.into_writer();
                    let mut err_writer = stderr_ep.into_writer();
                    let code = self.run_stateful_kind(&kind, &mut out_writer, &mut err_writer)?;
                    sync_exit_code = Some(code);
                }
            }
        }

        // Drop our copy of capture_stdout so reader sees EOF when all stage writers close
        drop(capture_stdout);

        // Background job registration (`... in background`)
        if in_background {
            let job_id = self.jobs.add_job(
                pipeline_pgid,
                child_pids.clone(),
                summary.clone(),
                JobStatus::Running,
                worker_threads,
            );
            let display_pid = if pipeline_pgid > 0 {
                pipeline_pgid
            } else {
                child_pids.first().copied().unwrap_or(0)
            };
            println!("[{}] {} ({})", job_id, display_pid, summary);
            self.last_exit_code = 0;
            return Ok(0);
        }

        // Foreground execution: hand controlling terminal to child `pgid` (for `nvim`, `htop`, etc.)
        if pipeline_pgid > 0 && self.interactive_mode {
            let _ = self
                .platform
                .process_manager()
                .give_terminal_to(pipeline_pgid);
        }

        let mut last_status = sync_exit_code.unwrap_or(0);
        let mut stopped = false;

        for &pid in &child_pids {
            let outcome = self
                .platform
                .process_manager()
                .wait_foreground(pid, Some(pipeline_pgid))?;
            match outcome {
                WaitOutcome::Exited(code) => {
                    last_status = code;
                }
                WaitOutcome::Signaled(code) => {
                    last_status = code;
                    if code == 130 {
                        // Child interrupted by SIGINT (Ctrl+C)
                        eprintln!();
                    }
                }
                WaitOutcome::Stopped(code) => {
                    last_status = code;
                    stopped = true;
                    break;
                }
                WaitOutcome::StillRunning => {}
            }
        }

        // Always reclaim the controlling terminal back to `hsb`!
        if pipeline_pgid > 0 && self.interactive_mode {
            let _ = self.platform.process_manager().reclaim_terminal();
        }

        if stopped {
            let job_id = self.jobs.add_job(
                pipeline_pgid,
                child_pids,
                summary.clone(),
                JobStatus::Stopped,
                worker_threads,
            );
            eprintln!("\n[{}] Stopped\t{}", job_id, summary);
            self.last_exit_code = last_status;
            return Ok(last_status);
        }

        // Join all streaming built-in threads; last stage determines exit status when last stage is builtin
        let last_stage_was_builtin = child_pids.is_empty()
            || !matches!(
                pipeline.stages.last().map(|s| &s.kind),
                Some(CommandKind::External { .. })
            );

        let mut last_thread_code = 0;
        for handle in worker_threads {
            if let Ok(code) = handle.join() {
                last_thread_code = code;
            }
        }

        if last_stage_was_builtin && sync_exit_code.is_none() {
            last_status = last_thread_code;
        }

        self.last_exit_code = last_status;
        Ok(last_status)
    }

    fn is_stateful_command(&self, kind: &CommandKind) -> bool {
        match kind {
            CommandKind::ChangeDirectory { .. }
            | CommandKind::Jobs
            | CommandKind::Foreground { .. }
            | CommandKind::Background { .. }
            | CommandKind::KillJob { .. }
            | CommandKind::PackageOp { .. }
            | CommandKind::ModuleOp { .. }
            | CommandKind::ServiceOp { .. }
            | CommandKind::StopProcessOnPort { .. }
            | CommandKind::UnscheduleTask { .. }
            | CommandKind::DownloadFile { .. }
            | CommandKind::CompressArchive { .. }
            | CommandKind::ExtractArchive { .. }
            | CommandKind::Notify { .. }
            | CommandKind::OpenApp { .. }
            | CommandKind::OpenUrl { .. }
            | CommandKind::KeepAwakeFor { .. }
            | CommandKind::KeepAwakeWhile { .. }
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
            | CommandKind::ChangePermissions { .. }
            | CommandKind::ChangeOwner { .. }
            | CommandKind::SetHostname { .. }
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
            | CommandKind::MonitorPipeline { .. }
            | CommandKind::SleepFor { .. }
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
            | CommandKind::WaitUntilUrl { .. }
            | CommandKind::DeployProjectToServer { .. }
            | CommandKind::GenerateGithubWorkflow { .. }
            | CommandKind::FlushDnsCache
            | CommandKind::CreateEmptyFile { .. }
            | CommandKind::CreateTempFile
            | CommandKind::CreateTempFolder
            | CommandKind::ResolveFullPath { .. }
            | CommandKind::FindCommand { .. }
            | CommandKind::TakeScreenshot { .. }
            | CommandKind::LockScreen
            | CommandKind::ConvertMedia { .. }
            | CommandKind::OpenCheatsheet
            | CommandKind::OpenFileExplorer
            | CommandKind::OpenMissionControl
            | CommandKind::CallFunction { .. } => true,
            CommandKind::External {
                program,
                shell_string: false,
                ..
            } => match program {
                crate::grammar::ast::Expr::RawString(s) if s == "__hsb_delete_config_key__" => true,
                crate::grammar::ast::Expr::BareWord(w) | crate::grammar::ast::Expr::Var(w) => {
                    self.functions.contains_key(w)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn execute_stateful_single(&mut self, stage: &SingleCommand) -> Result<i32> {
        let ResolvedRedirs::Streams {
            stdin_file: _,
            stdout_file,
            stderr_file,
            merge_err_to_out,
        } = self.resolve_redirections(&stage.redirections)?;

        let mut out_writer: Box<dyn Write + Send> = match stdout_file {
            Some(f) => Box::new(f),
            None => match &self.output_override {
                Some(arc) => Box::new(SharedWriter(arc.clone())),
                None => Box::new(io::stdout()),
            },
        };
        let mut err_writer: Box<dyn Write + Send> = if merge_err_to_out {
            Box::new(io::stdout())
        } else {
            match stderr_file {
                Some(f) => Box::new(f),
                None => Box::new(io::stderr()),
            }
        };

        self.run_stateful_kind(&stage.kind, &mut out_writer, &mut err_writer)
    }

    fn run_stateful_kind(
        &mut self,
        kind: &CommandKind,
        stdout: &mut Box<dyn Write + Send>,
        stderr: &mut Box<dyn Write + Send>,
    ) -> Result<i32> {
        match kind {
            CommandKind::ChangeDirectory { path } => {
                let target_dir = match path {
                    Some(expr) => self.resolve_path_expr(expr)?,
                    None => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
                };
                match std::fs::canonicalize(&target_dir) {
                    Ok(canon) => {
                        if let Err(e) = std::env::set_current_dir(&canon) {
                            let _ = writeln!(
                                stderr,
                                "hsb: cannot change directory to '{}': {}",
                                canon.display(),
                                e
                            );
                            return Ok(1);
                        }
                        self.cwd = canon;
                        Ok(0)
                    }
                    Err(e) => {
                        let _ = writeln!(
                            stderr,
                            "hsb: directory '{}' not found: {}",
                            target_dir.display(),
                            e
                        );
                        Ok(1)
                    }
                }
            }

            CommandKind::Jobs => {
                let notes = self.jobs.poll_and_reap(self.platform.process_manager());
                for n in notes {
                    let _ = writeln!(stdout, "{}", n);
                }
                let table = self.jobs.format_table();
                if !table.is_empty() {
                    let _ = write!(stdout, "{}", table);
                }
                let _ = stdout.flush();
                Ok(0)
            }

            CommandKind::Foreground { job_id } => {
                let id = match job_id {
                    Some(e) => Some(self.eval_expr(e)?.as_int()? as usize),
                    None => None,
                };
                let Some((jid, pgid, pids, cmd_summary)) = self
                    .jobs
                    .find_job_mut(id)
                    .map(|j| (j.id, j.pgid, j.pids.clone(), j.command.clone()))
                else {
                    let _ = writeln!(stderr, "hsb: no matching job to bring to foreground");
                    return Ok(1);
                };

                let _ = writeln!(stdout, "{}", cmd_summary);
                let _ = stdout.flush();

                if pgid > 0 {
                    if self.interactive_mode {
                        let _ = self.platform.process_manager().give_terminal_to(pgid);
                    }
                    let _ = self
                        .platform
                        .process_manager()
                        .send_signal(pgid, true, OsSignal::Continue);
                }

                let mut last_code = 0;
                let mut stopped_again = false;
                for pid in &pids {
                    match self
                        .platform
                        .process_manager()
                        .wait_foreground(*pid, Some(pgid))?
                    {
                        WaitOutcome::Exited(c) | WaitOutcome::Signaled(c) => last_code = c,
                        WaitOutcome::Stopped(c) => {
                            last_code = c;
                            stopped_again = true;
                            break;
                        }
                        WaitOutcome::StillRunning => {}
                    }
                }

                if pgid > 0 && self.interactive_mode {
                    let _ = self.platform.process_manager().reclaim_terminal();
                }

                if stopped_again {
                    if let Some(job) = self.jobs.find_job_mut(Some(jid)) {
                        job.status = JobStatus::Stopped;
                    }
                    let _ = writeln!(stderr, "\n[{}] Stopped\t{}", jid, cmd_summary);
                } else if let Some(mut job) = self.jobs.remove_job(jid) {
                    for h in job.worker_threads.drain(..) {
                        if let Ok(c) = h.join() {
                            if pids.is_empty() {
                                last_code = c;
                            }
                        }
                    }
                }

                Ok(last_code)
            }

            CommandKind::Background { job_id } => {
                let id = match job_id {
                    Some(e) => Some(self.eval_expr(e)?.as_int()? as usize),
                    None => None,
                };
                let Some(job) = self.jobs.find_job_mut(id) else {
                    let _ = writeln!(stderr, "hsb: no matching job to resume in background");
                    return Ok(1);
                };
                if job.pgid > 0 {
                    self.platform.process_manager().send_signal(
                        job.pgid,
                        true,
                        OsSignal::Continue,
                    )?;
                }
                job.status = JobStatus::Running;
                let _ = writeln!(stdout, "[{}] {}\tin background", job.id, job.command);
                Ok(0)
            }

            CommandKind::KillJob { job_id } => {
                let id = self.eval_expr(job_id)?.as_int()? as usize;
                let Some(job) = self.jobs.find_job_mut(Some(id)) else {
                    let _ = writeln!(stderr, "hsb: job {} not found", id);
                    return Ok(1);
                };
                if job.pgid > 0 {
                    self.platform.process_manager().send_signal(
                        job.pgid,
                        true,
                        OsSignal::Terminate,
                    )?;
                } else {
                    for &pid in &job.pids {
                        let _ = self.platform.process_manager().send_signal(
                            pid,
                            false,
                            OsSignal::Terminate,
                        );
                    }
                }
                Ok(0)
            }

            CommandKind::PackageOp { action, target } => {
                let pkg = self.eval_arg_single(target)?;
                match action {
                    PackageAction::Install => self.platform.package_manager().install(&pkg),
                    PackageAction::Remove => self.platform.package_manager().remove(&pkg),
                    PackageAction::Search => {
                        let res = self.platform.package_manager().search(&pkg)?;
                        let _ = write!(stdout, "{}", res);
                        Ok(0)
                    }
                }
            }

            CommandKind::ModuleOp { action, target } => {
                let spec = self.eval_arg_single(target)?;
                match action {
                    ModuleAction::Install => {
                        let installed = crate::pkg::install_package(&self.cwd, Some(&spec))?;
                        for name in installed {
                            let _ = writeln!(stdout, "Installed Hashbrowny module '{}'", name);
                        }
                        Ok(0)
                    }
                    ModuleAction::Remove => {
                        crate::pkg::remove_package(&self.cwd, &spec)?;
                        let _ = writeln!(stdout, "Removed Hashbrowny module '{}'", spec);
                        Ok(0)
                    }
                }
            }

            CommandKind::StopProcessOnPort { port } => {
                let p = self.eval_expr(port)?.as_int()?;
                if !(1..=65535).contains(&p) {
                    anyhow::bail!("Invalid port number {}", p);
                }
                let killed = crate::builders::network::stop_process_on_port(
                    p as u16,
                    self.platform.process_manager(),
                )?;
                let _ = writeln!(stdout, "Stopped process(es) {:?} on port {}", killed, p);
                Ok(0)
            }

            CommandKind::UnscheduleTask { name } => {
                let n = self.eval_arg_single(name)?;
                let removed = crate::builders::scheduler::unschedule_task(&n)?;
                if removed {
                    let _ = writeln!(stdout, "Unscheduled task '{}'", n);
                    Ok(0)
                } else {
                    let _ = writeln!(stderr, "hsb: scheduled task '{}' not found", n);
                    Ok(1)
                }
            }

            CommandKind::DownloadFile { url, dest } => {
                let u = self.eval_arg_single(url)?;
                let d = self.resolve_path_expr(dest)?;
                let bytes = crate::builders::network::download_file(&u, &d)?;
                let _ = writeln!(stdout, "Downloaded {} bytes to {}", bytes, d.display());
                Ok(0)
            }

            CommandKind::CompressArchive { src, dest } => {
                let s = self.resolve_path_expr(src)?;
                let d = self.resolve_path_expr(dest)?;
                crate::builders::archive::compress_path(&s, &d)?;
                let _ = writeln!(stdout, "Compressed '{}' -> '{}'", s.display(), d.display());
                Ok(0)
            }

            CommandKind::ExtractArchive { archive, dest } => {
                let a = self.resolve_path_expr(archive)?;
                let d = self.resolve_path_expr(dest)?;
                let files = crate::builders::archive::extract_archive(&a, &d)?;
                let _ = writeln!(stdout, "Extracted {} file(s) into '{}'", files.len(), d.display());
                Ok(0)
            }

            CommandKind::Notify { title, message } => {
                let t = self.eval_arg_single(title)?;
                let m = self.eval_arg_single(message)?;
                crate::builders::desktop::send_notification(&t, &m)?;
                Ok(0)
            }

            CommandKind::OpenApp { name } => {
                let app = self.eval_arg_single(name)?;
                crate::builders::desktop::open_app(&app)?;
                Ok(0)
            }

            CommandKind::OpenUrl { url } => {
                let u = self.eval_arg_single(url)?;
                crate::builders::desktop::open_url(&u)?;
                Ok(0)
            }

            CommandKind::KeepAwakeFor { duration, unit } => {
                let val = self.eval_expr(duration)?.as_int()?.max(0) as u64;
                let u = unit.to_ascii_lowercase();
                let dur = if u.starts_with("ms") || u.starts_with("millisecond") {
                    Duration::from_millis(val)
                } else if u.starts_with("min") {
                    Duration::from_secs(val * 60)
                } else if u.starts_with("hour") {
                    Duration::from_secs(val * 3600)
                } else {
                    Duration::from_secs(val)
                };
                crate::builders::desktop::keep_awake_for(dur)?;
                Ok(0)
            }

            CommandKind::KeepAwakeWhile { command } => {
                let cmd = self.eval_arg_single(command)?;
                crate::builders::desktop::keep_awake_while_running(&cmd)
            }

            CommandKind::SetStructured { query, path, value } => {
                let q = self.eval_arg_single(query)?;
                let p = self.resolve_path_expr(path)?;
                let v = self.eval_expr(value)?;
                crate::builders::universal_os::set_structured_file(&p, &q, v)?;
                Ok(0)
            }

            CommandKind::LinkPath { src, dest } => {
                let s = self.resolve_path_expr(src)?;
                let d = self.resolve_path_expr(dest)?;
                crate::builders::universal_os::create_symlink(&s, &d)?;
                let _ = writeln!(stdout, "Linked '{}' -> '{}'", s.display(), d.display());
                Ok(0)
            }

            CommandKind::MakeExecutable { path } => {
                let p = self.resolve_path_expr(path)?;
                crate::builders::universal_os::make_executable(&p)?;
                let _ = writeln!(stdout, "Marked '{}' executable", p.display());
                Ok(0)
            }

            CommandKind::AddToUserPath { dir } => {
                let d = self.resolve_path_expr(dir)?;
                let target = crate::builders::universal_os::add_to_user_path(&d)?;
                let _ = writeln!(stdout, "Added '{}' to PATH ({})", d.display(), target);
                Ok(0)
            }

            CommandKind::RemoveFromUserPath { dir } => {
                let d = self.resolve_path_expr(dir)?;
                let target = crate::builders::universal_os::remove_from_user_path(&d)?;
                let _ = writeln!(stdout, "Removed '{}' from PATH ({})", d.display(), target);
                Ok(0)
            }

            CommandKind::LogEvent { message, level } => {
                let msg = self.eval_arg_single(message)?;
                let lvl = match level {
                    Some(l) => self.eval_arg_single(l)?,
                    None => "info".to_string(),
                };
                let rec = crate::builders::universal_os::log_event(&msg, &lvl)?;
                let _ = writeln!(stdout, "Logged [{}] {}", lvl, rec.get("message").map(|v| v.to_string()).unwrap_or(msg));
                Ok(0)
            }

            CommandKind::SaveSecret { key, value } => {
                let k = self.eval_arg_single(key)?;
                let v = self.eval_arg_single(value)?;
                crate::builders::universal_os::save_secret(&k, &v)?;
                let _ = writeln!(stdout, "Saved secret '{}'", k);
                Ok(0)
            }

            CommandKind::DeleteSecret { key } => {
                let k = self.eval_arg_single(key)?;
                let existed = crate::builders::universal_os::delete_secret(&k)?;
                if existed {
                    let _ = writeln!(stdout, "Deleted secret '{}'", k);
                    Ok(0)
                } else {
                    let _ = writeln!(stderr, "hsb: secret '{}' not found", k);
                    Ok(1)
                }
            }

            CommandKind::TrashPath { path } => {
                let p = self.resolve_path_expr(path)?;
                let moved = crate::builders::universal_os::trash_path(&p)?;
                let _ = writeln!(stdout, "Trashed '{}' -> '{}'", p.display(), moved.display());
                Ok(0)
            }

            CommandKind::EmptyTrash => {
                let count = crate::builders::universal_os::empty_trash()?;
                let _ = writeln!(stdout, "Emptied trash ({} item(s) removed)", count);
                Ok(0)
            }

            CommandKind::ChangePermissions { path, mode } => {
                let p = self.resolve_path_expr(path)?;
                let m = self.eval_arg_single(mode)?;
                let applied = crate::builders::all_commands::change_permissions(&p, &m)?;
                let _ = writeln!(stdout, "Set permissions of '{}' to {}", p.display(), applied);
                Ok(0)
            }

            CommandKind::ChangeOwner { path, owner } => {
                let p = self.resolve_path_expr(path)?;
                let u = self.eval_arg_single(owner)?;
                let msg = crate::builders::all_commands::change_owner(&p, &u)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::SetHostname { name } => {
                let n = self.eval_arg_single(name)?;
                let msg = crate::builders::all_commands::set_hostname(&n)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DbCreateTable {
                table,
                db_path,
                columns,
            } => {
                let t = self.eval_arg_single(table)?;
                let db = self.resolve_path_expr(db_path)?;
                crate::builders::data::db_create_table(&db, &t, columns)?;
                let _ = writeln!(stdout, "Created table '{}' in '{}'", t, db.display());
                Ok(0)
            }

            CommandKind::DbInsertRow {
                row,
                db_path,
                table,
            } => {
                let t = self.eval_arg_single(table)?;
                let db = self.resolve_path_expr(db_path)?;
                let Value::Map(map) = self.eval_expr(row)? else {
                    anyhow::bail!("Expected a map expression for 'insert row'");
                };
                crate::builders::data::db_insert_row(&db, &t, &map)?;
                Ok(0)
            }

            CommandKind::DbUpdateRows {
                db_path,
                table,
                column,
                value,
                filter,
            } => {
                let db = self.resolve_path_expr(db_path)?;
                let t = self.eval_arg_single(table)?;
                let val = self.eval_expr(value)?;
                let filter_val = match filter {
                    Some((col, op, e)) => Some((col.as_str(), *op, self.eval_expr(e)?)),
                    None => None,
                };
                let filter_ref = filter_val
                    .as_ref()
                    .map(|(c, op, v)| (*c, *op, v));
                crate::builders::data::db_update_rows(&db, &t, column, &val, filter_ref)?;
                Ok(0)
            }

            CommandKind::DbDeleteRows {
                db_path,
                table,
                filter,
            } => {
                let db = self.resolve_path_expr(db_path)?;
                let t = self.eval_arg_single(table)?;
                let filter_val = match filter {
                    Some((col, op, e)) => Some((col.as_str(), *op, self.eval_expr(e)?)),
                    None => None,
                };
                let filter_ref = filter_val
                    .as_ref()
                    .map(|(c, op, v)| (*c, *op, v));
                crate::builders::data::db_delete_rows(&db, &t, filter_ref)?;
                Ok(0)
            }

            CommandKind::GitSaveAll { message } => {
                let msg = self.eval_arg_single(message)?;
                let out = crate::builders::devops::git_save_all(&self.cwd, &msg)?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::GitUpload => {
                let out = crate::builders::devops::git_upload(&self.cwd)?;
                if !out.is_empty() {
                    let _ = writeln!(stdout, "{}", out);
                }
                Ok(0)
            }

            CommandKind::GitDownload => {
                let out = crate::builders::devops::git_download(&self.cwd)?;
                if !out.is_empty() {
                    let _ = writeln!(stdout, "{}", out);
                }
                Ok(0)
            }

            CommandKind::GitCreateBranch { name } => {
                let b = self.eval_arg_single(name)?;
                let out = crate::builders::devops::git_create_branch(&self.cwd, &b)?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::GitSwitchBranch { name } => {
                let b = self.eval_arg_single(name)?;
                let out = crate::builders::devops::git_switch_branch(&self.cwd, &b)?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::StartContainer { name } => {
                let n = self.eval_arg_single(name)?;
                let out = crate::builders::devops::start_container(&n)?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::StopContainer { name } => {
                let n = self.eval_arg_single(name)?;
                let out = crate::builders::devops::stop_container(&n)?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::RemoteSend {
                local,
                host,
                remote_path,
                port,
                key,
            } => {
                let l = self.resolve_path_expr(local)?;
                let h = self.eval_arg_single(host)?;
                let r = self.eval_arg_single(remote_path)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()? as u16),
                    None => None,
                };
                let k = match key {
                    Some(ke) => Some(self.resolve_path_expr(ke)?),
                    None => None,
                };
                let out = crate::builders::remote::send_to_remote(&l, &h, &r, p, k.as_deref())?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::RemoteFetch {
                remote_path,
                host,
                local,
                port,
                key,
            } => {
                let r = self.eval_arg_single(remote_path)?;
                let h = self.eval_arg_single(host)?;
                let l = self.resolve_path_expr(local)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()? as u16),
                    None => None,
                };
                let k = match key {
                    Some(ke) => Some(self.resolve_path_expr(ke)?),
                    None => None,
                };
                let out = crate::builders::remote::fetch_from_remote(&r, &h, &l, p, k.as_deref())?;
                let _ = writeln!(stdout, "{}", out);
                Ok(0)
            }

            CommandKind::WatchFolder {
                dir,
                pattern,
                command,
            } => {
                let d = self.resolve_path_expr(dir)?;
                let pat = match pattern {
                    Some(p) => Some(self.eval_arg_single(p)?),
                    None => None,
                };
                let cmd_src = self.eval_arg_single(command)?;
                let cancel = self.cancel_flag.clone();
                let mut runner = self.clone_for_subshell();
                crate::builders::devops::watch_folder(
                    &d,
                    pat.as_deref(),
                    &cancel,
                    None,
                    |changed| {
                        let list = Value::List(
                            changed
                                .iter()
                                .map(|p| Value::String(p.display().to_string()))
                                .collect(),
                        );
                        runner.set_var("CHANGED_FILES".to_string(), list);
                        let _ = runner.eval_source(&cmd_src)?;
                        Ok(())
                    },
                )?;
                Ok(0)
            }

            CommandKind::OpenProject { target } => {
                let tgt = match target {
                    Some(e) => Some(self.eval_arg_single(e)?),
                    None => None,
                };
                let path = crate::builders::project::open_project(self, tgt.as_deref())?;
                let _ = writeln!(stdout, "Opened project '{}'", path.display());
                Ok(0)
            }

            CommandKind::StartProject { port } => {
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()?.clamp(1, 65535) as u16),
                    None => None,
                };
                crate::builders::project::start_project(self, p, stdout)
            }

            CommandKind::CleanProject => {
                let (dirs, bytes) = crate::builders::project::clean_project(&self.cwd)?;
                let _ = writeln!(
                    stdout,
                    "Cleaned {} build/cache directory(s), reclaimed {}",
                    dirs,
                    crate::builders::project::human_size(bytes)
                );
                Ok(0)
            }

            CommandKind::GenerateGitignore { stack } => {
                let s = self.eval_arg_single(stack)?;
                let dest = crate::builders::project::generate_gitignore(&self.cwd, &s)?;
                let _ = writeln!(stdout, "Generated '{}'", dest.display());
                Ok(0)
            }

            CommandKind::GenerateReadme { project_name } => {
                let n = self.eval_arg_single(project_name)?;
                let dest = crate::builders::project::generate_readme(&self.cwd, &n)?;
                let _ = writeln!(stdout, "Generated '{}'", dest.display());
                Ok(0)
            }

            CommandKind::WatchAndTest { directory } => {
                let dir = match directory {
                    Some(d) => self.resolve_path_expr(d)?,
                    None => self.cwd.clone(),
                };
                crate::builders::project::watch_and_test(self, &dir, stdout)
            }

            CommandKind::ServeFolder { dir, port } => {
                let d = self.resolve_path_expr(dir)?;
                let p = match port {
                    Some(pe) => self.eval_expr(pe)?.as_int()?.clamp(0, 65535) as u16,
                    None => 5000,
                };
                let cancel = self.cancel_flag.clone();
                crate::builders::web_server::serve_folder(&d, p, &cancel, stdout)
            }

            CommandKind::SnapshotFolder { dir, name } => {
                let d = self.resolve_path_expr(dir)?;
                let n = self.eval_arg_single(name)?;
                let m = crate::builders::snapshots::snapshot_folder(&d, &n)?;
                let _ = writeln!(
                    stdout,
                    "Created snapshot '{}' ({} file(s), {} bytes)",
                    m.name,
                    m.files.len(),
                    m.total_bytes
                );
                Ok(0)
            }

            CommandKind::RestoreSnapshot { name, target_dir } => {
                let n = self.eval_arg_single(name)?;
                let d = self.resolve_path_expr(target_dir)?;
                let count = crate::builders::snapshots::restore_snapshot(&n, &d)?;
                let _ = writeln!(
                    stdout,
                    "Restored {} file(s) from snapshot '{}' into '{}'",
                    count,
                    n,
                    d.display()
                );
                Ok(0)
            }

            CommandKind::DeleteSnapshot { name } => {
                let n = self.eval_arg_single(name)?;
                let gc = crate::builders::snapshots::delete_snapshot(&n)?;
                let _ = writeln!(
                    stdout,
                    "Deleted snapshot '{}' (garbage-collected {} blob(s))",
                    n, gc
                );
                Ok(0)
            }

            CommandKind::MonitorPipeline {
                pipeline_cmd,
                interval_secs,
            } => {
                let cmd = self.eval_arg_single(pipeline_cmd)?;
                let secs = match interval_secs {
                    Some(e) => self.eval_expr(e)?.as_int()?.max(0) as u64,
                    None => 2,
                };
                crate::tui::monitor::run_monitor(self, &cmd, secs, stdout)
            }

            CommandKind::SleepFor { amount, unit } => {
                let amt = self
                    .eval_expr(amount)?
                    .as_float()
                    .ok_or_else(|| anyhow::anyhow!("Expected numeric duration in 'sleep for'"))?;
                let cancel = self.cancel_flag.clone();
                crate::builders::power_suite::sleep_for(amt, unit, &cancel)?;
                Ok(0)
            }

            CommandKind::WakeDevice { mac } => {
                let m = self.eval_arg_single(mac)?;
                let msg = crate::builders::power_suite::wake_device(&m)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::BookmarkFolder { dir, alias } => {
                let d = self.resolve_path_expr(dir)?;
                let a = self.eval_arg_single(alias)?;
                let canon = crate::builders::power_suite::bookmark_folder(&d, &a)?;
                let _ = writeln!(stdout, "Bookmarked '{}' as '{}'", canon.display(), a);
                Ok(0)
            }

            CommandKind::JumpToBookmark { alias } => {
                let a = self.eval_arg_single(alias)?;
                let dest = crate::builders::power_suite::resolve_bookmark(&a)?;
                let canon = std::fs::canonicalize(&dest).unwrap_or(dest);
                std::env::set_current_dir(&canon)?;
                self.cwd = canon.clone();
                let _ = writeln!(stdout, "Jumped to '{}' ({})", a, canon.display());
                Ok(0)
            }

            CommandKind::SaveNote { text, tag } => {
                let txt = self.eval_arg_single(text)?;
                let t = match tag {
                    Some(te) => Some(self.eval_arg_single(te)?),
                    None => None,
                };
                crate::builders::power_suite::save_note(&txt, t.as_deref())?;
                let _ = writeln!(stdout, "Saved note [{}]", t.as_deref().unwrap_or("general"));
                Ok(0)
            }

            CommandKind::DockerInstallAndLaunch {
                image,
                port,
                name,
                detached,
            } => {
                let img = self.eval_arg_single(image)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()?.clamp(1, 65535) as u16),
                    None => None,
                };
                let n = match name {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let msg = crate::builders::containers_devops::install_and_launch(
                    &img,
                    p,
                    n.as_deref(),
                    *detached,
                )?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerRunImage {
                image,
                port_mapping,
                name,
                volumes,
                envs,
                detached,
            } => {
                let img = self.eval_arg_single(image)?;
                let pm = match port_mapping {
                    Some(pe) => Some(self.eval_arg_single(pe)?),
                    None => None,
                };
                let n = match name {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let mut vs = Vec::with_capacity(volumes.len());
                for v in volumes {
                    vs.push(self.eval_arg_single(v)?);
                }
                let mut es = Vec::with_capacity(envs.len());
                for e in envs {
                    es.push(self.eval_arg_single(e)?);
                }
                let msg = crate::builders::containers_devops::run_image(
                    &img,
                    pm.as_deref(),
                    n.as_deref(),
                    &vs,
                    &es,
                    *detached,
                )?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ContainerizeProject { port, tag } => {
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()?.clamp(1, 65535) as u16),
                    None => None,
                };
                let t = match tag {
                    Some(te) => Some(self.eval_arg_single(te)?),
                    None => None,
                };
                let msg = crate::builders::containers_devops::containerize_project(
                    &self.cwd,
                    p,
                    t.as_deref(),
                )?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerBuildImage { tag, dir } => {
                let t = self.eval_arg_single(tag)?;
                let d = match dir {
                    Some(de) => self.resolve_path_expr(de)?,
                    None => self.cwd.clone(),
                };
                let msg = crate::builders::containers_devops::build_image(&t, &d)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerPullImage { image } => {
                let img = self.eval_arg_single(image)?;
                let msg = crate::builders::containers_devops::pull_image(&img)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerPushImage { image } => {
                let img = self.eval_arg_single(image)?;
                let msg = crate::builders::containers_devops::push_image(&img)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerRestartContainer { name } => {
                let n = self.eval_arg_single(name)?;
                let msg = crate::builders::containers_devops::restart_container(&n)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerRemoveContainer { name, force } => {
                let n = self.eval_arg_single(name)?;
                let msg = crate::builders::containers_devops::remove_container(&n, *force)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerRemoveImage { image } => {
                let img = self.eval_arg_single(image)?;
                let msg = crate::builders::containers_devops::remove_image(&img)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerPrune => {
                let msg = crate::builders::containers_devops::prune_unused()?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DockerExec { command, container } => {
                let cmd = self.eval_arg_single(command)?;
                let ctr = self.eval_arg_single(container)?;
                let out = crate::builders::containers_devops::exec_in_container(&cmd, &ctr)?;
                if !out.is_empty() {
                    let _ = writeln!(stdout, "{}", out);
                }
                Ok(0)
            }

            CommandKind::ComposeStart { file } => {
                let f = match file {
                    Some(fe) => Some(self.resolve_path_expr(fe)?),
                    None => None,
                };
                let msg = crate::builders::containers_devops::compose_start(&self.cwd, f.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ComposeStop { file } => {
                let f = match file {
                    Some(fe) => Some(self.resolve_path_expr(fe)?),
                    None => None,
                };
                let msg = crate::builders::containers_devops::compose_stop(&self.cwd, f.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ComposeRestart { file } => {
                let f = match file {
                    Some(fe) => Some(self.resolve_path_expr(fe)?),
                    None => None,
                };
                let msg =
                    crate::builders::containers_devops::compose_restart(&self.cwd, f.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ComposeScale { service, replicas } => {
                let svc = self.eval_arg_single(service)?;
                let rep = self.eval_expr(replicas)?.as_int()?.max(0) as u32;
                let msg = crate::builders::containers_devops::compose_scale(&self.cwd, &svc, rep)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ComposeGenerate {
                services,
                output_file,
            } => {
                let list = self.eval_expr_with_expansion(services)?;
                let f = match output_file {
                    Some(fe) => Some(self.resolve_path_expr(fe)?),
                    None => None,
                };
                let dest = crate::builders::containers_devops::generate_stack_file(
                    &self.cwd,
                    &list,
                    f.as_deref(),
                )?;
                let _ = writeln!(stdout, "Generated Compose stack at '{}'", dest.display());
                Ok(0)
            }

            CommandKind::K8sDeployManifest { file, namespace } => {
                let f = self.resolve_path_expr(file)?;
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let msg = crate::builders::k8s_devops::deploy_manifest(&f, ns.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::K8sScaleDeployment {
                name,
                replicas,
                namespace,
            } => {
                let n = self.eval_arg_single(name)?;
                let r = self.eval_expr(replicas)?.as_int()?.max(0) as u32;
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let msg =
                    crate::builders::k8s_devops::scale_deployment(&n, r, ns.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::K8sPortForward {
                local_port,
                pod,
                remote_port,
                namespace,
            } => {
                let lp = self.eval_expr(local_port)?.as_int()?.clamp(1, 65535) as u16;
                let p = self.eval_arg_single(pod)?;
                let rp = self.eval_expr(remote_port)?.as_int()?.clamp(1, 65535) as u16;
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let msg =
                    crate::builders::k8s_devops::port_forward(lp, &p, rp, ns.as_deref())?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::K8sSwitchContext { context } => {
                let ctx = self.eval_arg_single(context)?;
                let msg = crate::builders::k8s_devops::switch_context(&ctx)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::WaitUntilUrl {
                url,
                expected_status,
                timeout_secs,
            } => {
                let u = self.eval_arg_single(url)?;
                let status = match expected_status {
                    Some(se) => self.eval_expr(se)?.as_int()?.clamp(100, 599) as u16,
                    None => 200,
                };
                let timeout = match timeout_secs {
                    Some(te) => self.eval_expr(te)?.as_int()?.max(1) as u64,
                    None => 30,
                };
                let cancel = self.cancel_flag.clone();
                let msg =
                    crate::builders::k8s_devops::wait_until_url(&u, status, timeout, &cancel)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::DeployProjectToServer {
                server,
                port,
                app_name,
            } => {
                let srv = self.eval_arg_single(server)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()?.clamp(1, 65535) as u16),
                    None => None,
                };
                let app = match app_name {
                    Some(ae) => Some(self.eval_arg_single(ae)?),
                    None => None,
                };
                let cancel = self.cancel_flag.clone();
                let msg = crate::builders::k8s_devops::deploy_project_to_server(
                    &self.cwd,
                    &srv,
                    p,
                    app.as_deref(),
                    &cancel,
                )?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::GenerateGithubWorkflow { stack } => {
                let st = self.eval_arg_single(stack)?;
                let dest = crate::builders::k8s_devops::generate_github_workflow(&self.cwd, &st)?;
                let _ = writeln!(stdout, "Generated GitHub Actions workflow '{}'", dest.display());
                Ok(0)
            }

            CommandKind::FlushDnsCache => {
                let msg = crate::builders::omni_terminal::flush_dns_cache()?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::CreateEmptyFile { path } => {
                let p = self.resolve_path_expr(path)?;
                let created = crate::builders::omni_terminal::create_empty_file(&p)?;
                let _ = writeln!(stdout, "Created '{}'", created.display());
                Ok(0)
            }

            CommandKind::CreateTempFile => {
                let p = crate::builders::omni_terminal::create_temp_file()?;
                let _ = writeln!(stdout, "{}", p.display());
                Ok(0)
            }

            CommandKind::CreateTempFolder => {
                let p = crate::builders::omni_terminal::create_temp_folder()?;
                let _ = writeln!(stdout, "{}", p.display());
                Ok(0)
            }

            CommandKind::ResolveFullPath { path } => {
                let p = self.resolve_path_expr(path)?;
                let canon = crate::builders::omni_terminal::resolve_full_path(&p)?;
                let _ = writeln!(stdout, "{}", canon.display());
                Ok(0)
            }

            CommandKind::FindCommand { name } => {
                let n = self.eval_arg_single(name)?;
                let resolved = crate::builders::omni_terminal::find_command(&n)?;
                let _ = writeln!(stdout, "{}", resolved);
                Ok(0)
            }

            CommandKind::TakeScreenshot { path } => {
                let p = self.resolve_path_expr(path)?;
                let msg = crate::builders::omni_terminal::take_screenshot(&p)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::LockScreen => {
                let msg = crate::builders::omni_terminal::lock_screen()?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::ConvertMedia { src, dest } => {
                let s = self.resolve_path_expr(src)?;
                let d = self.resolve_path_expr(dest)?;
                let msg = crate::builders::media_extras::convert_media(&s, &d)?;
                let _ = writeln!(stdout, "{}", msg);
                Ok(0)
            }

            CommandKind::OpenCheatsheet => crate::tui::run_cheatsheet(self),
            CommandKind::OpenFileExplorer => crate::tui::run_files(self),
            CommandKind::OpenMissionControl => crate::tui::run_hub(self),

            CommandKind::ServiceOp { action, service } => {
                let svc = self.eval_arg_single(service)?;
                match action {
                    ServiceAction::Status => {
                        let st = self.platform.service_manager().status(&svc)?;
                        let _ = writeln!(
                            stdout,
                            "Service '{}' ({}): {}",
                            st.name,
                            self.platform.service_manager().backend_name(),
                            st.state_description
                        );
                        Ok(if st.active { 0 } else { 3 })
                    }
                    ServiceAction::Start => self.platform.service_manager().start(&svc),
                    ServiceAction::Stop => self.platform.service_manager().stop(&svc),
                    ServiceAction::Restart => self.platform.service_manager().restart(&svc),
                }
            }

            CommandKind::CallFunction { name, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_expr(a)?);
                }
                self.invoke_user_function(name, eval_args, stdout)
            }

            CommandKind::External {
                program,
                args,
                shell_string: false,
            } => {
                let prog_name = self.eval_arg_single(program)?;
                if prog_name == "__hsb_delete_config_key__" {
                    if let Some(key_expr) = args.first() {
                        let k = self.eval_arg_single(key_expr)?;
                        let deleted = crate::builders::registry_store::delete_config_key(
                            self.platform.as_ref(),
                            &k,
                        )?;
                        return Ok(if deleted { 0 } else { 1 });
                    }
                    return Ok(1);
                }
                if self.functions.contains_key(&prog_name) {
                    let mut eval_args = Vec::with_capacity(args.len());
                    for a in args {
                        eval_args.push(self.eval_expr(a)?);
                    }
                    return self.invoke_user_function(&prog_name, eval_args, stdout);
                }
                Ok(127)
            }

            _ => Ok(0),
        }
    }

    fn prepare_stage_plan(
        &mut self,
        kind: &CommandKind,
        prev_emits_objects: bool,
    ) -> Result<StagePlan> {
        match kind {
            CommandKind::Show { values } => {
                let mut parts = Vec::with_capacity(values.len());
                for expr in values {
                    let expanded = self.eval_expr_with_expansion(expr)?;
                    for item in expanded {
                        parts.push(item);
                    }
                }
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::Show {
                    output: parts.join(" "),
                }))
            }

            CommandKind::FindText {
                pattern,
                source,
                ignore_case,
            } => {
                let pat = self.eval_arg_single(pattern)?;
                let src = match source {
                    Some(s) => Some(self.resolve_path_expr(s)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::FindText {
                    pattern: pat,
                    source: src,
                    ignore_case: *ignore_case,
                }))
            }

            CommandKind::SortLines { reverse, unique } => {
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::SortLines {
                    reverse: *reverse,
                    unique: *unique,
                }))
            }

            CommandKind::UniqueLines => Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::UniqueLines)),

            CommandKind::Count { mode, source } => {
                if prev_emits_objects && source.is_none() {
                    return Ok(StagePlan::ObjectTransform(ObjectStageOp::Count));
                }
                let src = match source {
                    Some(s) => Some(self.resolve_path_expr(s)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::Count {
                    mode: mode.clone(),
                    source: src,
                }))
            }

            CommandKind::ReadFile { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::ReadFile {
                    path: p,
                }))
            }

            CommandKind::FirstLines { count, source } => {
                let n = self.eval_expr(count)?.as_int()?.max(0) as usize;
                if prev_emits_objects && source.is_none() {
                    return Ok(StagePlan::ObjectTransform(ObjectStageOp::First {
                        count: n,
                    }));
                }
                let src = match source {
                    Some(s) => Some(self.resolve_path_expr(s)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::FirstLines {
                    count: n,
                    source: src,
                }))
            }

            CommandKind::LastLines { count, source } => {
                let n = self.eval_expr(count)?.as_int()?.max(0) as usize;
                if prev_emits_objects && source.is_none() {
                    return Ok(StagePlan::ObjectTransform(ObjectStageOp::Last {
                        count: n,
                    }));
                }
                let src = match source {
                    Some(s) => Some(self.resolve_path_expr(s)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::LastLines {
                    count: n,
                    source: src,
                }))
            }

            CommandKind::ReplaceText {
                pattern,
                replacement,
                source,
            } => {
                let pat = self.eval_arg_single(pattern)?;
                let rep = self.eval_arg_single(replacement)?;
                let src = match source {
                    Some(s) => Some(self.resolve_path_expr(s)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::ReplaceText {
                    pattern: pat,
                    replacement: rep,
                    source: src,
                }))
            }

            CommandKind::ListFiles {
                directory,
                glob_pattern,
            } => {
                let dir = match directory {
                    Some(d) => self.resolve_path_expr(d)?,
                    None => self.cwd.clone(),
                };
                let pat = match glob_pattern {
                    Some(g) => Some(self.eval_arg_single(g)?),
                    None => None,
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::ListFiles {
                    directory: dir,
                    glob_pattern: pat,
                }))
            }

            CommandKind::CurrentDirectory => Ok(StagePlan::StreamingBuiltin(
                PreparedBuiltin::CurrentDirectory {
                    cwd: self.cwd.clone(),
                },
            )),

            CommandKind::MakeDirectory { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::MakeDirectory {
                    path: p,
                }))
            }

            CommandKind::CreateFile { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::CreateFile {
                    path: p,
                }))
            }

            CommandKind::RemovePath { path, recursive } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::RemovePath {
                    path: p,
                    recursive: *recursive,
                }))
            }

            CommandKind::CopyPath { src, dst } => {
                let s = self.resolve_path_expr(src)?;
                let d = self.resolve_path_expr(dst)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::CopyPath {
                    src: s,
                    dst: d,
                }))
            }

            CommandKind::MovePath { src, dst } => {
                let s = self.resolve_path_expr(src)?;
                let d = self.resolve_path_expr(dst)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::MovePath {
                    src: s,
                    dst: d,
                }))
            }

            CommandKind::Wait {
                duration,
                milliseconds,
            } => {
                let val = self.eval_expr(duration)?;
                let dur = if *milliseconds {
                    Duration::from_millis(val.as_int()?.max(0) as u64)
                } else if let Some(f) = val.as_float() {
                    Duration::from_secs_f64(f.max(0.0))
                } else {
                    Duration::from_secs(val.as_int()?.max(0) as u64)
                };
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::Wait {
                    duration: dur,
                }))
            }

            CommandKind::CallFunction { name, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_expr(a)?);
                }
                Ok(StagePlan::UserFunction {
                    name: name.clone(),
                    args: eval_args,
                })
            }

            CommandKind::GetProcesses { filter } => {
                let procs = self.platform.process_manager().list_processes()?;
                let mut records: Vec<StreamRecord> = procs
                    .into_iter()
                    .map(|p| {
                        let mut rec = StreamRecord::new();
                        rec.insert("pid".to_string(), Value::Int(p.pid as i64));
                        rec.insert("name".to_string(), Value::String(p.name));
                        rec.insert("state".to_string(), Value::String(p.state));
                        rec.insert("memory".to_string(), Value::Int(p.memory_bytes as i64));
                        if let Some(pg) = p.pgid {
                            rec.insert("pgid".to_string(), Value::Int(pg as i64));
                        }
                        rec
                    })
                    .collect();

                if let Some((field, op, val_expr)) = filter {
                    let target_val = self.eval_expr(val_expr)?;
                    records.retain(|rec| {
                        rec.get(field)
                            .is_some_and(|fv| fv.compare(*op, &target_val))
                    });
                }
                Ok(StagePlan::ObjectSource(records))
            }

            CommandKind::WhereFilter { field, op, value } => {
                let target_val = self.eval_expr(value)?;
                Ok(StagePlan::ObjectTransform(ObjectStageOp::Where {
                    field: field.clone(),
                    op: *op,
                    value: target_val,
                }))
            }

            CommandKind::SelectFields { fields } => {
                Ok(StagePlan::ObjectTransform(ObjectStageOp::Select {
                    fields: fields.clone(),
                }))
            }

            CommandKind::SortByField { field, reverse } => {
                Ok(StagePlan::ObjectTransform(ObjectStageOp::SortBy {
                    field: field.clone(),
                    reverse: *reverse,
                }))
            }

            CommandKind::FormatAsJson => Ok(StagePlan::ObjectTransform(ObjectStageOp::AsJson)),
            CommandKind::FormatAsTable => Ok(StagePlan::ObjectTransform(ObjectStageOp::AsTable)),
            CommandKind::ParseFromJson => Ok(StagePlan::ObjectTransform(ObjectStageOp::FromJson)),

            CommandKind::RunPowerShell { command } => {
                let cmd_str = self.eval_arg_single(command)?;
                match crate::builders::run_powershell(&cmd_str)? {
                    PowerShellOutput::Records(recs) => Ok(StagePlan::ObjectSource(recs)),
                    PowerShellOutput::Value(v) => match v {
                        Value::List(items) => {
                            let mut recs = Vec::new();
                            for item in items {
                                match item {
                                    Value::Map(m) => recs.push(m),
                                    other => {
                                        let mut r = StreamRecord::new();
                                        r.insert("value".to_string(), other);
                                        recs.push(r);
                                    }
                                }
                            }
                            Ok(StagePlan::ObjectSource(recs))
                        }
                        Value::Map(m) => Ok(StagePlan::ObjectSource(vec![m])),
                        other => Ok(StagePlan::RawText(other.to_string())),
                    },
                    PowerShellOutput::Text(t) => Ok(StagePlan::RawText(t)),
                }
            }

            CommandKind::ReadConfigKey { key } => {
                let k = self.eval_arg_single(key)?;
                let val = crate::builders::registry_store::read_config_key(
                    self.platform.as_ref(),
                    &k,
                )?;
                Ok(StagePlan::RawText(
                    val.map(|v| v.to_string()).unwrap_or_default(),
                ))
            }

            CommandKind::ListConfigKeys { prefix } => {
                let pref = match prefix {
                    Some(p) => Some(self.eval_arg_single(p)?),
                    None => None,
                };
                let recs = crate::builders::registry_store::list_config_keys(pref.as_deref())?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::ScheduleTask {
                script,
                every,
                at_time,
                name,
            } => {
                let script_path = self.resolve_path_expr(script)?;
                let spec = if let Some((amt_expr, unit)) = every {
                    let amt = self.eval_expr(amt_expr)?.as_int()?.max(1) as u64;
                    ScheduleSpec::Every {
                        amount: amt,
                        unit: unit.clone(),
                    }
                } else if let Some(t_expr) = at_time {
                    ScheduleSpec::At {
                        time_hhmm: self.eval_arg_single(t_expr)?,
                    }
                } else {
                    anyhow::bail!("Missing schedule interval or time");
                };
                let task_name = match name {
                    Some(n) => Some(self.eval_arg_single(n)?),
                    None => None,
                };
                let rec = crate::builders::scheduler::schedule_task(
                    &script_path,
                    &spec,
                    task_name.as_deref(),
                )?;
                Ok(StagePlan::ObjectSource(vec![rec]))
            }

            CommandKind::ListScheduledTasks => {
                let recs = crate::builders::scheduler::list_scheduled_tasks()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::CopyToClipboard { value } => match value {
                Some(expr) => {
                    let text = match self.eval_expr(expr)? {
                        Value::List(items) if items.iter().all(|v| matches!(v, Value::Map(_))) => {
                            let arr: Vec<serde_json::Value> =
                                items.iter().map(Value::to_json).collect();
                            serde_json::to_string_pretty(&arr).unwrap_or_default()
                        }
                        other => other.to_string(),
                    };
                    crate::builders::clipboard::copy_to_clipboard(&text)?;
                    Ok(StagePlan::RawText(String::new()))
                }
                None => Ok(StagePlan::ObjectTransform(ObjectStageOp::CopyToClipboard)),
            },

            CommandKind::PasteClipboard => {
                let text = crate::builders::clipboard::paste_from_clipboard()?;
                Ok(StagePlan::RawText(text))
            }

            CommandKind::ShowOpenPorts => {
                let recs = crate::builders::network::list_open_ports()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::SpotlightSearch { query, directory } => {
                let q = self.eval_arg_single(query)?;
                let dir = match directory {
                    Some(d) => Some(self.resolve_path_expr(d)?),
                    None => None,
                };
                let recs = crate::builders::desktop::spotlight_search(&q, dir.as_deref())?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::FetchJson { url } => {
                let u = self.eval_arg_single(url)?;
                let val = crate::builders::network::fetch_json(&u)?;
                let jval = val.to_json();
                if let Some(recs) = json_value_to_records(&jval) {
                    Ok(StagePlan::ObjectSource(recs))
                } else {
                    Ok(StagePlan::RawText(val.to_string()))
                }
            }

            CommandKind::QueryStructured { query, path } => {
                let q = self.eval_arg_single(query)?;
                let p = self.resolve_path_expr(path)?;
                let val = crate::builders::universal_os::query_structured_file(&p, &q)?;
                let jval = val.to_json();
                if let Some(recs) = json_value_to_records(&jval) {
                    Ok(StagePlan::ObjectSource(recs))
                } else {
                    Ok(StagePlan::RawText(val.to_string()))
                }
            }

            CommandKind::GetSystemInfo => {
                let recs = crate::builders::universal_os::get_system_info()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::GetCpuUsage => {
                let recs = crate::builders::universal_os::get_cpu_usage()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::GetMemoryUsage => {
                let recs = crate::builders::universal_os::get_memory_usage()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::GetDiskUsage => {
                let recs = crate::builders::universal_os::get_disk_usage()?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::ListPathEntries => {
                let recs = crate::builders::universal_os::list_path_entries();
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::GetEventLogs { filter } => {
                let mut recs = crate::builders::universal_os::get_event_logs()?;
                if let Some((field, op, val_expr)) = filter {
                    let target_val = self.eval_expr(val_expr)?;
                    recs.retain(|rec| {
                        rec.get(field)
                            .is_some_and(|fv| fv.compare(*op, &target_val))
                    });
                }
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::ReadSecret { key } => {
                let k = self.eval_arg_single(key)?;
                let val = crate::builders::universal_os::read_secret(&k)?;
                Ok(StagePlan::RawText(val))
            }

            CommandKind::PreviewFile { path, native } => {
                let p = self.resolve_path_expr(path)?;
                let rendered = crate::builders::universal_os::preview_file(&p, *native)?;
                Ok(StagePlan::RawText(rendered))
            }

            CommandKind::ShowDetails { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::show_details(&p)?,
                ))
            }

            CommandKind::CompareFiles { left, right } => {
                let l = self.resolve_path_expr(left)?;
                let r = self.resolve_path_expr(right)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::compare_files(&l, &r)?,
                ))
            }

            CommandKind::FindFilesNamed { pattern, directory } => {
                let pat = self.eval_arg_single(pattern)?;
                let dir = match directory {
                    Some(d) => self.resolve_path_expr(d)?,
                    None => self.cwd.clone(),
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::find_files_named(&pat, &dir)?,
                ))
            }

            CommandKind::ShowFolderSize { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::show_folder_size(&p)?,
                ))
            }

            CommandKind::ReverseLines => {
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::ReverseLines))
            }

            CommandKind::NumberLines => {
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::NumberLines))
            }

            CommandKind::ConvertCase { uppercase } => Ok(StagePlan::StreamingBuiltin(
                PreparedBuiltin::ConvertCase {
                    uppercase: *uppercase,
                },
            )),

            CommandKind::SplitColumn { delimiter, column } => {
                let delim = self.eval_arg_single(delimiter)?;
                let col = self.eval_expr(column)?.as_int()?.max(1) as usize;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::SplitColumn {
                    delimiter: delim,
                    column: col,
                }))
            }

            CommandKind::JoinLines { separator } => {
                let sep = self.eval_arg_single(separator)?;
                Ok(StagePlan::StreamingBuiltin(PreparedBuiltin::JoinLines {
                    separator: sep,
                }))
            }

            CommandKind::CheckConnection { host, count } => {
                let h = self.eval_arg_single(host)?;
                let c = match count {
                    Some(ce) => self.eval_expr(ce)?.as_int()?.max(1) as u32,
                    None => 2,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::check_connection(&h, c)?,
                ))
            }

            CommandKind::TraceRoute { host } => {
                let h = self.eval_arg_single(host)?;
                Ok(StagePlan::RawText(
                    crate::builders::all_commands::trace_route(&h)?,
                ))
            }

            CommandKind::LookupDomain { domain } => {
                let d = self.eval_arg_single(domain)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::lookup_domain(&d)?,
                ))
            }

            CommandKind::ShowNetworkInterfaces => Ok(StagePlan::ObjectSource(
                crate::builders::all_commands::show_network_interfaces()?,
            )),

            CommandKind::TestPort { port, host } => {
                let p = self.eval_expr(port)?.as_int()?;
                let h = self.eval_arg_single(host)?;
                if !(1..=65535).contains(&p) {
                    anyhow::bail!("Invalid port {}", p);
                }
                Ok(StagePlan::ObjectSource(
                    crate::builders::all_commands::test_port(&h, p as u16)?,
                ))
            }

            CommandKind::ShowCurrentUser => Ok(StagePlan::RawText(
                crate::builders::all_commands::show_current_user(),
            )),

            CommandKind::ShowSystemUptime => Ok(StagePlan::ObjectSource(
                crate::builders::all_commands::show_system_uptime()?,
            )),

            CommandKind::ShowKernelVersion => Ok(StagePlan::RawText(
                crate::builders::all_commands::show_kernel_version(),
            )),

            CommandKind::HowDoI { query } => {
                let q = self.eval_arg_single(query)?;
                Ok(StagePlan::RawText(crate::builders::all_commands::how_do_i(&q)))
            }

            CommandKind::ReadSpreadsheet { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::data::read_spreadsheet(&p)?,
                ))
            }

            CommandKind::SaveSpreadsheet { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectTransform(ObjectStageOp::SaveSpreadsheet(p)))
            }

            CommandKind::ReadJsonLines { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::data::read_json_lines(&p)?,
                ))
            }

            CommandKind::SaveJsonLines { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectTransform(ObjectStageOp::SaveJsonLines(p)))
            }

            CommandKind::GroupByField { field } => {
                Ok(StagePlan::ObjectTransform(ObjectStageOp::GroupBy {
                    field: field.clone(),
                }))
            }

            CommandKind::CalculateAgg {
                func,
                field,
                group_by,
            } => Ok(StagePlan::ObjectTransform(ObjectStageOp::Calculate {
                func: *func,
                field: field.clone(),
                group_by: group_by.clone(),
            })),

            CommandKind::DbGetRows { db_path, table } => {
                let db = self.resolve_path_expr(db_path)?;
                let t = self.eval_arg_single(table)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::data::db_get_rows(&db, &t)?,
                ))
            }

            CommandKind::GitStatus => Ok(StagePlan::ObjectSource(
                crate::builders::devops::git_status(&self.cwd)?,
            )),

            CommandKind::GitHistory { limit } => {
                let n = match limit {
                    Some(l) => self.eval_expr(l)?.as_int()?.max(1) as usize,
                    None => 10,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::devops::git_history(&self.cwd, n)?,
                ))
            }

            CommandKind::ListContainers { all } => Ok(StagePlan::ObjectSource(
                crate::builders::devops::list_containers(*all)?,
            )),

            CommandKind::ContainerLogs { name } => {
                let n = self.eval_arg_single(name)?;
                Ok(StagePlan::RawText(
                    crate::builders::devops::container_logs(&n)?,
                ))
            }

            CommandKind::ListContainerImages => Ok(StagePlan::ObjectSource(
                crate::builders::devops::list_container_images()?,
            )),

            CommandKind::RemoteRun {
                host,
                port,
                key,
                command,
            } => {
                let h = self.eval_arg_single(host)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()? as u16),
                    None => None,
                };
                let k = match key {
                    Some(ke) => Some(self.resolve_path_expr(ke)?),
                    None => None,
                };
                let cmd = self.eval_arg_single(command)?;
                let rec = crate::builders::remote::run_remote_single(&h, p, k.as_deref(), &cmd)?;
                Ok(StagePlan::ObjectSource(vec![rec]))
            }

            CommandKind::RemoteFleetRun {
                hosts,
                port,
                key,
                command,
            } => {
                let host_list = self.eval_expr_with_expansion(hosts)?;
                let p = match port {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()? as u16),
                    None => None,
                };
                let k = match key {
                    Some(ke) => Some(self.resolve_path_expr(ke)?),
                    None => None,
                };
                let cmd = self.eval_arg_single(command)?;
                let recs = crate::builders::remote::run_remote_fleet(&host_list, p, k.as_deref(), &cmd)?;
                Ok(StagePlan::ObjectSource(recs))
            }

            CommandKind::HashFile { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::RawText(
                    crate::builders::universal_os::hash_file_sha256(&p)?,
                ))
            }

            CommandKind::HashText { text } => {
                let s = self.eval_arg_single(text)?;
                Ok(StagePlan::RawText(
                    crate::builders::universal_os::hash_text_sha256(&s),
                ))
            }

            CommandKind::GenerateSecret { length } => {
                let n = match length {
                    Some(l) => self.eval_expr(l)?.as_int()?.max(1) as usize,
                    None => 32,
                };
                Ok(StagePlan::RawText(
                    crate::builders::universal_os::generate_secret(n),
                ))
            }

            CommandKind::ListProjects { directory } => {
                let dir = match directory {
                    Some(d) => Some(self.resolve_path_expr(d)?),
                    None => None,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::project::list_projects_records(dir.as_deref())?,
                ))
            }

            CommandKind::CountCodeLines { directory } => {
                let dir = match directory {
                    Some(d) => self.resolve_path_expr(d)?,
                    None => self.cwd.clone(),
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::project::count_code_lines(&dir)?,
                ))
            }

            CommandKind::ListSnapshots => Ok(StagePlan::ObjectSource(
                crate::builders::snapshots::list_snapshots()?,
            )),

            CommandKind::ExtractPattern {
                pattern,
                field,
                source,
            } => {
                let pat = self.eval_arg_single(pattern)?;
                let fld = match field {
                    Some(f) => self.eval_arg_single(f)?,
                    None => "match".to_string(),
                };
                if let Some(src_expr) = source {
                    let p = self.resolve_path_expr(src_expr)?;
                    Ok(StagePlan::ObjectSource(
                        crate::builders::patterns::extract_pattern_from_file(&pat, &fld, &p)?,
                    ))
                } else {
                    Ok(StagePlan::ObjectTransform(
                        ObjectStageOp::ExtractPatternText {
                            pattern: pat,
                            field: fld,
                        },
                    ))
                }
            }

            CommandKind::KeepLinesMatchingPattern { pattern } => {
                let pat = self.eval_arg_single(pattern)?;
                Ok(StagePlan::StreamingBuiltin(
                    PreparedBuiltin::KeepLinesMatchingPattern { pattern: pat },
                ))
            }

            CommandKind::ReplacePattern {
                pattern,
                replacement,
            } => {
                let pat = self.eval_arg_single(pattern)?;
                let rep = self.eval_arg_single(replacement)?;
                Ok(StagePlan::StreamingBuiltin(
                    PreparedBuiltin::ReplacePattern {
                        pattern: pat,
                        replacement: rep,
                    },
                ))
            }

            CommandKind::RunDoctor { fix } => Ok(StagePlan::ObjectSource(
                crate::builders::doctor::run_doctor(*fix)?,
            )),

            CommandKind::FixLastError => Ok(StagePlan::RawText(
                crate::builders::doctor::diagnose_last_error(
                    self.last_failed_command.as_deref(),
                    self.last_error_message.as_deref(),
                ),
            )),

            CommandKind::Benchmark { command, repeat } => {
                let cmd = self.eval_arg_single(command)?;
                let runs = match repeat {
                    Some(r) => self.eval_expr(r)?.as_int()?.max(1) as usize,
                    None => 5,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::power_suite::benchmark_command(self, &cmd, runs)?,
                ))
            }

            CommandKind::LoadTestUrl {
                url,
                requests,
                concurrency,
            } => {
                let u = self.eval_arg_single(url)?;
                let reqs = match requests {
                    Some(r) => self.eval_expr(r)?.as_int()?.max(1) as usize,
                    None => 20,
                };
                let conc = match concurrency {
                    Some(c) => self.eval_expr(c)?.as_int()?.max(1) as usize,
                    None => 4,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::power_suite::load_test_url(&u, reqs, conc)?,
                ))
            }

            CommandKind::EncodeText { text, format } => {
                let t = self.eval_arg_single(text)?;
                Ok(StagePlan::RawText(
                    crate::builders::power_suite::encode_text(&t, format)?,
                ))
            }

            CommandKind::DecodeText { text, format } => {
                let t = self.eval_arg_single(text)?;
                Ok(StagePlan::RawText(
                    crate::builders::power_suite::decode_text(&t, format)?,
                ))
            }

            CommandKind::GenerateUuid => Ok(StagePlan::RawText(
                crate::builders::power_suite::generate_uuid_v4(),
            )),

            CommandKind::ShowTimestamp => Ok(StagePlan::RawText(
                crate::builders::power_suite::show_current_timestamp(),
            )),

            CommandKind::ConvertUnits {
                amount,
                from_unit,
                to_unit,
            } => {
                let amt = self
                    .eval_expr(amount)?
                    .as_float()
                    .ok_or_else(|| anyhow::anyhow!("Expected numeric value in 'convert'"))?;
                Ok(StagePlan::RawText(
                    crate::builders::power_suite::convert_units(amt, from_unit, to_unit)?,
                ))
            }

            CommandKind::ShowLocalIp => Ok(StagePlan::RawText(
                crate::builders::power_suite::show_local_ip(),
            )),

            CommandKind::ShowPublicIp => Ok(StagePlan::RawText(
                crate::builders::power_suite::show_public_ip()?,
            )),

            CommandKind::ListBookmarks => Ok(StagePlan::ObjectSource(
                crate::builders::power_suite::list_bookmarks()?,
            )),

            CommandKind::ListNotes { tag } => {
                let t = match tag {
                    Some(te) => Some(self.eval_arg_single(te)?),
                    None => None,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::power_suite::list_notes(t.as_deref())?,
                ))
            }

            CommandKind::SearchNotes { query } => {
                let q = self.eval_arg_single(query)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::power_suite::search_notes(&q)?,
                ))
            }

            CommandKind::ShowContainerStats => Ok(StagePlan::ObjectSource(
                crate::builders::containers_devops::show_container_stats()?,
            )),

            CommandKind::ComposeLogs { service, tail } => {
                let svc = match service {
                    Some(se) => Some(self.eval_arg_single(se)?),
                    None => None,
                };
                let t = match tail {
                    Some(te) => Some(self.eval_expr(te)?.as_int()?.max(1) as usize),
                    None => None,
                };
                Ok(StagePlan::RawText(
                    crate::builders::containers_devops::compose_logs(
                        &self.cwd,
                        svc.as_deref(),
                        t,
                    )?,
                ))
            }

            CommandKind::K8sListPods { namespace } => {
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::k8s_devops::list_cluster_pods(ns.as_deref())?,
                ))
            }

            CommandKind::K8sListServices { namespace } => {
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::k8s_devops::list_cluster_services(ns.as_deref())?,
                ))
            }

            CommandKind::K8sPodLogs {
                name,
                namespace,
                tail,
            } => {
                let n = self.eval_arg_single(name)?;
                let ns = match namespace {
                    Some(ne) => Some(self.eval_arg_single(ne)?),
                    None => None,
                };
                let t = match tail {
                    Some(te) => Some(self.eval_expr(te)?.as_int()?.max(1) as usize),
                    None => None,
                };
                Ok(StagePlan::RawText(crate::builders::k8s_devops::pod_logs(
                    &n,
                    ns.as_deref(),
                    t,
                )?))
            }

            CommandKind::K8sCurrentContext => Ok(StagePlan::RawText(
                crate::builders::k8s_devops::current_context()?,
            )),

            CommandKind::ShowBlockDevices => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_block_devices()?,
            )),

            CommandKind::ShowUsbDevices => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_usb_devices()?,
            )),

            CommandKind::ShowPciDevices => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_pci_devices()?,
            )),

            CommandKind::ShowKernelLogs => Ok(StagePlan::RawText(
                crate::builders::omni_terminal::show_kernel_logs(),
            )),

            CommandKind::ShowLoadedModules => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_loaded_modules()?,
            )),

            CommandKind::ShowBatteryStatus => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_battery_status()?,
            )),

            CommandKind::ShowRoutingTable => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_routing_table()?,
            )),

            CommandKind::ShowArpTable => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_arp_table()?,
            )),

            CommandKind::ShowActiveConnections => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_active_connections()?,
            )),

            CommandKind::ShowWifiPassword { ssid } => {
                let s = self.eval_arg_single(ssid)?;
                Ok(StagePlan::RawText(
                    crate::builders::omni_terminal::show_wifi_password(&s)?,
                ))
            }

            CommandKind::ShowFileType { path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::omni_terminal::show_file_type(&p)?,
                ))
            }

            CommandKind::ShowOpenFiles { pid } => {
                let p = match pid {
                    Some(pe) => Some(self.eval_expr(pe)?.as_int()?.max(1) as u32),
                    None => None,
                };
                Ok(StagePlan::ObjectSource(
                    crate::builders::omni_terminal::show_open_files(p)?,
                ))
            }

            CommandKind::ShowEnvironmentVariables => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_environment_variables(),
            )),

            CommandKind::ShowInstalledApps => Ok(StagePlan::ObjectSource(
                crate::builders::omni_terminal::show_installed_apps()?,
            )),

            CommandKind::ShowCalendar => Ok(StagePlan::RawText(
                crate::builders::omni_terminal::show_calendar(),
            )),

            CommandKind::ShowDateTime => Ok(StagePlan::RawText(
                crate::builders::omni_terminal::show_date_time(),
            )),

            CommandKind::GenerateQrCode { text, save_path } => {
                let txt = self.eval_arg_single(text)?;
                let save = match save_path {
                    Some(pe) => Some(self.resolve_path_expr(pe)?),
                    None => None,
                };
                Ok(StagePlan::RawText(
                    crate::builders::media_extras::generate_qr_code(&txt, save.as_deref())?,
                ))
            }

            CommandKind::ShowWeather { city } => {
                let c = self.eval_arg_single(city)?;
                Ok(StagePlan::ObjectSource(
                    crate::builders::media_extras::show_weather(&c)?,
                ))
            }

            CommandKind::RunWasm { path, args } => {
                let p = self.resolve_path_expr(path)?;
                let mut evaluated = Vec::new();
                for a in args {
                    evaluated.push(self.eval_arg_single(a)?);
                }
                let allowed_env = self
                    .flatten_vars()
                    .into_iter()
                    .map(|(k, v)| (k, v.to_string()))
                    .collect();
                Ok(StagePlan::WasmPlugin {
                    path: p,
                    input_fallback: evaluated.join(" ").into_bytes(),
                    allowed_env,
                })
            }

            CommandKind::External {
                program,
                args,
                shell_string,
            } => {
                let prog_str = self.eval_arg_single(program)?;
                if !*shell_string && self.functions.contains_key(&prog_str) {
                    let mut eval_args = Vec::with_capacity(args.len());
                    for a in args {
                        eval_args.push(self.eval_expr(a)?);
                    }
                    return Ok(StagePlan::UserFunction {
                        name: prog_str,
                        args: eval_args,
                    });
                }
                if !*shell_string {
                    if let Some(wasm_path) = self.wasm_plugins.get(&prog_str).cloned() {
                        let mut evaluated = Vec::new();
                        for a in args {
                            evaluated.push(self.eval_arg_single(a)?);
                        }
                        let allowed_env = self
                            .flatten_vars()
                            .into_iter()
                            .map(|(k, v)| (k, v.to_string()))
                            .collect();
                        return Ok(StagePlan::WasmPlugin {
                            path: wasm_path,
                            input_fallback: evaluated.join(" ").into_bytes(),
                            allowed_env,
                        });
                    }
                }

                if *shell_string {
                    // Split simple command string or run via `sh -c` if it contains shell operators
                    if prog_str.contains('|')
                        || prog_str.contains('>')
                        || prog_str.contains('<')
                        || prog_str.contains('&')
                        || prog_str.contains(';')
                    {
                        return Ok(StagePlan::External {
                            program: "sh".to_string(),
                            args: vec!["-c".to_string(), prog_str],
                        });
                    }
                    let words = split_command_words(&prog_str);
                    if let Some((first, rest)) = words.split_first() {
                        return Ok(StagePlan::External {
                            program: first.clone(),
                            args: rest.to_vec(),
                        });
                    }
                }

                let mut expanded_args = Vec::new();
                for arg in args {
                    expanded_args.extend(self.eval_arg_words(arg)?);
                }

                if !*shell_string && crate::builders::shims::should_use_shim(&prog_str) {
                    return Ok(StagePlan::Shim {
                        program: prog_str,
                        args: expanded_args,
                        cwd: self.cwd.clone(),
                    });
                }

                if !*shell_string && crate::builders::omni_bridge::should_use_omni_bridge(&prog_str)
                {
                    let bridge_args = if prog_str.eq_ignore_ascii_case("printenv") {
                        args.iter()
                            .filter_map(crate::grammar::ast::expr_literal_string)
                            .collect()
                    } else {
                        expanded_args
                    };
                    return Ok(StagePlan::OmniBridge {
                        program: prog_str,
                        args: bridge_args,
                        cwd: self.cwd.clone(),
                    });
                }

                Ok(StagePlan::External {
                    program: prog_str,
                    args: expanded_args,
                })
            }

            other => Ok(StagePlan::Stateful(other.clone())),
        }
    }

    fn resolve_redirections(&mut self, redirs: &[Redirection]) -> Result<ResolvedRedirs> {
        let mut stdin_file = None;
        let mut stdout_file = None;
        let mut stderr_file = None;
        let mut merge_err_to_out = false;

        for r in redirs {
            match r {
                Redirection::ReadInput(expr) => {
                    let p = self.resolve_path_expr(expr)?;
                    stdin_file = Some(
                        File::open(&p)
                            .with_context(|| format!("Failed to open input '{}'", p.display()))?,
                    );
                }
                Redirection::SaveOutput(expr) => {
                    let p = self.resolve_path_expr(expr)?;
                    if let Some(parent) = p.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    stdout_file = Some(
                        File::create(&p).with_context(|| {
                            format!("Failed to open '{}' for writing", p.display())
                        })?,
                    );
                }
                Redirection::AppendOutput(expr) => {
                    let p = self.resolve_path_expr(expr)?;
                    if let Some(parent) = p.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    stdout_file = Some(
                        OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&p)
                            .with_context(|| {
                                format!("Failed to open '{}' for appending", p.display())
                            })?,
                    );
                }
                Redirection::SaveErrors(expr) => {
                    let p = self.resolve_path_expr(expr)?;
                    if let Some(parent) = p.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    stderr_file = Some(File::create(&p).with_context(|| {
                        format!("Failed to open error log '{}'", p.display())
                    })?);
                }
                Redirection::AppendErrors(expr) => {
                    let p = self.resolve_path_expr(expr)?;
                    if let Some(parent) = p.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    stderr_file = Some(
                        OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&p)
                            .with_context(|| {
                                format!("Failed to open error log '{}' for appending", p.display())
                            })?,
                    );
                }
                Redirection::MergeErrorsIntoOutput => {
                    merge_err_to_out = true;
                }
            }
        }

        Ok(ResolvedRedirs::Streams {
            stdin_file,
            stdout_file,
            stderr_file,
            merge_err_to_out,
        })
    }

    pub(crate) fn invoke_user_function_shared(
        &mut self,
        name: &str,
        args: Vec<crate::engine::value::Value>,
        shared: &Arc<Mutex<Box<dyn Write + Send>>>,
    ) -> Result<i32> {
        let mut writer: Box<dyn Write + Send> = Box::new(SharedWriter(shared.clone()));
        self.invoke_user_function(name, args, &mut writer)
    }

    pub(crate) fn invoke_user_function(
        &mut self,
        name: &str,
        args: Vec<crate::engine::value::Value>,
        stdout: &mut Box<dyn Write + Send>,
    ) -> Result<i32> {
        let Some(func) = self.functions.get(name).cloned() else {
            anyhow::bail!("Undefined function '{}'", name);
        };

        self.push_scope();
        for (idx, param) in func.params.iter().enumerate() {
            let val = args
                .get(idx)
                .cloned()
                .unwrap_or(crate::engine::value::Value::Null);
            self.set_local_var(param.clone(), val);
        }

        let res = self.execute_block(&func.body);
        self.pop_scope();

        match res? {
            ControlFlowSignal::None => Ok(self.last_exit_code),
            ControlFlowSignal::Return(Some(val)) => {
                self.last_return_value = Some(val.clone());
                if !matches!(val, crate::engine::value::Value::Null) {
                    let _ = writeln!(stdout, "{}", val);
                }
                Ok(0)
            }
            ControlFlowSignal::Return(None) => Ok(0),
            ControlFlowSignal::Exit(code) => Ok(code),
            ControlFlowSignal::Break | ControlFlowSignal::Continue => Ok(0),
        }
    }
}

fn execute_object_transform(
    op: ObjectStageOp,
    mut stdin: Box<dyn Read + Send>,
    mut stdout: Box<dyn Write + Send>,
    mut stderr: Box<dyn Write + Send>,
    format_table_default: bool,
) -> i32 {
    let mut raw = String::new();
    if let Err(e) = stdin.read_to_string(&mut raw) {
        let _ = writeln!(stderr, "hsb: failed to read pipeline input: {}", e);
        return 1;
    }

    if matches!(op, ObjectStageOp::CopyToClipboard) {
        let trimmed = raw.trim_end_matches(&['\r', '\n'][..]);
        return match crate::builders::clipboard::copy_to_clipboard(trimmed) {
            Ok(_) => 0,
            Err(e) => {
                let _ = writeln!(stderr, "hsb: clipboard error: {}", e);
                1
            }
        };
    }

    if let ObjectStageOp::ExtractPatternText { pattern, field } = op {
        match crate::builders::patterns::extract_pattern_from_text(&pattern, &field, &raw) {
            Ok(records) => {
                let rendered = if format_table_default {
                    format_records_table(&records)
                } else {
                    format!("{}\n", records_to_json_pretty(&records))
                };
                let _ = stdout.write_all(rendered.as_bytes());
                let _ = stdout.flush();
                return 0;
            }
            Err(e) => {
                let _ = writeln!(stderr, "hsb: pattern extract error: {}", e);
                return 1;
            }
        }
    }

    let mut records = match parse_records_from_json_str(&raw) {
        Some(r) => r,
        None => {
            let _ = writeln!(
                stderr,
                "hsb: expected structured JSON object stream from upstream stage"
            );
            return 1;
        }
    };

    match op {
        ObjectStageOp::Where { field, op, value } => {
            records.retain(|rec| {
                rec.get(&field)
                    .is_some_and(|fv| fv.compare(op, &value))
            });
        }
        ObjectStageOp::Select { fields } => {
            for rec in &mut records {
                let mut projected = StreamRecord::new();
                for f in &fields {
                    if let Some(val) = rec.get(f) {
                        projected.insert(f.clone(), val.clone());
                    }
                }
                *rec = projected;
            }
        }
        ObjectStageOp::SortBy { field, reverse } => {
            records.sort_by(|a, b| {
                let va = a.get(&field).unwrap_or(&Value::Null);
                let vb = b.get(&field).unwrap_or(&Value::Null);
                if let (Some(na), Some(nb)) = (va.as_comparable_number(), vb.as_comparable_number())
                {
                    na.partial_cmp(&nb).unwrap_or(std::cmp::Ordering::Equal)
                } else {
                    va.to_string().cmp(&vb.to_string())
                }
            });
            if reverse {
                records.reverse();
            }
        }
        ObjectStageOp::First { count } => {
            records.truncate(count);
        }
        ObjectStageOp::Last { count } => {
            let len = records.len();
            if len > count {
                records.drain(0..(len - count));
            }
        }
        ObjectStageOp::Count => {
            let _ = writeln!(stdout, "{}", records.len());
            let _ = stdout.flush();
            return 0;
        }
        ObjectStageOp::AsJson => {
            let _ = writeln!(stdout, "{}", records_to_json_pretty(&records));
            let _ = stdout.flush();
            return 0;
        }
        ObjectStageOp::AsTable => {
            let _ = write!(stdout, "{}", format_records_table(&records));
            let _ = stdout.flush();
            return 0;
        }
        ObjectStageOp::FromJson => {}
        ObjectStageOp::CopyToClipboard => unreachable!(),
        ObjectStageOp::GroupBy { field } => {
            records = crate::builders::data::group_records_by(&records, &field);
        }
        ObjectStageOp::Calculate {
            func,
            field,
            group_by,
        } => {
            records = crate::builders::data::calculate_aggregation(
                &records,
                func,
                &field,
                group_by.as_deref(),
            );
        }
        ObjectStageOp::SaveSpreadsheet(path) => {
            match crate::builders::data::save_as_spreadsheet(&records, &path) {
                Ok(n) => {
                    let _ = writeln!(stdout, "Saved {} row(s) to '{}'", n, path.display());
                    let _ = stdout.flush();
                    return 0;
                }
                Err(e) => {
                    let _ = writeln!(stderr, "hsb: failed saving spreadsheet: {}", e);
                    return 1;
                }
            }
        }
        ObjectStageOp::SaveJsonLines(path) => {
            match crate::builders::data::save_as_json_lines(&records, &path) {
                Ok(n) => {
                    let _ = writeln!(stdout, "Saved {} record(s) to '{}'", n, path.display());
                    let _ = stdout.flush();
                    return 0;
                }
                Err(e) => {
                    let _ = writeln!(stderr, "hsb: failed saving json lines: {}", e);
                    return 1;
                }
            }
        }
        ObjectStageOp::ExtractPatternText { .. } => unreachable!(),
    }

    let rendered = if format_table_default {
        format_records_table(&records)
    } else {
        format!("{}\n", records_to_json_pretty(&records))
    };
    let _ = stdout.write_all(rendered.as_bytes());
    let _ = stdout.flush();
    0
}

fn pipeline_returns_structured_objects(pipeline: &Pipeline) -> bool {
    let Some(last) = pipeline.stages.last() else {
        return false;
    };
    matches!(
        last.kind,
        CommandKind::GetProcesses { .. }
            | CommandKind::GetSystemInfo
            | CommandKind::GetCpuUsage
            | CommandKind::GetMemoryUsage
            | CommandKind::GetDiskUsage
            | CommandKind::ListPathEntries
            | CommandKind::GetEventLogs { .. }
            | CommandKind::ShowDetails { .. }
            | CommandKind::CompareFiles { .. }
            | CommandKind::FindFilesNamed { .. }
            | CommandKind::ShowFolderSize { .. }
            | CommandKind::CheckConnection { .. }
            | CommandKind::LookupDomain { .. }
            | CommandKind::ShowNetworkInterfaces
            | CommandKind::TestPort { .. }
            | CommandKind::ShowSystemUptime
            | CommandKind::ReadSpreadsheet { .. }
            | CommandKind::ReadJsonLines { .. }
            | CommandKind::GroupByField { .. }
            | CommandKind::CalculateAgg { .. }
            | CommandKind::DbGetRows { .. }
            | CommandKind::GitStatus
            | CommandKind::GitHistory { .. }
            | CommandKind::ListContainers { .. }
            | CommandKind::ListContainerImages
            | CommandKind::RemoteRun { .. }
            | CommandKind::RemoteFleetRun { .. }
            | CommandKind::ShowOpenPorts
            | CommandKind::SpotlightSearch { .. }
            | CommandKind::ListScheduledTasks
            | CommandKind::ListConfigKeys { .. }
            | CommandKind::FetchJson { .. }
            | CommandKind::ParseFromJson
            | CommandKind::WhereFilter { .. }
            | CommandKind::SelectFields { .. }
            | CommandKind::SortByField { .. }
            | CommandKind::FormatAsJson
            | CommandKind::RunPowerShell { .. }
            | CommandKind::ListProjects { .. }
            | CommandKind::CountCodeLines { .. }
            | CommandKind::ListSnapshots
            | CommandKind::ExtractPattern { .. }
            | CommandKind::RunDoctor { .. }
            | CommandKind::Benchmark { .. }
            | CommandKind::LoadTestUrl { .. }
            | CommandKind::ListBookmarks
            | CommandKind::ListNotes { .. }
            | CommandKind::SearchNotes { .. }
            | CommandKind::ShowContainerStats
            | CommandKind::K8sListPods { .. }
            | CommandKind::K8sListServices { .. }
            | CommandKind::ShowBlockDevices
            | CommandKind::ShowUsbDevices
            | CommandKind::ShowPciDevices
            | CommandKind::ShowLoadedModules
            | CommandKind::ShowBatteryStatus
            | CommandKind::ShowRoutingTable
            | CommandKind::ShowArpTable
            | CommandKind::ShowActiveConnections
            | CommandKind::ShowFileType { .. }
            | CommandKind::ShowOpenFiles { .. }
            | CommandKind::ShowEnvironmentVariables
            | CommandKind::ShowInstalledApps
            | CommandKind::ShowWeather { .. }
    )
}

fn split_command_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;

    for ch in s.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch.is_whitespace() {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn summarize_pipeline(pipeline: &Pipeline) -> String {
    let parts: Vec<String> = pipeline
        .stages
        .iter()
        .map(|s| match &s.kind {
            CommandKind::Show { .. } => "show ...".to_string(),
            CommandKind::FindText { .. } => "find text ...".to_string(),
            CommandKind::SortLines { .. } => "sort lines".to_string(),
            CommandKind::UniqueLines => "unique lines".to_string(),
            CommandKind::Count { .. } => "count ...".to_string(),
            CommandKind::ReadFile { .. } => "read file ...".to_string(),
            CommandKind::FirstLines { .. } => "first lines ...".to_string(),
            CommandKind::LastLines { .. } => "last lines ...".to_string(),
            CommandKind::ReplaceText { .. } => "replace text ...".to_string(),
            CommandKind::ListFiles { .. } => "list files ...".to_string(),
            CommandKind::Wait { .. } => "wait ...".to_string(),
            CommandKind::CallFunction { name, .. } => format!("call {}", name),
            CommandKind::External { program, args, .. } => {
                format!("{:?} ({} args)", program, args.len())
            }
            other => format!("{:?}", other),
        })
        .collect();
    parts.join(" then ")
}
