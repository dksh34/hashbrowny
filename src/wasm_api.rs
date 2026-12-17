//! Browser `wasm32-unknown-unknown` Sandbox & Portable Transpiler Bindings (`src/wasm_api.rs`)
//!
//! Exposes zero-backend syntax validation, registry introspection, and Bash/Zsh/PowerShell
//! compilation in pure Rust and via `#[cfg(target_arch = "wasm32")]` C-ABI exports.

use crate::compiler::{compile_source, TargetShell};
use crate::grammar::diagnostics::parse_script_with_diagnostics;
use crate::grammar::registry::global_registry;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct WasmValidationResult {
    pub valid: bool,
    pub statement_count: usize,
    pub error: Option<String>,
    pub line: Option<usize>,
    pub col: Option<usize>,
    pub suggestion: Option<String>,
}

/// Validates `.hsb` syntax returning a JSON-serialized [`WasmValidationResult`].
pub fn validate_hsb_syntax(source: &str) -> String {
    let res = match parse_script_with_diagnostics(source) {
        Ok(prog) => WasmValidationResult {
            valid: true,
            statement_count: prog.statements.len(),
            error: None,
            line: None,
            col: None,
            suggestion: None,
        },
        Err(diag) => WasmValidationResult {
            valid: false,
            statement_count: 0,
            error: Some(diag.message),
            line: Some(diag.line),
            col: Some(diag.col),
            suggestion: diag.suggestion,
        },
    };
    serde_json::to_string(&res).unwrap_or_else(|_| "{\"valid\":false}".to_string())
}

/// Compiles `.hsb` source to dependency-free POSIX Bash script text (or `ERROR: ...`).
pub fn compile_hsb_to_bash(source: &str) -> String {
    match compile_source(source, TargetShell::Bash) {
        Ok(code) => code,
        Err(e) => format!("ERROR: {}", e),
    }
}

/// Compiles `.hsb` source to PowerShell `.ps1` script text (or `ERROR: ...`).
pub fn compile_hsb_to_ps1(source: &str) -> String {
    match compile_source(source, TargetShell::Pwsh) {
        Ok(code) => code,
        Err(e) => format!("ERROR: {}", e),
    }
}

/// Compiles `.hsb` source to Zsh script text (or `ERROR: ...`).
pub fn compile_hsb_to_zsh(source: &str) -> String {
    match compile_source(source, TargetShell::Zsh) {
        Ok(code) => code,
        Err(e) => format!("ERROR: {}", e),
    }
}

/// Returns the entire `global_registry()` command catalog as pretty JSON.
pub fn dump_registry_json() -> String {
    serde_json::to_string(global_registry()).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(target_arch = "wasm32")]
mod ffi {
    use super::*;

    #[no_mangle]
    pub extern "C" fn hsb_alloc(len: usize) -> *mut u8 {
        let mut buf = Vec::<u8>::with_capacity(len);
        let ptr = buf.as_mut_ptr();
        std::mem::forget(buf);
        ptr
    }

    #[no_mangle]
    pub extern "C" fn hsb_free(ptr: *mut u8, len: usize) {
        if !ptr.is_null() {
            unsafe {
                let _ = Vec::from_raw_parts(ptr, 0, len);
            }
        }
    }

    fn return_string_to_js(s: String) -> u64 {
        let bytes = s.into_bytes();
        let len = bytes.len() as u32;
        let ptr = Box::into_raw(bytes.into_boxed_slice()) as *mut u8 as u32;
        ((ptr as u64) << 32) | (len as u64)
    }

    fn read_utf8_from_js(ptr: *const u8, len: usize) -> String {
        if ptr.is_null() || len == 0 {
            return String::new();
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf8_lossy(slice).into_owned()
    }

    #[no_mangle]
    pub extern "C" fn hsb_wasm_compile_bash(ptr: *const u8, len: usize) -> u64 {
        let src = read_utf8_from_js(ptr, len);
        return_string_to_js(compile_hsb_to_bash(&src))
    }

    #[no_mangle]
    pub extern "C" fn hsb_wasm_compile_ps1(ptr: *const u8, len: usize) -> u64 {
        let src = read_utf8_from_js(ptr, len);
        return_string_to_js(compile_hsb_to_ps1(&src))
    }

    #[no_mangle]
    pub extern "C" fn hsb_wasm_validate(ptr: *const u8, len: usize) -> u64 {
        let src = read_utf8_from_js(ptr, len);
        return_string_to_js(validate_hsb_syntax(&src))
    }

    #[no_mangle]
    pub extern "C" fn hsb_wasm_registry_json() -> u64 {
        return_string_to_js(dump_registry_json())
    }
}
