# Hashbrowny (`hsb`)

**Hashbrowny** (`hsb`, scripts: `.hsb`) is a cross-platform scripting language and interactive shell written in pure structured English with dual-lane OS byte/line streaming, PowerShell-style structured object pipelines, zero-lock-in transpilation & reverse Bash/PowerShell import, sandboxed WebAssembly plugins, standalone binary bundling, interactive prompts/spinners/progress bars, native testing, Project Autopilot, an HTTP/webhook server, content-addressed snapshots, system doctor/error diagnosis, live terminal dashboards, Docker/Podman/Compose & Kubernetes DevOps automation, the Omni-Terminal command encyclopedia & auto-bridge, pure-Rust QR SVG generation, and a built-in web playground & Language Server.

## Highlights (v1 – v7 3-in-1 Interactive TUI Suite & Omni-Terminal Edition)

- **3-in-1 Interactive Mouse + Keyboard TUI Suite (v7)**:
  - `hsb cheatsheet` (`open cheatsheet`): Google/YouTube-style Command Atlas with live autocomplete suggestions, `~/.hsb_search_history`, `cat:` / `os:` filter chips, intent synonyms, `"Did you mean...?"` typo recovery, 10 clickable categories, cross-OS mappings, editable placeholder fields, and clickable `[ Run Command ]` / `[ Send to REPL ]` / `[ Copy ]` actions.
  - `hsb files` (`open file explorer` / `open files`): Dual-pane Interactive File, Code & Project Commander with clickable parent breadcrumbs, `[ Projects ]` auto-discovery toggle, rich preview pane, `[ Start Project :5000 ]` / `[ Containerize ]` / `[ Snapshot ]` / `[ Compress ]` / `[ Safe Trash ]` / `[ Hash SHA-256 ]` toolbar, and inline command bar.
  - `hsb hub` / `hsb control` (`open mission control`): Four mouse-clickable tabs (`Processes & Ports`, `Containers & Cluster`, `Snapshots & Tasks`, `Vault, Config & Notes`) with instant filter and live row actions (`Kill Process`, `Free Port`, container `Start`/`Stop`/`Restart`/`Logs`, `Restore Snapshot`, config/note add & delete).
  - Unified Top Switcher Bar (`[F1] Cheatsheet | [F2] Files & Projects | [F3] Mission Control | [F4] Predictive Studio | [Esc/Ctrl+Q] Exit`) with clean `EnableMouseCapture`/`DisableMouseCapture` lifecycle.

- **Docker, Podman & Compose Autopilot**: `install "<image>" with docker and launch on port 5000`, `run image`, `containerize project on port 5000` (multi-stage `Dockerfile` + `.dockerignore` generation), `show container stats` (`where`/`select`), Compose `start stack` / `stop stack` / `scale service`, and `generate stack file for`.
- **Kubernetes, Healthchecks & Remote Deploy**: `list cluster pods`, `list cluster services`, `deploy manifest`, `scale deployment`, `show logs for pod`, `forward port`, `wait until url "..." responds`, `deploy project to server` (default port `5000`), and `generate github workflow for`.
- **Omni-Terminal Encyclopedia & Auto-Bridge**: Cross-OS hardware/network/file/system commands (`show block devices`, `show routing table`, `show arp table`, `show active connections`, `show environment variables`, `show open files`, `show file type of`, `create empty file`, `resolve full path of`, `show calendar`, `take screenshot`, `lock screen`) plus automatic interception & pure-English hints for `lsblk`, `lsof`, `dmesg`, `arp`, `netstat`, `route`, `printenv`, `which`, `touch`, `realpath`, `cal`, `cls`, `ver`, and more.
- **Pure-Rust QR Encoder, Weather & Media**: `generate qr code for "<text>" saving to "<qr.svg>"` (Unicode terminal art + vector SVG with zero C deps), `show weather for "<city>"`, and `convert media`.
- **Smart Project Autopilot, Web Server, Snapshots, Patterns & Power Suite (v5)**: `list projects`, `open project`, `start project` (auto-port `5000` & picker), `clean project`, `count code lines`, `serve folder`, `listen on port`, deduplicated SHA-256 `snapshot folder`/`restore snapshot`, plain-English `extract pattern`/`keep lines matching pattern`/`replace pattern`, `hsb doctor --fix`, `fix last error` (`Ctrl+F`), `monitor`, `benchmark`, `load test url`, Base64/Hex/URL `encode`/`decode`, UUID v4, Wake-on-LAN, bookmarks, and quick notes.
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
