#!/usr/bin/env python3
"""
scripts/record_media.py — Authentic Terminal Video & Screenshot Capture for Hashbrowny (`hsb`)

Spawns the compiled `target/release/hsb` binary inside real Linux PTYs (`pty.openpty`),
emulates VT100/xterm Alternate Screen + 24-bit TrueColor ANSI SGR sequences, renders
grid-aligned Cairo/Pango frames using JetBrains Mono + Noto Color Emoji, encodes real
H.264 MP4, VP9 WebM, and animated WebP recordings via FFmpeg, and captures a live
Firefox headless screenshot of `hsb playground`.
"""

from __future__ import annotations

import codecs
import dataclasses
import fcntl
import math
import os
import pty
import select
import shutil
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unicodedata
from pathlib import Path

import cairo
import gi

gi.require_version("Pango", "1.0")
gi.require_version("PangoCairo", "1.0")
from gi.repository import Pango, PangoCairo  # noqa: E402
from PIL import Image  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parent.parent
ASSETS_DIR = REPO_ROOT / "assets"
VIDEOS_DIR = ASSETS_DIR / "videos"
SHOTS_DIR = ASSETS_DIR / "screenshots"

DEFAULT_FG = (230, 237, 243)
DEFAULT_BG = (14, 17, 22)
OUTER_BG = (9, 11, 14)
CHROME_BG = (22, 25, 32)
BORDER_COL = (38, 42, 51)

ANSI_16 = [
    (22, 27, 34),     # 0 black
    (247, 118, 142),  # 1 red
    (115, 218, 202),  # 2 green
    (224, 175, 104),  # 3 yellow
    (122, 162, 247),  # 4 blue
    (187, 154, 247),  # 5 magenta
    (125, 207, 255),  # 6 cyan
    (201, 209, 217),  # 7 white
    (92, 99, 112),    # 8 bright black / gray
    (255, 123, 114),  # 9 bright red
    (86, 211, 100),   # 10 bright green
    (251, 191, 36),   # 11 bright yellow
    (121, 192, 255),  # 12 bright blue
    (210, 168, 255),  # 13 bright magenta
    (165, 214, 255),  # 14 bright cyan
    (250, 250, 250),  # 15 bright white
]

BOX_LINES = {
    "─": (True, True, False, False),
    "━": (True, True, False, False),
    "│": (False, False, True, True),
    "┃": (False, False, True, True),
    "┌": (False, True, False, True),
    "┏": (False, True, False, True),
    "╭": (False, True, False, True),
    "┐": (True, False, False, True),
    "┓": (True, False, False, True),
    "╮": (True, False, False, True),
    "└": (False, True, True, False),
    "┗": (False, True, True, False),
    "╰": (False, True, True, False),
    "┘": (True, False, True, False),
    "┛": (True, False, True, False),
    "╯": (True, False, True, False),
    "├": (False, True, True, True),
    "┣": (False, True, True, True),
    "┤": (True, False, True, True),
    "┫": (True, False, True, True),
    "┬": (True, True, False, True),
    "┳": (True, True, False, True),
    "┴": (True, True, True, False),
    "┻": (True, True, True, False),
    "┼": (True, True, True, True),
    "╋": (True, True, True, True),
}


def xterm256_rgb(n: int) -> tuple[int, int, int]:
    if n < 16:
        return ANSI_16[n]
    if n < 232:
        idx = n - 16
        r = idx // 36
        g = (idx % 36) // 6
        b = idx % 6
        lut = [0, 95, 135, 175, 215, 255]
        return (lut[r], lut[g], lut[b])
    v = 8 + (n - 232) * 10
    return (v, v, v)


def rgb_float(rgb: tuple[int, int, int]) -> tuple[float, float, float]:
    return (rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0)


@dataclasses.dataclass
class Cell:
    ch: str = " "
    fg: tuple[int, int, int] = DEFAULT_FG
    bg: tuple[int, int, int] = DEFAULT_BG
    bold: bool = False
    dim: bool = False
    underline: bool = False
    reverse: bool = False
    wide_cont: bool = False


class ScreenBuffer:
    def __init__(self, cols: int, rows: int) -> None:
        self.cols = cols
        self.rows = rows
        self.grid = [[Cell() for _ in range(cols)] for _ in range(rows)]
        self.cx = 0
        self.cy = 0
        self.saved_cx = 0
        self.saved_cy = 0
        self.scroll_top = 0
        self.scroll_bottom = rows - 1

    def blank_cell(self, fg=DEFAULT_FG, bg=DEFAULT_BG) -> Cell:
        return Cell(" ", fg=fg, bg=bg)

    def clear_all(self, fg=DEFAULT_FG, bg=DEFAULT_BG) -> None:
        self.grid = [[self.blank_cell(fg, bg) for _ in range(self.cols)] for _ in range(self.rows)]

    def scroll_up(self, n: int = 1, fg=DEFAULT_FG, bg=DEFAULT_BG) -> None:
        for _ in range(n):
            self.grid.pop(self.scroll_top)
            self.grid.insert(
                self.scroll_bottom,
                [self.blank_cell(fg, bg) for _ in range(self.cols)],
            )

    def scroll_down(self, n: int = 1, fg=DEFAULT_FG, bg=DEFAULT_BG) -> None:
        for _ in range(n):
            self.grid.pop(self.scroll_bottom)
            self.grid.insert(
                self.scroll_top,
                [self.blank_cell(fg, bg) for _ in range(self.cols)],
            )


class VirtualTerminal:
    """VT100/xterm ANSI emulator handling primary + alternate screen buffers."""

    def __init__(self, cols: int, rows: int, responder=None) -> None:
        self.cols = cols
        self.rows = rows
        self.primary = ScreenBuffer(cols, rows)
        self.alternate = ScreenBuffer(cols, rows)
        self.active = self.primary
        self.fg = DEFAULT_FG
        self.bg = DEFAULT_BG
        self.bold = False
        self.dim = False
        self.underline = False
        self.reverse = False
        self.cursor_visible = True
        self.state = "NORMAL"
        self.esc_buf = ""
        self.responder = responder

    def feed(self, text: str) -> None:
        i = 0
        n = len(text)
        while i < n:
            ch = text[i]
            if self.state == "NORMAL":
                if ch == "\x1b":
                    self.state = "ESC"
                    self.esc_buf = ""
                elif ch == "\r":
                    self.active.cx = 0
                elif ch == "\n" or ch == "\x0b" or ch == "\x0c":
                    self._linefeed()
                elif ch == "\b":
                    self.active.cx = max(0, self.active.cx - 1)
                elif ch == "\t":
                    self.active.cx = min(self.cols - 1, ((self.active.cx // 8) + 1) * 8)
                elif ch == "\x07":
                    pass
                elif ord(ch) >= 32:
                    self._put_char(ch)
            elif self.state == "ESC":
                if ch == "[":
                    self.state = "CSI"
                    self.esc_buf = ""
                elif ch == "]":
                    self.state = "OSC"
                    self.esc_buf = ""
                elif ch == "(":
                    self.state = "CHARSET"
                elif ch in ("7",):
                    self.active.saved_cx = self.active.cx
                    self.active.saved_cy = self.active.cy
                    self.state = "NORMAL"
                elif ch in ("8",):
                    self.active.cx = self.active.saved_cx
                    self.active.cy = self.active.saved_cy
                    self.state = "NORMAL"
                else:
                    self.state = "NORMAL"
            elif self.state == "CHARSET":
                self.state = "NORMAL"
            elif self.state == "OSC":
                if ch == "\x07":
                    self.state = "NORMAL"
                elif ch == "\x1b" and i + 1 < n and text[i + 1] == "\\":
                    i += 1
                    self.state = "NORMAL"
            elif self.state == "CSI":
                if "\x40" <= ch <= "\x7e":
                    self._handle_csi(self.esc_buf, ch)
                    self.state = "NORMAL"
                else:
                    self.esc_buf += ch
            i += 1

    def _linefeed(self) -> None:
        buf = self.active
        if buf.cy == buf.scroll_bottom:
            buf.scroll_up(1, DEFAULT_FG, DEFAULT_BG)
        else:
            buf.cy = min(self.rows - 1, buf.cy + 1)

    def _put_char(self, ch: str) -> None:
        buf = self.active
        # Handle Unicode variation selectors (zero width)
        if unicodedata.combining(ch) or ch in ("\ufe0f", "\ufe0e", "\u200d"):
            return
        w = 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1
        if buf.cx >= self.cols:
            buf.cx = 0
            self._linefeed()
        if w == 2 and buf.cx == self.cols - 1:
            buf.grid[buf.cy][buf.cx] = Cell(" ", self.fg, self.bg)
            buf.cx = 0
            self._linefeed()
        buf.grid[buf.cy][buf.cx] = Cell(
            ch=ch,
            fg=self.fg,
            bg=self.bg,
            bold=self.bold,
            dim=self.dim,
            underline=self.underline,
            reverse=self.reverse,
            wide_cont=False,
        )
        buf.cx += 1
        if w == 2 and buf.cx < self.cols:
            buf.grid[buf.cy][buf.cx] = Cell(" ", self.fg, self.bg, wide_cont=True)
            buf.cx += 1

    def _handle_csi(self, raw_params: str, final: str) -> None:
        private = raw_params.startswith("?")
        clean = raw_params.lstrip("?>=<! ")
        params = [int(p) if p.isdigit() else 0 for p in clean.split(";")] if clean else []

        buf = self.active

        if private:
            if final in ("h", "l"):
                enable = final == "h"
                for p in params:
                    if p in (1049, 47, 1047):
                        if enable:
                            self.alternate.clear_all()
                            self.alternate.cx = 0
                            self.alternate.cy = 0
                            self.active = self.alternate
                        else:
                            self.active = self.primary
                    elif p == 25:
                        self.cursor_visible = enable
            return

        p0 = params[0] if len(params) >= 1 else 0
        p1 = params[1] if len(params) >= 2 else 0

        if final in ("H", "f"):
            row = (p0 or 1) - 1
            col = (p1 or 1) - 1
            buf.cy = max(0, min(self.rows - 1, row))
            buf.cx = max(0, min(self.cols - 1, col))
        elif final == "A":
            buf.cy = max(0, buf.cy - (p0 or 1))
        elif final == "B":
            buf.cy = min(self.rows - 1, buf.cy + (p0 or 1))
        elif final == "C":
            buf.cx = min(self.cols - 1, buf.cx + (p0 or 1))
        elif final == "D":
            buf.cx = max(0, buf.cx - (p0 or 1))
        elif final == "E":
            buf.cy = min(self.rows - 1, buf.cy + (p0 or 1))
            buf.cx = 0
        elif final == "F":
            buf.cy = max(0, buf.cy - (p0 or 1))
            buf.cx = 0
        elif final == "G":
            buf.cx = max(0, min(self.cols - 1, (p0 or 1) - 1))
        elif final == "d":
            buf.cy = max(0, min(self.rows - 1, (p0 or 1) - 1))
        elif final == "J":
            mode = p0
            if mode in (2, 3):
                buf.clear_all(self.fg, self.bg)
            elif mode == 0:
                for x in range(buf.cx, self.cols):
                    buf.grid[buf.cy][x] = Cell(" ", self.fg, self.bg)
                for y in range(buf.cy + 1, self.rows):
                    for x in range(self.cols):
                        buf.grid[y][x] = Cell(" ", self.fg, self.bg)
            elif mode == 1:
                for y in range(0, buf.cy):
                    for x in range(self.cols):
                        buf.grid[y][x] = Cell(" ", self.fg, self.bg)
                for x in range(0, buf.cx + 1):
                    buf.grid[buf.cy][x] = Cell(" ", self.fg, self.bg)
        elif final == "K":
            mode = p0
            if mode == 2:
                for x in range(self.cols):
                    buf.grid[buf.cy][x] = Cell(" ", self.fg, self.bg)
            elif mode == 0:
                for x in range(buf.cx, self.cols):
                    buf.grid[buf.cy][x] = Cell(" ", self.fg, self.bg)
            elif mode == 1:
                for x in range(0, buf.cx + 1):
                    buf.grid[buf.cy][x] = Cell(" ", self.fg, self.bg)
        elif final == "S":
            buf.scroll_up(p0 or 1, self.fg, self.bg)
        elif final == "T":
            buf.scroll_down(p0 or 1, self.fg, self.bg)
        elif final == "r":
            top = max(0, (p0 or 1) - 1)
            bot = min(self.rows - 1, (p1 or self.rows) - 1)
            if top < bot:
                buf.scroll_top = top
                buf.scroll_bottom = bot
        elif final == "s":
            buf.saved_cx, buf.saved_cy = buf.cx, buf.cy
        elif final == "u":
            buf.cx, buf.cy = buf.saved_cx, buf.saved_cy
        elif final == "n":
            if p0 == 6 and self.responder:
                self.responder(f"\x1b[{buf.cy + 1};{buf.cx + 1}R".encode())
            elif p0 == 5 and self.responder:
                self.responder(b"\x1b[0n")
        elif final == "t":
            if p0 == 18 and self.responder:
                self.responder(f"\x1b[8;{self.rows};{self.cols}t".encode())
        elif final == "c" and self.responder:
            self.responder(b"\x1b[?62;c")
        elif final == "m":
            self._handle_sgr(params if params else [0])

    def _handle_sgr(self, params: list[int]) -> None:
        i = 0
        while i < len(params):
            c = params[i]
            if c == 0:
                self.fg = DEFAULT_FG
                self.bg = DEFAULT_BG
                self.bold = False
                self.dim = False
                self.underline = False
                self.reverse = False
            elif c == 1:
                self.bold = True
            elif c == 2:
                self.dim = True
            elif c == 4:
                self.underline = True
            elif c == 7:
                self.reverse = True
            elif c in (21, 22):
                self.bold = False
                self.dim = False
            elif c == 24:
                self.underline = False
            elif c == 27:
                self.reverse = False
            elif 30 <= c <= 37:
                self.fg = ANSI_16[c - 30]
            elif c == 38:
                if i + 2 < len(params) and params[i + 1] == 5:
                    self.fg = xterm256_rgb(params[i + 2])
                    i += 2
                elif i + 4 < len(params) and params[i + 1] == 2:
                    self.fg = (params[i + 2], params[i + 3], params[i + 4])
                    i += 4
            elif c == 39:
                self.fg = DEFAULT_FG
            elif 40 <= c <= 47:
                self.bg = ANSI_16[c - 40]
            elif c == 48:
                if i + 2 < len(params) and params[i + 1] == 5:
                    self.bg = xterm256_rgb(params[i + 2])
                    i += 2
                elif i + 4 < len(params) and params[i + 1] == 2:
                    self.bg = (params[i + 2], params[i + 3], params[i + 4])
                    i += 4
            elif c == 49:
                self.bg = DEFAULT_BG
            elif 90 <= c <= 97:
                self.fg = ANSI_16[8 + (c - 90)]
            elif 100 <= c <= 107:
                self.bg = ANSI_16[8 + (c - 100)]
            i += 1


class TerminalRenderer:
    """Grid-exact Cairo + PangoCairo frame rasterizer using JetBrains Mono."""

    def __init__(self, cols: int, rows: int, title: str, font_pt: int = 13) -> None:
        self.cols = cols
        self.rows = rows
        self.title = title

        dummy = cairo.ImageSurface(cairo.FORMAT_ARGB32, 32, 32)
        ctx = cairo.Context(dummy)
        layout = PangoCairo.create_layout(ctx)
        self.font_reg = Pango.FontDescription.from_string(f"JetBrains Mono {font_pt}")
        self.font_bold = Pango.FontDescription.from_string(f"JetBrains Mono Bold {font_pt}")
        self.font_title = Pango.FontDescription.from_string("Noto Sans Semi-Bold 11")
        layout.set_font_description(self.font_reg)
        layout.set_text("M", -1)
        _, logical = layout.get_pixel_extents()

        self.cell_w = max(8, logical.width)
        self.cell_h = max(18, logical.height + 3)

        self.outer_pad = 14
        self.inner_pad_x = 16
        self.inner_pad_y = 10
        self.chrome_h = 34

        term_w = self.cols * self.cell_w + self.inner_pad_x * 2
        term_h = self.rows * self.cell_h + self.inner_pad_y * 2
        raw_w = term_w + self.outer_pad * 2
        raw_h = self.chrome_h + term_h + self.outer_pad * 2
        self.width = raw_w + (raw_w % 2)
        self.height = raw_h + (raw_h % 2)

    def render_surface(self, vt: VirtualTerminal) -> cairo.ImageSurface:
        surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, self.width, self.height)
        ctx = cairo.Context(surf)

        # Outer dark canvas
        ctx.set_source_rgb(*rgb_float(OUTER_BG))
        ctx.paint()

        wx = self.outer_pad
        wy = self.outer_pad
        ww = self.width - self.outer_pad * 2
        wh = self.height - self.outer_pad * 2
        r = 12

        # Rounded window container
        def rounded_rect(x: float, y: float, w: float, h: float, rad: float) -> None:
            ctx.new_sub_path()
            ctx.arc(x + w - rad, y + rad, rad, -math.pi / 2, 0)
            ctx.arc(x + w - rad, y + h - rad, rad, 0, math.pi / 2)
            ctx.arc(x + rad, y + h - rad, rad, math.pi / 2, math.pi)
            ctx.arc(x + rad, y + rad, rad, math.pi, 3 * math.pi / 2)
            ctx.close_path()

        rounded_rect(wx, wy, ww, wh, r)
        ctx.set_source_rgb(*rgb_float(DEFAULT_BG))
        ctx.fill_preserve()
        ctx.save()
        ctx.clip()

        # Subtle title strip
        ctx.rectangle(wx, wy, ww, self.chrome_h)
        ctx.set_source_rgb(*rgb_float(CHROME_BG))
        ctx.fill()
        ctx.move_to(wx, wy + self.chrome_h + 0.5)
        ctx.line_to(wx + ww, wy + self.chrome_h + 0.5)
        ctx.set_source_rgb(*rgb_float(BORDER_COL))
        ctx.set_line_width(1.0)
        ctx.stroke()

        # Window dots
        for dx, col in [(22, (224, 108, 117)), (42, (229, 192, 123)), (62, (152, 195, 121))]:
            ctx.arc(wx + dx, wy + self.chrome_h / 2.0, 5.5, 0, 2 * math.pi)
            ctx.set_source_rgb(*rgb_float(col))
            ctx.fill()

        # Centered title
        t_layout = PangoCairo.create_layout(ctx)
        t_layout.set_font_description(self.font_title)
        t_layout.set_text(self.title, -1)
        _, t_log = t_layout.get_pixel_extents()
        ctx.move_to(wx + (ww - t_log.width) / 2.0, wy + (self.chrome_h - t_log.height) / 2.0)
        ctx.set_source_rgb(0.55, 0.59, 0.64)
        PangoCairo.show_layout(ctx, t_layout)

        ox = wx + self.inner_pad_x
        oy = wy + self.chrome_h + self.inner_pad_y
        buf = vt.active

        # 1. Cell backgrounds
        for row_idx, row in enumerate(buf.grid):
            y = oy + row_idx * self.cell_h
            for col_idx, cell in enumerate(row):
                fg = cell.fg
                bg = cell.bg
                if cell.reverse:
                    fg, bg = bg, fg
                if bg != DEFAULT_BG:
                    ctx.rectangle(ox + col_idx * self.cell_w, y, self.cell_w + 0.6, self.cell_h + 0.6)
                    ctx.set_source_rgb(*rgb_float(bg))
                    ctx.fill()

        # 2. Geometric box-drawing, block elements & text glyphs
        p_layout = PangoCairo.create_layout(ctx)
        for row_idx, row in enumerate(buf.grid):
            y = oy + row_idx * self.cell_h
            for col_idx, cell in enumerate(row):
                if cell.wide_cont or cell.ch == " ":
                    continue
                x = ox + col_idx * self.cell_w
                fg = cell.bg if cell.reverse else cell.fg
                if cell.dim:
                    fg = (int(fg[0] * 0.62), int(fg[1] * 0.62), int(fg[2] * 0.62))

                if cell.ch in BOX_LINES:
                    left, right, up, down = BOX_LINES[cell.ch]
                    mx = x + self.cell_w / 2.0
                    my = y + self.cell_h / 2.0
                    ctx.set_source_rgb(*rgb_float(fg))
                    ctx.set_line_width(1.6 if cell.ch not in "━┃┏┓┗┛┣┫┳┻╋" else 2.4)
                    if left:
                        ctx.move_to(x, my)
                        ctx.line_to(mx, my)
                        ctx.stroke()
                    if right:
                        ctx.move_to(mx, my)
                        ctx.line_to(x + self.cell_w, my)
                        ctx.stroke()
                    if up:
                        ctx.move_to(mx, y)
                        ctx.line_to(mx, my)
                        ctx.stroke()
                    if down:
                        ctx.move_to(mx, my)
                        ctx.line_to(mx, y + self.cell_h)
                        ctx.stroke()
                    continue

                if cell.ch in ("█", "▀", "▄", "▌", "▐"):
                    ctx.set_source_rgb(*rgb_float(fg))
                    if cell.ch == "█":
                        ctx.rectangle(x, y, self.cell_w + 0.3, self.cell_h + 0.3)
                    elif cell.ch == "▀":
                        ctx.rectangle(x, y, self.cell_w + 0.3, self.cell_h / 2.0 + 0.3)
                    elif cell.ch == "▄":
                        ctx.rectangle(x, y + self.cell_h / 2.0, self.cell_w + 0.3, self.cell_h / 2.0 + 0.3)
                    elif cell.ch == "▌":
                        ctx.rectangle(x, y, self.cell_w / 2.0 + 0.3, self.cell_h + 0.3)
                    elif cell.ch == "▐":
                        ctx.rectangle(x + self.cell_w / 2.0, y, self.cell_w / 2.0 + 0.3, self.cell_h + 0.3)
                    ctx.fill()
                    continue

                p_layout.set_font_description(self.font_bold if cell.bold else self.font_reg)
                p_layout.set_text(cell.ch, -1)
                ctx.move_to(x, y + 1.0)
                ctx.set_source_rgb(*rgb_float(fg))
                PangoCairo.show_layout(ctx, p_layout)

                if cell.underline:
                    ctx.rectangle(x, y + self.cell_h - 2, self.cell_w, 1.2)
                    ctx.fill()

        # 3. Terminal cursor block
        if vt.cursor_visible and 0 <= buf.cy < self.rows and 0 <= buf.cx < self.cols:
            cx_px = ox + buf.cx * self.cell_w
            cy_px = oy + buf.cy * self.cell_h
            ctx.rectangle(cx_px, cy_px + 2, max(2.2, self.cell_w * 0.22), self.cell_h - 4)
            ctx.set_source_rgba(0.98, 0.75, 0.14, 0.92)
            ctx.fill()

        ctx.restore()

        # Subtle crisp outer border
        rounded_rect(wx + 0.5, wy + 0.5, ww - 1, wh - 1, r)
        ctx.set_source_rgb(*rgb_float(BORDER_COL))
        ctx.set_line_width(1.2)
        ctx.stroke()

        return surf

    def render(self, vt: VirtualTerminal, out_png: Path) -> None:
        self.render_surface(vt).write_to_png(str(out_png))


class PtySession:
    """Drives a real child process over a Linux PTY while recording 20 FPS frames."""

    def __init__(
        self,
        argv: list[str],
        cwd: Path,
        env_extra: dict[str, str],
        cols: int,
        rows: int,
        title: str,
        frames_dir: Path,
        fps: int = 20,
        font_pt: int = 13,
    ) -> None:
        self.cols = cols
        self.rows = rows
        self.fps = fps
        self.frames_dir = frames_dir
        self.frames_dir.mkdir(parents=True, exist_ok=True)
        self.frame_idx = 0
        self.renderer = TerminalRenderer(cols, rows, title, font_pt=font_pt)

        env = os.environ.copy()
        env["TERM"] = "xterm-256color"
        env["COLORTERM"] = "truecolor"
        env.update(env_extra)

        self.master_fd, slave_fd = pty.openpty()
        winsize = struct.pack("HHHH", rows, cols, 0, 0)
        fcntl.ioctl(slave_fd, termios.TIOCSWINSZ, winsize)

        self.vt = VirtualTerminal(cols, rows, responder=self._write_master)
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.proc = subprocess.Popen(
            argv,
            cwd=str(cwd),
            env=env,
            stdin=slave_fd,
            stdout=slave_fd,
            stderr=slave_fd,
            preexec_fn=os.setsid,
            close_fds=True,
        )
        os.close(slave_fd)

    def _write_master(self, data: bytes) -> None:
        try:
            os.write(self.master_fd, data)
        except OSError:
            pass

    def drain(self, wait_s: float = 0.08) -> bool:
        got_data = False
        deadline = time.monotonic() + wait_s
        while True:
            rem = deadline - time.monotonic()
            if rem <= 0:
                break
            r, _, _ = select.select([self.master_fd], [], [], min(0.03, rem))
            if not r:
                continue
            try:
                chunk = os.read(self.master_fd, 65536)
                if not chunk:
                    break
                self.vt.feed(self.decoder.decode(chunk, final=False))
                got_data = True
                deadline = time.monotonic() + 0.06
            except OSError:
                break
        return got_data

    def wait_until_idle(self, timeout_s: float = 3.0) -> None:
        end = time.monotonic() + timeout_s
        while time.monotonic() < end:
            if not self.drain(0.12):
                break

    def emit_frames(self, count: int = 1) -> Path:
        first_path = self.frames_dir / f"frame_{self.frame_idx:05d}.png"
        self.renderer.render(self.vt, first_path)
        self.frame_idx += 1
        for _ in range(count - 1):
            next_path = self.frames_dir / f"frame_{self.frame_idx:05d}.png"
            os.link(first_path, next_path)
            self.frame_idx += 1
        return first_path

    def save_screenshot(self, dest_png: Path) -> None:
        dest_png.parent.mkdir(parents=True, exist_ok=True)
        self.renderer.render(self.vt, dest_png)
        print(f"✓ Captured screenshot -> {dest_png.relative_to(REPO_ROOT)}")

    def send_key(self, data: bytes, wait_s: float = 0.05, frames: int = 1) -> None:
        self._write_master(data)
        self.drain(wait_s)
        self.emit_frames(frames)

    def type_text(self, text: str, per_char_frames: int = 1, wait_s: float = 0.03) -> None:
        for idx, ch in enumerate(text):
            self._write_master(ch.encode("utf-8"))
            self.drain(wait_s)
            # Sample crisp frames cleanly without bloating frame count unnecessarily
            if idx % 2 == 0 or idx == len(text) - 1:
                self.emit_frames(per_char_frames)

    def hold_seconds(self, seconds: float) -> None:
        self.emit_frames(max(1, int(round(seconds * self.fps))))

    def close(self) -> None:
        try:
            self.proc.wait(timeout=1.5)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=1.5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        try:
            os.close(self.master_fd)
        except OSError:
            pass


def encode_recording(frames_dir: Path, name: str, fps: int = 20) -> None:
    pattern = str(frames_dir / "frame_%05d.png")
    mp4_out = VIDEOS_DIR / f"{name}.mp4"
    webm_out = VIDEOS_DIR / f"{name}.webm"
    webp_out = ASSETS_DIR / f"{name}.webp"

    # 1. H.264 MP4
    subprocess.run(
        [
            "ffmpeg", "-y", "-loglevel", "error",
            "-framerate", str(fps), "-i", pattern,
            "-c:v", "libopenh264", "-b:v", "2400k",
            "-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart",
            str(mp4_out),
        ],
        check=True,
    )
    # 2. VP9 WebM
    subprocess.run(
        [
            "ffmpeg", "-y", "-loglevel", "error",
            "-framerate", str(fps), "-i", pattern,
            "-c:v", "libvpx-vp9", "-crf", "26", "-b:v", "0",
            "-pix_fmt", "yuv420p", "-an",
            str(webm_out),
        ],
        check=True,
    )
    # 3. 24-bit Animated WebP (works directly via relative Markdown/<img> on GitHub!)
    subprocess.run(
        [
            "ffmpeg", "-y", "-loglevel", "error",
            "-framerate", str(fps), "-i", pattern,
            "-c:v", "libwebp_anim", "-loop", "0", "-q:v", "82", "-compression_level", "4",
            str(webp_out),
        ],
        check=True,
    )
    print(
        f"✓ Encoded {name}: MP4={mp4_out.stat().st_size // 1024}KB, "
        f"WebM={webm_out.stat().st_size // 1024}KB, WebP={webp_out.stat().st_size // 1024}KB"
    )


def find_hsb_binary() -> Path:
    rel = REPO_ROOT / "target" / "release" / "hsb"
    if rel.is_file() and os.access(rel, os.X_OK):
        return rel
    subprocess.run(["cargo", "build", "--release"], cwd=REPO_ROOT, check=True)
    return rel


def setup_sandbox(tmp: Path) -> tuple[Path, Path, dict[str, str]]:
    work = tmp / "work"
    work.mkdir()
    src = work / "src"
    src.mkdir()
    (src / "main.hsb").write_text('show "api ready"\n')
    (src / "worker.hsb").write_text('show "worker ready"\n')

    ws = tmp / "projects"
    (ws / "storefront-web").mkdir(parents=True)
    (ws / "storefront-web" / "package.json").write_text('{"name":"storefront-web","scripts":{"dev":"vite"}}\n')
    (ws / "core-engine").mkdir(parents=True)
    (ws / "core-engine" / "Cargo.toml").write_text('[package]\nname="core-engine"\nversion="0.1.0"\n')
    (ws / "analytics-api").mkdir(parents=True)
    (ws / "analytics-api" / "app.py").write_text('print("ok")\n')

    hist = tmp / "hsb_history.txt"
    search_hist = tmp / "search_history.txt"
    snaps = tmp / "snapshots"
    reg = tmp / "registry.db"
    notes = tmp / "notes.jsonl"
    vault = tmp / "vault.db"

    env = {
        "HSB_HISTORY_PATH": str(hist),
        "HSB_SEARCH_HISTORY_PATH": str(search_hist),
        "HSB_SNAPSHOTS_DIR": str(snaps),
        "HSB_REGISTRY_PATH": str(reg),
        "HSB_NOTES_PATH": str(notes),
        "HSB_VAULT_PATH": str(vault),
        "HSB_VAULT_KEY": "demo-key",
        "HSB_PROJECTS_ROOT": str(ws),
    }
    return work, ws, env


def record_demo_hero(hsb: Path, tmp: Path, work: Path, env: dict[str, str]) -> None:
    # Seed real SQLite DB in `work` via real hsb commands
    subprocess.run(
        [
            str(hsb), "-c",
            'create table "users" in database "app.db" with columns ["name", "age", "role"]\n'
            'insert row {"name": "Alice", "age": 29, "role": "engineer"} into database "app.db" table "users"\n'
            'insert row {"name": "Bob", "age": 17, "role": "intern"} into database "app.db" table "users"\n'
            'insert row {"name": "Maya", "age": 34, "role": "architect"} into database "app.db" table "users"\n'
            'insert row {"name": "Liam", "age": 24, "role": "devops"} into database "app.db" table "users"',
        ],
        cwd=str(work),
        env={**os.environ, **env},
        check=True,
        stdout=subprocess.DEVNULL,
    )

    frames = tmp / "frames_hero"
    sess = PtySession(
        argv=[str(hsb)],
        cwd=work,
        env_extra=env,
        cols=108,
        rows=28,
        title="hsb — Structured English Shell",
        frames_dir=frames,
    )
    sess.wait_until_idle(2.0)
    sess.hold_seconds(0.4)

    cmds = [
        ("get processes where memory is greater than 50mb then sort by memory then first 5 lines then select pid, name", 2.0),
        ('get rows from database "app.db" table "users" where age is greater than 18 then sort by age', 2.0),
        ('snapshot folder "src" as "v1" then list snapshots', 1.8),
        (f'{hsb} translate "grep -rn error ./logs | sort | uniq"', 2.2),
    ]
    for cmd, pause_s in cmds:
        sess.type_text(cmd, per_char_frames=1, wait_s=0.025)
        sess.send_key(b"\r", wait_s=0.25, frames=1)
        sess.wait_until_idle(2.0)
        sess.hold_seconds(pause_s)

    sess.send_key(b"\x04", wait_s=0.2, frames=1)  # Ctrl+D exit REPL cleanly
    sess.close()
    encode_recording(frames, "demo-hero")


def seed_hub_state(hsb: Path, work: Path, env: dict[str, str]) -> None:
    seed_script = """
snapshot folder "src" as "pre-deploy"
set config key "server.port" to 5000
set config key "env.mode" to "production"
save note "Verify release binary checksums" tagged "release"
save secret "api_signing_key" as "demo-secret-value"
"""
    subprocess.run(
        [str(hsb), "-c", seed_script],
        cwd=str(work),
        env={**os.environ, **env},
        check=True,
        stdout=subprocess.DEVNULL,
    )


def record_demo_cheatsheet(hsb: Path, tmp: Path, env: dict[str, str]) -> None:
    frames = tmp / "frames_cheatsheet"
    sess = PtySession(
        argv=[str(hsb), "cheatsheet"],
        cwd=REPO_ROOT,
        env_extra=env,
        cols=122,
        rows=33,
        title="hsb cheatsheet [F1] — Command Search & Live Runner",
        frames_dir=frames,
    )
    sess.wait_until_idle(2.0)
    sess.hold_seconds(0.8)

    # Filter by category chip
    sess.type_text("cat:devops", per_char_frames=2, wait_s=0.04)
    sess.hold_seconds(1.0)
    for _ in range(10):
        sess.send_key(b"\x7f", wait_s=0.02, frames=1)

    # Intent synonym search
    sess.type_text("kill port", per_char_frames=2, wait_s=0.04)
    sess.hold_seconds(1.0)
    for _ in range(9):
        sess.send_key(b"\x7f", wait_s=0.02, frames=1)

    # Live parameter editing & execution
    sess.type_text("hash text", per_char_frames=2, wait_s=0.04)
    sess.send_key(b"\x1b", wait_s=0.08, frames=2)  # close dropdown
    sess.send_key(b"\r", wait_s=0.1, frames=2)     # focus parameter field
    for _ in range(3):
        sess.send_key(b"\x7f", wait_s=0.02, frames=1)
    sess.type_text("hashbrowny", per_char_frames=2, wait_s=0.04)
    sess.send_key(b"\r", wait_s=0.25, frames=2)    # execute inside Live Output
    sess.wait_until_idle(1.2)
    sess.hold_seconds(2.0)
    sess.save_screenshot(SHOTS_DIR / "cheatsheet.png")

    sess.send_key(b"\x11", wait_s=0.15, frames=1)
    sess.close()
    encode_recording(frames, "demo-cheatsheet")


def record_demo_files(hsb: Path, tmp: Path, env: dict[str, str]) -> None:
    frames = tmp / "frames_files"
    sess = PtySession(
        argv=[str(hsb), "files"],
        cwd=REPO_ROOT,
        env_extra=env,
        cols=122,
        rows=33,
        title="hsb files [F2] — Dual-Pane File & Project Browser",
        frames_dir=frames,
    )
    sess.wait_until_idle(2.0)
    sess.hold_seconds(0.8)

    # Filter to Cargo.toml and preview + hash SHA-256
    sess.type_text("/Cargo.toml", per_char_frames=2, wait_s=0.03)
    sess.send_key(b"\r", wait_s=0.1, frames=2)
    sess.send_key(b"\x1b[B", wait_s=0.15, frames=2)
    sess.hold_seconds(1.0)
    sess.send_key(b"h", wait_s=0.2, frames=2)
    sess.hold_seconds(1.4)
    sess.save_screenshot(SHOTS_DIR / "files.png")

    # Clear filter and inspect [ Projects ] view
    sess.send_key(b"/", wait_s=0.05, frames=1)
    for _ in range(10):
        sess.send_key(b"\x7f", wait_s=0.01, frames=1)
    sess.send_key(b"\r", wait_s=0.08, frames=1)
    sess.send_key(b"p", wait_s=0.25, frames=2)
    sess.hold_seconds(1.4)
    sess.send_key(b"p", wait_s=0.2, frames=2)

    # Run inline command inside browser
    sess.send_key(b":", wait_s=0.08, frames=1)
    sess.type_text('count code lines in "src/tui"', per_char_frames=2, wait_s=0.03)
    sess.send_key(b"\r", wait_s=0.3, frames=2)
    sess.wait_until_idle(1.5)
    sess.hold_seconds(2.0)

    sess.send_key(b"\x11", wait_s=0.15, frames=1)
    sess.close()
    encode_recording(frames, "demo-files")


def record_demo_hub(hsb: Path, tmp: Path, work: Path, env: dict[str, str]) -> None:
    seed_hub_state(hsb, work, env)
    frames = tmp / "frames_hub"
    sess = PtySession(
        argv=[str(hsb), "hub"],
        cwd=work,
        env_extra=env,
        cols=122,
        rows=33,
        title="hsb hub [F3] — Processes, Ports, Containers, Snapshots & Vault",
        frames_dir=frames,
    )
    sess.wait_until_idle(2.0)
    sess.hold_seconds(1.5)
    sess.save_screenshot(SHOTS_DIR / "hub.png")

    # Filter port 5000 live
    sess.type_text("/5000", per_char_frames=2, wait_s=0.04)
    sess.send_key(b"\r", wait_s=0.15, frames=2)
    sess.hold_seconds(1.3)
    sess.send_key(b"/", wait_s=0.05, frames=1)
    for _ in range(4):
        sess.send_key(b"\x7f", wait_s=0.02, frames=1)
    sess.send_key(b"\r", wait_s=0.1, frames=2)

    # Tab 2: Containers & Cluster (showing live nginx-demo Podman container)
    sess.send_key(b"\t", wait_s=0.5, frames=4)
    sess.hold_seconds(1.8)

    # Tab 3: Snapshots & Tasks
    sess.send_key(b"\t", wait_s=0.3, frames=4)
    sess.hold_seconds(1.6)

    # Tab 4: Vault, Config & Notes
    sess.send_key(b"\t", wait_s=0.3, frames=4)
    sess.hold_seconds(1.8)

    sess.send_key(b"\x11", wait_s=0.15, frames=1)
    sess.close()
    encode_recording(frames, "demo-hub")


def record_demo_studio(hsb: Path, tmp: Path, work: Path, env: dict[str, str]) -> None:
    frames = tmp / "frames_studio"
    sess = PtySession(
        argv=[str(hsb), "--studio"],
        cwd=work,
        env_extra=env,
        cols=122,
        rows=33,
        title="hsb --studio [F4] — Ghost-Text Completion & Ctrl+P Command Palette",
        frames_dir=frames,
    )
    sess.wait_until_idle(2.0)
    sess.hold_seconds(0.8)

    # Inline ghost-text completion + execution
    sess.type_text("get sys", per_char_frames=2, wait_s=0.045)
    sess.hold_seconds(0.9)
    sess.send_key(b"\t", wait_s=0.12, frames=3)
    sess.hold_seconds(0.6)
    sess.send_key(b"\r", wait_s=0.3, frames=2)
    sess.wait_until_idle(1.2)
    sess.hold_seconds(1.2)

    # Ctrl+P Command Palette -> insert template -> fill tab-stops -> execute
    sess.send_key(b"\x10", wait_s=0.2, frames=3)
    sess.type_text("snapshot", per_char_frames=2, wait_s=0.04)
    sess.hold_seconds(1.4)
    sess.save_screenshot(SHOTS_DIR / "studio.png")
    sess.send_key(b"\r", wait_s=0.15, frames=3)
    sess.type_text("src", per_char_frames=2, wait_s=0.04)
    sess.send_key(b"\t", wait_s=0.12, frames=3)
    sess.type_text("v7-release", per_char_frames=2, wait_s=0.04)
    sess.hold_seconds(0.7)
    sess.send_key(b"\r", wait_s=0.3, frames=2)
    sess.wait_until_idle(1.2)
    sess.hold_seconds(1.8)

    sess.send_key(b"\x11", wait_s=0.15, frames=1)
    sess.close()
    encode_recording(frames, "demo-studio")


def build_browser_window_surface(page_png: Path, url: str, width: int, height: int) -> cairo.ImageSurface:
    """Frames a real Firefox page screenshot inside a clean dark browser chrome."""
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, width, height)
    ctx = cairo.Context(surf)
    rad = 12.0
    chrome_h = 40.0

    ctx.new_sub_path()
    ctx.arc(width - rad, rad, rad, -math.pi / 2, 0)
    ctx.arc(width - rad, height - rad, rad, 0, math.pi / 2)
    ctx.arc(rad, height - rad, rad, math.pi / 2, math.pi)
    ctx.arc(rad, rad, rad, math.pi, 3 * math.pi / 2)
    ctx.close_path()
    ctx.set_source_rgb(1.0, 1.0, 1.0)
    ctx.fill_preserve()
    ctx.save()
    ctx.clip()

    # Browser chrome strip
    ctx.rectangle(0, 0, width, chrome_h)
    ctx.set_source_rgb(*rgb_float(CHROME_BG))
    ctx.fill()
    for dx, col in [(20, (224, 108, 117)), (38, (229, 192, 123)), (56, (152, 195, 121))]:
        ctx.arc(dx, chrome_h / 2.0, 5.0, 0, 2 * math.pi)
        ctx.set_source_rgb(*rgb_float(col))
        ctx.fill()

    # URL address bar
    bar_x = 84
    bar_w = max(180, width - 104)
    ctx.rectangle(bar_x, 8, bar_w, 24)
    ctx.set_source_rgb(*rgb_float(OUTER_BG))
    ctx.fill()
    ctx.rectangle(bar_x + 0.5, 8.5, bar_w - 1, 23)
    ctx.set_source_rgb(*rgb_float(BORDER_COL))
    ctx.set_line_width(1.0)
    ctx.stroke()

    u_layout = PangoCairo.create_layout(ctx)
    u_layout.set_font_description(Pango.FontDescription.from_string("JetBrains Mono 11"))
    u_layout.set_text(url, -1)
    _, u_log = u_layout.get_pixel_extents()
    ctx.move_to(bar_x + 12, 8 + (24 - u_log.height) / 2.0)
    ctx.set_source_rgb(*rgb_float(DEFAULT_FG))
    PangoCairo.show_layout(ctx, u_layout)

    # Real Firefox page capture scaled smoothly into content viewport
    page_surf = cairo.ImageSurface.create_from_png(str(page_png))
    pw = page_surf.get_width()
    ph = page_surf.get_height()
    avail_w = width
    avail_h = height - chrome_h
    sx = avail_w / pw
    sy = avail_h / ph
    ctx.save()
    ctx.translate(0, chrome_h)
    ctx.scale(sx, sy)
    ctx.set_source_surface(page_surf, 0, 0)
    ctx.get_source().set_filter(cairo.FILTER_BILINEAR)
    ctx.paint()
    ctx.restore()

    ctx.restore()
    ctx.new_sub_path()
    ctx.arc(width - 0.5 - rad, 0.5 + rad, rad, -math.pi / 2, 0)
    ctx.arc(width - 0.5 - rad, height - 0.5 - rad, rad, 0, math.pi / 2)
    ctx.arc(0.5 + rad, height - 0.5 - rad, rad, math.pi / 2, math.pi)
    ctx.arc(0.5 + rad, 0.5 + rad, rad, math.pi, 3 * math.pi / 2)
    ctx.close_path()
    ctx.set_source_rgb(*rgb_float(BORDER_COL))
    ctx.set_line_width(1.2)
    ctx.stroke()
    return surf


def capture_url_firefox(url: str, width: int, height: int, out_png: Path, tmp: Path) -> None:
    ff = shutil.which("firefox")
    if not ff:
        raise RuntimeError("firefox is required for real browser capture")
    ff_profile = tmp / f"ff_prof_{out_png.stem}"
    ff_profile.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["MOZ_HEADLESS"] = "1"
    subprocess.run(
        [
            ff,
            "--headless",
            "--no-remote",
            "-profile", str(ff_profile),
            f"--screenshot={out_png}",
            f"--window-size={width},{height}",
            url,
        ],
        env=env,
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    with Image.open(out_png) as img:
        extrema = img.convert("RGB").getextrema()
        if all(lo == hi for lo, hi in extrema):
            raise RuntimeError(f"Captured {out_png} appears blank")


def record_demo_autopilot(hsb: Path, tmp: Path, work: Path, env: dict[str, str]) -> None:
    """Records real Podman container launch on :5000 + live http://127.0.0.1:5000 browser reveal."""
    desk_w, desk_h = 1440, 860
    frames = tmp / "frames_autopilot"
    frames.mkdir(parents=True, exist_ok=True)

    # Launch real hsb PTY sized to fit the left half cleanly during split-screen reveal
    sess = PtySession(
        argv=[str(hsb)],
        cwd=work,
        env_extra=env,
        cols=68,
        rows=28,
        title="hsb — Real Podman Container & Port 5000 Launch",
        frames_dir=frames,
        font_pt=12,
    )

    term_w = sess.renderer.width
    term_h = sess.renderer.height

    def composite_desktop(term_x: int, term_y: int, browser_surf: cairo.ImageSurface | None = None, browser_x: int = 0, browser_y: int = 0, hold: int = 1) -> Path:
        desk = cairo.ImageSurface(cairo.FORMAT_ARGB32, desk_w, desk_h)
        dctx = cairo.Context(desk)
        dctx.set_source_rgb(*rgb_float(OUTER_BG))
        dctx.paint()
        t_surf = sess.renderer.render_surface(sess.vt)
        dctx.set_source_surface(t_surf, term_x, term_y)
        dctx.paint()
        if browser_surf is not None:
            dctx.set_source_surface(browser_surf, browser_x, browser_y)
            dctx.paint()
        first = frames / f"frame_{sess.frame_idx:05d}.png"
        desk.write_to_png(str(first))
        sess.frame_idx += 1
        for _ in range(hold - 1):
            nxt = frames / f"frame_{sess.frame_idx:05d}.png"
            os.link(first, nxt)
            sess.frame_idx += 1
        return first

    cx = (desk_w - term_w) // 2
    cy = (desk_h - term_h) // 2

    def type_on_desktop(text: str) -> None:
        for idx, ch in enumerate(text):
            sess._write_master(ch.encode("utf-8"))
            sess.drain(0.025)
            if idx % 2 == 0 or idx == len(text) - 1:
                composite_desktop(cx, cy, hold=1)

    def run_on_desktop(cmd: str, pause_s: float) -> None:
        type_on_desktop(cmd)
        sess._write_master(b"\r")
        sess.drain(0.25)
        sess.wait_until_idle(6.0)
        composite_desktop(cx, cy, hold=max(1, int(round(pause_s * sess.fps))))

    sess.wait_until_idle(2.0)
    composite_desktop(cx, cy, hold=10)

    # 1. Real Podman launch on port 5000 + real HTTP healthcheck + stats + TCP check
    run_on_desktop('run image "docker.io/nginxdemos/hello" on port "5000:80" named "nginx-demo" in background', 1.2)
    run_on_desktop('wait until url "http://127.0.0.1:5000" responds timeout 15 seconds', 1.0)
    run_on_desktop("show container stats", 1.3)
    run_on_desktop('test port 5000 on "127.0.0.1"', 1.0)

    # 2. Capture live Firefox view of http://127.0.0.1:5000 and open it beside the terminal
    left_x = 18
    right_x = left_x + term_w + 16
    browser_w = max(520, desk_w - right_x - 18)
    browser_h = term_h - 28
    raw_page = tmp / "nginx_5000.png"
    capture_url_firefox("http://127.0.0.1:5000/", browser_w, browser_h - 40, raw_page, tmp)
    browser_surf = build_browser_window_surface(raw_page, "http://127.0.0.1:5000", browser_w, browser_h)

    type_on_desktop('show "Live at http://127.0.0.1:5000"')
    sess._write_master(b"\r")
    sess.wait_until_idle(1.0)

    browser_y = cy + 14
    steps = 14
    for s in range(1, steps + 1):
        t = s / steps
        ease = 1.0 - (1.0 - t) ** 3
        tx = int(round(cx + (left_x - cx) * ease))
        bx = int(round(desk_w + (right_x - desk_w) * ease))
        composite_desktop(tx, cy, browser_surf, bx, browser_y, hold=1)

    last_split = composite_desktop(left_x, cy, browser_surf, right_x, browser_y, hold=80)
    shutil.copyfile(last_split, SHOTS_DIR / "port-5000-live.png")
    print("✓ Captured live port 5000 browser reveal -> assets/screenshots/port-5000-live.png")

    sess._write_master(b"\x04")
    sess.drain(0.2)
    sess.close()
    encode_recording(frames, "demo-autopilot")


def main() -> int:
    VIDEOS_DIR.mkdir(parents=True, exist_ok=True)
    SHOTS_DIR.mkdir(parents=True, exist_ok=True)
    hsb = find_hsb_binary()

    # Ensure clean container state before and after recording
    subprocess.run(["podman", "rm", "-f", "nginx-demo"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        with tempfile.TemporaryDirectory(prefix="hsb_media_") as raw_tmp:
            tmp = Path(raw_tmp)
            work, _ws, env = setup_sandbox(tmp)
            record_demo_hero(hsb, tmp, work, env)
            record_demo_autopilot(hsb, tmp, work, env)
            record_demo_cheatsheet(hsb, tmp, env)
            record_demo_files(hsb, tmp, env)
            record_demo_hub(hsb, tmp, work, env)
            record_demo_studio(hsb, tmp, work, env)
    finally:
        subprocess.run(["podman", "rm", "-f", "nginx-demo"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
