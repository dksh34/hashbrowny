# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming and PowerShell-style structured object pipelines.

## Highlights (Phase 1 + Phase 2)

- **Pure Structured English**: `please set x to 10`, `find text "error" in "app.log" then sort lines saving output to "out.txt"`.
- **Dual-Lane Streaming & Object Pipelines**:
  - Real OS-level `os_pipe` byte/line streams (`read file`, `find text`, `sort lines`, `first/last N lines`, external binaries).
  - Cross-OS structured object queries: `get processes where memory is greater than 500mb then select name, pid`, `show open ports then sort by port`, `where`, `select`, `sort by`, `as json`, `as table`, `from json`.
- **Cross-OS Universal Builders & Legacy Shims**:
  - Virtualized Registry & Config Store (`set config key`, `read config key`, `delete config key`) backed by `winreg` on Windows and atomic `~/.config/hsb/registry.db` on Linux/macOS.
  - Universal Scheduler (`schedule`, `list scheduled tasks`, `unschedule`) backed by `schtasks`, `systemd` user timers / `cron`, and `launchd`.
  - Universal Clipboard (`copy ... to clipboard`, `paste from clipboard`), Network/Port Manager (`show open ports`, `stop process on port <N>`, `fetch json from "<url>"`, `download "<url>" to "<path>"`), Archive Builder (`compress`, `extract` for `.zip` and `.tar.gz`), and PowerShell JSON interop (`run powershell "<cmd>"`).
  - Automatic Legacy Shims (`ipconfig`, `pbcopy`, `pbpaste`, `clip`, `dir`, `open`) when missing on the host OS.
- **Built-in Package Manager**: `hsb init`, `hsb install <git-url-or-pkg>`, `hsb remove <pkg>`, `hsb publish`, plus in-script `install module`, `remove module`, and `load module "<pkg>"`.
- **Grammar Introspection Registry**: `hsb --dump-registry` exposes typed command metadata and next-token predictions.

## Building & Running

```bash
# Launch interactive `hsb >` shell
cargo run

# Run a `.hsb` script
cargo run -- examples/showcase.hsb

# Execute an inline structured English command
cargo run -- -c 'set x to 10; show "x is {x}"'

# Inspect the Grammar Introspection Registry
cargo run -- --dump-registry

# Install system-wide on Linux (/usr/local/bin/hsb + desktop launcher + SVG icon)
./installers/linux/install.sh
```
