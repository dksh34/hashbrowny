//! Pure-English Static HTTP File Server & Programmable Webhook Server (`src/builders/web_server.rs`)
//!
//! Built directly on pure-Rust `std::net::TcpListener` with zero external C or async runtimes.
//! Supports `serve folder "<dir>" [on port <N>]` and `listen [on port <N>] do ... when get/post/put/delete ... end`.

use crate::engine::value::Value;
use crate::engine::Engine;
use crate::grammar::ast::HttpRoute;
use anyhow::{Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn max_requests_limit() -> usize {
    std::env::var("HSB_SERVER_MAX_REQUESTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(usize::MAX)
}

fn record_bound_port(port: u16) {
    if let Ok(path) = std::env::var("HSB_SERVER_PORT_FILE") {
        let _ = fs::write(path, port.to_string());
    }
}

pub fn serve_folder(
    dir: &Path,
    port: u16,
    cancel: &AtomicBool,
    stdout: &mut dyn Write,
) -> Result<i32> {
    let root = fs::canonicalize(dir)
        .with_context(|| format!("Static serve directory '{}' not found", dir.display()))?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("Failed to bind HTTP static server on port {}", port))?;
    let actual_port = listener.local_addr()?.port();
    record_bound_port(actual_port);
    listener.set_nonblocking(true)?;

    let _ = writeln!(
        stdout,
        "Serving '{}' at http://127.0.0.1:{}",
        root.display(),
        actual_port
    );

    let max_reqs = max_requests_limit();
    let mut handled = 0usize;

    while handled < max_reqs && !cancel.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                handled += 1;
                let _ = handle_static_request(&mut stream, &root, stdout);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = writeln!(stdout, "HTTP accept error: {}", e);
                break;
            }
        }
    }
    Ok(0)
}

fn handle_static_request(stream: &mut TcpStream, root: &Path, stdout: &mut dyn Write) -> Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let req = read_http_request(stream)?;
    let url_path = req.path.split('?').next().unwrap_or("/");
    let decoded = percent_decode(url_path);

    let mut rel = PathBuf::new();
    for comp in Path::new(&decoded).components() {
        match comp {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(seg) => rel.push(seg),
            Component::ParentDir | Component::Prefix(_) => {
                write_http_response(stream, 403, "text/plain", b"Forbidden: path traversal")?;
                let _ = writeln!(stdout, "{} {} -> 403", req.method, url_path);
                return Ok(());
            }
        }
    }

    let mut target = root.join(&rel);
    if target.is_dir() {
        target = target.join("index.html");
    }

    if !target.is_file() {
        write_http_response(stream, 404, "text/plain", b"404 Not Found")?;
        let _ = writeln!(stdout, "{} {} -> 404", req.method, url_path);
        return Ok(());
    }

    let canon = fs::canonicalize(&target)?;
    if !canon.starts_with(root) {
        write_http_response(stream, 403, "text/plain", b"Forbidden")?;
        let _ = writeln!(stdout, "{} {} -> 403", req.method, url_path);
        return Ok(());
    }

    let body = fs::read(&canon)?;
    let mime = mime_type_for_path(&canon);
    write_http_response(stream, 200, mime, &body)?;
    let _ = writeln!(stdout, "{} {} -> 200", req.method, url_path);
    Ok(())
}

pub fn run_listen_server(
    engine: &mut Engine,
    port: u16,
    routes: &[HttpRoute],
    stdout: &mut dyn Write,
) -> Result<i32> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("Failed to bind HTTP listen server on port {}", port))?;
    let actual_port = listener.local_addr()?.port();
    record_bound_port(actual_port);
    listener.set_nonblocking(true)?;

    let _ = writeln!(
        stdout,
        "Listening on http://127.0.0.1:{} ({} route(s))",
        actual_port,
        routes.len()
    );

    let max_reqs = max_requests_limit();
    let mut handled = 0usize;

    while handled < max_reqs && !engine.is_cancelled() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                handled += 1;
                let _ = handle_route_request(engine, &mut stream, routes, stdout);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = writeln!(stdout, "HTTP accept error: {}", e);
                break;
            }
        }
    }
    Ok(0)
}

fn handle_route_request(
    engine: &mut Engine,
    stream: &mut TcpStream,
    routes: &[HttpRoute],
    stdout: &mut dyn Write,
) -> Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let req = read_http_request(stream)?;
    let clean_path = req.path.split('?').next().unwrap_or("/");

    let matched = routes
        .iter()
        .find(|r| r.method.eq_ignore_ascii_case(&req.method) && r.path == clean_path);

    let Some(route) = matched else {
        write_http_response(stream, 404, "text/plain", b"Not Found")?;
        let _ = writeln!(stdout, "{} {} -> 404", req.method, clean_path);
        return Ok(());
    };

    let mut sub = engine.clone_for_subshell();
    sub.pending_http_response = None;
    if let Some(ref var_name) = route.body_var {
        sub.set_var(var_name.clone(), Value::String(req.body.clone()));
    }

    match sub.execute_block(&route.body) {
        Ok(_) => {
            if let Some((content_type, payload)) = sub.pending_http_response {
                write_http_response(stream, 200, &content_type, payload.as_bytes())?;
                let _ = writeln!(stdout, "{} {} -> 200", req.method, clean_path);
            } else {
                write_http_response(stream, 200, "text/plain", b"OK")?;
                let _ = writeln!(stdout, "{} {} -> 200", req.method, clean_path);
            }
        }
        Err(e) => {
            let msg = format!("Route execution error: {}", e);
            write_http_response(stream, 500, "text/plain", msg.as_bytes())?;
            let _ = writeln!(stdout, "{} {} -> 500", req.method, clean_path);
        }
    }
    Ok(())
}

struct HttpRequest {
    method: String,
    path: String,
    body: String,
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end;

    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos);
            break;
        }
        if buf.len() > 64 * 1024 {
            header_end = None;
            break;
        }
    }

    let hdr_end = header_end.unwrap_or(buf.len());
    let header_str = String::from_utf8_lossy(&buf[..hdr_end]);
    let mut lines = header_str.lines();
    let req_line = lines.next().unwrap_or("GET / HTTP/1.1");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_ascii_uppercase();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }

    let body_start = if header_end.is_some() {
        hdr_end + 4
    } else {
        buf.len()
    };
    let mut body_bytes = if body_start < buf.len() {
        buf[body_start..].to_vec()
    } else {
        Vec::new()
    };

    while body_bytes.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    body_bytes.truncate(content_length);

    Ok(HttpRequest {
        method,
        path,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
    })
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

fn mime_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "application/javascript",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "txt" | "md" | "hsb" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
