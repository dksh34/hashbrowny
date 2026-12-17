//! `hsb` CLI Entrypoint (`src/main.rs`)

use anyhow::{Context, Result};
use clap::{Parser as ClapParser, Subcommand};
use hashbrowny::compiler::bundler::{
    bundle_script, read_embedded_bundle_from_current_exe, EmbeddedBundle,
};
use hashbrowny::compiler::importer::{import_script, translate_command};
use hashbrowny::compiler::{compile_program, compile_source, TargetShell};
use hashbrowny::engine::debug::ExecutionMode;
use hashbrowny::engine::testing::{format_test_summary, run_test_suite};
use hashbrowny::engine::value::Value;
use hashbrowny::engine::Engine;
use hashbrowny::grammar::parse_script;
use hashbrowny::grammar::registry::global_registry;
use hashbrowny::lsp::run_lsp_stdio;
use hashbrowny::pkg::{init_project, install_package, publish_package, remove_package};
use hashbrowny::playground::run_playground;
use hashbrowny::repl::run_repl;
use hashbrowny::tui::run_studio;
use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(ClapParser, Debug)]
#[command(
    name = "hsb",
    version,
    args_conflicts_with_subcommands = true,
    about = "Hashbrowny (hsb): Pure Structured English Scripting Language & Interactive Shell"
)]
struct Cli {
    #[command(subcommand)]
    subcommand: Option<PkgCommand>,

    /// Execute an inline Hashbrowny English command string
    #[arg(short = 'c', long = "command")]
    command: Option<String>,

    /// Force interactive `hsb >` REPL mode
    #[arg(short = 'i', long = "interactive")]
    interactive: bool,

    /// Launch VS Code-style Predictive Studio CLI (`Ctrl+P` Command Palette & Ghost-Text IntelliSense)
    #[arg(long = "studio", visible_alias = "ui")]
    studio: bool,

    /// Validate `.hsb` syntax without executing
    #[arg(long = "check")]
    check: bool,

    /// Simulate execution safely without performing filesystem/OS/process/registry mutations
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Print timestamped step execution, variable mutations, and exit codes
    #[arg(long = "trace")]
    trace: bool,

    /// Transpile the script to POSIX Bash and print to stdout
    #[arg(long = "to-bash")]
    to_bash: bool,

    /// Transpile the script to PowerShell (.ps1) and print to stdout
    #[arg(long = "to-ps1")]
    to_ps1: bool,

    /// Transpile the script to Zsh and print to stdout
    #[arg(long = "to-zsh")]
    to_zsh: bool,

    /// Print the parsed structured English AST and exit
    #[arg(long = "dump-ast")]
    dump_ast: bool,

    /// Print the grammar introspection registry as JSON and exit
    #[arg(long = "dump-registry")]
    dump_registry: bool,

    /// Path to a `.hsb` script file to execute
    script: Option<PathBuf>,

    /// Positional arguments passed to the `.hsb` script (`ARGS`)
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    script_args: Vec<String>,
}

#[derive(Subcommand, Debug)]
enum PkgCommand {
    /// Initialize a new Hashbrowny module (`hashbrowny.toml` + `hashbrowny.lock`)
    Init {
        /// Optional module name
        name: Option<String>,
    },
    /// Install a Hashbrowny module from a local path, tarball, Git URL, or manifest dependencies
    Install {
        /// Package name, local directory, tarball, or Git URL
        package: Option<String>,
    },
    /// Remove an installed Hashbrowny module
    Remove {
        /// Package name to remove
        package: String,
    },
    /// Package and publish the current Hashbrowny module to the local registry
    Publish,
    /// Transpile a `.hsb` script into Bash, Zsh, or PowerShell
    Compile {
        /// Path to the `.hsb` source script
        script: PathBuf,
        /// Target shell: bash, zsh, or pwsh
        #[arg(long, default_value = "bash")]
        target: String,
        /// Optional output file path (prints to stdout when omitted)
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
    },
    /// Bundle a `.hsb` script and its modules/plugins into a standalone executable binary
    Bundle {
        /// Path to the `.hsb` script to bundle
        script: PathBuf,
        /// Output path for the standalone executable
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    /// Reverse-translate a single Bash, Zsh, or PowerShell command into pure English
    Translate {
        /// Shell command string to translate
        command: String,
    },
    /// Import an existing `.sh`, `.zsh`, or `.ps1` script into pure-English Hashbrowny (`.hsb`)
    Import {
        /// Path to the `.sh` or `.ps1` script to import
        script: PathBuf,
        /// Optional output `.hsb` path (prints to stdout when omitted)
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
    },
    /// Discover and run native `test "..." do ... end` Hashbrowny test files
    Test {
        /// File or directory to test (defaults to current working directory)
        path: Option<PathBuf>,
    },
    /// Launch the built-in local web Playground IDE (`http://127.0.0.1:7474`)
    Playground {
        /// Port to bind the local HTTP Playground server
        #[arg(long, default_value_t = 7474)]
        port: u16,
    },
    /// Audit system setup health (`PATH`, desktop launcher, config store, vault, tools)
    Doctor {
        /// Automatically repair missing Hashbrowny directories and config files
        #[arg(long)]
        fix: bool,
    },
    /// Run the built-in JSON-RPC Language Server over stdio (VS Code / Neovim / Cursor)
    Lsp,
    /// Step-through interactive debugger (`step`, `next`, `print <var>`, `vars`, `continue`)
    Debug {
        /// Path to the `.hsb` script to debug
        script: PathBuf,
    },
    /// Open the interactive Google/YouTube-style Command Atlas (`F1`–`F4` TUI suite)
    Cheatsheet,
    /// Open the interactive File, Code & Project Commander (`F1`–`F4` TUI suite)
    Files,
    /// Open the interactive System, Container, Network & Task Mission Control (`F1`–`F4` TUI suite)
    #[command(visible_alias = "control")]
    Hub,
}

fn main() -> ExitCode {
    match try_main() {
        Ok(code) => ExitCode::from((code & 0xff) as u8),
        Err(err) => {
            eprintln!("hsb: {:#}", err);
            ExitCode::from(1)
        }
    }
}

fn try_main() -> Result<i32> {
    if let Some(bundle) = read_embedded_bundle_from_current_exe()? {
        return run_embedded_bundle(bundle);
    }

    let cli = Cli::parse();

    if cli.dump_registry {
        println!("{}", serde_json::to_string_pretty(global_registry())?);
        return Ok(0);
    }

    if let Some(sub) = cli.subcommand {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        match sub {
            PkgCommand::Init { name } => {
                let manifest = init_project(&cwd, name.as_deref())?;
                println!("Initialized Hashbrowny package at {}", manifest.display());
            }
            PkgCommand::Install { package } => {
                let installed = install_package(&cwd, package.as_deref())?;
                if installed.is_empty() {
                    println!("No dependencies to install.");
                } else {
                    for pkg in installed {
                        println!("Installed Hashbrowny module '{}'", pkg);
                    }
                }
            }
            PkgCommand::Remove { package } => {
                remove_package(&cwd, &package)?;
                println!("Removed Hashbrowny module '{}'", package);
            }
            PkgCommand::Publish => {
                let archive = publish_package(&cwd)?;
                println!("Published Hashbrowny module archive to {}", archive.display());
            }
            PkgCommand::Compile {
                script,
                target,
                output,
            } => {
                let raw = fs::read_to_string(&script)
                    .with_context(|| format!("Failed to read '{}'", script.display()))?;
                let shell = TargetShell::parse(&target)?;
                let compiled = compile_source(&raw, shell)?;
                if let Some(out_path) = output {
                    fs::write(&out_path, &compiled)?;
                    println!("Compiled '{}' -> '{}'", script.display(), out_path.display());
                } else {
                    print!("{}", compiled);
                }
            }
            PkgCommand::Bundle { script, output } => {
                let bundled = bundle_script(&script, &output)?;
                println!("Bundled standalone executable at {}", bundled.display());
            }
            PkgCommand::Translate { command } => {
                println!("{}", translate_command(&command));
            }
            PkgCommand::Import { script, output } => {
                let raw = fs::read_to_string(&script)
                    .with_context(|| format!("Failed to read '{}'", script.display()))?;
                let is_pwsh = script
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ps1"));
                let imported = import_script(&raw, is_pwsh);
                if let Some(out_path) = output {
                    fs::write(&out_path, &imported)?;
                    println!("Imported '{}' -> '{}'", script.display(), out_path.display());
                } else {
                    print!("{}", imported);
                }
            }
            PkgCommand::Test { path } => {
                let target = path.unwrap_or(cwd);
                let summary = run_test_suite(&target)?;
                print!("{}", format_test_summary(&summary));
                return Ok(if summary.failed == 0 { 0 } else { 1 });
            }
            PkgCommand::Playground { port } => {
                run_playground(port)?;
            }
            PkgCommand::Doctor { fix } => {
                let records = hashbrowny::builders::doctor::run_doctor(fix)?;
                print!(
                    "{}",
                    hashbrowny::engine::value::format_records_table(&records)
                );
            }
            PkgCommand::Lsp => {
                run_lsp_stdio()?;
            }
            PkgCommand::Debug { script } => {
                let raw = fs::read_to_string(&script)
                    .with_context(|| format!("Failed to read '{}'", script.display()))?;
                let program = parse_script(&raw)
                    .with_context(|| format!("Syntax error in '{}'", script.display()))?;
                let mut engine = Engine::new();
                engine.set_var(
                    "ARG0".to_string(),
                    Value::String(script.to_string_lossy().into_owned()),
                );
                engine.set_execution_mode(ExecutionMode::StepDebug);
                engine.install_signal_handlers()?;
                let code = engine.execute_program(&program)?;
                engine.run_exit_trap()?;
                return Ok(code);
            }
            PkgCommand::Cheatsheet => {
                let mut engine = Engine::new();
                engine.install_signal_handlers()?;
                let code = hashbrowny::tui::run_cheatsheet(&mut engine)?;
                return Ok(code);
            }
            PkgCommand::Files => {
                let mut engine = Engine::new();
                engine.install_signal_handlers()?;
                let code = hashbrowny::tui::run_files(&mut engine)?;
                return Ok(code);
            }
            PkgCommand::Hub => {
                let mut engine = Engine::new();
                engine.install_signal_handlers()?;
                let code = hashbrowny::tui::run_hub(&mut engine)?;
                return Ok(code);
            }
        }
        return Ok(0);
    }

    let mut engine = Engine::new();
    if cli.dry_run {
        engine.set_execution_mode(ExecutionMode::DryRun);
    } else if cli.trace {
        engine.set_execution_mode(ExecutionMode::Trace);
    }

    // Populate script arguments (`ARGS` list + `ARG0`, `ARG1`, ...)
    let mut arg_values = Vec::new();
    if let Some(ref script_path) = cli.script {
        let s = script_path.to_string_lossy().into_owned();
        engine.set_var("ARG0".to_string(), Value::String(s));
    }
    for (idx, a) in cli.script_args.iter().enumerate() {
        engine.set_var(format!("ARG{}", idx + 1), Value::String(a.clone()));
        arg_values.push(Value::String(a.clone()));
    }
    engine.set_var("ARGS".to_string(), Value::List(arg_values));

    // Mode 1: `-c "..."` inline command string
    if let Some(cmd_src) = cli.command.as_deref() {
        let program = parse_script(cmd_src)?;
        if cli.dump_ast {
            println!("{:#?}", program);
            return Ok(0);
        }
        if maybe_emit_transpiled(&cli, &program)? {
            return Ok(0);
        }
        if cli.check {
            return Ok(0);
        }
        engine.install_signal_handlers()?;
        let code = engine.execute_program(&program)?;
        engine.run_exit_trap()?;
        return Ok(code);
    }

    // Mode 2: `hsb script.hsb`
    if let Some(script_path) = cli.script.as_ref() {
        let raw = fs::read_to_string(script_path)
            .with_context(|| format!("Failed to read script '{}'", script_path.display()))?;
        let program = parse_script(&raw)
            .with_context(|| format!("Syntax error in '{}'", script_path.display()))?;

        if cli.dump_ast {
            println!("{:#?}", program);
            return Ok(0);
        }
        if maybe_emit_transpiled(&cli, &program)? {
            return Ok(0);
        }
        if cli.check {
            println!("OK: '{}' syntax is valid.", script_path.display());
            return Ok(0);
        }

        engine.install_signal_handlers()?;
        let code = engine.execute_program(&program)?;
        engine.run_exit_trap()?;
        return Ok(code);
    }

    // Mode 3: No arguments — launch Studio if `--studio`/`--ui`, standard REPL on TTY (or `-i`),
    // otherwise execute piped stdin script!
    if cli.studio {
        engine.set_interactive(true)?;
        engine.install_signal_handlers()?;
        return run_studio(&mut engine, false);
    }

    if cli.interactive || io::stdin().is_terminal() {
        return run_repl(&mut engine);
    }

    let mut piped_src = String::new();
    io::stdin().read_to_string(&mut piped_src)?;
    let program = parse_script(&piped_src)?;
    if cli.dump_ast {
        println!("{:#?}", program);
        return Ok(0);
    }
    if maybe_emit_transpiled(&cli, &program)? {
        return Ok(0);
    }
    if cli.check {
        return Ok(0);
    }
    engine.install_signal_handlers()?;
    let code = engine.execute_program(&program)?;
    engine.run_exit_trap()?;
    Ok(code)
}

fn maybe_emit_transpiled(
    cli: &Cli,
    program: &hashbrowny::grammar::ast::Program,
) -> Result<bool> {
    if cli.to_bash || cli.to_ps1 || cli.to_zsh {
        let target = if cli.to_ps1 {
            TargetShell::Pwsh
        } else if cli.to_zsh {
            TargetShell::Zsh
        } else {
            TargetShell::Bash
        };
        print!("{}", compile_program(program, target)?);
        return Ok(true);
    }
    Ok(false)
}

fn run_embedded_bundle(bundle: EmbeddedBundle) -> Result<i32> {
    let mut engine = Engine::new();
    let argv: Vec<String> = std::env::args().collect();
    if let Some(exe_name) = argv.first() {
        engine.set_var("ARG0".to_string(), Value::String(exe_name.clone()));
    }
    let mut arg_values = Vec::new();
    for (idx, a) in argv.iter().skip(1).enumerate() {
        engine.set_var(format!("ARG{}", idx + 1), Value::String(a.clone()));
        arg_values.push(Value::String(a.clone()));
    }
    engine.set_var("ARGS".to_string(), Value::List(arg_values));

    // Materialize embedded modules into an isolated temp directory if any are present
    let _temp_pkgs_guard = if !bundle.modules.is_empty() {
        let dir = std::env::temp_dir().join(format!("hsb-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (mod_name, m) in &bundle.modules {
            let mod_dir = dir.join(mod_name);
            fs::create_dir_all(&mod_dir)?;
            let manifest = format!(
                "[package]\nname = \"{}\"\nversion = \"1.0.0\"\nentry = \"{}\"\n",
                mod_name, m.entry_file
            );
            fs::write(mod_dir.join("hashbrowny.toml"), manifest)?;
            fs::write(mod_dir.join(&m.entry_file), &m.bytes)?;
        }
        std::env::set_var("HSB_PACKAGES_DIR", &dir);
        Some(dir)
    } else {
        None
    };

    let program = parse_script(&bundle.entry_source)
        .with_context(|| format!("Syntax error in bundled '{}'", bundle.entry_name))?;
    engine.install_signal_handlers()?;
    let code = engine.execute_program(&program)?;
    engine.run_exit_trap()?;

    if let Some(dir) = _temp_pkgs_guard {
        std::env::remove_var("HSB_PACKAGES_DIR");
        let _ = fs::remove_dir_all(dir);
    }
    Ok(code)
}
