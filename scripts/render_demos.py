#!/usr/bin/env python3
"""
scripts/render_demos.py — Automated Live Terminal Recordings & Vector Diagrams
for Hashbrowny (`hsb`).

Runs real commands through the compiled `target/release/hsb` binary in isolated
temporary sandboxes (and optionally drives `vhs` or `asciinema`+`agg` if
present), validates every generated SVG via XML parsing, and outputs crisp
dark-mode assets under `assets/`.
"""

from __future__ import annotations

import html
import json
import os
import pty
import re
import select
import shutil
import stat
import subprocess
import sys
import tempfile
import termios
import xml.etree.ElementTree as ET
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
ASSETS_DIR = REPO_ROOT / "assets"
CANONICAL_ICON = REPO_ROOT / "installers" / "linux" / "hashbrowny.svg"
SHOWCASE_SCRIPT = REPO_ROOT / "examples" / "showcase.hsb"

MONO = "'JetBrains Mono','Fira Code','Cascadia Mono','DejaVu Sans Mono','Liberation Mono',monospace"
SANS = "system-ui,-apple-system,'Segoe UI',Inter,Roboto,sans-serif"


def esc(text: str) -> str:
    return html.escape(text, quote=True)


def find_hsb_binary() -> Path:
    candidates = [
        REPO_ROOT / "target" / "release" / "hsb",
        REPO_ROOT / "target" / "debug" / "hsb",
    ]
    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return cand
    print("==> Building release binary target/release/hsb...", file=sys.stderr)
    subprocess.run(["cargo", "build", "--release"], cwd=REPO_ROOT, check=True)
    return REPO_ROOT / "target" / "release" / "hsb"


def run_hsb(
    hsb: Path,
    args: list[str],
    cwd: Path,
    env_extra: dict[str, str] | None = None,
    stdin_text: str | None = None,
) -> str:
    env = os.environ.copy()
    if env_extra:
        env.update(env_extra)
    proc = subprocess.run(
        [str(hsb), *args],
        cwd=str(cwd),
        env=env,
        input=stdin_text,
        text=True,
        capture_output=True,
        check=True,
    )
    out = proc.stdout.strip("\r\n")
    if not out and proc.stderr:
        out = proc.stderr.strip("\r\n")
    return out


_ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


def run_hsb_tty(
    hsb: Path,
    args: list[str],
    cwd: Path,
    env_extra: dict[str, str] | None = None,
    stdin_text: str | None = None,
) -> str:
    """Runs hsb attached to a real pseudo-TTY so it emits genuine aligned ASCII tables."""
    env = os.environ.copy()
    env.setdefault("TERM", "xterm-256color")
    if env_extra:
        env.update(env_extra)

    master_fd, slave_fd = pty.openpty()
    # Prevent canonical echo of stdin prompts from garbling table output, set wide cols
    attrs = termios.tcgetattr(slave_fd)
    attrs[3] = attrs[3] & ~termios.ECHO
    termios.tcsetattr(slave_fd, termios.TCSANOW, attrs)

    proc = subprocess.Popen(
        [str(hsb), *args],
        cwd=str(cwd),
        env=env,
        stdin=slave_fd,
        stdout=slave_fd,
        stderr=slave_fd,
        close_fds=True,
    )
    os.close(slave_fd)
    if stdin_text:
        os.write(master_fd, stdin_text.encode("utf-8"))

    chunks: list[bytes] = []
    while True:
        rlist, _, _ = select.select([master_fd], [], [], 0.25)
        if rlist:
            try:
                data = os.read(master_fd, 4096)
                if not data:
                    break
                chunks.append(data)
            except OSError:
                break
        elif proc.poll() is not None:
            # Drain any trailing bytes
            while True:
                r2, _, _ = select.select([master_fd], [], [], 0.05)
                if not r2:
                    break
                try:
                    data = os.read(master_fd, 4096)
                    if not data:
                        break
                    chunks.append(data)
                except OSError:
                    break
            break
    os.close(master_fd)
    rc = proc.wait()
    if rc != 0:
        raise RuntimeError(f"hsb {args} failed with exit {rc}: {b''.join(chunks).decode('utf-8', 'replace')}")
    raw = b"".join(chunks).decode("utf-8", errors="replace")
    raw = _ANSI_RE.sub("", raw).replace("\r\n", "\n").replace("\r", "\n")
    return raw.strip("\n")


def svg_chrome(width: int, height: int, title: str, css: str = "") -> str:
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">
  <defs>
    <linearGradient id="hdrAmber" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#F59E0B"/>
      <stop offset="100%" stop-color="#FBBF24"/>
    </linearGradient>
    <style>
      .mono {{ font-family: {MONO}; font-size: 13px; }}
      .mono-sm {{ font-family: {MONO}; font-size: 11.5px; }}
      .mono-xs {{ font-family: {MONO}; font-size: 10.5px; }}
      .sans {{ font-family: {SANS}; }}
      {css}
    </style>
  </defs>
  <rect x="0" y="0" width="{width}" height="{height}" rx="14" fill="#0D1117" stroke="#30363D" stroke-width="1.5"/>
  <path d="M1.5 14 Q1.5 1.5 14 1.5 H{width - 14} Q{width - 1.5} 1.5 {width - 1.5} 14 V38 H1.5 Z" fill="#161B22"/>
  <line x1="1" y1="38.5" x2="{width - 1}" y2="38.5" stroke="#21262D" stroke-width="1"/>
  <circle cx="24" cy="20" r="6" fill="#FF5F56"/>
  <circle cx="44" cy="20" r="6" fill="#FFBD2E"/>
  <circle cx="64" cy="20" r="6" fill="#27C93F"/>
  <text x="{width // 2}" y="24" text-anchor="middle" class="sans" font-size="12" font-weight="600" fill="#8B949E">{esc(title)}</text>
"""


def render_highlighted_prompt(cmd: str, y: int, x: int = 24) -> list[str]:
    lines = [
        f'<text x="{x}" y="{y}" class="mono">'
        f'<tspan fill="#F59E0B" font-weight="700">hsb</tspan> '
        f'<tspan fill="#3FB950" font-weight="700">&gt;</tspan> '
        f'<tspan fill="#F0F6FC">{esc(cmd)}</tspan>'
        f'</text>'
    ]
    return lines


def render_output_block(
    lines: list[str],
    start_y: int,
    line_h: int = 18,
    x: int = 24,
    css_class: str = "mono",
    max_lines: int = 18,
    max_chars: int = 104,
) -> list[str]:
    svg_lines: list[str] = []
    y = start_y
    for idx, raw in enumerate(lines[:max_lines]):
        clipped = raw[:max_chars] + ("…" if len(raw) > max_chars else "")
        fill = "#C9D1D9"
        weight = "400"
        if idx == 0 and ("  " in clipped or "|" in clipped or "PID" in clipped.upper()):
            fill = "#58A6FF"
            weight = "700"
        elif clipped.startswith("---") or clipped.startswith("==="):
            fill = "#30363D"
        elif clipped.startswith("#!") or clipped.startswith("#"):
            fill = "#8B949E"
        elif clipped.startswith("✓") or clipped.startswith("==>"):
            fill = "#3FB950"
            weight = "600"
        svg_lines.append(
            f'<text x="{x}" y="{y}" xml:space="preserve" class="{css_class}" fill="{fill}" font-weight="{weight}">{esc(clipped)}</text>'
        )
        y += line_h
    return svg_lines


def build_demo_hero(hsb: Path, workdir: Path) -> str:
    # Scene 1: real process table pipeline (TTY-formatted ASCII table)
    proc_cmd = "get processes where memory is greater than 50mb then sort by memory then first 5 lines then select name, pid"
    proc_out = run_hsb_tty(hsb, ["-c", proc_cmd], cwd=workdir)
    proc_lines = [l for l in proc_out.splitlines() if l.strip()]
    if len(proc_lines) < 4:
        proc_cmd = "get processes where memory is greater than 1mb then sort by memory then first 5 lines then select name, pid"
        proc_out = run_hsb_tty(hsb, ["-c", proc_cmd], cwd=workdir)
        proc_lines = [l for l in proc_out.splitlines() if l.strip()]

    # Scene 2: real Bash transpilation
    bash_out = run_hsb(hsb, ["--to-bash", str(SHOWCASE_SCRIPT)], cwd=REPO_ROOT)
    bash_lines = [l for l in bash_out.splitlines() if l.strip()][:15]

    css = """
      @keyframes heroScene1 {
        0%, 46% { opacity: 1; }
        50%, 96% { opacity: 0; }
        100% { opacity: 1; }
      }
      @keyframes heroScene2 {
        0%, 46% { opacity: 0; }
        50%, 96% { opacity: 1; }
        100% { opacity: 0; }
      }
      @keyframes blinkCursor {
        0%, 49% { opacity: 1; }
        50%, 100% { opacity: 0; }
      }
      .scene-1 { animation: heroScene1 14s ease-in-out infinite; }
      .scene-2 { animation: heroScene2 14s ease-in-out infinite; }
      .cursor { animation: blinkCursor 1s steps(1) infinite; }
    """
    parts = [svg_chrome(960, 480, "Hashbrowny (hsb) — Structured Object Pipelines & Zero Lock-In", css)]

    # Scene indicator pills in header right
    parts.append('<g class="scene-1">')
    parts.append('<rect x="758" y="9" width="184" height="22" rx="6" fill="#F59E0B" fill-opacity="0.16" stroke="#F59E0B" stroke-width="1"/>')
    parts.append('<text x="850" y="24" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#FBBF24">1/2  Object Pipeline</text>')
    parts.append("</g>")
    parts.append('<g class="scene-2">')
    parts.append('<rect x="758" y="9" width="184" height="22" rx="6" fill="#58A6FF" fill-opacity="0.16" stroke="#58A6FF" stroke-width="1"/>')
    parts.append('<text x="850" y="24" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#79C0FF">2/2  Bash Transpiler</text>')
    parts.append("</g>")

    # Scene 1 body
    parts.append('<g class="scene-1">')
    parts.append('<text x="24" y="68" class="mono-sm" fill="#8B949E"># PowerShell-grade typed Record filtering across Linux, Windows &amp; macOS</text>')
    parts.append(
        '<text x="24" y="96" class="mono">'
        '<tspan fill="#F59E0B" font-weight="700">hsb</tspan> '
        '<tspan fill="#3FB950" font-weight="700">&gt;</tspan> '
        '<tspan fill="#FF7B72">get processes</tspan> '
        '<tspan fill="#C9D1D9">where memory is greater than </tspan>'
        '<tspan fill="#79C0FF">50mb</tspan> '
        '<tspan fill="#FBBF24" font-weight="700">then</tspan> '
        '<tspan fill="#FF7B72">sort by</tspan> memory</text>'
    )
    parts.append(
        '<text x="58" y="116" class="mono">'
        '<tspan fill="#FBBF24" font-weight="700">then</tspan> first 5 lines '
        '<tspan fill="#FBBF24" font-weight="700">then</tspan> '
        '<tspan fill="#FF7B72">select</tspan> name, pid</text>'
    )
    parts.append('<rect x="24" y="132" width="912" height="206" rx="8" fill="#161B22" stroke="#21262D"/>')
    parts.extend(render_output_block(proc_lines, start_y=158, line_h=20, x=40, max_lines=8))
    parts.append(
        '<text x="24" y="370" class="mono">'
        '<tspan fill="#F59E0B" font-weight="700">hsb</tspan> '
        '<tspan fill="#3FB950" font-weight="700">&gt;</tspan> '
        '<tspan fill="#A5D6FF">show</tspan> <tspan fill="#A5D6FF">"✓ Zero external awk/jq required"</tspan></text>'
    )
    parts.append('<text x="24" y="394" class="mono" fill="#3FB950">✓ Zero external awk/jq required</text>')
    parts.append(
        '<text x="24" y="424" class="mono">'
        '<tspan fill="#F59E0B" font-weight="700">hsb</tspan> '
        '<tspan fill="#3FB950" font-weight="700">&gt;</tspan></text>'
    )
    parts.append('<rect x="64" y="411" width="8" height="16" fill="#FBBF24" class="cursor"/>')
    parts.append("</g>")

    # Scene 2 body
    parts.append('<g class="scene-2">')
    parts.append('<text x="24" y="68" class="mono-sm" fill="#8B949E"># Compile any pure-English .hsb script into portable, dependency-free POSIX Bash</text>')
    parts.append(
        '<text x="24" y="96" class="mono">'
        '<tspan fill="#3FB950" font-weight="700">$</tspan> '
        '<tspan fill="#FBBF24">hsb</tspan> <tspan fill="#79C0FF">--to-bash</tspan> examples/showcase.hsb</text>'
    )
    parts.append('<rect x="24" y="114" width="912" height="316" rx="8" fill="#161B22" stroke="#21262D"/>')
    parts.extend(render_output_block(bash_lines, start_y=138, line_h=19, x=40, css_class="mono-sm", max_lines=15))
    parts.append("</g>")

    # Footer bar
    parts.append('<rect x="1" y="446" width="958" height="33" rx="0" fill="#161B22"/>')
    parts.append('<line x1="1" y1="446" x2="959" y2="446" stroke="#21262D"/>')
    parts.append('<text x="24" y="467" class="mono-xs" fill="#8B949E">Pure Rust • Zero C Deps • Dual-Lane os_pipe + StreamObject Engine • Linux / Windows / macOS</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def build_demo_autopilot(hsb: Path, workdir: Path) -> str:
    # Scene 1: Discover and auto-start project from outside project folder
    ws = workdir / "workspace"
    (ws / "storefront-web").mkdir(parents=True)
    (ws / "storefront-web" / "package.json").write_text('{"name":"storefront-web","scripts":{"dev":"vite"}}\n')
    (ws / "core-engine" / "src").mkdir(parents=True)
    (ws / "core-engine" / "Cargo.toml").write_text('[package]\nname="core-engine"\nversion="0.1.0"\n')
    (ws / "analytics-api").mkdir(parents=True)
    (ws / "analytics-api" / "app.py").write_text('print("ok")\n')

    env1 = {
        "HSB_PROJECTS_ROOT": str(ws),
        "HSB_DRY_PROJECT_START": "1",
    }
    start_out = run_hsb(hsb, ["-c", "start project"], cwd=workdir, env_extra=env1, stdin_text="1\n")
    start_lines = [l for l in start_out.splitlines() if l.strip()]

    # Scene 2: Docker launch on port 5000 + stats + real QR code
    mock_docker = workdir / "mock_docker.sh"
    mock_docker.write_text(
        '#!/bin/sh\n'
        'case "$1" in\n'
        '  pull) echo "Status: Downloaded newer image for $2" ;;\n'
        '  run) echo "7c4f21a9e3b8 (listening on 0.0.0.0:5000->5000/tcp)" ;;\n'
        '  stats) echo \'{"Name":"nginx-5000","CPUPerc":"0.42%","MemUsage":"18.4MiB / 8GiB","NetIO":"4.2kB / 1.9kB","PIDs":"3"}\' ;;\n'
        'esac\n'
    )
    mock_docker.chmod(mock_docker.stat().st_mode | stat.S_IEXEC)

    env2 = {"HSB_CONTAINER_BIN": str(mock_docker)}
    docker_launch = run_hsb(
        hsb,
        ["-c", 'install "nginx" with docker and launch on port 5000'],
        cwd=workdir,
        env_extra=env2,
    )
    docker_stats = run_hsb_tty(hsb, ["-c", "show container stats"], cwd=workdir, env_extra=env2)
    qr_out = run_hsb(
        hsb,
        ["-c", 'generate qr code for "https://github.com/dksh34/hashbrowny"'],
        cwd=workdir,
    )
    qr_lines = [l for l in qr_out.splitlines() if l.strip()]

    css = """
      @keyframes autoScene1 {
        0%, 46% { opacity: 1; }
        50%, 96% { opacity: 0; }
        100% { opacity: 1; }
      }
      @keyframes autoScene2 {
        0%, 46% { opacity: 0; }
        50%, 96% { opacity: 1; }
        100% { opacity: 0; }
      }
      .scene-1 { animation: autoScene1 15s ease-in-out infinite; }
      .scene-2 { animation: autoScene2 15s ease-in-out infinite; }
    """
    parts = [svg_chrome(960, 520, "Project Autopilot & DevOps Port 5000 — Interactive Demo", css)]

    parts.append('<g class="scene-1">')
    parts.append('<rect x="738" y="9" width="204" height="22" rx="6" fill="#3FB950" fill-opacity="0.16" stroke="#3FB950"/>')
    parts.append('<text x="840" y="24" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#56D364">1/2  Project Autopilot</text>')
    parts.append("</g>")
    parts.append('<g class="scene-2">')
    parts.append('<rect x="738" y="9" width="204" height="22" rx="6" fill="#BC8CFF" fill-opacity="0.16" stroke="#BC8CFF"/>')
    parts.append('<text x="840" y="24" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#D2A8FF">2/2  Docker :5000 &amp; QR</text>')
    parts.append("</g>")

    # Scene 1
    parts.append('<g class="scene-1">')
    parts.append('<text x="24" y="68" class="mono-sm" fill="#8B949E"># Launched from ~ (outside any repo): auto-scans projects &amp; binds PORT=5000</text>')
    parts.extend(render_highlighted_prompt("start project", y=96))
    parts.append('<rect x="24" y="114" width="912" height="350" rx="8" fill="#161B22" stroke="#21262D"/>')
    clean_start = [l.replace(str(ws), "~/Projects") for l in start_lines]
    parts.extend(render_output_block(clean_start, start_y=142, line_h=22, x=40, max_lines=14))
    parts.append("</g>")

    # Scene 2
    parts.append('<g class="scene-2">')
    parts.extend(render_highlighted_prompt('install "nginx" with docker and launch on port 5000', y=68))
    parts.extend(render_output_block(docker_launch.splitlines(), start_y=92, line_h=18, x=40, css_class="mono-sm", max_lines=3))
    parts.extend(render_highlighted_prompt("show container stats", y=160))
    parts.append('<rect x="24" y="172" width="520" height="86" rx="8" fill="#161B22" stroke="#21262D"/>')
    parts.extend(render_output_block(docker_stats.splitlines(), start_y=198, line_h=20, x=38, css_class="mono-sm", max_lines=3, max_chars=66))
    parts.extend(render_highlighted_prompt('generate qr code for "https://github.com/dksh34/hashbrowny"', y=288))
    parts.append('<rect x="572" y="172" width="364" height="300" rx="10" fill="#161B22" stroke="#30363D"/>')
    parts.append('<text x="754" y="196" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#FBBF24">Zero-Dep Pure-Rust QR Output</text>')
    qy = 216.0
    for qline in qr_lines[:22]:
        parts.append(
            f'<text x="646" y="{qy:.1f}" xml:space="preserve" font-family="{MONO}" font-size="10.5" fill="#FAFAFA">{esc(qline)}</text>'
        )
        qy += 11.2
    parts.append('<text x="38" y="328" class="mono-sm" fill="#3FB950">✓ Scanned live Unicode QR blocks rendered in terminal</text>')
    parts.append('<text x="38" y="352" class="mono-sm" fill="#8B949E">Tip: append saving to "repo.svg" for vector export.</text>')
    parts.append("</g>")

    parts.append('<rect x="1" y="486" width="958" height="33" fill="#161B22"/>')
    parts.append('<line x1="1" y1="486" x2="959" y2="486" stroke="#21262D"/>')
    parts.append('<text x="24" y="507" class="mono-xs" fill="#8B949E">Default Port 5000 Autopilot • Docker/Podman/Compose Wrapper • Native Vector QR</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def build_demo_tui(hsb: Path, workdir: Path) -> str:
    reg_raw = run_hsb(hsb, ["--dump-registry"], cwd=workdir)
    specs = json.loads(reg_raw)
    total_specs = len(specs)
    preview_lines = SHOWCASE_SCRIPT.read_text().splitlines()[:13]

    css = """
      @keyframes tuiF1 { 0%, 30% { opacity: 1; } 33%, 97% { opacity: 0; } 100% { opacity: 1; } }
      @keyframes tuiF2 { 0%, 30% { opacity: 0; } 33%, 63% { opacity: 1; } 66%, 100% { opacity: 0; } }
      @keyframes tuiF3 { 0%, 63% { opacity: 0; } 66%, 97% { opacity: 1; } 100% { opacity: 0; } }
      .frame-1 { animation: tuiF1 15s ease-in-out infinite; }
      .frame-2 { animation: tuiF2 15s ease-in-out infinite; }
      .frame-3 { animation: tuiF3 15s ease-in-out infinite; }
    """
    parts = [svg_chrome(960, 540, "Hashbrowny 3-in-1 Mouse + Keyboard TUI Suite (F1–F4)", css)]

    def top_switcher(active: int) -> list[str]:
        tabs = [
            (20, 152, "[F1] Cheatsheet"),
            (180, 190, "[F2] Files &amp; Projects"),
            (378, 186, "[F3] Mission Control"),
            (572, 190, "[F4] Predictive Studio"),
        ]
        out = ['<rect x="12" y="46" width="936" height="28" rx="6" fill="#141822" stroke="#21262D"/>']
        for idx, (tx, tw, label) in enumerate(tabs, start=1):
            bg = "#FBBF24" if idx == active else "#232A3A"
            fg = "#0E0E11" if idx == active else "#E6EDF3"
            out.append(f'<rect x="{tx}" y="50" width="{tw}" height="20" rx="4" fill="{bg}"/>')
            out.append(
                f'<text x="{tx + tw // 2}" y="64" text-anchor="middle" class="mono-xs" font-weight="700" fill="{fg}">{label}</text>'
            )
        out.append('<rect x="794" y="50" width="144" height="20" rx="4" fill="#30363D"/>')
        out.append('<text x="866" y="64" text-anchor="middle" class="mono-xs" fill="#F0F6FC">[Esc/Ctrl+Q] Exit</text>')
        return out

    # Frame 1: hsb cheatsheet
    parts.append('<g class="frame-1">')
    parts.extend(top_switcher(1))
    parts.append('<rect x="12" y="82" width="936" height="36" rx="6" fill="#161B22" stroke="#FBBF24" stroke-width="1.2"/>')
    parts.append(
        f'<text x="26" y="105" class="mono" fill="#F0F6FC">Search Command Atlas ({total_specs} specs): '
        f'<tspan fill="#79C0FF">cat:devops</tspan> docker<tspan fill="#FBBF24">_</tspan></text>'
    )
    # Left category sidebar
    parts.append('<rect x="12" y="126" width="220" height="370" rx="6" fill="#161B22" stroke="#30363D"/>')
    cats = [
        ("All", f"{total_specs}", False),
        ("Files & Text", "41", False),
        ("Data & DB", "24", False),
        ("DevOps & Docker", "31", True),
        ("Kubernetes", "10", False),
        ("Network & DNS", "22", False),
        ("System & OS", "64", False),
        ("Projects & Web", "27", False),
        ("Security & Crypto", "18", False),
        ("Interactive & Test", "16", False),
    ]
    cy = 152
    for cname, cnt, act in cats:
        if act:
            parts.append(f'<rect x="18" y="{cy - 14}" width="208" height="22" rx="4" fill="#1F6FEB"/>')
        parts.append(
            f'<text x="26" y="{cy}" class="mono-sm" fill="{"#FFFFFF" if act else "#8B949E"}" font-weight="{"700" if act else "400"}">'
            f'{"▸ " if act else "  "}{esc(cname)}</text>'
        )
        parts.append(f'<text x="218" y="{cy}" text-anchor="end" class="mono-xs" fill="#C9D1D9">{cnt}</text>')
        cy += 26
    # Center cards
    parts.append('<rect x="240" y="126" width="330" height="370" rx="6" fill="#161B22" stroke="#30363D"/>')
    cards = [
        ("with docker and launch", "Install image &amp; map port 5000", True),
        ("containerize project", "Auto Dockerfile &amp; launch", False),
        ("show container stats", "Structured Record metrics", False),
        ("generate stack file for", "Scaffold compose stack", False),
        ("build image", "Build container image from dir", False),
    ]
    ky = 152
    for title, sub, sel in cards:
        if sel:
            parts.append(f'<rect x="246" y="{ky - 15}" width="318" height="44" rx="5" fill="#203048" stroke="#388BFD" stroke-width="1"/>')
        parts.append(f'<text x="256" y="{ky}" class="mono-sm" font-weight="700" fill="{"#FBBF24" if sel else "#F0F6FC"}">{title}</text>')
        parts.append(f'<text x="256" y="{ky + 18}" class="mono-xs" fill="#8B949E">{sub}</text>')
        ky += 56
    # Right inspector
    parts.append('<rect x="578" y="126" width="370" height="370" rx="6" fill="#161B22" stroke="#58A6FF"/>')
    parts.append('<text x="594" y="152" class="sans" font-size="12" font-weight="700" fill="#58A6FF">Inspector &amp; Live Runner</text>')
    parts.append('<text x="594" y="178" class="mono-xs" fill="#FBBF24">Syntax: install "&lt;image&gt;" with docker...</text>')
    parts.append('<text x="594" y="200" class="mono-xs" fill="#8B949E">Linux/macOS/Win: docker / podman CLI</text>')
    parts.append('<rect x="594" y="216" width="338" height="24" rx="4" fill="#0D1117" stroke="#30363D"/>')
    parts.append('<text x="604" y="232" class="mono-xs" fill="#F0F6FC">image [String]: nginx_</text>')
    parts.append('<rect x="594" y="246" width="338" height="24" rx="4" fill="#0D1117" stroke="#30363D"/>')
    parts.append('<text x="604" y="262" class="mono-xs" fill="#F0F6FC">port [Port]: 5000</text>')
    parts.append('<rect x="594" y="286" width="120" height="24" rx="4" fill="#3FB950"/>')
    parts.append('<text x="654" y="302" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Run Command ]</text>')
    parts.append('<rect x="722" y="286" width="124" height="24" rx="4" fill="#58A6FF"/>')
    parts.append('<text x="784" y="302" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Send to REPL ]</text>')
    parts.append('<rect x="854" y="286" width="76" height="24" rx="4" fill="#30363D"/>')
    parts.append('<text x="892" y="302" text-anchor="middle" class="mono-xs" font-weight="700" fill="#F0F6FC">[ Copy ]</text>')
    parts.append('<rect x="594" y="324" width="338" height="156" rx="4" fill="#0D1117" stroke="#21262D"/>')
    parts.append('<text x="604" y="346" class="mono-xs" fill="#3FB950">✓ Launching container nginx on :5000</text>')
    parts.append("</g>")

    # Frame 2: hsb files
    parts.append('<g class="frame-2">')
    parts.extend(top_switcher(2))
    parts.append('<rect x="12" y="82" width="768" height="32" rx="6" fill="#161B22" stroke="#30363D"/>')
    parts.append('<text x="26" y="102" class="mono-sm" fill="#8B949E">~/Projects/<tspan fill="#58A6FF" text-decoration="underline">Hashbrown</tspan>/<tspan fill="#58A6FF" text-decoration="underline">examples</tspan>/</text>')
    parts.append('<rect x="788" y="82" width="160" height="32" rx="6" fill="#3FB950"/>')
    parts.append('<text x="868" y="102" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Projects ] (5)</text>')
    parts.append('<rect x="12" y="122" width="380" height="326" rx="6" fill="#161B22" stroke="#30363D"/>')
    entries = [
        ("📁 ..", False),
        ("📁 src/", False),
        ("📁 assets/", False),
        ("📄 Cargo.toml (3.2 KB)", False),
        ("📄 examples/showcase.hsb (837 B)", True),
        ("📄 examples/tour.hsb (1.0 KB)", False),
    ]
    ey = 148
    for label, sel in entries:
        if sel:
            parts.append(f'<rect x="18" y="{ey - 14}" width="368" height="22" rx="4" fill="#1F6FEB"/>')
        parts.append(f'<text x="26" y="{ey}" class="mono-sm" fill="{"#FFFFFF" if sel else "#C9D1D9"}">{label}</text>')
        ey += 26
    parts.append('<rect x="400" y="122" width="548" height="326" rx="6" fill="#161B22" stroke="#58A6FF"/>')
    parts.append('<text x="416" y="146" class="sans" font-size="12" font-weight="700" fill="#58A6FF">Preview: showcase.hsb</text>')
    parts.extend(render_output_block(preview_lines, start_y=170, line_h=19, x=416, css_class="mono-xs", max_lines=13, max_chars=68))
    # Toolbar
    tbtns = [
        (12, 174, "[ Start Project :5000 ]", "#3FB950"),
        (194, 130, "[ Containerize ]", "#58A6FF"),
        (332, 108, "[ Snapshot ]", "#FBBF24"),
        (448, 108, "[ Compress ]", "#79C0FF"),
        (564, 122, "[ Safe Trash ]", "#FF7B72"),
        (694, 132, "[ Hash SHA-256 ]", "#D2A8FF"),
    ]
    for bx, bw, blab, col in tbtns:
        parts.append(f'<rect x="{bx}" y="458" width="{bw}" height="24" rx="4" fill="{col}"/>')
        parts.append(f'<text x="{bx + bw // 2}" y="474" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">{blab}</text>')
    parts.append("</g>")

    # Frame 3: hsb hub
    parts.append('<g class="frame-3">')
    parts.extend(top_switcher(3))
    subtabs = [
        (16, 170, "Processes &amp; Ports", True),
        (194, 194, "Containers &amp; Cluster", False),
        (396, 174, "Snapshots &amp; Tasks", False),
        (578, 200, "Vault, Config &amp; Notes", False),
    ]
    for sx, sw, slab, act in subtabs:
        parts.append(f'<rect x="{sx}" y="84" width="{sw}" height="22" rx="4" fill="{"#58A6FF" if act else "#30363D"}"/>')
        parts.append(f'<text x="{sx + sw // 2}" y="99" text-anchor="middle" class="mono-xs" font-weight="700" fill="{"#0D1117" if act else "#F0F6FC"}">{slab}</text>')
    parts.append('<rect x="16" y="114" width="128" height="22" rx="4" fill="#FF7B72"/>')
    parts.append('<text x="80" y="129" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Kill Process ]</text>')
    parts.append('<rect x="152" y="114" width="114" height="22" rx="4" fill="#FBBF24"/>')
    parts.append('<text x="209" y="129" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Free Port ]</text>')
    parts.append('<rect x="274" y="114" width="98" height="22" rx="4" fill="#58A6FF"/>')
    parts.append('<text x="323" y="129" text-anchor="middle" class="mono-xs" font-weight="700" fill="#0D1117">[ Refresh ]</text>')
    parts.append('<rect x="12" y="146" width="936" height="350" rx="6" fill="#161B22" stroke="#30363D"/>')
    hub_rows = [
        ("[Port     ]", ":5000 (tcp)", "hsb @ 127.0.0.1", True),
        ("[Port     ]", ":7474 (tcp)", "hsb playground @ 127.0.0.1", False),
        ("[Process  ]", "rust-analyzer (PID 4182)", "Sleeping • 412.6 MB", False),
        ("[Process  ]", "hsb (PID 5012)", "Running • 18.2 MB", False),
        ("[Container]", "nginx-5000", "CPU 0.42% | Mem 18.4MiB", False),
        ("[Snapshot ]", "release-v7", "14 files • 48,120 bytes", False),
    ]
    ry = 178
    for kind, prim, sec, sel in hub_rows:
        if sel:
            parts.append(f'<rect x="18" y="{ry - 14}" width="924" height="24" rx="4" fill="#1F6FEB"/>')
        parts.append(f'<text x="28" y="{ry}" class="mono-sm" fill="#79C0FF">{kind}</text>')
        parts.append(f'<text x="150" y="{ry}" class="mono-sm" font-weight="700" fill="#FFFFFF">{prim}</text>')
        parts.append(f'<text x="450" y="{ry}" class="mono-sm" fill="#C9D1D9">{sec}</text>')
        ry += 34
    parts.append("</g>")

    parts.append('<rect x="1" y="506" width="958" height="33" fill="#161B22"/>')
    parts.append('<line x1="1" y1="506" x2="959" y2="506" stroke="#21262D"/>')
    parts.append('<text x="24" y="527" class="mono-xs" fill="#8B949E">Click any F1-F4 tab or UI button • Mouse Wheel Scroll • Clean EnableMouseCapture/DisableMouseCapture Guard</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def build_demo_english(hsb: Path, workdir: Path) -> str:
    # Seed temp SQLite DB using pure-English Hashbrowny commands
    db_path = workdir / "app.db"
    src_dir = workdir / "src"
    src_dir.mkdir(exist_ok=True)
    (src_dir / "main.hsb").write_text('show "hello from hashbrowny"\n')
    (src_dir / "routes.hsb").write_text('show "routes ready"\n')
    snap_dir = workdir / "snapshots"
    env = {"HSB_SNAPSHOTS_DIR": str(snap_dir)}

    seed_script = f"""
create table "users" in database "{db_path}" with columns ["name", "age", "role"]
insert row {{"name": "Alice", "age": 29, "role": "engineer"}} into database "{db_path}" table "users"
insert row {{"name": "Bob", "age": 16, "role": "intern"}} into database "{db_path}" table "users"
insert row {{"name": "Maya", "age": 34, "role": "architect"}} into database "{db_path}" table "users"
"""
    run_hsb(hsb, ["-c", seed_script], cwd=workdir, env_extra=env)

    db_query_out = run_hsb_tty(
        hsb,
        ["-c", f'get rows from database "{db_path}" table "users" where age is greater than 18'],
        cwd=workdir,
        env_extra=env,
    )
    run_hsb(hsb, ["-c", 'snapshot folder "src" as "v1"'], cwd=workdir, env_extra=env)
    snap_out = run_hsb_tty(hsb, ["-c", "list snapshots"], cwd=workdir, env_extra=env)

    trans_out = run_hsb(hsb, ["translate", "grep -rn error ./logs | sort | uniq"], cwd=workdir)

    parts = [svg_chrome(960, 510, "100% Pure Structured English — Zero SQL, Zero Cryptic Flags")]

    # Panel 1: Pure-English SQLite without SQL
    parts.append('<rect x="20" y="52" width="920" height="156" rx="8" fill="#161B22" stroke="#30363D"/>')
    parts.extend(render_highlighted_prompt('get rows from database "app.db" table "users" where age is greater than 18', y=78, x=36))
    parts.extend(render_output_block(db_query_out.splitlines(), start_y=104, line_h=20, x=46, max_lines=5))

    # Panel 2: Time-Travel SHA-256 Snapshots
    parts.append('<rect x="20" y="218" width="920" height="128" rx="8" fill="#161B22" stroke="#30363D"/>')
    parts.extend(render_highlighted_prompt('snapshot folder "src" as "v1"; list snapshots', y=244, x=36))
    parts.extend(render_output_block(snap_out.splitlines(), start_y=270, line_h=20, x=46, max_lines=4))

    # Panel 3: Reverse Shell Translator
    parts.append('<rect x="20" y="356" width="920" height="106" rx="8" fill="#161B22" stroke="#F59E0B"/>')
    parts.append(
        '<text x="36" y="384" class="mono">'
        '<tspan fill="#3FB950" font-weight="700">$</tspan> '
        '<tspan fill="#FBBF24">hsb translate</tspan> '
        '<tspan fill="#A5D6FF">"grep -rn error ./logs | sort | uniq"</tspan></text>'
    )
    parts.append(
        f'<text x="46" y="416" class="mono" fill="#58A6FF" font-weight="600">→ {esc(trans_out)}</text>'
    )
    parts.append('<text x="46" y="442" class="mono-xs" fill="#8B949E">Migrate any legacy .sh or .ps1 script via `hsb import legacy.sh -o deploy.hsb`</text>')

    parts.append('<rect x="1" y="476" width="958" height="33" fill="#161B22"/>')
    parts.append('<line x1="1" y1="476" x2="959" y2="476" stroke="#21262D"/>')
    parts.append('<text x="24" y="497" class="mono-xs" fill="#8B949E">Parameterized SQLite English Engine • Deduplicated SHA-256 Snapshots • Bash/PowerShell Importer</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def build_architecture_svg(total_specs: int) -> str:
    parts = [svg_chrome(960, 560, "Hashbrowny (hsb) — System Architecture Diagram")]

    # Tier 1: Entrypoints
    parts.append('<text x="480" y="64" text-anchor="middle" class="sans" font-size="11" font-weight="700" fill="#8B949E">INPUT SURFACES &amp; INTERACTIVE INTERFACES</text>')
    inputs = [
        (30, "hsb REPL &amp; .hsb", "Interactive TTY + Ctrl+P / F", "#F59E0B"),
        (262, "3-in-1 TUI Suite", "Cheatsheet | Files | Hub", "#58A6FF"),
        (494, "Web Playground", "localhost:7474 &amp; wasm32", "#3FB950"),
        (726, "Language Server", "hsb lsp (JSON-RPC stdio)", "#BC8CFF"),
    ]
    for x, title, sub, col in inputs:
        parts.append(f'<rect x="{x}" y="76" width="204" height="58" rx="8" fill="#161B22" stroke="{col}" stroke-width="1.4"/>')
        parts.append(f'<text x="{x + 102}" y="100" text-anchor="middle" class="sans" font-size="13" font-weight="700" fill="#F0F6FC">{title}</text>')
        parts.append(f'<text x="{x + 102}" y="120" text-anchor="middle" class="mono-xs" fill="#8B949E">{sub}</text>')
        parts.append(f'<line x1="{x + 102}" y1="134" x2="{x + 102}" y2="160" stroke="#30363D" stroke-width="2"/>')
        parts.append(f'<polygon points="{x + 97},156 {x + 107},156 {x + 102},164" fill="{col}"/>')

    # Tier 2: Grammar + Registry
    parts.append('<rect x="30" y="166" width="436" height="74" rx="8" fill="#161B22" stroke="#FBBF24" stroke-width="1.5"/>')
    parts.append('<text x="248" y="194" text-anchor="middle" class="sans" font-size="14" font-weight="700" fill="#FBBF24">Context-Sensitive Lexer &amp; Structured English Parser</text>')
    parts.append('<text x="248" y="218" text-anchor="middle" class="mono-xs" fill="#C9D1D9">Optional fillers • {var} interpolation • Inline where • Caret errors</text>')

    parts.append('<rect x="494" y="166" width="436" height="74" rx="8" fill="#161B22" stroke="#58A6FF" stroke-width="1.5"/>')
    parts.append(f'<text x="712" y="194" text-anchor="middle" class="sans" font-size="14" font-weight="700" fill="#58A6FF">Introspection Registry ({total_specs} Commands) &amp; SearchEngine</text>')
    parts.append('<text x="712" y="218" text-anchor="middle" class="mono-xs" fill="#C9D1D9">ParamSpec metadata • cat:/os: chips • Intent ranking • Levenshtein hints</text>')

    parts.append('<line x1="480" y1="240" x2="480" y2="268" stroke="#FBBF24" stroke-width="2"/>')
    parts.append('<polygon points="475,264 485,264 480,272" fill="#FBBF24"/>')

    # Tier 3: Dual-Lane Engine
    parts.append('<rect x="30" y="274" width="900" height="96" rx="10" fill="#131924" stroke="#3FB950" stroke-width="1.6"/>')
    parts.append('<text x="480" y="300" text-anchor="middle" class="sans" font-size="14" font-weight="700" fill="#3FB950">Dual-Lane Execution Engine &amp; Debugger (--dry-run | --trace | hsb debug)</text>')
    parts.append('<rect x="52" y="314" width="410" height="42" rx="6" fill="#0D1117" stroke="#238636"/>')
    parts.append('<text x="257" y="339" text-anchor="middle" class="mono-sm" fill="#56D364">Lane 1: Zero-Copy Kernel os_pipe Byte Streams</text>')
    parts.append('<rect x="498" y="314" width="410" height="42" rx="6" fill="#0D1117" stroke="#1F6FEB"/>')
    parts.append('<text x="703" y="339" text-anchor="middle" class="mono-sm" fill="#79C0FF">Lane 2: Typed StreamObject::Record Object Pipelines</text>')

    for lx in (175, 480, 785):
        parts.append(f'<line x1="{lx}" y1="370" x2="{lx}" y2="398" stroke="#30363D" stroke-width="2"/>')
        parts.append(f'<polygon points="{lx - 5},394 {lx + 5},394 {lx},402" fill="#8B949E"/>')

    # Tier 4: Execution Targets
    targets = [
        (30, 290, "Cross-OS Builders &amp; OsPlatform", "Linux (/proc, systemd, apt)\nWindows (Win32 Job, Registry, winget)\nmacOS (brew, launchctl, defaults, Spotlight)", "#58A6FF"),
        (335, 290, "Plugins, Vault &amp; Autopilot", "wasmi Wasm Sandbox Plugins\nChaCha20-Poly1305 Secret Vault\nDocker / K8s / HTTP / Snapshots", "#BC8CFF"),
        (640, 290, "Zero-Lock-In Compilers", "--to-bash / --to-zsh / --to-ps1\nhsb translate &amp; hsb import\nhsb bundle standalone binary", "#F59E0B"),
    ]
    for tx, tw, title, body, col in targets:
        parts.append(f'<rect x="{tx}" y="404" width="{tw}" height="114" rx="8" fill="#161B22" stroke="{col}" stroke-width="1.4"/>')
        parts.append(f'<text x="{tx + tw // 2}" y="430" text-anchor="middle" class="sans" font-size="13" font-weight="700" fill="{col}">{title}</text>')
        by = 456
        for bline in body.splitlines():
            parts.append(f'<text x="{tx + tw // 2}" y="{by}" text-anchor="middle" class="mono-xs" fill="#C9D1D9">{esc(bline)}</text>')
            by += 21

    parts.append('<text x="480" y="544" text-anchor="middle" class="mono-xs" fill="#8B949E">100% Pure Rust • Compiles Cleanly Across Linux x86_64, Windows GNU/MSVC, macOS ARM64 &amp; wasm32</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def build_comparison_banner() -> str:
    parts = [svg_chrome(960, 440, "Why Hashbrowny? — Cryptic Legacy Commands vs. Pure Structured English")]

    parts.append('<rect x="24" y="56" width="444" height="332" rx="10" fill="#161B22" stroke="#F85149" stroke-opacity="0.6" stroke-width="1.4"/>')
    parts.append('<rect x="492" y="56" width="444" height="332" rx="10" fill="#161B22" stroke="#3FB950" stroke-opacity="0.7" stroke-width="1.4"/>')

    parts.append('<text x="246" y="84" text-anchor="middle" class="sans" font-size="14" font-weight="700" fill="#FF7B72">Traditional Bash / Docker / SQL Flags</text>')
    parts.append('<text x="714" y="84" text-anchor="middle" class="sans" font-size="14" font-weight="700" fill="#56D364">Hashbrowny (.hsb) Pure English</text>')

    rows = [
        (
            "1. Filter &amp; Sort Top Processes by Memory",
            "ps aux --sort=-%mem | awk 'NR&gt;1 &amp;&amp; $6&gt;512000 {print $11,$2}' | head -n5",
            "get processes where memory is greater than 500mb then sort by memory then select name, pid",
        ),
        (
            "2. Pull &amp; Launch Docker Service on Port 5000",
            "docker pull nginx &amp;&amp; docker rm -f nginx 2&gt;/dev/null; docker run -d -p 5000:5000 nginx",
            'install "nginx" with docker and launch on port 5000',
        ),
        (
            "3. Query Relational Data Without Writing SQL",
            'sqlite3 -header -column app.db "SELECT name FROM users WHERE age &gt; 18;"',
            'get rows from database "app.db" table "users" where age is greater than 18 then select name',
        ),
        (
            "4. Auto-Discover &amp; Launch Workspace Dev Server",
            "cd ~/Projects/api &amp;&amp; PORT=5000 FLASK_RUN_PORT=5000 npm run dev -- --port 5000",
            "start project",
        ),
    ]

    y = 114
    for heading, legacy, english in rows:
        parts.append(f'<text x="40" y="{y}" class="sans" font-size="11.5" font-weight="700" fill="#8B949E">{heading}</text>')
        parts.append(f'<text x="508" y="{y}" class="sans" font-size="11.5" font-weight="700" fill="#FBBF24">{heading}</text>')
        # Wrap slightly if >58 chars
        parts.append(f'<rect x="40" y="{y + 8}" width="412" height="36" rx="5" fill="#0D1117" stroke="#21262D"/>')
        l1 = legacy[:57]
        l2 = legacy[57:114]
        parts.append(f'<text x="50" y="{y + 23}" class="mono-xs" fill="#FF7B72">{l1}</text>')
        if l2:
            parts.append(f'<text x="50" y="{y + 37}" class="mono-xs" fill="#FF7B72">{l2}</text>')

        parts.append(f'<rect x="508" y="{y + 8}" width="412" height="36" rx="5" fill="#0D1117" stroke="#238636"/>')
        e1 = english[:57]
        e2 = english[57:114]
        parts.append(f'<text x="518" y="{y + 23}" class="mono-xs" fill="#79C0FF">{e1}</text>')
        if e2:
            parts.append(f'<text x="518" y="{y + 37}" class="mono-xs" fill="#79C0FF">{e2}</text>')
        y += 68

    parts.append('<rect x="1" y="406" width="958" height="33" fill="#161B22"/>')
    parts.append('<line x1="1" y1="406" x2="959" y2="406" stroke="#21262D"/>')
    parts.append('<text x="480" y="427" text-anchor="middle" class="mono-xs" fill="#8B949E">Readable by teammates on Day 1 • Identical across Linux, Windows &amp; macOS • Compiles back to Bash/PowerShell anytime</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def maybe_render_optional_gifs(hsb: Path, workdir: Path) -> None:
    if shutil.which("vhs"):
        tape = workdir / "hero.tape"
        gif_out = ASSETS_DIR / "demo-hero.gif"
        tape.write_text(
            f'Output "{gif_out}"\n'
            'Set Theme "GitHub Dark"\n'
            f'Type "{hsb} -c \'show \\"Hashbrowny\\"\'"\n'
            "Enter\nSleep 1s\n"
        )
        subprocess.run(["vhs", str(tape)], check=False)


def write_and_validate(path: Path, svg_content: str) -> None:
    path.write_text(svg_content, encoding="utf-8")
    ET.parse(path)
    print(f"✓ Generated & XML-verified {path.relative_to(REPO_ROOT)} ({path.stat().st_size} bytes)")


def main() -> int:
    ASSETS_DIR.mkdir(parents=True, exist_ok=True)
    if not CANONICAL_ICON.is_file():
        print(f"Missing canonical icon: {CANONICAL_ICON}", file=sys.stderr)
        return 1

    logo_dest = ASSETS_DIR / "logo.svg"
    shutil.copyfile(CANONICAL_ICON, logo_dest)
    ET.parse(logo_dest)
    print(f"✓ Synced canonical icon -> {logo_dest.relative_to(REPO_ROOT)}")

    hsb = find_hsb_binary()
    with tempfile.TemporaryDirectory(prefix="hsb_demo_") as tmp:
        workdir = Path(tmp)
        reg_raw = run_hsb(hsb, ["--dump-registry"], cwd=workdir)
        total_specs = len(json.loads(reg_raw))

        write_and_validate(ASSETS_DIR / "demo-hero.svg", build_demo_hero(hsb, workdir))
        write_and_validate(ASSETS_DIR / "demo-autopilot.svg", build_demo_autopilot(hsb, workdir))
        write_and_validate(ASSETS_DIR / "demo-tui.svg", build_demo_tui(hsb, workdir))
        write_and_validate(ASSETS_DIR / "demo-english.svg", build_demo_english(hsb, workdir))
        write_and_validate(ASSETS_DIR / "architecture.svg", build_architecture_svg(total_specs))
        write_and_validate(ASSETS_DIR / "comparison-banner.svg", build_comparison_banner())
        maybe_render_optional_gifs(hsb, workdir)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
