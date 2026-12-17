# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming, PowerShell-style structured object pipelines, zero-lock-in shell compilation, sandboxed WebAssembly plugins, and a built-in IDE studio & Language Server.

## Highlights (v1 Phases 1–4 + v2)

- **Pure Structured English**: `please set x to 10`, `find text "error" in "app.log" then sort lines saving output to "out.txt"`.
- **v2 Universal Cross-OS Feature Matrix (Linux, Windows, macOS)**:
  - **Structured Data**: `query json|yaml|toml "<path>" in "<file>"`, `set json "<path>" in "<file>" to <val>`.
  - **Unified Telemetry**: `get system info`, `get cpu usage`, `get memory usage`, `get disk usage` / `get drives` (all emitting `StreamRecord` pipelines).
  - **Filesystem Links & Permissions**: `link "<src>" to "<dest>"`, `make "<file>" executable`.
  - **Persistent `PATH` Manager**: `add "<dir>" to user path`, `remove "<dir>" from user path`, `list path entries`.
  - **Structured Event & Audit Log**: `log event "<msg>" with level "error"`, `get event logs where level is "error"`.
  - **Cross-OS Secret Vault / Keychain**: `save secret "<key>" as "<val>"`, `read secret "<key>"`, `delete secret "<key>"`.
  - **Universal Safe Trash & Terminal QuickLook**: `trash "<path>"`, `empty trash`, `preview "<file>"`.
- **Zero-Lock-In Shell Transpiler (`hsb compile` / `--to-bash` / `--to-ps1`)**:
  - Deterministically compiles `.hsb` ASTs to standalone POSIX Bash, Zsh, or PowerShell scripts.
- **Sandboxed WebAssembly Plugin Runtime (`wasmi`)**:
  - Fuel-metered WASM plugin host ABI (`hsb_log`, `hsb_read_input`, `hsb_write_output`, `hsb_get_env`) supporting `.wasm` packages via `hsb install`, `hsb publish`, `load module`, and `run wasm`.
- **Built-in JSON-RPC Language Server (`hsb lsp`)**:
  - Live syntax diagnostics (caret spans + `"Did you mean...?"` suggestions), hover docs, document symbols, and autocomplete for VS Code, Cursor, and Neovim.
- **Dry-Run, Execution Tracing & Step Debugger**:
  - `hsb --dry-run <script.hsb>`, `hsb --trace <script.hsb>`, and interactive `hsb debug <script.hsb>` (`step`, `next`, `print <var>`, `vars`, `continue`).
- **VS Code-Style Predictive Studio CLI (`hsb --studio` / `Ctrl+P`)**:
  - Pure-Rust `ratatui` Studio IDE with fuzzy Command Palette, `<placeholder>` tab-stops, dimmed inline Ghost-Text IntelliSense, syntax highlighting, and clean TTY handoff for interactive tools (`nvim`, `htop`).
- **Dual-Lane Streaming & Cross-OS Backends**:
  - OS pipes (`os_pipe`) with concurrent user-function stages & cohesive background chains (`... in background`), structured object stages (`where`, `select`, `sort by`, `as json`, `as table`), Win32 Job Objects/`winreg`/`winget`, macOS `brew`/`launchctl`/`defaults`, Linux `/proc`/`systemd`/`apt`, and legacy shims.

## Quick Web Installers

```bash
# Linux & macOS (one-line installer with SHA256 verification)
curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh
```

```powershell
# Windows (one-line PowerShell installer with SHA256 verification & Start Menu launcher)
irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex
```

## Building & Running

```bash
# Launch interactive `hsb >` shell (press Ctrl+P anytime for Studio Palette)
cargo run

# Launch Predictive Studio CLI, transpiler, debugger, or Language Server
cargo run -- --studio
cargo run -- --to-bash examples/showcase.hsb
cargo run -- --to-ps1 examples/showcase.hsb
cargo run -- --dry-run examples/showcase.hsb
cargo run -- debug examples/showcase.hsb
cargo run -- lsp
```
