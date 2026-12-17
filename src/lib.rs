//! Hashbrowny (`hsb`) — Cross-Platform Structured English Scripting Language & Shell

#[cfg(not(target_arch = "wasm32"))]
pub mod builders;
pub mod compiler;
#[cfg(not(target_arch = "wasm32"))]
pub mod engine;
pub mod grammar;
#[cfg(not(target_arch = "wasm32"))]
pub mod lsp;
#[cfg(not(target_arch = "wasm32"))]
pub mod os;
#[cfg(not(target_arch = "wasm32"))]
pub mod pkg;
#[cfg(not(target_arch = "wasm32"))]
pub mod playground;
#[cfg(not(target_arch = "wasm32"))]
pub mod repl;
#[cfg(not(target_arch = "wasm32"))]
pub mod tui;
pub mod wasm_api;
