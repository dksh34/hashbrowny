<img src="assets/logo.svg" width="44" align="left" alt="hashbrowny">

# hashbrowny

`hsb` is an interactive shell and scripting language (`.hsb`) written in plain English syntax instead of short flags. Built-in commands pass typed records through `then` pipelines (`where`, `sort by`, `select`, `group by`) and fall back to OS byte pipes when talking to external binaries like `git`, `grep`, or `ffmpeg`.

It compiles to a single Rust binary with no C build dependencies on Linux, Windows, and macOS, and can translate `.hsb` scripts back out to plain Bash, Zsh, or PowerShell.

![hsb terminal session](assets/demo-hero.webp)

Watch as [MP4](assets/videos/demo-hero.mp4) or [WebM](assets/videos/demo-hero.webm).

## Examples

```hsb
# Filter and sort live host processes by memory
get processes where memory is greater than 500mb then sort by memory then first 5 lines then select pid, name

# Query SQLite rows without raw SQL and save to CSV
get rows from database "app.db" table "users" where age is greater than 18
  then sort by name
  then save as spreadsheet "adults.csv"

# Back up a folder by SHA-256 content hash and launch nginx on port 5000
snapshot folder "src" as "pre-deploy"
run image "docker.io/nginxdemos/hello" on port "5000:80" named "nginx-demo" in background
wait until url "http://127.0.0.1:5000" responds timeout 15 seconds
```

| `sh` / `sqlite3` / `docker` | `hsb` |
| --- | --- |
| `ps aux --sort=-%mem \| awk '$6>512000 {print $2,$11}' \| head -n5` | `get processes where memory is greater than 500mb then sort by memory then first 5 lines then select pid, name` |
| `docker run -d -p 5000:80 --name nginx-demo nginxdemos/hello` | `run image "docker.io/nginxdemos/hello" on port "5000:80" named "nginx-demo" in background` |
| `sqlite3 app.db "SELECT name FROM users WHERE age > 18;"` | `get rows from database "app.db" table "users" where age is greater than 18 then select name` |
| `pbcopy` / `xclip -sel clip` / `Set-Clipboard` | `copy output of running "git status" to clipboard` |
| `qrencode -t ANSIUTF8 "https://github.com/dksh34/hashbrowny"` | `generate qr code for "https://github.com/dksh34/hashbrowny"` |

Launching `docker.io/nginxdemos/hello` on port `5000` through Podman, waiting for HTTP `200`, inspecting container stats, testing TCP latency on `:5000`, and opening `http://127.0.0.1:5000` in Firefox:

![Podman container launched on port 5000 and opened in Firefox](assets/demo-autopilot.webp)

Watch as [MP4](assets/videos/demo-autopilot.mp4) or [WebM](assets/videos/demo-autopilot.webm). Static capture: [port-5000-live.png](assets/screenshots/port-5000-live.png).

From outside any repository directory, `start project` also scans common workspace folders, prompts you to pick a project, `cd`s into it, sets `PORT=5000`, and runs the project's dev server (`cargo run`, `npm run dev`, `manage.py runserver`, or `go run .`).

## Interactive UI

`hsb` includes four terminal views that share session state (`engine.cwd`, variables, history). You can open any view directly from the CLI, or press `F1` through `F4` (or click the top bar with the mouse) to switch between them.

![hsb TUI session](assets/demo-tui.webp)

Watch as [MP4](assets/videos/demo-tui.mp4) or [WebM](assets/videos/demo-tui.webm).

| `hsb cheatsheet` (`F1`) | `hsb files` (`F2`) |
| :---: | :---: |
| ![hsb cheatsheet](assets/screenshots/cheatsheet.png) | ![hsb files](assets/screenshots/files.png) |
| **`hsb hub` (`F3`)** | **`hsb --studio` (`F4` / `Ctrl+P`)** |
| ![hsb hub](assets/screenshots/hub.png) | ![hsb studio](assets/screenshots/studio.png) |

- `hsb cheatsheet` (`open cheatsheet`): search built-in commands with `cat:` / `os:` filters, synonyms, history (`~/.hsb_search_history`), and typo suggestions; edit parameter values inline and run or copy them.
- `hsb files` (`open file explorer`): two-pane directory and project browser with clickable breadcrumbs, file previews, SHA-256 hashing, archive compression, trash, and snapshots.
- `hsb hub` / `hsb control` (`open mission control`): four tabs for processes/ports, Docker/Podman/Kubernetes state, snapshots/scheduled tasks, and config/notes/secret keys.
- `hsb --studio` (`Ctrl+P` in the REPL): fuzzy command palette, inline completion hints, and placeholder tab stops.

## Bash & PowerShell interop

You can compile `.hsb` scripts to shell scripts without a runtime dependency on `hsb`, convert existing shell commands into `.hsb`, or bundle a script and its modules into a single executable:

```bash
# Export to POSIX shell or PowerShell
hsb --to-bash examples/showcase.hsb > showcase.sh
hsb --to-ps1 examples/showcase.hsb > showcase.ps1

# Convert shell commands or scripts into .hsb
hsb translate "grep -rn error ./logs | sort | uniq"
hsb import deploy.sh -o deploy.hsb

# Pack a script, hashbrowny.toml dependencies, and .wasm plugins into one binary
hsb bundle app.hsb -o dist/mytool
```

## Web playground, testing & tooling

`hsb playground --port 7474` starts a local HTTP server with an editor and runner backed by `hsb` (and the parser/transpiler library compiles to `wasm32-unknown-unknown`):

```bash
hsb playground --port 7474
```

![hsb playground in Firefox](assets/screenshots/playground.png)

Other CLI subcommands and flags built into `hsb`:

- `hsb test [path]`: runs `test "..." do ... assert ... end` blocks in isolated subshell scopes.
- `hsb --dry-run <file.hsb>`, `hsb --trace <file.hsb>`, `hsb debug <file.hsb>`: execution simulation, trace logging, and interactive stepping (`step`, `next`, `print`, `vars`).
- `hsb lsp`: JSON-RPC language server over stdio (diagnostics, hover docs, completions, symbols).
- `hsb doctor --fix`: checks `PATH`, desktop entries, config dirs, vault integrity, and host tools.
- `hsb init` / `hsb install` / `hsb remove` / `hsb publish`: module manager (`hashbrowny.toml`, `hashbrowny.lock`) supporting `.hsb` libraries and sandboxed `.wasm` plugins (`wasmi`).

## Install

Linux & macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.ps1 | iex
```

From source:

```bash
git clone https://github.com/dksh34/hashbrowny.git && cd hashbrowny
cargo build --release
sudo ./installers/linux/install.sh
```

Packaging scripts for `.deb`, `.rpm`, macOS `Hashbrowny.app` / `.dmg` / `.pkg`, and Windows `.msi` / `.exe` are in [installers/linux/](installers/linux/), [installers/macos/](installers/macos/), and [installers/windows/](installers/windows/).

## Repo layout & tests

- [src/grammar/](src/grammar/): lexer, AST, parser, and command metadata registry
- [src/engine/](src/engine/): byte/record pipeline engine, built-ins, test runner, and step debugger
- [src/builders/](src/builders/): files, SQLite/CSV, Docker/K8s/SSH, HTTP server, snapshots, vault, QR, and legacy command shims
- [src/os/](src/os/): Linux, Windows, and macOS platform implementations
- [src/tui/](src/tui/): `cheatsheet`, `files`, `hub`, `studio`, monitor, and search ranking
- [src/compiler/](src/compiler/): Bash/Zsh/PowerShell transpiler, reverse importer, and standalone bundler
- [src/pkg/](src/pkg/), [src/lsp/](src/lsp/), [src/playground/](src/playground/): package manager (`wasmi` plugins), LSP server, and web playground

Run tests and cross-target checks:

```bash
cargo test
cargo check --target x86_64-pc-windows-gnu
cargo check --target aarch64-apple-darwin
python3 scripts/record_media.py
```

## License

Dual-licensed under `MIT` or `Apache-2.0`. See [Cargo.toml](Cargo.toml).
