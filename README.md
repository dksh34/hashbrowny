# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming and PowerShell-style structured object pipelines.

## Highlights (Phase 1 + Phase 2 + Phase 3 + Phase 4)

- **Pure Structured English**: `please set x to 10`, `find text "error" in "app.log" then sort lines saving output to "out.txt"`.
- **VS Code-Style Predictive Studio CLI (Phase 4)**:
  - `hsb --studio` (or `--ui`) launches the pure-Rust `ratatui` Studio IDE with `Ctrl+P` Fuzzy Command Palette, `<placeholder>` `Tab`/`Shift+Tab` tab-stops, dimmed inline Ghost-Text IntelliSense (`Right`/`Tab`), context-aware completions (`FilePath`, `ConfigKey`, `ModuleName`, variables), real-time syntax highlighting, live cross-OS footer hints, and clean TTY handoff for interactive tools (`nvim`, `htop`).
  - Pressing `Ctrl+P` inside the standard `hsb >` REPL toggles seamlessly into Studio mode mid-session without losing shell state.
- **Dual-Lane Streaming & Object Pipelines**:
  - Real OS-level `os_pipe` byte/line streams (`read file`, `find text`, `sort lines`, `first/last N lines`, external binaries).
  - Cross-OS structured object queries: `get processes where memory is greater than 500mb then select name, pid`, `show open ports then sort by port`, `spotlight search "config" in "src"`, `where`, `select`, `sort by`, `as json`, `as table`, `from json`.
- **Full Cross-Platform OS Backends**:
  - **Linux**: POSIX job control & `tcsetpgrp`, `/proc` process & socket inspection, `systemd`, `apt`/`dnf`/`pacman`/`zypper`/`apk`, `.deb`/`.rpm`/`.desktop` packaging.
  - **Windows**: Win32 Job Objects, `SetConsoleCtrlHandler` / `GenerateConsoleCtrlEvent`, `winreg` Registry, SCM, `winget`, PowerShell JSON interop, WiX `.msi` & Inno Setup packaging.
  - **macOS**: POSIX job control + `ps` RSS process enumeration, Homebrew (`brew`), `launchd` (`launchctl`), `defaults` plist settings, and native `Hashbrowny.app` / `.pkg` / `.dmg` packaging (`installers/macos/`).
- **Cross-OS Universal Builders & Legacy Shims**:
  - Virtualized Registry & Config Store (`set config key`, `read config key`, `delete config key`).
  - Universal Scheduler (`schedule`, `list scheduled tasks`, `unschedule`) backed by `schtasks`, `systemd` user timers / `cron`, and `launchd`.
  - Desktop & macOS-Inspired Builders: `notify "<title>" with "<msg>"`, `spotlight search "<query>" [in "<dir>"]`, `open app "<name>"`, `open url "<url>"`, `keep awake for <N> <unit>` / `keep awake while running "<cmd>"`.
  - Universal Clipboard (`copy ... to clipboard`, `paste from clipboard`), Network/Port Manager (`show open ports`, `stop process on port <N>`, `fetch json from "<url>"`, `download "<url>" to "<path>"`), Archive Builder (`compress`, `extract` for `.zip` and `.tar.gz`), and PowerShell JSON interop (`run powershell "<cmd>"`).
  - Automatic Legacy Shims (`ipconfig`, `pbcopy`, `pbpaste`, `clip`, `dir`, `open`, `mdfind`, `defaults`, `caffeinate`, `say`) when missing on the host OS.
- **Built-in Package Manager**: `hsb init`, `hsb install <git-url-or-pkg>`, `hsb remove <pkg>`, `hsb publish`, plus in-script `install module`, `remove module`, and `load module "<pkg>"`.
- **Grammar Introspection Registry**: `hsb --dump-registry` exposes typed command metadata and next-token predictions.

## Building & Running

```bash
# Launch standard interactive `hsb >` shell (press Ctrl+P anytime for Studio Palette)
cargo run

# Launch VS Code-style Predictive Studio CLI directly
cargo run -- --studio

# Run a `.hsb` script
cargo run -- examples/showcase.hsb

# Execute an inline structured English command
cargo run -- -c 'set x to 10; show "x is {x}"'

# Inspect the Grammar Introspection Registry
cargo run -- --dump-registry

# Install system-wide on Linux (/usr/local/bin/hsb + desktop launcher + SVG icon)
./installers/linux/install.sh

# Install system-wide on macOS (/Applications/Hashbrowny.app + /usr/local/bin/hsb)
./installers/macos/install.sh
```
