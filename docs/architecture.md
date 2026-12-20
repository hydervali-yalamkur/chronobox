# ChronoBox Architecture & Low-Level Design (LLD)

## High-Level Data Flow

```mermaid
flowchart LR
    Agent["Agent Harness (MCP Client)"] -- "JSON-RPC 2.0 stdio" --> MCP["chronobox-mcp (cbox-mcp)"]
    User["Developer"] -- "CLI flags" --> CLI["chronobox-cli (cbox)"]
    MCP --> Core["chronobox-core"]
    CLI --> Core
    CLI --> Wasm["chronobox-wasm"]
    MCP --> Wasm
    Core -- "dag.json + blake3 diff" --> Store[".chronobox/ Store"]
    Core -- "fork_many / rollback" --> CoW["chronobox-cow"]
    CoW -- "clonefile(2) / reflink" --> FS["APFS / Linux CoW Extents"]
    Wasm -- "WASI p1 + fuel + memory cap" --> Snap["Snapshot Workspace (/workspace)"]
```

## Crate Responsibilities & Key Contracts
* **`chronobox-cow`**: OS-native copy-on-write directory cloning (`clonetree`).
* **`chronobox-core`**: Persistent Snapshot DAG (`dag.json`), `fork_many`, `blake3` structural diffing, and leaf `rollback`.
* **`chronobox-wasm`**: Wasmtime v51 WASI sandbox with fuel metering, memory caps, and `/workspace` mounts.
* **`chronobox-cli`**: `cbox` CLI (`init`, `fork`, `list`, `diff`, `rollback`, `exec`).
* **`chronobox-mcp`**: `cbox-mcp` JSON-RPC 2.0 `stdio` MCP server.
