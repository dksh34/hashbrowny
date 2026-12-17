//! Sandboxed WebAssembly Plugin Runtime (`src/pkg/wasm_host.rs`)
//!
//! Powered by pure-Rust `wasmi` with fuel metering and a capability-scoped
//! host ABI (`hsb_log`, `hsb_read_input`, `hsb_write_output`, `hsb_get_env`).

use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use wasmi::{Caller, Config, Engine, Linker, Module, Store};

pub const DEFAULT_FUEL_LIMIT: u64 = 10_000_000;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct WasmPluginContext {
    pub input: Vec<u8>,
    pub output: Vec<u8>,
    pub logs: Vec<String>,
    pub allowed_env: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct WasmRunResult {
    pub exit_code: i32,
    pub output: Vec<u8>,
    pub logs: Vec<String>,
}

/// Validates that a `.wasm` file compiles cleanly under `wasmi` without executing it.
pub fn validate_wasm_file(path: &Path) -> Result<()> {
    let bytes = fs::read(path)
        .with_context(|| format!("Failed to read WASM plugin '{}'", path.display()))?;
    let engine = Engine::default();
    Module::new(&engine, &bytes)
        .with_context(|| format!("Invalid WASM module '{}'", path.display()))?;
    Ok(())
}

/// Executes a `.wasm` plugin file inside a fuel-metered `wasmi` sandbox.
pub fn run_wasm_file(
    path: &Path,
    input: &[u8],
    allowed_env: HashMap<String, String>,
) -> Result<WasmRunResult> {
    let bytes = fs::read(path)
        .with_context(|| format!("Failed to read WASM plugin '{}'", path.display()))?;
    run_wasm_bytes(&bytes, input, allowed_env)
}

/// Executes raw `.wasm` module bytes inside a fuel-metered `wasmi` sandbox.
pub fn run_wasm_bytes(
    wasm_bytes: &[u8],
    input: &[u8],
    allowed_env: HashMap<String, String>,
) -> Result<WasmRunResult> {
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, wasm_bytes).context("Failed to compile WASM module")?;

    let ctx = WasmPluginContext {
        input: input.to_vec(),
        output: Vec::new(),
        logs: Vec::new(),
        allowed_env,
    };
    let mut store = Store::new(&engine, ctx);
    store
        .set_fuel(DEFAULT_FUEL_LIMIT)
        .map_err(|e| anyhow!("Failed to set WASM fuel budget: {}", e))?;

    let mut linker = Linker::<WasmPluginContext>::new(&engine);

    // Host ABI: `hsb_log(ptr: i32, len: i32) -> i32`
    linker
        .func_wrap(
            "hsb",
            "hsb_log",
            |mut caller: Caller<'_, WasmPluginContext>, ptr: i32, len: i32| -> i32 {
                if ptr < 0 || len < 0 || len > 65_536 {
                    return -1;
                }
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let mut buf = vec![0u8; len as usize];
                if mem.read(&caller, ptr as usize, &mut buf).is_err() {
                    return -1;
                }
                let msg = String::from_utf8_lossy(&buf).into_owned();
                caller.data_mut().logs.push(msg);
                0
            },
        )
        .map_err(|e| anyhow!("Linker error binding hsb_log: {}", e))?;

    // Host ABI: `hsb_read_input(ptr: i32, max_len: i32) -> i32`
    linker
        .func_wrap(
            "hsb",
            "hsb_read_input",
            |mut caller: Caller<'_, WasmPluginContext>, ptr: i32, max_len: i32| -> i32 {
                if ptr < 0 || max_len < 0 {
                    return -1;
                }
                let input = caller.data().input.clone();
                let copy_len = input.len().min(max_len as usize);
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                if mem
                    .write(&mut caller, ptr as usize, &input[..copy_len])
                    .is_err()
                {
                    return -1;
                }
                copy_len as i32
            },
        )
        .map_err(|e| anyhow!("Linker error binding hsb_read_input: {}", e))?;

    // Host ABI: `hsb_write_output(ptr: i32, len: i32) -> i32`
    linker
        .func_wrap(
            "hsb",
            "hsb_write_output",
            |mut caller: Caller<'_, WasmPluginContext>, ptr: i32, len: i32| -> i32 {
                if ptr < 0 || len < 0 || len > 4 * 1024 * 1024 {
                    return -1;
                }
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let mut buf = vec![0u8; len as usize];
                if mem.read(&caller, ptr as usize, &mut buf).is_err() {
                    return -1;
                }
                let out = &mut caller.data_mut().output;
                if out.len().saturating_add(buf.len()) > MAX_OUTPUT_BYTES {
                    return -1;
                }
                out.extend_from_slice(&buf);
                buf.len() as i32
            },
        )
        .map_err(|e| anyhow!("Linker error binding hsb_write_output: {}", e))?;

    // Host ABI: `hsb_get_env(key_ptr: i32, key_len: i32, out_ptr: i32, out_max: i32) -> i32`
    linker
        .func_wrap(
            "hsb",
            "hsb_get_env",
            |mut caller: Caller<'_, WasmPluginContext>,
             key_ptr: i32,
             key_len: i32,
             out_ptr: i32,
             out_max: i32|
             -> i32 {
                if key_ptr < 0 || key_len < 0 || out_ptr < 0 || out_max < 0 || key_len > 4096 {
                    return -1;
                }
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let mut kbuf = vec![0u8; key_len as usize];
                if mem.read(&caller, key_ptr as usize, &mut kbuf).is_err() {
                    return -1;
                }
                let key = String::from_utf8_lossy(&kbuf).into_owned();
                let Some(val) = caller.data().allowed_env.get(&key).cloned() else {
                    return -1;
                };
                let vbytes = val.as_bytes();
                let copy_len = vbytes.len().min(out_max as usize);
                if mem
                    .write(&mut caller, out_ptr as usize, &vbytes[..copy_len])
                    .is_err()
                {
                    return -1;
                }
                copy_len as i32
            },
        )
        .map_err(|e| anyhow!("Linker error binding hsb_get_env: {}", e))?;

    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| anyhow!("WASM instantiation failed: {}", e))?
        .start(&mut store)
        .map_err(|e| anyhow!("WASM start hook failed: {}", e))?;

    let exit_code = if let Ok(main_fn) = instance.get_typed_func::<(), i32>(&store, "hsb_main") {
        main_fn
            .call(&mut store, ())
            .map_err(|e| anyhow!("WASM hsb_main execution error: {}", e))?
    } else if let Ok(start_fn) = instance.get_typed_func::<(), ()>(&store, "_start") {
        start_fn
            .call(&mut store, ())
            .map_err(|e| anyhow!("WASM _start execution error: {}", e))?;
        0
    } else {
        return Err(anyhow!(
            "WASM plugin must export 'hsb_main() -> i32' or '_start()'"
        ));
    };

    let data = store.into_data();
    Ok(WasmRunResult {
        exit_code,
        output: data.output,
        logs: data.logs,
    })
}
