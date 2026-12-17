<div align="center">
  <img src="assets/logo.svg" width="110" alt="Hashbrowny Logo" />

  # Hashbrowny (`hsb`)

  **The cross-platform scripting language, DevOps autopilot, and interactive terminal OS written in 100% pure structured English.**

  <p>
    <img src="https://img.shields.io/badge/Rust-100%25%20Pure-F59E0B?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 100% Pure" />
    <img src="https://img.shields.io/badge/Platforms-Linux%20%7C%20Windows%20%7C%20macOS-58A6FF?style=for-the-badge" alt="Platforms Linux Windows macOS" />
    <img src="https://img.shields.io/badge/C%20Dependencies-Zero-3FB950?style=for-the-badge" alt="Zero C Dependencies" />
    <img src="https://img.shields.io/badge/Tests-56%2F56%20Passing-2EA043?style=for-the-badge" alt="56/56 Tests Passing" />
    <img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-BC8CFF?style=for-the-badge" alt="License MIT OR Apache-2.0" />
  </p>

  <p>
    <a href="#one-line-installers--native-desktop-launchers"><strong>Quick Install</strong></a> •
    <a href="#interactive-visual-suites--live-demos"><strong>Live Demos</strong></a> •
    <a href="#why-hashbrowny"><strong>Why Hashbrowny?</strong></a> •
    <a href="#3-in-1-mouse--keyboard-tui-suite--predictive-studio"><strong>3-in-1 TUI Suite</strong></a> •
    <a href="#complete-capability-matrix"><strong>Command Reference</strong></a> •
    <a href="#contributing--good-first-issues"><strong>Contributing</strong></a>
  </p>

  <br />

  ![Hashbrowny Live Demo](assets/demo-hero.svg)
</div>

---

## Why Hashbrowny?

Shell scripting shouldn't require memorizing decades of incompatible POSIX flags, `awk`/`sed` runes, PowerShell cmdlets, SQL dialect quirks, and platform-specific clipboard/service commands. **Hashbrowny (`hsb`)** gives you **one readable, strongly-structured English grammar** with real kernel streaming pipelines (`os_pipe`), typed structured object queries (`where` / `sort by` / `select`), interactive mouse+keyboard TUI apps, and **zero lock-in** (`--to-bash`, `--to-zsh`, `--to-ps1`, and reverse `hsb import`).

<div align="center">
  <img src="assets/comparison-banner.svg" alt="Hashbrowny vs Traditional Shell Comparison" />
</div>

| Capability | Traditional Bash / PowerShell / CLI | Hashbrowny (`.hsb`) |
| --- | --- | --- |
| **Process & Memory Filtering** | `ps aux --sort=-%mem \| awk '$6 > 512000 {print $11, $2}'` | `get processes where memory is greater than 500mb then sort by memory then select name, pid` |
| **Docker & Port 5000 Launch** | `docker pull nginx && docker run -d -p 5000:5000 --name web nginx` | `install "nginx" with docker and launch on port 5000` |
| **Project Discovery & Auto-Start** | `cd ~/Projects/app && PORT=5000 npm run dev -- --port 5000` | `start project` *(discovers projects, prompts if outside repo, binds port 5000)* |
| **Database Queries Without SQL** | `sqlite3 -json app.db "SELECT name FROM users WHERE age > 18;"` | `get rows from database "app.db" table "users" where age is greater than 18 then select name` |
| **Cross-OS Clipboard, Vault & Trash** | `pbcopy` / `xclip -sel clip` / `Set-Clipboard` | `copy output of running "git status" to clipboard` |
| **Reverse Shell Migration** | Manual line-by-line rewrite | `hsb import deploy.sh -o deploy.hsb` |
| **Zero Lock-In Compilation** | Vendor runtime required forever | `hsb --to-bash deploy.hsb` / `hsb --to-ps1 deploy.hsb` |
| **Instant QR Code & Weather** | External `qrencode` + `curl wttr.in \| jq` | `generate qr code for "https://github.com/dksh34/hashbrowny"` |

---

## One-Line Installers & Native Desktop Launchers

Every native installer registers `hsb`, associates `.hsb` scripts, and installs the `#_` desktop icon across Linux GNOME/KDE (`hashbrowny.desktop`), Windows Start Menu & Windows Terminal, and macOS Spotlight/`Hashbrowny.app`.

### Linux & macOS (SHA-256 Verified Web Installer)

```bash
curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh
```

### Windows PowerShell (Adds to `PATH` & Registers Start Menu Launcher)

```powershell
irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex
```

### Native OS Packages & Desktop Registration

- **Debian / Ubuntu (`.deb`) & Fedora / RHEL (`.rpm`)**: Installs `/usr/local/bin/hsb`, `/usr/share/applications/hashbrowny.desktop`, and `/usr/share/icons/hicolor/scalable/apps/hashbrowny.svg`. See [installers/linux/deb/build-deb.sh](installers/linux/deb/build-deb.sh) and [installers/linux/rpm/build-rpm.sh](installers/linux/rpm/build-rpm.sh).
- **Windows (`.msi` & `.exe`)**: WiX Toolset ([hashbrowny.wxs](installers/windows/hashbrowny.wxs)) and Inno Setup ([hashbrowny.iss](installers/windows/hashbrowny.iss)) bundles register `PATH`, `.hsb` file associations, and a Start Menu shortcut opening `hsb` in Windows Terminal.
- **macOS (`Hashbrowny.app`, `.dmg`, `.pkg`)**: Universal Apple Silicon + Intel app bundle ([build-macos-bundle.sh](installers/macos/build-macos-bundle.sh) & [build-pkg-dmg.sh](installers/macos/build-pkg-dmg.sh)) launching directly from Spotlight and `/Applications`.

### Building & Installing from Source

```bash
git clone https://github.com/dksh34/hashbrowny.git && cd hashbrowny
cargo build --release
sudo ./installers/linux/install.sh
```

---

## Interactive Visual Suites & Live Demos

### Project Autopilot & DevOps on Port 5000

Run `start project` anywhere—even outside a workspace folder—to auto-discover Rust, Node/Vite/Next, Python, Go, or Hashbrowny repos, pick interactively, and bind `PORT=5000` (`FLASK_RUN_PORT`, `UVICORN_PORT`, `APP_PORT`). Launch containers, inspect live stats, or render crisp terminal & `.svg` QR codes natively with zero C libraries.

<div align="center">
  <img src="assets/demo-autopilot.svg" alt="Project Autopilot & DevOps Port 5000 Demo" />
</div>

### 100% Pure Structured English — Zero SQL, Zero Cryptic Flags

Write spreadsheets, SQLite CRUD + object filters, deduplicated SHA-256 time-travel snapshots, and legacy command migrations cleanly in plain English:

<div align="center">
  <img src="assets/demo-english.svg" alt="Strict English Data, Snapshots & Translator Demo" />
</div>

### 3-in-1 Mouse + Keyboard TUI Suite & Predictive Studio

Switch seamlessly between all four interactive terminal apps via the unified top bar (`[F1]`–`[F4]`) with full mouse click/wheel support and clean raw-mode/mouse teardown on exit (`Ctrl+Q` / `Esc`):

<div align="center">
  <img src="assets/demo-tui.svg" alt="Hashbrowny 3-in-1 Mouse + Keyboard TUI Suite" />
</div>

| CLI Command | Pure-English Trigger | Key | Interactive Capabilities |
| --- | --- | --- | --- |
| `hsb cheatsheet` | `open cheatsheet` | `[F1]` | Google/YouTube-style instant search (`cat:` / `os:` chips, synonyms, `"Did you mean...?"`, `~/.hsb_search_history`), 10 clickable categories, right inspector with `ParamSpec`, Linux/Windows/macOS backend mapping, editable `<placeholder>` inputs, `[ Run Command ]`, `[ Send to REPL ]`, `[ Copy ]` |
| `hsb files` | `open file explorer` | `[F2]` | Dual-pane file & project commander, clickable parent breadcrumbs, `[ Projects ]` workspace switcher, live code/CSV/JSON preview, clickable `[ Start Project :5000 ]`, `[ Containerize ]`, `[ Snapshot ]`, `[ Compress ]`, `[ Safe Trash ]`, `[ Hash SHA-256 ]` toolbar, inline command prompt |
| `hsb hub` / `hsb control` | `open mission control` | `[F3]` | 4 clickable live operational tabs: **Processes & Ports** (`[ Kill Process ]`, `[ Free Port ]`), **Containers & Cluster** (`[ Start ]`, `[ Stop ]`, `[ Restart ]`, `[ Logs ]`), **Snapshots & Tasks** (`[ Restore Snapshot ]`, `[ Delete ]`, `[ Run Now ]`), **Vault, Config & Notes** |
| `hsb --studio` | `Ctrl+P` in `hsb >` | `[F4]` | VS Code-style fuzzy Command Palette + live dimmed ghost-text IntelliSense (`Tab` / `Right Arrow`), syntax highlighting, and interactive `Tab` / `Shift+Tab` placeholder tab-stops |

---

## System Architecture

<div align="center">
  <img src="assets/architecture.svg" alt="Hashbrowny System Architecture Diagram" />
</div>

---

## Complete Capability Matrix

<details>
<summary><strong>1. Core Language & Dual-Lane Object Engine (`src/grammar/`, `src/engine/`)</strong></summary>

- **Structured English Grammar**: Variables (`set x to 10`), lists, maps, `{var}` interpolation, brace expansion, recursive globs (`**/*.rs`), control flow (`if / else if / else`, `for each`, `while`, `repeat N times`, `try / on error`), functions (`define ...`), script imports (`load script`), traps (`on exit do ...`), and optional fillers (`the`, `a`, `please`).
- **Dual-Lane Streaming Pipeline (`then`)**: Streams kernel-level OS bytes via `os_pipe` (with `saving output to`, `appending output to`, `saving errors to`, `merging errors into output`) alongside typed `StreamObject::Record` object transformations (`where <field> <op> <val>`, `sort by <field>`, `select <fields>`, `group by`, `calculate sum|average|minimum|maximum|count`, `first N lines`, `last N lines`, `keep lines matching pattern`, `replace pattern`).
- **Rich Diagnostics & Job Control**: Short-circuiting (`and if that succeeds`, `or if that fails`), job control (`in background`, `jobs`, `foreground`), caret syntax/runtime errors with fuzzy `"Did you mean...?"`, and error memory (`fix last error` / `Ctrl+F`).

</details>

<details>
<summary><strong>2. Cross-OS Builders & Omni-Terminal Encyclopedia (`src/builders/`, `src/os/`)</strong></summary>

- **Native OS Parity (`OsPlatform`)**: Linux (`/proc`, `systemd`, `apt`/`dnf`/`pacman`), Windows (Win32 Job Objects, `winreg`, Service Control Manager, `winget`, PowerShell JSON interop), and macOS (`ps`/`sysctl`, `brew`, `launchctl`, `defaults`).
- **Desktop & Hardware Builders**: Notifications (`notify`), Spotlight/instant file search (`spotlight search`), app/URL opener (`open app`/`open url`), prevent sleep (`keep awake`), live hardware telemetry (`get system info`, `get cpu usage`, `get memory usage`, `get disk usage`), hardware buses (`show block/usb/pci devices`), network tables (`show routing table`, `show arp table`, `show active connections`, `show open ports`, `stop process on port`, `test port`), clipboard (`copy`/`paste`), archives (`compress`/`extract`), `PATH` manager, screenshots, safe Trash (`trash`/`empty trash`), and quick previews (`preview`).
- **Legacy CLI Auto-Bridge**: Intercepts raw legacy commands (`ipconfig`, `pbcopy`, `pbpaste`, `dir`, `open`, `clip`, `mdfind`, `defaults`, `caffeinate`, `say`, `lsblk`, `lsof`, `dmesg`, `arp`, `netstat`, `route`, `printenv`, `which`, `touch`, `realpath`, `cal`, `cls`, `ver`) across every OS and routes them through cross-OS builders with non-intrusive English hints.

</details>

<details>
<summary><strong>3. Docker, Podman, Compose & Kubernetes Autopilot (`src/builders/containers_devops.rs`, `k8s_devops.rs`)</strong></summary>

- **Containers**: `install "<image>" with docker and launch on port 5000`, `run image`, `containerize project on port 5000` (auto-generates multi-stage `Dockerfile` + `.dockerignore`), `build image`, `pull image`, `push image`, `restart container`, `remove container`, `prune unused containers and images`, `execute "<cmd>" inside container "<name>"`, `show container stats`.
- **Compose & CI/CD**: `start stack`, `stop stack`, `restart stack`, `show stack logs`, `scale service`, `generate stack file for`, and `generate github workflow for`.
- **Kubernetes & Fleet Deploy**: `list cluster pods`, `list cluster services`, `deploy manifest`, `scale deployment`, `show logs for pod`, `forward port`, `switch cluster context to`, `wait until url "..." responds`, `deploy project to server "<user@host>" on port 5000`, plus remote SSH fleet execution (`on all servers in ... run`).

</details>

<details>
<summary><strong>4. HTTP/Webhook Server, Databases & Time-Travel Snapshots (`src/builders/`)</strong></summary>

- **Pure-Rust HTTP/Webhook Server (`web_server.rs`)**: Static server (`serve folder "<dir>" on port 5000` with MIME detection & path-traversal protection) and programmable routes (`listen on port 5000 do when get "/health" do ... respond with json ... end`).
- **Pure-English Data & SQLite (`data.rs`)**: RFC-4180 CSV (`read spreadsheet`, `save as spreadsheet`), JSONL, and parameterized SQLite (`create table`, `insert row`, `get rows`, `update rows`, `delete rows`) chaining cleanly into `where`/`sort by`/`select`.
- **Content-Addressed Snapshots (`snapshots.rs`)**: Deduplicated SHA-256 blob + manifest store (`snapshot folder`, `restore snapshot`, `list snapshots`, `delete snapshot` with automatic blob GC).

</details>

<details>
<summary><strong>5. Hardened ChaCha20-Poly1305 Vault, Crypto & QR Generation (`src/builders/universal_os.rs`, `media_extras.rs`)</strong></summary>

- **Encrypted Secret Vault**: Keychain integration (`security` on macOS, `secret-tool` on Linux, Credential Manager on Windows) backed by pure-Rust `ChaCha20-Poly1305` authenticated encryption (`vault.db`).
- **Crypto & Media Utilities**: `hash file "<path>" with sha256`, `hash text "<str>" with sha256`, `generate secret length 32`, `generate uuid`, Base64/Hex/URL `encode`/`decode`, Wake-on-LAN (`wake device`), `show weather for "<city>"`, `convert media`, and pure-Rust QR code terminal + `.svg` generation (`generate qr code for`).

</details>

<details>
<summary><strong>6. WebAssembly Plugins & Package Manager (`src/pkg/`)</strong></summary>

- **Package Manager**: `hsb init`, `hsb install`, `hsb remove`, `hsb publish`, and `load module "<pkg>"` backed by `hashbrowny.toml` and `hashbrowny.lock`.
- **Sandboxed Wasm Runtime (`wasmi`)**: Run `.wasm` builder plugins identically across Linux, Windows, and macOS through a capability-scoped host ABI (`hsb_log`, `hsb_read_input`, `hsb_write_output`, `hsb_get_env`).

</details>

<details>
<summary><strong>7. Developer Tooling: Transpiler, LSP, Debugger, Test Runner & Playground (`src/compiler/`, `src/lsp/`, `src/playground/`)</strong></summary>

- **Zero-Lock-In Compiler & Importer**: `hsb --to-bash`, `hsb --to-ps1`, `hsb compile --target zsh`, `hsb translate "<shell>"`, `hsb import script.sh -o out.hsb`, and self-contained `hsb bundle app.hsb -o mytool`.
- **IDE, Debugger & Web Sandbox**: Built-in JSON-RPC Language Server (`hsb lsp`), safe `--dry-run`, `--trace`, interactive `hsb debug`, native `hsb test` (`test "..." do ... assert ... end`), live web studio (`hsb playground --port 7474`), `wasm32` browser library bindings, and `hsb doctor --fix`.

</details>

---

## Contributing & Good First Issues

We welcome PRs that keep Hashbrowny 100% pure-Rust (zero C dependencies), zero-warning across Linux/Windows/macOS, and strictly plain-English!

- **Add a New Universal Builder**: Implement logic in [src/builders/](src/builders/), add the AST variant in [src/grammar/ast.rs](src/grammar/ast.rs) + parser arm in [src/grammar/parser.rs](src/grammar/parser.rs), register metadata in [src/grammar/registry.rs](src/grammar/registry.rs) (automatically surfacing in `hsb cheatsheet`, `--studio`, and `hsb lsp`), and add lowering in [src/compiler/mod.rs](src/compiler/mod.rs).
- **Good First Issues**:
  1. Add new OS intent synonyms and `cat:` / `os:` presets to [src/tui/search_engine.rs](src/tui/search_engine.rs).
  2. Expand legacy PowerShell cmdlet mappings in [src/compiler/importer.rs](src/compiler/importer.rs) (`hsb import`).
  3. Add interactive unit-converter formulas to [src/builders/power_suite.rs](src/builders/power_suite.rs).
  4. Add new end-to-end headless TUI or pipeline tests under [tests/](tests/).

```bash
# Run all 56 integration tests & verify cross-target zero-warning builds
cargo test
cargo check --target x86_64-pc-windows-gnu
cargo check --target aarch64-apple-darwin
```

---

<div align="center">
  Built in pure Rust • Zero C dependencies • MIT / Apache-2.0 License
</div>
