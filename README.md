# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming, PowerShell-style structured object pipelines, zero-lock-in transpilation & reverse Bash/PowerShell import, sandboxed WebAssembly plugins, standalone binary bundling, interactive prompts/spinners/progress bars, native testing, and a built-in web playground & Language Server.

## Highlights (v1 + v2 + v3 + v4 Definitive Edition)

- **100% Pure-English Terminal Dictionary**: Files & metadata (`show details`, `compare files`, `change permissions`, `find files named`, `show folder size`), text streams (`remove duplicate lines`, `reverse lines`, `number lines`, `convert to uppercase/lowercase`, `split by ... taking column`, `join lines with`), networking (`check connection`, `trace route`, `lookup domain`, `show network interfaces`, `test port`), identity/power, and `how do i "<query>"` synonym discovery.
- **Reverse Shell Translator & Importer (`hsb translate` / `hsb import`)**: Deterministically converts existing Bash, Zsh, and PowerShell scripts/pipelines into pure-English `.hsb` code.
- **Interactive CLI UI Primitives**: `ask "<prompt>" saving to <var>`, `ask secret "<prompt>" saving to <var>`, `confirm "<prompt>" saving to <var>`, `choose one from <list> saving to <var>`, `with spinner "<msg>" run <cmd>`, and `for each ... with progress bar "<label>" do ... end`.
- **Native Pure-English Test Runner (`hsb test`)**: Run isolated `test "<name>" do ... end` suites with `assert <expr> equals <expr>`, `assert file "<p>" exists`, and `assert output of running "<cmd>" contains "<txt>"`.
- **Local Web Playground (`hsb playground`) & Browser `wasm32` Bindings**: Pure-Rust HTTP server serving an interactive single-page studio (`/`, `/api/run`, `/api/compile`, `/api/translate`, `/api/registry`), plus `wasm32`-ready parser/transpiler exports (`src/wasm_api.rs`).
- **Pure-English Spreadsheets, Aggregations & SQLite (`sqlite3`)**: RFC-4180 CSV/JSONL, `group by`, `calculate sum|average|minimum|maximum|count`, and zero-SQL CRUD (`create table`, `insert row`, `get rows from database`, `update rows`, `delete rows`).
- **Pure-English Git, Containers, Remote Servers & Watcher**: Git workflows, `docker`/`podman` containers, single & concurrent SSH fleet execution + SCP, and live `watch folder` automation.
- **Hardened AEAD Vault, Crypto & Single-Binary Bundler**: `ChaCha20-Poly1305` `vault.db`, SHA-256 hashing, `hsb compile`/`--to-bash`/`--to-ps1`/`--to-zsh`, `wasmi` WASM plugins, `hsb bundle`, `hsb lsp`, `hsb --studio`, `hsb --dry-run`, `hsb --trace`, and `hsb debug`.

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
