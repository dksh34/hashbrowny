# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming, PowerShell-style structured object pipelines, zero-lock-in transpilation & reverse Bash/PowerShell import, sandboxed WebAssembly plugins, standalone binary bundling, interactive prompts/spinners/progress bars, native testing, Project Autopilot, an HTTP/webhook server, content-addressed snapshots, system doctor/self-healing error diagnosis, live terminal dashboards, and a built-in web playground & Language Server.

## Highlights (v1 – v5 Project Autopilot & Daily-Driver Edition)

- **Smart Project Autopilot & Auto-Port 5000**: `list projects`, `open project`, `start project` (defaults to port `5000` and auto-prompts via interactive picker when invoked outside a project), `clean project` (Safe Trash), `count code lines`, `generate gitignore for`, `generate readme for`, and `watch and test`.
- **Pure-English HTTP/REST & Webhook Server**: Static serving (`serve folder "<dir>" on port 5000`) and programmable servers (`listen on port 5000 do when get "/health" do respond with json "ok" end ... end`) on pure-Rust `std::net::TcpListener`.
- **Content-Addressed Folder Snapshots**: Deduplicated SHA-256 `snapshot folder "<dir>" as "<name>"`, `restore snapshot`, `list snapshots`, and GC-enabled `delete snapshot`.
- **Zero-Symbol Pure-English Patterns**: `extract pattern`, `keep lines matching pattern`, and `replace pattern` using readable tokens (`digits`, `number`, `word`, `email`, `ip`, `url`, `date`, `whitespace`).
- **System Doctor, `fix last error` (`Ctrl+F`) & Live Dashboards**: `hsb doctor [--fix]` / `run system doctor` / `repair system setup`, session error memory diagnosis (`fix last error`), and `monitor "<pipeline>" every <N> seconds`.
- **Complete Power-User Suite**: `benchmark`, multi-threaded `load test url`, pure-Rust `encode`/`decode` (`base64`/`hex`/`url`), `generate uuid`, `show current timestamp`, `sleep for`, unit `convert` (`b/kb/mb/gb/tb`, `ms/s/m/h/d`, `c/f/k`), `show local ip`, `show public ip`, Wake-on-LAN (`wake device`), `bookmark folder` / `jump to`, and `save note` / `list notes` / `search notes for`.
- **100% Pure-English Terminal Dictionary, Data, DevOps, Testing, Transpiler & Studio**: Coreutils, text streams, networking, CSV/JSONL/SQLite without SQL, Git/Containers/SSH fleet automation, `ChaCha20-Poly1305` `vault.db`, `wasmi` WASM plugins, `hsb translate`/`import`, `hsb test`, `hsb playground`, `hsb bundle`, `hsb lsp`, `hsb --studio`, `hsb --to-bash`/`--to-ps1`, `hsb --dry-run`, `hsb --trace`, and `hsb debug`.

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
