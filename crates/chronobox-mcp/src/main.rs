use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use chronobox_core::ChronoBox;
use chronobox_wasm::{SandboxLimits, WasmSandbox};
use serde_json::{Value, json};

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                writeln!(stdout, "{err}")?;
                stdout.flush()?;
                continue;
            }
        };

        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        if method == "notifications/initialized" {
            continue;
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "chronobox-mcp", "version": "0.1.0" }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "chronobox_init",
                            "description": "Initialize a ChronoBox CoW store and capture the root snapshot of a repo.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "repo": { "type": "string" },
                                    "store": { "type": "string" }
                                },
                                "required": ["repo", "store"]
                            }
                        },
                        {
                            "name": "chronobox_fork",
                            "description": "Speculatively fork N isolated sub-millisecond CoW branches from a snapshot.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "store": { "type": "string" },
                                    "parent_id": { "type": "string" },
                                    "count": { "type": "integer", "default": 1 },
                                    "label": { "type": "string", "default": "agent" }
                                },
                                "required": ["store", "parent_id"]
                            }
                        },
                        {
                            "name": "chronobox_diff",
                            "description": "Compute a blake3 structural diff between two snapshots.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "store": { "type": "string" },
                                    "base_id": { "type": "string" },
                                    "target_id": { "type": "string" }
                                },
                                "required": ["store", "base_id", "target_id"]
                            }
                        },
                        {
                            "name": "chronobox_rollback",
                            "description": "Destroy a leaf snapshot branch and reclaim its state.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "store": { "type": "string" },
                                    "snapshot_id": { "type": "string" }
                                },
                                "required": ["store", "snapshot_id"]
                            }
                        },
                        {
                            "name": "chronobox_exec",
                            "description": "Execute a .wasm/.wat module inside a fuel-capped WASI sandbox mounted on a snapshot.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "store": { "type": "string" },
                                    "snapshot_id": { "type": "string" },
                                    "wasm_path": { "type": "string" },
                                    "max_fuel": { "type": "integer", "default": 10000000 }
                                },
                                "required": ["store", "snapshot_id", "wasm_path"]
                            }
                        }
                    ]
                }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(json!({}));
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                match dispatch_tool(name, &args) {
                    Ok(payload) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": payload.to_string() }]
                        }
                    }),
                    Err(msg) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": msg }]
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        writeln!(stdout, "{response}")?;
        stdout.flush()?;
    }

    Ok(())
}

fn dispatch_tool(name: &str, args: &Value) -> Result<Value, String> {
    let req_str = |k: &str| -> Result<String, String> {
        args.get(k)
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| format!("missing required string argument: {k}"))
    };

    match name {
        "chronobox_init" => {
            let repo = PathBuf::from(req_str("repo")?);
            let store = PathBuf::from(req_str("store")?);
            let (_engine, root) = ChronoBox::init(&repo, &store).map_err(|e| e.to_string())?;
            Ok(json!({ "root": root }))
        }
        "chronobox_fork" => {
            let store = PathBuf::from(req_str("store")?);
            let parent_id = req_str("parent_id")?;
            let count = args.get("count").and_then(Value::as_u64).unwrap_or(1) as usize;
            let label = args.get("label").and_then(Value::as_str).unwrap_or("agent");
            let mut engine = ChronoBox::load(&store).map_err(|e| e.to_string())?;
            let (branches, duration_us) = engine
                .fork_many(&parent_id, count, label)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "duration_us": duration_us, "branches": branches }))
        }
        "chronobox_diff" => {
            let store = PathBuf::from(req_str("store")?);
            let base_id = req_str("base_id")?;
            let target_id = req_str("target_id")?;
            let engine = ChronoBox::load(&store).map_err(|e| e.to_string())?;
            let diffs = engine.diff(&base_id, &target_id).map_err(|e| e.to_string())?;
            Ok(json!({ "diffs": diffs }))
        }
        "chronobox_rollback" => {
            let store = PathBuf::from(req_str("store")?);
            let snapshot_id = req_str("snapshot_id")?;
            let mut engine = ChronoBox::load(&store).map_err(|e| e.to_string())?;
            engine.rollback(&snapshot_id).map_err(|e| e.to_string())?;
            Ok(json!({ "rolled_back": snapshot_id }))
        }
        "chronobox_exec" => {
            let store = PathBuf::from(req_str("store")?);
            let snapshot_id = req_str("snapshot_id")?;
            let wasm_path = PathBuf::from(req_str("wasm_path")?);
            let max_fuel = args.get("max_fuel").and_then(Value::as_u64).unwrap_or(10_000_000);
            let engine = ChronoBox::load(&store).map_err(|e| e.to_string())?;
            let snap = engine
                .list_snapshots()
                .into_iter()
                .find(|s| s.id == snapshot_id)
                .ok_or_else(|| format!("snapshot not found: {snapshot_id}"))?;
            let wasm_bytes = fs::read(&wasm_path).map_err(|e| e.to_string())?;
            let sandbox = WasmSandbox::new().map_err(|e| e.to_string())?;
            let limits = SandboxLimits {
                max_fuel,
                ..SandboxLimits::default()
            };
            let res = sandbox
                .run_bytes(&wasm_bytes, &snap.path, &["cbox-mcp"], &limits)
                .map_err(|e| e.to_string())?;
            Ok(json!(res))
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}
