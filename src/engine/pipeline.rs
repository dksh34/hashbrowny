//! Real OS-Level Streaming Pipeline Executor (`src/engine/pipeline.rs`)
//!
//! Connects N pipeline stages (`cmd1 then cmd2 then cmd3`) using kernel file-descriptor
//! pipes (`os_pipe::pipe()`), mixing:
//! - Built-in pure English commands (running concurrently on dedicated OS threads)
//! - User-defined Hashbrowny functions
//! - External OS binaries (spawned in a shared POSIX process group `pgid` with
//!   `tcsetpgrp` foreground TTY handoff for interactive programs like `nvim` or `htop`).

use crate::engine::builtins::PreparedBuiltin;
use crate::engine::jobs::JobStatus;
use crate::engine::{ControlFlowSignal, Engine};
use crate::grammar::ast::{
    ChainOp, CommandChain, CommandKind, PackageAction, Pipeline, Redirection, ServiceAction,
    SingleCommand,
};
use crate::os::{OsSignal, WaitOutcome};
use anyhow::{Context, Result};
use os_pipe::{pipe, PipeReader, PipeWriter};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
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

enum StagePlan {
    StreamingBuiltin(PreparedBuiltin),
    External {
        program: String,
        args: Vec<String>,
    },
    UserFunction {
        name: String,
        args: Vec<crate::engine::value::Value>,
    },
    /// Stateful shell command (`cd`, `jobs`, `fg`, `bg`, `kill job`, package/service ops)
    Stateful(CommandKind),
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
}

impl OutputEndpoint {
    fn try_clone(&self) -> Result<Self> {
        Ok(match self {
            OutputEndpoint::InheritStdout => OutputEndpoint::InheritStdout,
            OutputEndpoint::InheritStderr => OutputEndpoint::InheritStderr,
            OutputEndpoint::Pipe(w) => OutputEndpoint::Pipe(w.try_clone()?),
            OutputEndpoint::File(f) => OutputEndpoint::File(f.try_clone()?),
        })
    }

    fn into_stdio(self) -> Result<Stdio> {
        Ok(match self {
            OutputEndpoint::InheritStdout | OutputEndpoint::InheritStderr => Stdio::inherit(),
            OutputEndpoint::Pipe(w) => Stdio::from(w),
            OutputEndpoint::File(f) => Stdio::from(f),
        })
    }

    fn into_writer(self) -> Box<dyn Write + Send> {
        match self {
            OutputEndpoint::InheritStdout => Box::new(io::stdout()),
            OutputEndpoint::InheritStderr => Box::new(io::stderr()),
            OutputEndpoint::Pipe(w) => Box::new(w),
            OutputEndpoint::File(f) => Box::new(f),
        }
    }
}

impl Engine {
    /// Executes a `CommandChain` (`pipe1 [and if that succeeds / or if that fails pipe2]* [in background]`).
    pub fn execute_command_chain(&mut self, chain: &CommandChain) -> Result<i32> {
        if chain.in_background && chain.rest.is_empty() {
            return self.execute_pipeline(&chain.first, true, None);
        }

        // If an entire short-circuit chain is marked `in background`, run the first or whole chain
        let mut status = self.execute_pipeline(&chain.first, false, None)?;
        self.last_exit_code = status;

        for (op, next_pipe) in &chain.rest {
            if self.is_cancelled() {
                break;
            }
            match op {
                ChainOp::AndIfSucceeds => {
                    if status == 0 {
                        status = self.execute_pipeline(next_pipe, chain.in_background, None)?;
                        self.last_exit_code = status;
                    }
                }
                ChainOp::OrIfFails => {
                    if status != 0 {
                        status = self.execute_pipeline(next_pipe, chain.in_background, None)?;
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
        for stage in &pipeline.stages {
            let plan = self.prepare_stage_plan(&stage.kind)?;
            let redir = self.resolve_redirections(&stage.redirections)?;
            plans.push((plan, redir));
        }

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
            let stdin_ep = if let Some(f) = stdin_file {
                InputEndpoint::File(f)
            } else if let Some(r) = prev_pipe {
                InputEndpoint::Pipe(r)
            } else {
                InputEndpoint::Inherit
            };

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
                            sync_exit_code = Some(127);
                        }
                    }
                }

                StagePlan::UserFunction { name, args } => {
                    // Run user-defined function synchronously with redirected output buffer
                    let mut out_writer = stdout_ep.into_writer();
                    let code = self.invoke_user_function(&name, args, &mut out_writer)?;
                    let _ = out_writer.flush();
                    sync_exit_code = Some(code);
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
            | CommandKind::ServiceOp { .. }
            | CommandKind::CallFunction { .. } => true,
            CommandKind::External {
                program,
                shell_string: false,
                ..
            } => {
                if let crate::grammar::ast::Expr::BareWord(w) | crate::grammar::ast::Expr::Var(w) =
                    program
                {
                    self.functions.contains_key(w)
                } else {
                    false
                }
            }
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
            None => Box::new(io::stdout()),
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

    fn prepare_stage_plan(&mut self, kind: &CommandKind) -> Result<StagePlan> {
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
