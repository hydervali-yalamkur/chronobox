use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use wasmtime::{Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("sandbox exceeded CPU fuel limit ({limit} instructions)")]
    FuelExhausted { limit: u64 },

    #[error("wasmtime execution error: {0}")]
    Wasmtime(#[from] wasmtime::Error),

    #[error("workspace directory does not exist: {0}")]
    InvalidWorkspace(String),
}

pub type Result<T> = std::result::Result<T, SandboxError>;

/// Resource guardrails enforced on every sandbox execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxLimits {
    /// Maximum WebAssembly instructions allowed before deterministic termination.
    pub max_fuel: u64,
    /// Maximum linear memory (bytes) the guest module can allocate.
    pub max_memory_bytes: usize,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            max_fuel: 10_000_000,
            max_memory_bytes: 64 * 1024 * 1024, // 64 MiB
        }
    }
}

/// Telemetry and captured output from a single sandboxed execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub fuel_consumed: u64,
    pub duration_us: u128,
}

struct SandboxState {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

/// Sub-millisecond WASI micro-sandbox backed by Wasmtime.
pub struct WasmSandbox {
    engine: Engine,
}

impl WasmSandbox {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        Ok(Self { engine })
    }

    /// Execute a WebAssembly module (binary `.wasm` or `.wat` text) with `workspace_dir`
    /// mounted as `/workspace` inside the sandbox.
    pub fn run_bytes(
        &self,
        wasm_bytes: &[u8],
        workspace_dir: &Path,
        args: &[&str],
        limits: &SandboxLimits,
    ) -> Result<ExecResult> {
        if !workspace_dir.is_dir() {
            return Err(SandboxError::InvalidWorkspace(
                workspace_dir.display().to_string(),
            ));
        }

        let start = Instant::now();
        let module = Module::new(&self.engine, wasm_bytes)?;

        let stdout_pipe = MemoryOutputPipe::new(1024 * 1024);
        let stderr_pipe = MemoryOutputPipe::new(1024 * 1024);

        let mut wasi_builder = WasiCtxBuilder::new();
        wasi_builder
            .stdout(stdout_pipe.clone())
            .stderr(stderr_pipe.clone())
            .args(args)
            .preopened_dir(workspace_dir, "/workspace", FsPerms::ReadWrite)?;

        let store_limits = StoreLimitsBuilder::new()
            .memory_size(limits.max_memory_bytes)
            .build();

        let state = SandboxState {
            wasi: wasi_builder.build_p1(),
            limits: store_limits,
        };

        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(limits.max_fuel)?;

        let mut linker = Linker::new(&self.engine);
        p1::add_to_linker_sync(&mut linker, |s: &mut SandboxState| &mut s.wasi)?;

        let instance = linker.instantiate(&mut store, &module)?;
        let entry = instance.get_typed_func::<(), ()>(&mut store, "_start")?;

        let exec_outcome = entry.call(&mut store, ());
        let remaining_fuel = store.get_fuel().unwrap_or(0);
        let fuel_consumed = limits.max_fuel.saturating_sub(remaining_fuel);
        let duration_us = start.elapsed().as_micros();

        let exit_code = match exec_outcome {
            Ok(()) => 0,
            Err(err) => {
                if let Some(Trap::OutOfFuel) = err.downcast_ref::<Trap>() {
                    return Err(SandboxError::FuelExhausted {
                        limit: limits.max_fuel,
                    });
                }
                return Err(SandboxError::Wasmtime(err));
            }
        };

        let stdout = String::from_utf8_lossy(&stdout_pipe.contents()).to_string();
        let stderr = String::from_utf8_lossy(&stderr_pipe.contents()).to_string();

        Ok(ExecResult {
            exit_code,
            stdout,
            stderr,
            fuel_consumed,
            duration_us,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_wasm_sandbox_exec_and_fuel_telemetry() {
        let workspace = tempdir().unwrap();
        let sandbox = WasmSandbox::new().unwrap();

        let wat = r#"
        (module
          (func (export "_start")
            (local $i i32)
            (loop $continue
              (local.set $i (i32.add (local.get $i) (i32.const 1)))
              (br_if $continue (i32.lt_u (local.get $i) (i32.const 100)))
            )
          )
        )
        "#;

        let res = sandbox
            .run_bytes(wat.as_bytes(), workspace.path(), &["agent-task"], &SandboxLimits::default())
            .unwrap();

        assert_eq!(res.exit_code, 0);
        assert!(res.fuel_consumed > 0);
        println!(
            "WASI sandbox executed in {} µs (fuel consumed: {})",
            res.duration_us, res.fuel_consumed
        );
    }

    #[test]
    fn test_wasm_sandbox_kills_infinite_loop() {
        let workspace = tempdir().unwrap();
        let sandbox = WasmSandbox::new().unwrap();

        let wat = r#"
        (module
          (func (export "_start")
            (loop $forever
              (br $forever)
            )
          )
        )
        "#;

        let limits = SandboxLimits {
            max_fuel: 5_000,
            max_memory_bytes: 16 * 1024 * 1024,
        };

        let err = sandbox
            .run_bytes(wat.as_bytes(), workspace.path(), &["rogue-agent"], &limits)
            .unwrap_err();

        assert!(matches!(err, SandboxError::FuelExhausted { limit: 5_000 }));
        println!("Infinite loop deterministically killed: {err}");
    }
}
