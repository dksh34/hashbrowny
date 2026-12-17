<div align="center">
  <img src="assets/logo.svg" width="76" alt="Hashbrowny">

  # Hashbrowny

  A cross-platform shell and scripting language (`hsb`) written in structured English — with typed object pipelines, a mouse-and-keyboard TUI suite, and Bash/PowerShell compilation.

  <p>
    <img src="https://img.shields.io/badge/tests-56%20passed-2EA043?style=flat-square" alt="Tests: 56 passed">
    <img src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-58A6FF?style=flat-square" alt="Platforms: Linux, Windows, macOS">
    <img src="https://img.shields.io/badge/rust-pure%20rust%20%28zero%20C%20deps%29-F59E0B?style=flat-square" alt="Pure Rust">
    <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-6E7681?style=flat-square" alt="License: MIT OR Apache-2.0">
  </p>

  <p>
    <a href="#install">Install</a> ·
    <a href="#at-a-glance">At a glance</a> ·
    <a href="#interactive-tui-suite">TUI suite</a> ·
    <a href="#project-autopilot-devops--playground">Autopilot &amp; playground</a> ·
    <a href="#zero-lock-in-transpile-import--bundle">Transpiler</a> ·
    <a href="#builtin-commands--subsystems">Reference</a>
  </p>

  ![Hashbrowny terminal session](assets/demo-hero.webp)

  <sub>Recorded from a live <code>hsb</code> PTY session · <a href="assets/videos/demo-hero.mp4">MP4</a> · <a href="assets/videos/demo-hero.webm">WebM</a></sub>
</div>

---

## Install

### Linux & macOS

```bash
curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh
```

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex
```

### Build from source & register desktop launcher

```bash
git clone https://github.com/dksh34/hashbrowny.git && cd hashbrowny
cargo build --release
sudo ./installers/linux/install.sh
```

Native packaging configs live under [installers/linux/](installers/linux/) (`.deb`, `.rpm`, `.desktop`, `hashbrowny.svg`), [installers/macos/](installers/macos/) (`Hashbrowny.app`, `.dmg`, `.pkg`), and [installers/windows/](installers/windows/) (`.msi`, `.exe`). Every installer registers `hsb`, associates `.hsb` scripts, and installs the `#_` launcher icon.

---

## At a glance

Hashbrowny runs kernel-level `os_pipe` byte streams (`then`) alongside typed `StreamObject::Record` object queries (`where`, `sort by`, `select`, `group by`, `calculate`) natively across Linux, Windows, and macOS:

```hsb
# Query running processes by memory
get processes where memory is greater than 500mb then sort by memory then select pid, name

# Query SQLite rows without raw SQL and export CSV
get rows from database "app.db" table "users" where age is greater than 18
  then sort by name
  then save as spreadsheet "adults.csv"

# Snapshot a directory before changes, deploy nginx on port 5000
snapshot folder "src" as "pre-deploy"
install "nginx" with docker and launch on port 5000
```

| Task | `sh` / `pwsh` / `sqlite3` | `hsb` |
| --- | --- | --- |
| Top memory processes | `ps aux --sort=-%mem \| awk '$6>512000 {print $2,$11}' \| head -n5` | `get processes where memory is greater than 500mb then sort by memory then first 5 lines then select pid, name` |
| Pull & run Docker | `docker pull nginx && docker run -d -p 5000:5000 nginx` | `install "nginx" with docker and launch on port 5000` |
| Discover & launch app | `cd ~/Projects/api && PORT=5000 npm run dev -- --port 5000` | `start project` *(scans workspace, prompts if outside repo, binds `:5000`)* |
| SQLite without SQL | `sqlite3 -json app.db "SELECT name FROM users WHERE age > 18;"` | `get rows from database "app.db" table "users" where age is greater than 18 then select name` |
| Cross-OS clipboard | `pbcopy` / `xclip -sel clip` / `Set-Clipboard` | `copy output of running "git status" to clipboard` |
| Migrate existing scripts | Manual rewrite | `hsb import deploy.sh -o deploy.hsb` |
| Leave `hsb` anytime | Vendor runtime lock-in | `hsb --to-bash deploy.hsb` / `hsb --to-ps1 deploy.hsb` |
| Terminal QR code | External `qrencode` | `generate qr code for "https://github.com/dksh34/hashbrowny"` |

---

## Interactive TUI suite

<div align="center">

![Hashbrowny interactive TUI suite](assets/demo-tui.webp)

<sub>Live PTY session switching between <code>hsb cheatsheet</code>, <code>hsb files</code>, <code>hsb hub</code>, and <code>hsb --studio</code> · <a href="assets/videos/demo-tui.mp4">MP4</a> · <a href="assets/videos/demo-tui.webm">WebM</a></sub>

</div>

All four interactive TUIs support mouse click/scroll + keyboard navigation under one unified top bar (`F1`–`F4`), with `EnableMouseCapture` / `DisableMouseCapture` cleanup on exit:

<div align="center">
  <img src="assets/screenshots/cheatsheet.png" width="49%" alt="hsb cheatsheet — Command Atlas with live search and parameter runner">
  <img src="assets/screenshots/files.png" width="49%" alt="hsb files — Dual-pane file browser, live preview, and project toolbar">
  <br>
  <img src="assets/screenshots/hub.png" width="49%" alt="hsb hub — Mission Control for processes, ports, containers, snapshots, and vault">
  <img src="assets/screenshots/studio.png" width="49%" alt="hsb --studio — Predictive Studio REPL with Ctrl+P Command Palette">
</div>

| Command | English trigger | Key | Role |
| --- | --- | --- | --- |
| `hsb cheatsheet` | `open cheatsheet` | `F1` | Searchable command atlas (`cat:` / `os:` chips, synonyms, `~/.hsb_search_history`, `"Did you mean...?"`), editable parameter fields, `[ Run Command ]`, `[ Send to REPL ]`, `[ Copy ]` |
| `hsb files` | `open file explorer` | `F2` | Dual-pane file & project commander, clickable breadcrumbs, `[ Projects ]` toggle, live code/CSV/JSON preview, `[ Start Project :5000 ]`, `[ Containerize ]`, `[ Snapshot ]`, `[ Compress ]`, `[ Safe Trash ]`, `[ Hash SHA-256 ]` |
| `hsb hub` / `hsb control` | `open mission control` | `F3` | Four live tabs: **Processes & Ports**, **Containers & Cluster**, **Snapshots & Tasks**, and **Vault, Config & Notes** |
| `hsb --studio` | `Ctrl+P` in `hsb >` | `F4` | Fuzzy Command Palette, dimmed inline ghost-text completion (`Tab` / `Right`), and placeholder tab-stops |

---

## Project autopilot, DevOps & playground

<div align="center">

![Project autopilot, Docker on port 5000, and QR generation](assets/demo-autopilot.webp)

<sub>Live PTY session: <code>start project</code> workspace picker on port 5000, Docker launch, container stats, Unicode QR, and Bash compilation · <a href="assets/videos/demo-autopilot.mp4">MP4</a> · <a href="assets/videos/demo-autopilot.webm">WebM</a></sub>

</div>

`hsb playground` serves a zero-dependency local web sandbox (and core grammar/transpiler targets `wasm32-unknown-unknown`):

<div align="center">
  <img src="assets/screenshots/playground.png" width="92%" alt="hsb playground running in Firefox">
</div>

```bash
hsb playground --port 7474
```

---

## Zero lock-in: transpile, import & bundle

```bash
# Compile .hsb scripts to portable Bash, Zsh, or PowerShell
hsb --to-bash examples/showcase.hsb > showcase.sh
hsb --to-ps1  examples/showcase.hsb > showcase.ps1

# Reverse-translate single commands or whole shell scripts into English
hsb translate "grep -rn error ./logs | sort | uniq"
hsb import deploy.sh -o deploy.hsb

# Bundle a script + hashbrowny.toml modules + .wasm plugins into a single binary
hsb bundle app.hsb -o dist/mytool
```

---

## Builtin commands & subsystems

Every verb, builder, and legacy OS shim is indexed in [src/grammar/registry.rs](src/grammar/registry.rs) (queryable via `hsb --dump-registry` or `how do i "<query>"`):

| Domain | Examples | Implementation |
| --- | --- | --- |
| **Language & Object Engine** | `set`, `{var}`, `if/else`, `for each`, `try/on error`, `then`, `where`, `sort by`, `select`, `fix last error` | [src/grammar/](src/grammar/), [src/engine/](src/engine/) |
| **Cross-OS Systems & Legacy Shims** | `get system/cpu/memory/disk usage`, `notify`, `spotlight search`, `open app/url`, `keep awake`, `trash`, `preview`, `add to user path`, `lsblk`/`ipconfig`/`pbcopy` shims | [src/builders/universal_os.rs](src/builders/universal_os.rs), [src/builders/omni_terminal.rs](src/builders/omni_terminal.rs), [src/os/](src/os/) |
| **Data, Spreadsheets & SQLite** | `read spreadsheet`, `save as spreadsheet`, `group by`, `calculate average of`, `create table`, `insert row`, `get rows`, `update rows`, `delete rows` | [src/builders/data.rs](src/builders/data.rs) |
| **Projects, HTTP & Snapshots** | `list projects`, `open project`, `start project on port 5000`, `clean project`, `serve folder`, `listen on port 5000 do ...`, `snapshot folder`, `restore snapshot` | [src/builders/project.rs](src/builders/project.rs), [src/builders/web_server.rs](src/builders/web_server.rs), [src/builders/snapshots.rs](src/builders/snapshots.rs) |
| **Docker, Compose, K8s & SSH** | `containerize project`, `show container stats`, `start stack`, `list cluster pods`, `deploy project to server`, `on all servers in ... run` | [src/builders/containers_devops.rs](src/builders/containers_devops.rs), [src/builders/k8s_devops.rs](src/builders/k8s_devops.rs), [src/builders/remote.rs](src/builders/remote.rs) |
| **Vault, Hashing & Media** | `save secret`/`read secret` (Keychain + `ChaCha20-Poly1305` `vault.db`), `hash file/text with sha256`, `generate qr code for`, `show weather for` | [src/builders/universal_os.rs](src/builders/universal_os.rs), [src/builders/media_extras.rs](src/builders/media_extras.rs) |
| **Tooling & Plugins** | `hsb lsp`, `hsb debug`, `--dry-run`, `--trace`, `hsb test`, `hsb doctor --fix`, `hsb install` (`wasmi` `.wasm` plugins + `.hsb` modules) | [src/lsp/](src/lsp/), [src/pkg/](src/pkg/), [src/compiler/](src/compiler/) |

---

## Development

```bash
# Run all unit & integration tests (Phase 1–v7)
cargo test

# Verify cross-target builds (Linux, Windows, macOS)
cargo check --target x86_64-pc-windows-gnu
cargo check --target aarch64-apple-darwin

# Re-record live PTY videos, WebP loops, and Firefox screenshots into assets/
python3 scripts/record_media.py
```

Dual-licensed under `MIT` or `Apache-2.0`. See [Cargo.toml](Cargo.toml).
