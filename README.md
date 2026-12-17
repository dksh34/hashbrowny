# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming, PowerShell-style structured object pipelines, zero-lock-in shell compilation, sandboxed WebAssembly plugins, standalone binary bundling, and a built-in IDE studio & Language Server.

## Highlights (v1 + v2 + v3 Pure-English Platform)

- **100% Pure-English Terminal Dictionary**: Every everyday Linux, Windows, and macOS utility without cryptic flags or symbol soup:
  - **Files & Metadata**: `show details for "<path>"`, `compare files "<a>" and "<b>"`, `change permissions of "<p>" to "executable"`, `change owner of "<p>" to "<user>"`, `find files named "*.rs" in "src"`, `show folder size of "src"`.
  - **Text Streams**: `remove duplicate lines`, `reverse lines`, `number lines`, `convert to uppercase`, `convert to lowercase`, `split by "," taking column 2`, `join lines with "-"`.
  - **Networking & Identity**: `check connection to "<host>" count 2`, `trace route to "<host>"`, `lookup domain "<domain>"`, `show network interfaces`, `test port 443 on "<host>"`, `show current user`, `show system uptime`, `show kernel version`, `set hostname to "<name>"`.
  - **Built-in Discovery**: `how do i "compare files"` searches registered pure-English syntax with synonym expansion.
- **Pure-English Spreadsheets, Aggregations & SQLite (`sqlite3`)**:
  - `read spreadsheet "<file.csv>"`, `save as spreadsheet "<file.csv>"`, `read json lines "<file.jsonl>"`, `save as json lines "<file.jsonl>"`.
  - `group by <field>` and `calculate sum|average|minimum|maximum|count of <field> [grouped by <field>]`.
  - Zero-SQL database CRUD: `create table`, `insert row`, `get rows from database ... table ... then where ... then sort by ... then select ...`, `update rows`, `delete rows`.
- **Pure-English Git, Containers, Remote Servers & Watcher**:
  - Git: `show repository status`, `save all changes with message "<msg>"`, `upload changes`, `download latest changes`, `create branch "<name>"`, `switch to branch "<name>"`, `show commit history last 10`.
  - Containers (`docker` / `podman`): `list running containers`, `list all containers`, `start container`, `stop container`, `show logs for container`, `list container images`.
  - Remote SSH & Fleet: `on remote server "user@host" run "<cmd>"`, `on all servers in [...] run "<cmd>"`, `send "<local>" to remote server ...`, `fetch "<remote>" from remote server ...`.
  - Live Folder Watcher: `watch folder "<dir>" matching "*.rs" and whenever files change run "<cmd>"`.
- **Hardened AEAD Vault, Crypto & Single-Binary Bundler**:
  - `ChaCha20-Poly1305` authenticated `vault.db` encryption (`save secret`, `read secret`, `delete secret`), `hash file`/`hash text` SHA-256, `generate secret length 32`, and `hsb bundle app.hsb -o my_tool` to compile scripts + modules + `.wasm` plugins into one self-contained executable.
- **Zero-Lock-In Transpiler, WebAssembly Plugins, Studio CLI & LSP**:
  - `hsb compile` / `--to-bash` / `--to-ps1` / `--to-zsh`, `wasmi` plugin runtime, `hsb lsp` Language Server, `hsb --studio` (`Ctrl+P`), `hsb --dry-run`, `hsb --trace`, and `hsb debug`.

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
