//! Built-in Local Web Playground Server (`hsb playground`, `src/playground/mod.rs`)
//!
//! Pure-Rust HTTP/1.1 server (`std::net::TcpListener`) serving an embedded single-page
//! interactive Hashbrowny Studio IDE with live execution, real-time Bash/Zsh/PowerShell
//! transpilation tabs, reverse shell translation, and dark/light theme support.

use crate::compiler::importer::import_script;
use crate::compiler::{compile_source, TargetShell};
use crate::engine::Engine;
use crate::grammar::registry::global_registry;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

struct SharedCaptureBuf(Arc<Mutex<Vec<u8>>>);

impl Write for SharedCaptureBuf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| io::Error::other("capture buffer lock poisoned"))?;
        guard.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs the local Hashbrowny Playground Web UI blocking on `127.0.0.1:<port>`.
pub fn run_playground(port: u16) -> Result<()> {
    let addr = format!("127.0.0.1:{}", port);
    let listener = TcpListener::bind(&addr)?;
    let bound = listener.local_addr()?;
    println!("Hashbrowny Playground running at http://{}", bound);
    println!("Press Ctrl+C to stop.");

    for stream in listener.incoming().flatten() {
        let _ = handle_connection(stream);
    }
    Ok(())
}

/// Spawns a non-blocking background playground HTTP server (ideal for embedded use & CI tests).
pub fn spawn_playground_server(
    bind_addr: &str,
) -> Result<(SocketAddr, JoinHandle<()>, Arc<AtomicBool>)> {
    let listener = TcpListener::bind(bind_addr)?;
    listener.set_nonblocking(true)?;
    let bound = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();

    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = handle_connection(stream);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    Ok((bound, handle, stop))
}

#[derive(Deserialize)]
struct RunRequest {
    source: String,
}

#[derive(Deserialize)]
struct CompileRequest {
    source: String,
    #[serde(default = "default_target")]
    target: String,
}

fn default_target() -> String {
    "bash".to_string()
}

#[derive(Deserialize)]
struct TranslateRequest {
    command: String,
    #[serde(default)]
    pwsh: bool,
}

#[derive(Serialize)]
struct RunResponse {
    ok: bool,
    exit_code: i32,
    output: String,
    error: Option<String>,
}

fn handle_connection(mut stream: TcpStream) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");

    let mut content_len: usize = 0;
    loop {
        let mut hdr = String::new();
        let n = reader.read_line(&mut hdr)?;
        if n == 0 || hdr.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = hdr.split_once(':') {
            if k.trim().eq_ignore_ascii_case("Content-Length") {
                content_len = v.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_len.min(2 * 1024 * 1024)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }
    let body_str = String::from_utf8_lossy(&body).into_owned();

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http_response(&mut stream, "200 OK", "text/html; charset=utf-8", PLAYGROUND_HTML)?;
        }
        ("GET", "/api/registry") => {
            let json_body = serde_json::to_string(global_registry())?;
            write_http_response(&mut stream, "200 OK", "application/json", &json_body)?;
        }
        ("POST", "/api/run") => {
            let resp = match serde_json::from_str::<RunRequest>(&body_str) {
                Ok(req) => execute_in_sandbox(&req.source),
                Err(e) => RunResponse {
                    ok: false,
                    exit_code: 1,
                    output: String::new(),
                    error: Some(format!("Invalid JSON payload: {}", e)),
                },
            };
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::to_string(&resp)?,
            )?;
        }
        ("POST", "/api/compile") => {
            let resp = match serde_json::from_str::<CompileRequest>(&body_str) {
                Ok(req) => match TargetShell::parse(&req.target)
                    .and_then(|shell| compile_source(&req.source, shell))
                {
                    Ok(code) => json!({ "ok": true, "code": code, "error": null }),
                    Err(e) => json!({ "ok": false, "code": "", "error": e.to_string() }),
                },
                Err(e) => json!({ "ok": false, "code": "", "error": e.to_string() }),
            };
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::to_string(&resp)?,
            )?;
        }
        ("POST", "/api/translate") => {
            let resp = match serde_json::from_str::<TranslateRequest>(&body_str) {
                Ok(req) => {
                    let hsb = import_script(&req.command, req.pwsh);
                    json!({ "ok": true, "hsb": hsb })
                }
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            };
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::to_string(&resp)?,
            )?;
        }
        _ => {
            write_http_response(
                &mut stream,
                "404 Not Found",
                "application/json",
                "{\"error\":\"Not found\"}",
            )?;
        }
    }
    Ok(())
}

fn execute_in_sandbox(source: &str) -> RunResponse {
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer: Box<dyn Write + Send> = Box::new(SharedCaptureBuf(buf.clone()));
    let mut engine = Engine::new();
    engine.output_override = Some(Arc::new(Mutex::new(writer)));

    let res = engine.eval_source(source);
    let captured = {
        let guard = buf.lock().map(|g| g.clone()).unwrap_or_default();
        String::from_utf8_lossy(&guard).into_owned()
    };

    match res {
        Ok(code) => RunResponse {
            ok: code == 0,
            exit_code: code,
            output: captured,
            error: None,
        },
        Err(e) => RunResponse {
            ok: false,
            exit_code: 1,
            output: captured,
            error: Some(e.to_string()),
        },
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
        status,
        content_type,
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()?;
    Ok(())
}

pub const PLAYGROUND_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Hashbrowny Playground</title>
  <style>
    :root { --bg: #0f1117; --panel: #181b24; --text: #e6edf3; --muted: #8b949e; --accent: #f59e0b; --border: #2b313e; }
    .light { --bg: #f6f8fa; --panel: #ffffff; --text: #1f2328; --muted: #656d76; --accent: #d97706; --border: #d0d7de; }
    * { box-sizing: border-box; }
    body { margin: 0; font-family: system-ui, -apple-system, sans-serif; background: var(--bg); color: var(--text); height: 100vh; display: flex; flex-direction: column; }
    header { display: flex; justify-content: space-between; align-items: center; padding: 12px 20px; border-bottom: 1px solid var(--border); background: var(--panel); }
    .brand { font-weight: 700; font-size: 1.05rem; color: var(--accent); }
    .controls { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
    button, select { background: var(--panel); color: var(--text); border: 1px solid var(--border); padding: 6px 12px; border-radius: 6px; cursor: pointer; font-size: 0.88rem; }
    button.primary { background: var(--accent); color: #111; border-color: var(--accent); font-weight: 600; }
    main { flex: 1; display: grid; grid-template-columns: 1fr 1fr; gap: 12px; padding: 12px; min-height: 0; }
    .pane { display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
    .pane-head { display: flex; justify-content: space-between; align-items: center; padding: 8px 12px; border-bottom: 1px solid var(--border); font-size: 0.85rem; color: var(--muted); }
    textarea, pre { flex: 1; margin: 0; padding: 14px; border: 0; outline: none; resize: none; background: transparent; color: var(--text); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.9rem; overflow: auto; }
    .tabs button.active { border-color: var(--accent); color: var(--accent); }
  </style>
</head>
<body>
  <header>
    <div class="brand">Hashbrowny Studio Playground</div>
    <div class="controls">
      <select id="examples" onchange="loadExample(this.value)">
        <option value="hello">Starter: Hello &amp; Variables</option>
        <option value="telemetry">Starter: System Telemetry</option>
        <option value="crypto">Starter: SHA-256 &amp; Assertions</option>
      </select>
      <button class="primary" onclick="runScript()">Run Script</button>
      <button onclick="compileScript('bash')">To Bash</button>
      <button onclick="compileScript('pwsh')">To PowerShell</button>
      <button onclick="document.body.classList.toggle('light')">Theme</button>
    </div>
  </header>
  <main>
    <div class="pane">
      <div class="pane-head"><span>Pure-English Editor (.hsb)</span></div>
      <textarea id="editor" spellcheck="false">set app to "Hashbrowny v4"
show "Welcome to {app}!"
get system info then select os, arch, cpu_cores then as json</textarea>
    </div>
    <div class="pane">
      <div class="pane-head">
        <span id="outLabel">Output</span>
        <div class="tabs">
          <button onclick="runScript()">Run</button>
          <button onclick="compileScript('bash')">Bash</button>
          <button onclick="compileScript('pwsh')">PowerShell</button>
        </div>
      </div>
      <pre id="output">Click "Run Script" to execute live or transpile to Bash/PowerShell.</pre>
    </div>
  </main>
  <script>
    const SAMPLES = {
      hello: 'set app to "Hashbrowny v4"\nshow "Welcome to {app}!"\nget system info then select os, arch, cpu_cores then as json',
      telemetry: 'get memory usage then select total_bytes, usage_percent then as table',
      crypto: 'set digest to hash text "hashbrowny" with sha256\nshow "SHA-256: {digest}"\nassert digest does not equal ""'
    };
    function loadExample(k) { document.getElementById('editor').value = SAMPLES[k] || SAMPLES.hello; }
    async function runScript() {
      const source = document.getElementById('editor').value;
      document.getElementById('outLabel').textContent = 'Live Execution Output';
      const r = await fetch('/api/run', { method: 'POST', headers: {'Content-Type':'application/json'}, body: JSON.stringify({source}) });
      const d = await r.json();
      document.getElementById('output').textContent = d.error ? ('ERROR:\n' + d.error + '\n\n' + d.output) : (d.output || '(no output, exit code ' + d.exit_code + ')');
    }
    async function compileScript(target) {
      const source = document.getElementById('editor').value;
      document.getElementById('outLabel').textContent = 'Transpiled (' + target + ')';
      const r = await fetch('/api/compile', { method: 'POST', headers: {'Content-Type':'application/json'}, body: JSON.stringify({source, target}) });
      const d = await r.json();
      document.getElementById('output').textContent = d.error ? ('ERROR: ' + d.error) : d.code;
    }
    window.addEventListener('DOMContentLoaded', () => { runScript(); });
  </script>
</body>
</html>
"##;
