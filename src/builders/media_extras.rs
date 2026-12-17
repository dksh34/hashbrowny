//! Pure-Rust QR Code Generator, Weather & Media Extras (`src/builders/media_extras.rs`)
//!
//! Includes a self-contained zero-C-dependency ISO/IEC 18004 QR Code encoder (Versions 1–6,
//! EC Level L, GF(256) Reed-Solomon, Unicode half-block terminal rendering & crisp SVG output),
//! `wttr.in` weather lookup returning `StreamRecord` objects, and cross-platform media conversion.

use crate::engine::value::{StreamRecord, Value};
use anyhow::{anyhow, bail, Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

// ============================================================================
// 1. Pure-Rust ISO/IEC 18004 QR Code Encoder (Versions 1–6, EC Level L)
// ============================================================================

struct QrVersionSpec {
    size: usize,
    data_codewords: usize,
    ec_codewords_per_block: usize,
    blocks: usize,
    align_centers: &'static [usize],
}

const QR_SPECS: &[QrVersionSpec] = &[
    QrVersionSpec { size: 21, data_codewords: 19,  ec_codewords_per_block: 7,  blocks: 1, align_centers: &[] },
    QrVersionSpec { size: 25, data_codewords: 34,  ec_codewords_per_block: 10, blocks: 1, align_centers: &[6, 18] },
    QrVersionSpec { size: 29, data_codewords: 55,  ec_codewords_per_block: 15, blocks: 1, align_centers: &[6, 22] },
    QrVersionSpec { size: 33, data_codewords: 80,  ec_codewords_per_block: 20, blocks: 1, align_centers: &[6, 26] },
    QrVersionSpec { size: 37, data_codewords: 108, ec_codewords_per_block: 26, blocks: 1, align_centers: &[6, 30] },
    QrVersionSpec { size: 41, data_codewords: 136, ec_codewords_per_block: 18, blocks: 2, align_centers: &[6, 34] },
];

pub fn encode_qr_matrix(text: &str) -> Result<Vec<Vec<bool>>> {
    let payload = text.as_bytes();
    let needed_bytes = payload.len() + 2; // 4-bit mode + 8-bit count + payload + terminator overhead
    let spec = QR_SPECS
        .iter()
        .find(|s| s.data_codewords >= needed_bytes)
        .ok_or_else(|| {
            anyhow!(
                "QR payload too long ({} bytes; max 134 bytes for pure-Rust Versions 1–6)",
                payload.len()
            )
        })?;

    let bits = build_qr_data_bits(payload, spec.data_codewords);
    let mut data_cw = Vec::with_capacity(spec.data_codewords);
    for chunk in bits.chunks_exact(8) {
        let mut b = 0u8;
        for &bit in chunk {
            b = (b << 1) | (bit as u8);
        }
        data_cw.push(b);
    }

    let final_bits = interleave_and_ec(&data_cw, spec);
    let n = spec.size;
    let mut modules = vec![vec![false; n]; n];
    let mut reserved = vec![vec![false; n]; n];

    place_finder(&mut modules, &mut reserved, 0, 0);
    place_finder(&mut modules, &mut reserved, n - 7, 0);
    place_finder(&mut modules, &mut reserved, 0, n - 7);
    place_alignment_patterns(&mut modules, &mut reserved, spec.align_centers);
    place_timing_and_dark(&mut modules, &mut reserved, n);
    reserve_format_areas(&mut reserved, n);
    place_data_bits(&mut modules, &reserved, &final_bits, n);

    // Mask 0: (r + c) % 2 == 0
    for r in 0..n {
        for c in 0..n {
            if !reserved[r][c] && (r + c) % 2 == 0 {
                modules[r][c] = !modules[r][c];
            }
        }
    }

    write_format_bits(&mut modules, n);
    Ok(modules)
}

fn build_qr_data_bits(payload: &[u8], data_codewords: usize) -> Vec<bool> {
    let total_bits = data_codewords * 8;
    let mut bits = Vec::with_capacity(total_bits);
    // Byte mode indicator: 0100
    push_bits(&mut bits, 0b0100, 4);
    // Character count indicator (8 bits for versions 1-9)
    push_bits(&mut bits, payload.len() as u32, 8);
    for &byte in payload {
        push_bits(&mut bits, byte as u32, 8);
    }
    // Terminator (up to 4 zero bits)
    for _ in 0..4 {
        if bits.len() < total_bits {
            bits.push(false);
        }
    }
    // Pad to byte boundary
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    // Pad codewords 0xEC, 0x11
    let mut toggle = false;
    while bits.len() < total_bits {
        push_bits(&mut bits, if toggle { 0x11 } else { 0xEC }, 8);
        toggle = !toggle;
    }
    bits
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(deg: usize) -> Vec<u8> {
    let mut gen = vec![1u8];
    let mut alpha = 1u8;
    for _ in 0..deg {
        let mut next = vec![0u8; gen.len() + 1];
        for i in 0..gen.len() {
            next[i] ^= gen[i];
            next[i + 1] ^= gf_mul(gen[i], alpha);
        }
        gen = next;
        alpha = gf_mul(alpha, 2);
    }
    gen
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for j in 0..ec_len {
            rem[j] ^= gf_mul(gen[j + 1], factor);
        }
    }
    rem
}

fn interleave_and_ec(data_cw: &[u8], spec: &QrVersionSpec) -> Vec<bool> {
    let block_size = data_cw.len() / spec.blocks;
    let mut data_blocks = Vec::with_capacity(spec.blocks);
    let mut ec_blocks = Vec::with_capacity(spec.blocks);
    for b in 0..spec.blocks {
        let start = b * block_size;
        let end = start + block_size;
        let slice = &data_cw[start..end];
        data_blocks.push(slice.to_vec());
        ec_blocks.push(rs_remainder(slice, spec.ec_codewords_per_block));
    }

    let mut codewords = Vec::with_capacity(data_cw.len() + spec.blocks * spec.ec_codewords_per_block);
    for i in 0..block_size {
        for blk in &data_blocks {
            codewords.push(blk[i]);
        }
    }
    for i in 0..spec.ec_codewords_per_block {
        for ec in &ec_blocks {
            codewords.push(ec[i]);
        }
    }

    let mut bits = Vec::with_capacity(codewords.len() * 8 + 7);
    for cw in codewords {
        push_bits(&mut bits, cw as u32, 8);
    }
    while bits.len() < (data_cw.len() + spec.blocks * spec.ec_codewords_per_block) * 8 + 7 {
        bits.push(false);
    }
    bits
}

fn place_finder(m: &mut [Vec<bool>], res: &mut [Vec<bool>], top: usize, left: usize) {
    let n = m.len();
    for dr in -1isize..=7 {
        for dc in -1isize..=7 {
            let r = top as isize + dr;
            let c = left as isize + dc;
            if r < 0 || c < 0 || r >= n as isize || c >= n as isize {
                continue;
            }
            let ru = r as usize;
            let cu = c as usize;
            res[ru][cu] = true;
            let dark = dr >= 0
                && dc >= 0
                && dr <= 6
                && dc <= 6
                && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || (2..=4).contains(&dr) && (2..=4).contains(&dc));
            m[ru][cu] = dark;
        }
    }
}

fn place_alignment_patterns(m: &mut [Vec<bool>], res: &mut [Vec<bool>], centers: &[usize]) {
    let n = m.len();
    for &r0 in centers {
        for &c0 in centers {
            let overlaps_finder = (r0 <= 8 && c0 <= 8)
                || (r0 <= 8 && c0 >= n - 9)
                || (r0 >= n - 9 && c0 <= 8);
            if overlaps_finder {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let r = (r0 as isize + dr) as usize;
                    let c = (c0 as isize + dc) as usize;
                    res[r][c] = true;
                    m[r][c] = dr.abs() == 2 || dc.abs() == 2 || (dr == 0 && dc == 0);
                }
            }
        }
    }
}

fn place_timing_and_dark(m: &mut [Vec<bool>], res: &mut [Vec<bool>], n: usize) {
    for i in 8..(n - 8) {
        let dark = i % 2 == 0;
        if !res[6][i] {
            res[6][i] = true;
            m[6][i] = dark;
        }
        if !res[i][6] {
            res[i][6] = true;
            m[i][6] = dark;
        }
    }
    res[n - 8][8] = true;
    m[n - 8][8] = true;
}

fn reserve_format_areas(res: &mut [Vec<bool>], n: usize) {
    for i in 0..9 {
        res[8][i] = true;
        res[i][8] = true;
    }
    for i in 0..8 {
        res[8][n - 1 - i] = true;
        res[n - 1 - i][8] = true;
    }
}

fn place_data_bits(m: &mut [Vec<bool>], res: &[Vec<bool>], bits: &[bool], n: usize) {
    let mut bit_idx = 0usize;
    let mut col = (n as isize) - 1;
    let mut upward = true;

    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..n {
            let row = if upward { n - 1 - step } else { step };
            for offset in 0..2 {
                let c = (col - offset) as usize;
                if !res[row][c] {
                    m[row][c] = bits.get(bit_idx).copied().unwrap_or(false);
                    bit_idx += 1;
                }
            }
        }
        col -= 2;
        upward = !upward;
    }
}

fn write_format_bits(m: &mut [Vec<bool>], n: usize) {
    // EC Level L (01) + Mask 0 (000) -> 0b01000, BCH(15,5) + XOR 0x5412 = 0x77C4
    let mut rem: u32 = 0b01000 << 10;
    let poly: u32 = 0b10100110111;
    for shift in (0..=4).rev() {
        if (rem & (1 << (shift + 10))) != 0 {
            rem ^= poly << shift;
        }
    }
    let format_bits = ((0b01000 << 10) | rem) ^ 0x5412;

    for i in 0..15 {
        let bit = ((format_bits >> i) & 1) != 0;
        // Top-left horizontal & bottom-left vertical
        if i < 6 {
            m[i][8] = bit;
        } else if i < 8 {
            m[i + 1][8] = bit;
        } else {
            m[n - 15 + i][8] = bit;
        }

        if i < 8 {
            m[8][n - 1 - i] = bit;
        } else if i < 9 {
            m[8][15 - i] = bit;
        } else {
            m[8][14 - i] = bit;
        }
    }
}

pub fn render_qr_terminal(matrix: &[Vec<bool>]) -> String {
    let quiet = 2usize;
    let size = matrix.len();
    let total = size + quiet * 2;
    let get = |r: usize, c: usize| -> bool {
        if r < quiet || c < quiet || r >= quiet + size || c >= quiet + size {
            false
        } else {
            matrix[r - quiet][c - quiet]
        }
    };

    let mut out = String::new();
    let mut r = 0usize;
    while r < total {
        for c in 0..total {
            let top = get(r, c);
            let bot = if r + 1 < total { get(r + 1, c) } else { false };
            let ch = match (top, bot) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            out.push(ch);
        }
        out.push('\n');
        r += 2;
    }
    out
}

pub fn render_qr_svg(matrix: &[Vec<bool>]) -> String {
    let quiet = 4usize;
    let size = matrix.len();
    let dim = size + quiet * 2;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" shape-rendering=\"crispEdges\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n",
        dim, dim
    );
    for (r, row) in matrix.iter().enumerate() {
        for (c, &dark) in row.iter().enumerate() {
            if dark {
                svg.push_str(&format!(
                    "<rect x=\"{}\" y=\"{}\" width=\"1\" height=\"1\" fill=\"#000000\"/>\n",
                    c + quiet,
                    r + quiet
                ));
            }
        }
    }
    svg.push_str("</svg>\n");
    svg
}

pub fn generate_qr_code(text: &str, save_path: Option<&Path>) -> Result<String> {
    let matrix = encode_qr_matrix(text)?;
    let term = render_qr_terminal(&matrix);
    if let Some(p) = save_path {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let svg = render_qr_svg(&matrix);
        fs::write(p, svg)?;
        return Ok(format!("{}Saved QR SVG to '{}'", term, p.display()));
    }
    Ok(term.trim_end().to_string())
}

// ============================================================================
// 2. Weather (`show weather for "<city>"`)
// ============================================================================

pub fn show_weather(city: &str) -> Result<Vec<StreamRecord>> {
    let json_raw = if let Ok(custom) = std::env::var("HSB_WEATHER_JSON_OVERRIDE") {
        if !custom.trim().is_empty() {
            custom
        } else {
            fetch_wttr_json(city)?
        }
    } else {
        fetch_wttr_json(city)?
    };

    let doc: serde_json::Value =
        serde_json::from_str(&json_raw).context("Failed to parse weather JSON")?;
    let cur = doc
        .get("current_condition")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| anyhow!("Unexpected wttr.in JSON response format"))?;

    let get_s = |k: &str| {
        cur.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let cond = cur
        .get("weatherDesc")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|o| o.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();

    let mut rec = StreamRecord::new();
    rec.insert("city".to_string(), Value::String(city.to_string()));
    rec.insert("temp_c".to_string(), Value::String(get_s("temp_C")));
    rec.insert("temp_f".to_string(), Value::String(get_s("temp_F")));
    rec.insert("condition".to_string(), Value::String(cond));
    rec.insert("humidity".to_string(), Value::String(get_s("humidity")));
    rec.insert("wind_kmph".to_string(), Value::String(get_s("windspeedKmph")));
    Ok(vec![rec])
}

fn fetch_wttr_json(city: &str) -> Result<String> {
    let encoded = city.replace(' ', "+");
    if let Ok(mut stream) = TcpStream::connect("wttr.in:80") {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(6)));
        let req = format!(
            "GET /{}?format=j1 HTTP/1.1\r\nHost: wttr.in\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n",
            encoded
        );
        stream.write_all(req.as_bytes())?;
        let mut raw = String::new();
        stream.read_to_string(&mut raw)?;
        if let Some((_, body)) = raw.split_once("\r\n\r\n") {
            if body.trim_start().starts_with('{') {
                return Ok(body.to_string());
            }
        }
    }
    let out = Command::new("curl")
        .args(["-fsSL", &format!("https://wttr.in/{}?format=j1", encoded)])
        .output()
        .context("Failed to fetch weather via curl")?;
    if !out.status.success() {
        bail!("Weather lookup failed for '{}'", city);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ============================================================================
// 3. Media Conversion (`convert media "<src>" to "<dest>"`)
// ============================================================================

pub fn convert_media(src: &Path, dest: &Path) -> Result<String> {
    if !src.exists() {
        bail!("Source media '{}' does not exist", src.display());
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    if let Ok(custom) = std::env::var("HSB_MEDIA_BIN") {
        if !custom.trim().is_empty() {
            let out = Command::new(custom.trim())
                .args([src.display().to_string(), dest.display().to_string()])
                .output()?;
            if !out.status.success() {
                bail!("Media conversion failed: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            return Ok(format!("Converted '{}' -> '{}'", src.display(), dest.display()));
        }
    }

    let ext = dest
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tiff");

    if is_image && cfg!(target_os = "macos") {
        if let Ok(out) = Command::new("sips")
            .args([
                "-s",
                "format",
                &ext,
                &src.display().to_string(),
                "--out",
                &dest.display().to_string(),
            ])
            .output()
        {
            if out.status.success() {
                return Ok(format!("Converted '{}' -> '{}'", src.display(), dest.display()));
            }
        }
    }

    if is_image {
        if let Ok(out) = Command::new("magick")
            .args([&src.display().to_string(), &dest.display().to_string()])
            .output()
        {
            if out.status.success() {
                return Ok(format!("Converted '{}' -> '{}'", src.display(), dest.display()));
            }
        }
    }

    let out = Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            &src.display().to_string(),
            &dest.display().to_string(),
        ])
        .output()
        .context("Failed to execute `ffmpeg` (install `ffmpeg` or `magick`, or set HSB_MEDIA_BIN)")?;
    if !out.status.success() {
        bail!(
            "ffmpeg conversion failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(format!("Converted '{}' -> '{}'", src.display(), dest.display()))
}
