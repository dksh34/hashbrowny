//! Hashbrowny Execution Engine (`src/engine/mod.rs`)
//!
//! Coordinates lexical scopes, variables, arrays, maps, user-defined functions,
//! script sourcing (`load script`), control flow, signal traps (`on cancel or exit`),
//! job control, and the OS-level streaming pipeline.

pub mod builtins;
pub mod debug;
pub mod expand;
pub mod jobs;
pub mod pipeline;
pub mod testing;
pub mod value;

use crate::engine::debug::{
    describe_statement, pipeline_is_mutating, prompt_debug_step, DebugPromptAction, DebugState,
    ExecutionMode,
};
use crate::engine::expand::{
    contains_glob_meta, expand_braces, expand_glob, expand_tilde, interpolate_template,
};
use crate::engine::jobs::JobTable;
use crate::engine::value::Value;
use crate::grammar::ast::{
    Condition, Expr, PathCheckKind, Program, Statement, TrapEvent,
};
use crate::grammar::parse_script;
use crate::os::{current_platform, OsPlatform};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct UserFunction {
    pub params: Vec<String>,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone)]
pub enum ControlFlowSignal {
    None,
    Return(Option<Value>),
    Break,
    Continue,
    Exit(i32),
}

pub struct Engine {
    /// Lexical variable scopes (index 0 is global scope).
    pub(crate) scopes: Vec<HashMap<String, Value>>,
    /// User-defined functions (`define ... end`).
    pub(crate) functions: HashMap<String, UserFunction>,
    /// Loaded sandboxed WASM plugin commands (`module_name` -> `.wasm` path).
    pub(crate) wasm_plugins: HashMap<String, PathBuf>,
    /// Signal traps (`on cancel or exit do ... end`).
    pub(crate) traps: HashMap<TrapEvent, Vec<Statement>>,
    /// Active working directory.
    pub cwd: PathBuf,
    /// Exit code of most recent command/pipeline.
    pub last_exit_code: i32,
    /// Return value from most recent user function call.
    pub last_return_value: Option<Value>,
    /// Background & stopped job table.
    pub jobs: JobTable,
    /// Cross-platform OS backend.
    pub platform: Box<dyn OsPlatform>,
    /// Shared SIGINT/cancel flag.
    pub cancel_flag: Arc<AtomicBool>,
    /// True when attached to an interactive REPL TTY.
    pub interactive_mode: bool,
    /// Execution mode & telemetry for `--dry-run`, `--trace`, and `hsb debug`.
    pub debug: DebugState,
    /// Optional redirected stdout sink for concurrent user-function pipeline stages.
    pub(crate) output_override: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
    /// Optional simulated stdin stream for testing interactive prompts deterministically.
    pub input_override: Option<Arc<Mutex<Box<dyn BufRead + Send>>>>,
    /// Most recent failed command summary (for `fix last error` and `Ctrl+F`).
    pub last_failed_command: Option<String>,
    /// Most recent error detail string (for `fix last error` and `Ctrl+F`).
    pub last_error_message: Option<String>,
    /// HTTP response captured by `respond with text|json <expr>` inside a `listen` route.
    pub(crate) pending_http_response: Option<(String, String)>,
    in_trap_handler: bool,
    exit_trap_executed: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            scopes: vec![HashMap::new()],
            functions: HashMap::new(),
            wasm_plugins: HashMap::new(),
            traps: HashMap::new(),
            cwd,
            last_exit_code: 0,
            last_return_value: None,
            jobs: JobTable::new(),
            platform: current_platform(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            interactive_mode: false,
            debug: DebugState::default(),
            output_override: None,
            input_override: None,
            last_failed_command: None,
            last_error_message: None,
            pending_http_response: None,
            in_trap_handler: false,
            exit_trap_executed: false,
        }
    }

    pub fn set_execution_mode(&mut self, mode: ExecutionMode) {
        self.debug = DebugState::new(mode);
    }

    /// Clones execution context (scopes, functions, traps, cwd, cancel flag) for concurrent
    /// user-function pipeline stages and cohesive background command chains.
    pub fn clone_for_subshell(&self) -> Self {
        Self {
            scopes: self.scopes.clone(),
            functions: self.functions.clone(),
            wasm_plugins: self.wasm_plugins.clone(),
            traps: self.traps.clone(),
            cwd: self.cwd.clone(),
            last_exit_code: self.last_exit_code,
            last_return_value: self.last_return_value.clone(),
            jobs: JobTable::new(),
            platform: current_platform(),
            cancel_flag: self.cancel_flag.clone(),
            interactive_mode: false,
            debug: DebugState::new(match self.debug.mode {
                ExecutionMode::StepDebug => ExecutionMode::Normal,
                other => other,
            }),
            output_override: self.output_override.clone(),
            input_override: self.input_override.clone(),
            last_failed_command: self.last_failed_command.clone(),
            last_error_message: self.last_error_message.clone(),
            pending_http_response: None,
            in_trap_handler: self.in_trap_handler,
            exit_trap_executed: false,
        }
    }

    /// Flattens lexical scopes (inner scopes shadowing outer scopes) for debugger inspection.
    pub fn flatten_vars(&self) -> BTreeMap<String, Value> {
        let mut flat = BTreeMap::new();
        for scope in &self.scopes {
            for (k, v) in scope {
                flat.insert(k.clone(), v.clone());
            }
        }
        flat
    }

    pub fn set_interactive(&mut self, interactive: bool) -> Result<()> {
        self.interactive_mode = interactive;
        if interactive {
            self.platform
                .process_manager()
                .init_interactive_shell_tty()?;
        }
        Ok(())
    }

    /// Registers OS signal notifications (`SIGINT`, plus `SIGTERM` in non-interactive mode)
    /// onto `self.cancel_flag` so `on cancel` traps and loops respond cleanly.
    pub fn install_signal_handlers(&self) -> Result<()> {
        #[cfg(unix)]
        {
            signal_hook::flag::register(signal_hook::consts::SIGINT, self.cancel_flag.clone())?;
            if !self.interactive_mode {
                signal_hook::flag::register(
                    signal_hook::consts::SIGTERM,
                    self.cancel_flag.clone(),
                )?;
            }
        }
        Ok(())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    pub fn clear_cancel(&self) {
        self.cancel_flag.store(false, Ordering::Relaxed);
    }

    /// Evaluates and executes a `.hsb` script string.
    pub fn eval_source(&mut self, source: &str) -> Result<i32> {
        let program = match parse_script(source) {
            Ok(p) => p,
            Err(e) => {
                self.last_failed_command = Some(source.trim().to_string());
                self.last_error_message = Some(e.to_string());
                return Err(e);
            }
        };
        match self.execute_program(&program) {
            Ok(code) => {
                if code != 0 {
                    let is_fix_cmd = matches!(
                        program.statements.last(),
                        Some(Statement::CommandChain(c))
                            if matches!(
                                c.first.stages.last().map(|s| &s.kind),
                                Some(crate::grammar::ast::CommandKind::FixLastError)
                            )
                    );
                    if !is_fix_cmd {
                        self.last_failed_command = Some(source.trim().to_string());
                        if self.last_error_message.is_none() {
                            self.last_error_message =
                                Some(format!("Command exited with code {}", code));
                        }
                    }
                }
                Ok(code)
            }
            Err(e) => {
                self.last_failed_command = Some(source.trim().to_string());
                self.last_error_message = Some(e.to_string());
                Err(e)
            }
        }
    }

    /// Executes a parsed [`Program`].
    pub fn execute_program(&mut self, program: &Program) -> Result<i32> {
        match self.execute_block(&program.statements)? {
            ControlFlowSignal::Exit(code) => {
                self.last_exit_code = code;
                self.run_exit_trap()?;
                Ok(code)
            }
            ControlFlowSignal::Return(Some(v)) => {
                let code = v.as_int().unwrap_or(0) as i32;
                self.last_exit_code = code;
                Ok(code)
            }
            _ => Ok(self.last_exit_code),
        }
    }

    /// Runs registered `on exit` trap if present (idempotent).
    pub fn run_exit_trap(&mut self) -> Result<()> {
        if self.exit_trap_executed {
            return Ok(());
        }
        self.exit_trap_executed = true;
        if let Some(body) = self.traps.get(&TrapEvent::Exit).cloned() {
            let prev = self.in_trap_handler;
            self.in_trap_handler = true;
            let _ = self.execute_block(&body);
            self.in_trap_handler = prev;
        }
        Ok(())
    }

    /// Checks and dispatches `on cancel` trap if `cancel_flag` was raised.
    pub fn check_and_handle_cancel(&mut self) -> Result<bool> {
        if !self.in_trap_handler && self.cancel_flag.swap(false, Ordering::SeqCst) {
            self.last_exit_code = 130;
            if let Some(body) = self.traps.get(&TrapEvent::Cancel).cloned() {
                self.in_trap_handler = true;
                let _ = self.execute_block(&body);
                self.in_trap_handler = false;
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn execute_block(&mut self, statements: &[Statement]) -> Result<ControlFlowSignal> {
        for stmt in statements {
            if self.check_and_handle_cancel()? {
                return Ok(ControlFlowSignal::Exit(130));
            }
            let sig = self.execute_statement(stmt)?;
            if !matches!(sig, ControlFlowSignal::None) {
                return Ok(sig);
            }
        }
        Ok(ControlFlowSignal::None)
    }

    pub fn execute_statement(&mut self, stmt: &Statement) -> Result<ControlFlowSignal> {
        self.debug.step_count += 1;
        let summary = describe_statement(stmt);

        match self.debug.mode {
            ExecutionMode::Trace => {
                self.debug.record_trace(&summary);
            }
            ExecutionMode::StepDebug if !self.debug.continue_running => {
                let vars = self.flatten_vars();
                let stdin = io::stdin();
                let mut reader = stdin.lock();
                let mut stderr = io::stderr();
                match prompt_debug_step(
                    &mut reader,
                    &mut stderr,
                    self.debug.step_count,
                    &summary,
                    &vars,
                )? {
                    DebugPromptAction::Step => {}
                    DebugPromptAction::Continue => {
                        self.debug.continue_running = true;
                    }
                    DebugPromptAction::Quit => {
                        return Ok(ControlFlowSignal::Exit(0));
                    }
                }
            }
            ExecutionMode::DryRun => {
                match stmt {
                    Statement::CommandChain(chain)
                        if pipeline_is_mutating(&chain.first)
                            || chain.rest.iter().any(|(_, p)| pipeline_is_mutating(p)) =>
                    {
                        self.debug.record_dry_run(&format!("Would run: {}", summary));
                        self.last_exit_code = 0;
                        return Ok(ControlFlowSignal::None);
                    }
                    Statement::SetConfigKey { .. } | Statement::DeleteConfigKey { .. } => {
                        self.debug.record_dry_run(&format!("Would mutate config: {}", summary));
                        self.last_exit_code = 0;
                        return Ok(ControlFlowSignal::None);
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        let sig = match self.execute_statement_inner(stmt) {
            Ok(s) => s,
            Err(e) => {
                let is_fix = matches!(
                    stmt,
                    Statement::CommandChain(c)
                        if matches!(
                            c.first.stages.last().map(|s| &s.kind),
                            Some(crate::grammar::ast::CommandKind::FixLastError)
                        )
                );
                if !is_fix {
                    self.last_failed_command = Some(summary.clone());
                    self.last_error_message = Some(e.to_string());
                }
                return Err(e);
            }
        };

        if self.debug.mode == ExecutionMode::Trace {
            match stmt {
                Statement::SetVar { name, .. } | Statement::ExportEnv { name, .. } => {
                    if let Some(val) = self.get_var(name) {
                        self.debug.record_trace(&format!("var {} = {}", name, val));
                    }
                }
                Statement::CommandChain(_) => {
                    self.debug
                        .record_trace(&format!("exit_code = {}", self.last_exit_code));
                }
                _ => {}
            }
        }

        Ok(sig)
    }

    fn execute_statement_inner(&mut self, stmt: &Statement) -> Result<ControlFlowSignal> {
        match stmt {
            Statement::SetVar { name, value } => {
                let val = self.eval_expr(value)?;
                self.set_var(name.clone(), val);
                Ok(ControlFlowSignal::None)
            }

            Statement::SetIndex {
                target,
                index,
                value,
            } => {
                let idx_val = self.eval_expr(index)?;
                let new_val = self.eval_expr(value)?;
                let current = self
                    .get_var(target)
                    .ok_or_else(|| anyhow!("Undefined collection variable '{}'", target))?;
                match current {
                    Value::List(mut items) => {
                        let i = idx_val.as_int()?;
                        let pos = if i < 0 {
                            (items.len() as i64) + i
                        } else {
                            i
                        };
                        if pos < 0 || (pos as usize) >= items.len() {
                            bail!(
                                "List index {} out of bounds for '{}' (length {})",
                                i,
                                target,
                                items.len()
                            );
                        }
                        items[pos as usize] = new_val;
                        self.set_var(target.clone(), Value::List(items));
                    }
                    Value::Map(mut map) => {
                        map.insert(idx_val.to_string(), new_val);
                        self.set_var(target.clone(), Value::Map(map));
                    }
                    other => bail!("Cannot set index on non-collection value '{}'", other),
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::AppendList { target, value } => {
                let val = self.eval_expr(value)?;
                match self.get_var(target) {
                    Some(Value::List(mut items)) => {
                        items.push(val);
                        self.set_var(target.clone(), Value::List(items));
                    }
                    None => {
                        self.set_var(target.clone(), Value::List(vec![val]));
                    }
                    Some(other) => bail!("Cannot append to non-list variable '{}' ({})", target, other),
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::ExportEnv { name, value } => {
                let val = self.eval_expr(value)?;
                let s = val.to_string();
                self.set_var(name.clone(), Value::String(s.clone()));
                std::env::set_var(name, &s);
                Ok(ControlFlowSignal::None)
            }

            Statement::LoadScript { path } => {
                let script_path = self.resolve_path_expr(path)?;
                let content = fs::read_to_string(&script_path).with_context(|| {
                    format!("Failed to load script '{}'", script_path.display())
                })?;
                let program = parse_script(&content).with_context(|| {
                    format!("Syntax error in loaded script '{}'", script_path.display())
                })?;
                self.execute_block(&program.statements)
            }

            Statement::LoadModule { name } => {
                let mod_name = self.eval_arg_single(name)?;
                let entry_path = crate::pkg::resolve_module_entry(&self.cwd, &mod_name)?;
                if entry_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("wasm"))
                {
                    crate::pkg::wasm_host::validate_wasm_file(&entry_path)?;
                    self.wasm_plugins.insert(mod_name, entry_path);
                    return Ok(ControlFlowSignal::None);
                }
                let content = fs::read_to_string(&entry_path).with_context(|| {
                    format!(
                        "Failed to read module '{}' entry '{}'",
                        mod_name,
                        entry_path.display()
                    )
                })?;
                let program = parse_script(&content).with_context(|| {
                    format!(
                        "Syntax error in module '{}' ('{}')",
                        mod_name,
                        entry_path.display()
                    )
                })?;
                self.execute_block(&program.statements)
            }

            Statement::SetConfigKey { key, value } => {
                let k = self.eval_arg_single(key)?;
                let v = self.eval_expr(value)?;
                crate::builders::registry_store::set_config_key(self.platform.as_ref(), &k, v)?;
                self.last_exit_code = 0;
                Ok(ControlFlowSignal::None)
            }

            Statement::DeleteConfigKey { key } => {
                let k = self.eval_arg_single(key)?;
                let deleted =
                    crate::builders::registry_store::delete_config_key(self.platform.as_ref(), &k)?;
                self.last_exit_code = if deleted { 0 } else { 1 };
                Ok(ControlFlowSignal::None)
            }

            Statement::If {
                branches,
                else_branch,
            } => {
                for (cond, body) in branches {
                    if self.eval_condition(cond)? {
                        return self.execute_block(body);
                    }
                }
                if let Some(else_body) = else_branch {
                    return self.execute_block(else_body);
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::ForEach {
                key_var,
                item_var,
                iterable,
                progress_label,
                body,
            } => {
                let items = self.eval_iterable(iterable)?;
                let total = items.len();
                let label = match progress_label {
                    Some(e) => Some(self.eval_arg_single(e)?),
                    None => None,
                };
                let started = Instant::now();
                for (idx, (k, v)) in items.into_iter().enumerate() {
                    if self.check_and_handle_cancel()? {
                        return Ok(ControlFlowSignal::Exit(130));
                    }
                    if let Some(kv) = key_var {
                        self.set_var(
                            kv.clone(),
                            k.map(Value::String).unwrap_or(Value::Null),
                        );
                    }
                    self.set_var(item_var.clone(), v);
                    let sig = self.execute_block(body)?;
                    if let Some(ref lbl) = label {
                        crate::builders::interactive::render_progress_bar(
                            lbl,
                            idx + 1,
                            total,
                            started,
                        );
                    }
                    match sig {
                        ControlFlowSignal::None | ControlFlowSignal::Continue => continue,
                        ControlFlowSignal::Break => break,
                        other => return Ok(other),
                    }
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::While { condition, body } => {
                while self.eval_condition(condition)? {
                    if self.check_and_handle_cancel()? {
                        return Ok(ControlFlowSignal::Exit(130));
                    }
                    match self.execute_block(body)? {
                        ControlFlowSignal::None | ControlFlowSignal::Continue => continue,
                        ControlFlowSignal::Break => break,
                        other => return Ok(other),
                    }
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::Repeat { count, body } => {
                let n = self.eval_expr(count)?.as_int()?.max(0);
                for _ in 0..n {
                    if self.check_and_handle_cancel()? {
                        return Ok(ControlFlowSignal::Exit(130));
                    }
                    match self.execute_block(body)? {
                        ControlFlowSignal::None | ControlFlowSignal::Continue => continue,
                        ControlFlowSignal::Break => break,
                        other => return Ok(other),
                    }
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::TryCatch {
                try_body,
                error_var,
                catch_body,
            } => {
                let result = self.execute_block(try_body);
                match result {
                    Ok(sig) => {
                        if self.last_exit_code != 0 {
                            let err_msg =
                                format!("Command failed with exit code {}", self.last_exit_code);
                            if let Some(var_name) = error_var {
                                self.set_var(var_name.clone(), Value::String(err_msg));
                            }
                            self.last_exit_code = 0;
                            return self.execute_block(catch_body);
                        }
                        Ok(sig)
                    }
                    Err(err) => {
                        if let Some(var_name) = error_var {
                            self.set_var(var_name.clone(), Value::String(err.to_string()));
                        }
                        self.last_exit_code = 0;
                        self.execute_block(catch_body)
                    }
                }
            }

            Statement::DefineFunction { name, params, body } => {
                self.functions.insert(
                    name.clone(),
                    UserFunction {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
                Ok(ControlFlowSignal::None)
            }

            Statement::OnSignal { events, body } => {
                for ev in events {
                    self.traps.insert(*ev, body.clone());
                }
                Ok(ControlFlowSignal::None)
            }

            Statement::Return(expr) => {
                let val = match expr {
                    Some(e) => Some(self.eval_expr(e)?),
                    None => None,
                };
                Ok(ControlFlowSignal::Return(val))
            }

            Statement::Exit(expr) => {
                let code = match expr {
                    Some(e) => self.eval_expr(e)?.as_int()? as i32,
                    None => 0,
                };
                Ok(ControlFlowSignal::Exit(code))
            }

            Statement::Break => Ok(ControlFlowSignal::Break),
            Statement::Continue => Ok(ControlFlowSignal::Continue),

            Statement::AskPrompt {
                prompt,
                default,
                secret,
                target_var,
            } => {
                let p = self.eval_arg_single(prompt)?;
                let def = match default {
                    Some(d) => Some(self.eval_arg_single(d)?),
                    None => None,
                };
                let ans = crate::builders::interactive::ask_prompt(
                    &p,
                    def.as_deref(),
                    *secret,
                    self.input_override.as_ref(),
                )?;
                self.set_var(target_var.clone(), Value::String(ans));
                Ok(ControlFlowSignal::None)
            }

            Statement::ConfirmPrompt {
                prompt,
                default_yes,
                target_var,
            } => {
                let p = self.eval_arg_single(prompt)?;
                let ok = crate::builders::interactive::confirm_prompt(
                    &p,
                    *default_yes,
                    self.input_override.as_ref(),
                )?;
                self.set_var(target_var.clone(), Value::Bool(ok));
                Ok(ControlFlowSignal::None)
            }

            Statement::ChoosePrompt {
                options,
                prompt,
                target_var,
            } => {
                let opts = match self.eval_expr(options)? {
                    Value::List(items) => items,
                    other => vec![other],
                };
                let p = match prompt {
                    Some(e) => Some(self.eval_arg_single(e)?),
                    None => None,
                };
                let picked = crate::builders::interactive::choose_prompt(
                    &opts,
                    p.as_deref(),
                    self.input_override.as_ref(),
                )?;
                self.set_var(target_var.clone(), picked);
                Ok(ControlFlowSignal::None)
            }

            Statement::WithSpinner { message, pipeline } => {
                let msg = self.eval_arg_single(message)?;
                let code = crate::builders::interactive::run_with_spinner(&msg, || {
                    self.execute_pipeline(pipeline, false, None)
                })?;
                self.last_exit_code = code;
                Ok(ControlFlowSignal::None)
            }

            Statement::TestBlock { name, body } => {
                let label = self.eval_arg_single(name)?;
                let mut sub = self.clone_for_subshell();
                sub.execute_block(body).with_context(|| format!("Test '{}' failed", label))
            }

            Statement::Assert { condition, message } => {
                if !self.eval_condition(condition)? {
                    let msg = match message {
                        Some(m) => self.eval_arg_single(m)?,
                        None => format!("{:?}", condition),
                    };
                    bail!("Assertion failed: {}", msg);
                }
                self.last_exit_code = 0;
                Ok(ControlFlowSignal::None)
            }

            Statement::ListenServer { port, routes } => {
                let p = match port {
                    Some(pe) => self.eval_expr(pe)?.as_int()? as u16,
                    None => 5000,
                };
                let mut stdout: Box<dyn Write + Send> = match &self.output_override {
                    Some(arc) => Box::new(crate::engine::pipeline::SharedWriter(arc.clone())),
                    None => Box::new(io::stdout()),
                };
                let code =
                    crate::builders::web_server::run_listen_server(self, p, routes, &mut stdout)?;
                self.last_exit_code = code;
                Ok(ControlFlowSignal::None)
            }

            Statement::HttpRespond { kind, expr } => {
                let val = self.eval_expr(expr)?;
                let (ct, body) = match kind {
                    crate::grammar::ast::HttpResponseKind::Json => {
                        let json_str = match &val {
                            Value::String(s)
                                if (s.trim_start().starts_with('{')
                                    || s.trim_start().starts_with('['))
                                    && serde_json::from_str::<serde_json::Value>(s).is_ok() =>
                            {
                                s.clone()
                            }
                            _ => serde_json::to_string(&val.to_json())?,
                        };
                        ("application/json".to_string(), json_str)
                    }
                    crate::grammar::ast::HttpResponseKind::Text => {
                        ("text/plain".to_string(), val.to_string())
                    }
                };
                self.pending_http_response = Some((ct, body));
                self.last_exit_code = 0;
                Ok(ControlFlowSignal::None)
            }

            Statement::CommandChain(chain) => {
                let is_fix = matches!(
                    chain.first.stages.last().map(|s| &s.kind),
                    Some(crate::grammar::ast::CommandKind::FixLastError)
                );
                let code = self.execute_command_chain(chain)?;
                self.last_exit_code = code;
                if code != 0 && !is_fix {
                    self.last_failed_command = Some(crate::engine::debug::describe_chain(chain));
                    if self.last_error_message.is_none() {
                        self.last_error_message =
                            Some(format!("Command exited with code {}", code));
                    }
                }
                Ok(ControlFlowSignal::None)
            }
        }
    }

    // -------------------------------------------------------------------------
    // Scope & Variable Management
    // -------------------------------------------------------------------------

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub(crate) fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    pub(crate) fn set_local_var(&mut self, name: String, val: Value) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, val);
        }
    }

    pub fn set_var(&mut self, name: String, val: Value) {
        for scope in self.scopes.iter_mut().rev() {
            if scope.contains_key(&name) {
                scope.insert(name, val);
                return;
            }
        }
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, val);
        }
    }

    pub fn get_var(&self, name: &str) -> Option<Value> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        std::env::var(name).ok().map(Value::String)
    }

    pub fn variable_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for scope in &self.scopes {
            for k in scope.keys() {
                if !names.contains(k) {
                    names.push(k.clone());
                }
            }
        }
        for f in self.functions.keys() {
            if !names.contains(f) {
                names.push(f.clone());
            }
        }
        names
    }

    /// Returns sorted `(name, params)` pairs for all user-defined functions in scope.
    pub fn function_signatures(&self) -> Vec<(String, Vec<String>)> {
        let mut sigs: Vec<(String, Vec<String>)> = self
            .functions
            .iter()
            .map(|(name, func)| (name.clone(), func.params.clone()))
            .collect();
        sigs.sort_by(|a, b| a.0.cmp(&b.0));
        sigs
    }

    /// Resolves `{var}`, `{map.key}`, `{arr[0]}` references inside interpolated strings.
    pub fn lookup_interpolation(&self, expr_str: &str) -> Option<String> {
        if let Some(v) = self.get_var(expr_str) {
            return Some(v.to_string());
        }
        // Support `map.key` dot lookup
        if let Some((base, key)) = expr_str.split_once('.') {
            if let Some(Value::Map(map)) = self.get_var(base.trim()) {
                return map.get(key.trim()).map(|v| v.to_string());
            }
        }
        // Support `arr[0]` or `map[key]` bracket lookup
        if let Some((base, rest)) = expr_str.split_once('[') {
            if let Some(idx_raw) = rest.strip_suffix(']') {
                let idx_clean = idx_raw.trim().trim_matches('"').trim_matches('\'');
                if let Some(container) = self.get_var(base.trim()) {
                    let idx_val = idx_clean
                        .parse::<i64>()
                        .map(Value::Int)
                        .unwrap_or_else(|_| Value::String(idx_clean.to_string()));
                    if let Ok(v) = container.index(&idx_val) {
                        return Some(v.to_string());
                    }
                }
            }
        }
        None
    }

    // -------------------------------------------------------------------------
    // Expression, Condition & Expansion Evaluation
    // -------------------------------------------------------------------------

    pub fn eval_condition(&mut self, cond: &Condition) -> Result<bool> {
        match cond {
            Condition::Compare { left, op, right } => {
                let l = self.eval_expr(left)?;
                let r = self.eval_expr(right)?;
                Ok(l.compare(*op, &r))
            }
            Condition::PathExists { kind, path } => {
                let p = self.resolve_path_expr(path)?;
                Ok(match kind {
                    PathCheckKind::Any => p.exists(),
                    PathCheckKind::File => p.is_file(),
                    PathCheckKind::Directory => p.is_dir(),
                })
            }
            Condition::Not(inner) => Ok(!self.eval_condition(inner)?),
            Condition::And(a, b) => Ok(self.eval_condition(a)? && self.eval_condition(b)?),
            Condition::Or(a, b) => Ok(self.eval_condition(a)? || self.eval_condition(b)?),
            Condition::Truthy(expr) => Ok(self.eval_expr(expr)?.is_truthy()),
        }
    }

    pub fn eval_expr(&mut self, expr: &Expr) -> Result<Value> {
        match expr {
            Expr::InterpolatedString(t) => {
                let s = interpolate_template(t, |k| self.lookup_interpolation(k));
                let braced = expand_braces(&s);
                if braced.len() == 1 {
                    Ok(Value::String(braced.into_iter().next().unwrap()))
                } else {
                    Ok(Value::List(braced.into_iter().map(Value::String).collect()))
                }
            }
            Expr::RawString(s) => Ok(Value::String(s.clone())),
            Expr::BareWord(w) => {
                let interp = interpolate_template(w, |k| self.lookup_interpolation(k));
                let tilded = expand_tilde(&interp);
                let braced = expand_braces(&tilded);
                if braced.len() > 1 {
                    return Ok(Value::List(braced.into_iter().map(Value::String).collect()));
                }
                let single = braced.into_iter().next().unwrap_or(tilded);
                if contains_glob_meta(&single) {
                    let matches = expand_glob(&single, Some(&self.cwd))?;
                    if !matches.is_empty() {
                        return Ok(Value::List(
                            matches.into_iter().map(Value::String).collect(),
                        ));
                    }
                }
                Ok(Value::String(single))
            }
            Expr::Int(n) => Ok(Value::Int(*n)),
            Expr::Float(f) => Ok(Value::Float(*f)),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Null => Ok(Value::Null),
            Expr::Var(name) => Ok(self.get_var(name).unwrap_or_else(|| Value::String(name.clone()))),
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let v = self.eval_expr(item)?;
                    out.push(v);
                }
                Ok(Value::List(out))
            }
            Expr::Map(entries) => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let key_str = match k {
                        Expr::Var(w) => w.clone(),
                        _ => self.eval_expr(k)?.to_string(),
                    };
                    let val = self.eval_expr(v)?;
                    map.insert(key_str, val);
                }
                Ok(Value::Map(map))
            }
            Expr::Index { target, index } => {
                let container = self.eval_expr(target)?;
                let idx = self.eval_expr(index)?;
                container.index(&idx)
            }
            Expr::LengthOf(target) => {
                let v = self.eval_expr(target)?;
                Ok(Value::Int(v.length() as i64))
            }
            Expr::GlobFiles { pattern, base_dir } => {
                let pat = self.eval_arg_single(pattern)?;
                let dir = match base_dir {
                    Some(b) => self.resolve_path_expr(b)?,
                    None => self.cwd.clone(),
                };
                let matches = expand_glob(&pat, Some(&dir))?;
                Ok(Value::List(
                    matches.into_iter().map(Value::String).collect(),
                ))
            }
            Expr::CommandOutput(pipe) => self.capture_pipeline_value(pipe),
            Expr::ReadConfigKey(key) => {
                let k = self.eval_arg_single(key)?;
                Ok(crate::builders::registry_store::read_config_key(
                    self.platform.as_ref(),
                    &k,
                )?
                .unwrap_or(Value::Null))
            }
            Expr::QueryStructured { query, path } => {
                let q = self.eval_arg_single(query)?;
                let p = self.resolve_path_expr(path)?;
                crate::builders::universal_os::query_structured_file(&p, &q)
            }
            Expr::ReadSecret(key) => {
                let k = self.eval_arg_single(key)?;
                let val = crate::builders::universal_os::read_secret(&k)?;
                Ok(Value::String(val))
            }
            Expr::HashFile(path) => {
                let p = self.resolve_path_expr(path)?;
                let hex = crate::builders::universal_os::hash_file_sha256(&p)?;
                Ok(Value::String(hex))
            }
            Expr::HashText(text) => {
                let s = self.eval_arg_single(text)?;
                let hex = crate::builders::universal_os::hash_text_sha256(&s);
                Ok(Value::String(hex))
            }
            Expr::GenerateSecret(len_opt) => {
                let len = match len_opt {
                    Some(e) => self.eval_expr(e)?.as_int()?.max(1) as usize,
                    None => 32,
                };
                Ok(Value::String(crate::builders::universal_os::generate_secret(len)))
            }
            Expr::PasteClipboard => {
                let text = crate::builders::clipboard::paste_from_clipboard()?;
                Ok(Value::String(text))
            }
            Expr::FetchJson(url) => {
                let u = self.eval_arg_single(url)?;
                crate::builders::network::fetch_json(&u)
            }
            Expr::LastExitCode => Ok(Value::Int(self.last_exit_code as i64)),
            Expr::Binary { left, op, right } => {
                let l = self.eval_expr(left)?;
                let r = self.eval_expr(right)?;
                l.binary_op(*op, &r)
            }
        }
    }

    pub(crate) fn eval_iterable(&mut self, expr: &Expr) -> Result<Vec<(Option<String>, Value)>> {
        let v = self.eval_expr(expr)?;
        // Also expand recursive globs if a quoted glob pattern like `"**/*.rs"` was passed directly
        if let Value::String(ref s) = v {
            if contains_glob_meta(s) {
                let matches = expand_glob(s, Some(&self.cwd))?;
                if !matches.is_empty() {
                    return Ok(matches
                        .into_iter()
                        .map(|m| (None, Value::String(m)))
                        .collect());
                }
            }
        }
        Ok(v.into_items())
    }

    /// Evaluates a single command argument into a String (preserving variable lookup if a bare identifier matches a variable).
    pub(crate) fn eval_arg_single(&mut self, expr: &Expr) -> Result<String> {
        match expr {
            Expr::BareWord(w) => {
                if let Some(val) = self.get_var(w) {
                    return Ok(val.to_string());
                }
                let interp = interpolate_template(w, |k| self.lookup_interpolation(k));
                Ok(expand_tilde(&interp))
            }
            Expr::InterpolatedString(t) => {
                let interp = interpolate_template(t, |k| self.lookup_interpolation(k));
                Ok(expand_tilde(&interp))
            }
            Expr::RawString(s) => Ok(s.clone()),
            other => Ok(self.eval_expr(other)?.to_string()),
        }
    }

    /// Evaluates an argument expression with full brace expansion & globbing into 1..N words.
    pub(crate) fn eval_arg_words(&mut self, expr: &Expr) -> Result<Vec<String>> {
        match expr {
            Expr::RawString(s) => Ok(vec![s.clone()]),
            Expr::InterpolatedString(t) => {
                let interp = interpolate_template(t, |k| self.lookup_interpolation(k));
                Ok(expand_braces(&interp))
            }
            Expr::BareWord(w) => {
                if let Some(val) = self.get_var(w) {
                    return Ok(match val {
                        Value::List(items) => items.into_iter().map(|i| i.to_string()).collect(),
                        other => vec![other.to_string()],
                    });
                }
                let interp = interpolate_template(w, |k| self.lookup_interpolation(k));
                let tilded = expand_tilde(&interp);
                let mut words = Vec::new();
                for item in expand_braces(&tilded) {
                    if contains_glob_meta(&item) {
                        let matches = expand_glob(&item, Some(&self.cwd))?;
                        if !matches.is_empty() {
                            words.extend(matches);
                            continue;
                        }
                    }
                    words.push(item);
                }
                Ok(words)
            }
            other => match self.eval_expr(other)? {
                Value::List(items) => Ok(items.into_iter().map(|i| i.to_string()).collect()),
                v => Ok(vec![v.to_string()]),
            },
        }
    }

    pub(crate) fn eval_expr_with_expansion(&mut self, expr: &Expr) -> Result<Vec<String>> {
        match self.eval_expr(expr)? {
            Value::List(items) => Ok(items.into_iter().map(|i| i.to_string()).collect()),
            other => Ok(vec![other.to_string()]),
        }
    }

    pub(crate) fn resolve_path_expr(&mut self, expr: &Expr) -> Result<PathBuf> {
        let raw = self.eval_arg_single(expr)?;
        let expanded = expand_tilde(&raw);
        let p = Path::new(&expanded);
        if p.is_absolute() {
            Ok(p.to_path_buf())
        } else {
            Ok(self.cwd.join(p))
        }
    }
}
