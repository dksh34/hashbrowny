<img src="assets/logo.svg" width="44" align="left" alt="hashbrowny">

# hashbrowny

`hsb` is a cross-platform command shell and scripting language (`.hsb`) written in structured English syntax instead of short flags. Built-in stages pass typed records through `then` pipelines (`where`, `sort by`, `select`, `group by`, `calculate`) and switch to OS byte pipes (`os_pipe`) when connected to external binaries like `git`, `grep`, or `ffmpeg`.

It compiles to a standalone Rust binary with no C dependencies on Linux, Windows, and macOS, includes four full-screen terminal CLIs (`hsb cheatsheet`, `hsb files`, `hsb hub`, `hsb --studio`), and exports `.hsb` scripts to Bash, Zsh, or PowerShell.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-pure%20Rust-orange)
![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey)

**Quick access:** [Install (Linux/macOS)](#linux--macos-release-binary-installer) · [Install (Windows)](#windows-powershell) · [Native packages](#native-packages) · [Build from source](#build-from-source) · [Language tour](#quick-start--language-tour) · [CLIs](#the-four-clis) · [Commands](#built-in-command-reference) · [License](#license)

| Install | Command |
| --- | --- |
| Linux / macOS | `curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh \| sh` |
| Windows | `irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 \| iex` |
| From source | `cargo build --release && sudo ./installers/linux/install.sh` |

## Contents

- [Installation](#installation)
- [Quick start & language tour](#quick-start--language-tour)
- [The four CLIs](#the-four-clis)
- [Containers, project launcher & port 5000](#containers-project-launcher--port-5000)
- [Built-in command reference](#built-in-command-reference)
- [Bash & PowerShell compiler, importer & bundler](#bash--powershell-compiler-importer--bundler)
- [Packages, Wasm plugins & developer tooling](#packages-wasm-plugins--developer-tooling)
- [Repo layout, building & tests](#repo-layout-building--tests)

![hsb shell session](assets/demo-hero.webp)

Video: [MP4](assets/videos/demo-hero.mp4) | [WebM](assets/videos/demo-hero.webm)

## Installation

### Linux & macOS (release binary installer)

Downloads the release tarball for your CPU (`x86_64` or `aarch64`), verifies its `SHA256SUMS.txt` checksum, installs `hsb` to `/usr/local/bin/hsb` (or `$HSB_INSTALL_DIR`), and installs `hashbrowny.desktop` + `hashbrowny.svg` on Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh
```

### Windows (PowerShell)

Downloads `hashbrowny-windows-x64.zip` or `arm64.zip`, verifies its SHA-256 hash, adds the install folder to user `PATH`, and registers a Start Menu entry that opens `hsb` inside Windows Terminal:

```powershell
irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex
```

### Native packages

- **Debian / Ubuntu (`.deb`)**: [installers/linux/deb/build-deb.sh](installers/linux/deb/build-deb.sh)
- **Fedora / RHEL (`.rpm`)**: [installers/linux/rpm/build-rpm.sh](installers/linux/rpm/build-rpm.sh)
- **macOS (`Hashbrowny.app`, `.dmg`, `.pkg`)**: [installers/macos/build-macos-bundle.sh](installers/macos/build-macos-bundle.sh), [installers/macos/build-pkg-dmg.sh](installers/macos/build-pkg-dmg.sh), [installers/macos/install.sh](installers/macos/install.sh)
- **Windows (`.msi`, `.exe`)**: [installers/windows/hashbrowny.wxs](installers/windows/hashbrowny.wxs) (WiX), [installers/windows/hashbrowny.iss](installers/windows/hashbrowny.iss) (Inno Setup), [installers/windows/build-windows-installers.ps1](installers/windows/build-windows-installers.ps1)

### Build from source

```bash
git clone https://github.com/dksh34/hashbrowny.git && cd hashbrowny
cargo build --release
sudo ./installers/linux/install.sh
```

On macOS from source, run `./installers/macos/install.sh` instead.

## Quick start & language tour

```hsb
#!/usr/local/bin/hsb

# Optional filler words ("please", "the", "a") and variable interpolation
please set app_name to "api-gateway"
set ports to [5000, 8080]
set env_config to {"host": "127.0.0.1", "mode": "release"}
show "Starting {app_name} on {env_config.host}:{ports[0]}"

# Structured object pipelines (`where`, `sort by`, `select`)
get processes where memory is greater than 50mb
  then sort by memory
  then first 5 lines
  then select pid, name

# Query SQLite without writing SQL and export typed CSV
get rows from database "app.db" table "users" where age is greater than 18
  then sort by name
  then save as spreadsheet "adults.csv"

# User-defined functions, globs, control flow, error handling, and traps
on cancel or exit do
  show "Done."
end

define count_rust with folder do
  set files to files matching "**/*.rs" in folder
  show "Found " + length of files + " Rust files"
end

try
  call count_rust with "src"
on error err
  show "Error: {err}"
end
```

Run a script, execute a one-liner, or drop into the `hsb >` prompt:

```bash
hsb                      # start the line-editing shell (`Ctrl+P` opens studio, `Ctrl+F` diagnoses errors)
hsb script.hsb arg1      # run a script file (`ARG0`, `ARG1`, `ARGS`)
hsb -c 'show local ip'   # run a single command string
```

| `sh` / `sqlite3` / `docker` | `hsb` |
| --- | --- |
| `ps aux --sort=-%mem \| awk '$6>512000 {print $2,$11}' \| head -n5` | `get processes where memory is greater than 500mb then sort by memory then first 5 lines then select pid, name` |
| `docker run -d -p 5000:80 --name nginx-demo nginxdemos/hello` | `run image "docker.io/nginxdemos/hello" on port "5000:80" named "nginx-demo" in background` |
| `sqlite3 app.db "SELECT name FROM users WHERE age > 18;"` | `get rows from database "app.db" table "users" where age is greater than 18 then select name` |
| `pbcopy` / `xclip -sel clip` / `Set-Clipboard` | `copy output of running "git status" to clipboard` |
| `qrencode -t ANSIUTF8 "https://github.com/dksh34/hashbrowny"` | `generate qr code for "https://github.com/dksh34/hashbrowny"` |
| `tar -czf backup.tar.gz ./src && tar -xzf backup.tar.gz -C out` | `compress "src" to "backup.tar.gz" and if that succeeds extract "backup.tar.gz" to "out"` |
| `grep -rn error ./logs \| sort \| uniq` | `find text "error" in "./logs" then sort lines then remove duplicate lines` |

## The four CLIs

All four terminal CLIs run cleanly with mouse click/scroll + keyboard shortcuts, share session state (`engine.cwd`, variables, history), and sit under a single top switcher bar (`F1` through `F4`, `Ctrl+Q` / `Esc` to exit with clean `DisableMouseCapture` teardown).

| CLI | Pure-English trigger | Key | Focus |
| --- | --- | --- | --- |
| `hsb cheatsheet` | `open cheatsheet` | `F1` | Command search, category sidebar, editable parameters, inline execution |
| `hsb files` | `open file explorer` / `open files` | `F2` | Two-pane directory/project browser, file preview, SHA-256/snapshot/compress/trash actions |
| `hsb hub` / `hsb control` | `open mission control` / `open hub` | `F3` | Live processes/ports, Docker/Podman/K8s containers & pods, snapshots/tasks, vault/config/notes |
| `hsb --studio` | `Ctrl+P` inside `hsb >` | `F4` | Ghost-text autocompletion, syntax diagnostics, `Ctrl+P` fuzzy command palette, tab-stops |

### 1. `hsb cheatsheet`

Searches all 250+ indexed commands (`cat:devops`, `os:macos`, `kill port`, `unzip`, `~/.hsb_search_history`, Levenshtein typo hints), displays Linux/Windows/macOS backend implementations, lets you edit `<placeholder>` values directly, and runs or copies the command inline.

![hsb cheatsheet demo](assets/demo-cheatsheet.webp)

Video: [MP4](assets/videos/demo-cheatsheet.mp4) | [WebM](assets/videos/demo-cheatsheet.webm) | Screenshot: [cheatsheet.png](assets/screenshots/cheatsheet.png)

### 2. `hsb files`

Two-pane file and project manager with clickable parent breadcrumbs, `[ Projects ]` toggle (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, `hashbrowny.toml`), file/CSV/JSON previews, bottom pure-English command prompt (`:`), and toolbar buttons (`[ Start Project :5000 ]`, `[ Containerize ]`, `[ Snapshot ]`, `[ Compress ]`, `[ Safe Trash ]`, `[ Hash SHA-256 ]`).

![hsb files demo](assets/demo-files.webp)

Video: [MP4](assets/videos/demo-files.mp4) | [WebM](assets/videos/demo-files.webm) | Screenshot: [files.png](assets/screenshots/files.png)

### 3. `hsb hub` (`hsb control`)

System, container, snapshot, and config manager across four tabs (`Processes & Ports`, `Containers & Cluster`, `Snapshots & Tasks`, `Vault, Config & Notes`) with `/filter` search and row buttons (`Kill Process`, `Free Port`, container `Start`/`Stop`/`Restart`/`Logs`, `Restore Snapshot`, `Delete`, `+ Add Config`, `+ Add Note`). Note that `Vault, Config & Notes` shows secret key names without printing decrypted values.

![hsb hub demo](assets/demo-hub.webp)

Video: [MP4](assets/videos/demo-hub.mp4) | [WebM](assets/videos/demo-hub.webm) | Screenshot: [hub.png](assets/screenshots/hub.png)

### 4. `hsb --studio`

Full-screen shell view accessible at startup via `hsb --studio` or mid-session with `Ctrl+P`. Queries the grammar registry on every keystroke for dimmed ghost-text suggestions (`Tab` / `Right Arrow`), live filesystem/variable dropdowns, and template tab-stops (`Tab` / `Shift+Tab`).

![hsb studio demo](assets/demo-studio.webp)

Video: [MP4](assets/videos/demo-studio.mp4) | [WebM](assets/videos/demo-studio.webm) | Screenshot: [studio.png](assets/screenshots/studio.png)

## Containers, project launcher & port 5000

Launching `docker.io/nginxdemos/hello` on port `5000` via Podman (`run image ... on port "5000:80"`), verifying HTTP `200`, inspecting container stats (`CPU`, `MemUsage`, `Network`, `PIDs`), checking TCP latency on `127.0.0.1:5000`, and opening `http://127.0.0.1:5000` in Firefox:

![Podman container launched on port 5000 and opened in Firefox](assets/demo-autopilot.webp)

Video: [MP4](assets/videos/demo-autopilot.mp4) | [WebM](assets/videos/demo-autopilot.webm) | Screenshot: [port-5000-live.png](assets/screenshots/port-5000-live.png)

Common workspace, container, Kubernetes, SSH, and HTTP server workflows:

```hsb
# Project discovery & dev-server startup (defaults to PORT=5000)
list projects
open project "my-api"
start project on port 5000
count code lines in "src"
clean project

# Auto-detect Docker or Podman
containerize project on port 5000 named "api:v1"
show container stats then where name equals "nginx-demo" then select name, cpu, memory
generate stack file for ["postgres", "redis", "api"] saving to "compose.yml"
start stack from "compose.yml"

# Kubernetes & remote SSH fleet
list cluster pods in namespace "prod" then where restarts is greater than 0
deploy manifest "k8s/deployment.yaml" in namespace "prod"
wait until url "http://127.0.0.1:5000/health" responds with status 200 timeout 30 seconds
on all servers in ["ops@web1", "ops@web2"] run "get memory usage"

# Pure-Rust static & programmable HTTP servers (default port 5000)
serve folder "./public" on port 5000
listen on port 5000 do
  when get "/health" do
    respond with json {"status": "ok"}
  end
end
```

## Built-in command reference

### Files, text, search & English patterns

- Files & metadata: `show details for "<path>"` (`stat`), `compare files "<a>" and "<b>"` (`diff`), `change permissions of "<path>" to "executable"`, `change owner of "<path>" to "<user>"`, `find files named "<glob>" in "<dir>"`, `show folder size of "<dir>"`, `link "<src>" to "<dest>"`, `make "<file>" executable`, `create empty file "<path>"`, `create temporary folder`, `resolve full path of "<path>"`, `show file type of "<path>"`, `watch folder "<dir>" matching "*.rs" and whenever files change run "<cmd>"`.
- Text pipelines: `find text "<pat>" in "<path>"`, `replace text "<old>" with "<new>"`, `sort lines`, `remove duplicate lines`, `reverse lines`, `number lines`, `convert to uppercase` / `lowercase`, `split by "," taking column 2`, `join lines with ","`, `first N lines`, `last N lines`, `count lines`.
- Plain-English pattern matching (zero regex symbols required): `extract pattern "<digits|word|email|ip|url|date>" as "<field>" from "<file>"`, `keep lines matching pattern "..."`, `replace pattern "..." with "..."`.

### Spreadsheets, JSON/YAML/TOML & SQLite

- Structured files: `query json "<path>" in "<file>"`, `set json "<path>" in "<file>" to <val>`, `read spreadsheet "data.csv"`, `save as spreadsheet "out.csv"`, `read json lines "events.jsonl"`, `save as json lines "out.jsonl"`.
- Aggregations: `group by <field>`, `calculate sum|average|minimum|maximum|count of <field> grouped by <group_field>`.
- SQLite without raw SQL: `create table "users" in database "app.db" with columns ["name", "age"]`, `insert row {"name": "Alice", "age": 29} into database "app.db" table "users"`, `get rows from database "app.db" table "users" where age is greater than 18`, `update rows ... setting <col> to <val> where ...`, `delete rows ... where ...`.

### System, hardware, network & legacy OS shims

- Hardware & OS telemetry: `get system info`, `get cpu usage`, `get memory usage`, `get disk usage`, `show block devices`, `show usb devices`, `show pci devices`, `show kernel logs`, `show loaded modules`, `show battery status`, `show current user`, `show system uptime`, `show environment variables`, `show open files`.
- Network & diagnostics: `show open ports`, `stop process on port <N>`, `test port <N> on "<host>"`, `check connection to "<host>" count 4`, `trace route to "<host>"`, `lookup domain "<domain>"`, `show network interfaces`, `show routing table`, `show arp table`, `show active connections`, `flush dns cache`, `show local ip`, `show public ip`, `wake device "<mac>"`, `load test url "<url>" requests 100 concurrency 10`, `benchmark "<cmd>" repeat 5 times`.
- Legacy command shims routed across Linux, Windows, and macOS: `ipconfig`, `dir`, `cls`, `ver`, `driverquery`, `systeminfo`, `pbcopy`, `pbpaste`, `clip`, `open`, `mdfind`, `defaults`, `caffeinate`, `say`, `screencapture`, `lsblk`, `lsof`, `dmesg`, `lsusb`, `lspci`, `arp`, `netstat`, `route`, `printenv`, `which`, `touch`, `realpath`, `cal`.

### Snapshots, vault, registry & desktop actions

- Deduplicated SHA-256 snapshots: `snapshot folder "<dir>" as "<name>"`, `restore snapshot "<name>" to "<dir>"`, `list snapshots`, `delete snapshot "<name>"`.
- Secret vault (macOS Keychain, Linux `secret-tool`, Windows Credential Manager + pure-Rust `ChaCha20-Poly1305` `vault.db`): `save secret "<key>" as "<val>"`, `read secret "<key>"`, `delete secret "<key>"`, `hash file "<path>" with sha256`, `hash text "<str>" with sha256`, `generate secret length 32`, `generate uuid`, `encode "<text>" as base64|hex|url`, `decode ...`.
- Virtualized config store & scheduling: `set config key "<path>" to <val>`, `read config key "<path>"`, `delete config key "<path>"`, `schedule "<script.hsb>" every "15 minutes"`, `list scheduled tasks`, `unschedule "<name>"`.
- Desktop utilities & discovery: `notify "<title>" with "<msg>"`, `spotlight search "<query>"`, `open app "<name>"`, `open url "<url>"`, `keep awake for 30 minutes`, `trash "<path>"`, `empty trash`, `preview "<file>"`, `take screenshot saving to "<path>"`, `generate qr code for "<text>" saving to "qr.svg"`, `show weather for "<city>"`, `convert media "<src>" to "<dest>"`, `how do i "<topic>"`.

## Bash & PowerShell compiler, importer & bundler

```bash
# Export .hsb scripts to dependency-free shell scripts
hsb --to-bash examples/showcase.hsb > showcase.sh
hsb --to-ps1 examples/showcase.hsb > showcase.ps1
hsb compile examples/showcase.hsb --target zsh -o showcase.zsh

# Reverse-translate single commands or existing shell scripts into .hsb
hsb translate "grep -rn error ./logs | sort | uniq"
hsb import legacy_deploy.sh -o deploy.hsb

# Pack a script + hashbrowny.toml modules + .wasm plugins into one standalone executable
hsb bundle app.hsb -o dist/mytool
```

## Packages, Wasm plugins & developer tooling

- Package manager (`hashbrowny.toml` + `hashbrowny.lock`): `hsb init`, `hsb install <path|git-url|pkg>`, `hsb remove <pkg>`, `hsb publish`, plus `install module "<pkg>"` and `load module "<pkg>"` inside scripts.
- Sandboxed WebAssembly plugins (`wasmi`): compiled `.wasm` plugins register custom verbs over a capability-scoped ABI (`hsb_log`, `hsb_read_input`, `hsb_write_output`, `hsb_get_env`).
- Native test runner: write `test "<name>" do ... assert <expr> equals <expr> ... end` in `*_test.hsb` and run `hsb test [path]`.
- Execution inspection: `hsb --dry-run <file.hsb>`, `hsb --trace <file.hsb>`, and `hsb debug <file.hsb>` (`step`, `next`, `print <var>`, `vars`, `continue`).
- Language server & web sandbox: `hsb lsp` runs JSON-RPC over stdio (diagnostics, hover docs, symbols, registry autocomplete); `hsb playground --port 7474` serves a local HTTP code editor and transpiler (`wasm32-unknown-unknown` bindings also live in `src/lib.rs`).
- System diagnostics & monitoring: `hsb doctor --fix`, `fix last error` (`Ctrl+F` in REPL), `monitor "<pipeline>" every 2 seconds`.

## Repo layout, building & tests

- [src/grammar/](src/grammar/): lexer, AST, recursive-descent parser, and 250+ entry command metadata registry
- [src/engine/](src/engine/): `os_pipe` byte + `StreamObject::Record` execution engine, built-ins, test runner, and step debugger
- [src/builders/](src/builders/): universal builders across files, SQLite/CSV, Docker/Podman/Compose, K8s, SSH fleet, HTTP server, snapshots, vault, QR, prompts/spinners/progress bars, and legacy shims
- [src/os/](src/os/): `OsPlatform`, `ProcessManager`, `PackageManager`, and `ServiceManager` traits with Linux, Windows, and macOS backends
- [src/tui/](src/tui/): `cheatsheet`, `files`, `hub`, `studio`, live `monitor`, and search/synonym ranking engine
- [src/compiler/](src/compiler/): Bash/Zsh/PowerShell transpiler, shell importer, and standalone binary bundler
- [src/pkg/](src/pkg/), [src/lsp/](src/lsp/), [src/playground/](src/playground/), [src/repl/](src/repl/): package manager (`wasmi`), LSP server, HTTP playground, and `rustyline` REPL
- [tests/](tests/): integration suites covering `phase1_parity` through `phase4_tui` and `v2_perfection` through `v7_interactive_clis`

```bash
cargo test
cargo check --target x86_64-pc-windows-gnu
cargo check --target aarch64-apple-darwin
python3 scripts/record_media.py
```

## License

Released under the [MIT License](LICENSE).
