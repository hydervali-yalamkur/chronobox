# ChronoBox

**Sub-millisecond Copy-on-Write (CoW) time-travel sandboxes for parallel AI coding agents, built in Rust.**

Autonomous coding agents are shifting from sequential loops to **parallel speculative execution**—forking 5–20 isolated branches to test competing patches, run verifications, and roll back failed attempts. Containers (Docker) introduce seconds of cold-start latency and gigabytes of disk amplification, while `git worktree` struggles with high branch factors and lacks execution isolation.

**ChronoBox** combines OS-native Copy-on-Write filesystem cloning (APFS `clonefile(2)` / Linux reflinks) with a deterministic **Snapshot DAG**, **`blake3`** structural diffing, a **Wasmtime v51 WASI micro-sandbox** (CPU fuel + linear memory caps), and a native **Model Context Protocol (MCP)** server.

![ChronoBox Demo](demo/chronobox-demo.gif)

---

## Benchmarks (Apple Silicon, macOS APFS)

Measured on a **1,000-file repository** (20 modules x 50 Rust source files) forking **5 isolated parallel branches** (`benchmarks/run_bench.py`, 5 runs):

| Method (5 Parallel Branches, 1,000 Files) | Median (ms) | Min (ms) | Max (ms) | Relative Speed |
| :--- | :---: | :---: | :---: | :---: |
| **ChronoBox (APFS CoW)** | **41.49 ms** | 38.53 | 42.28 | **1.0x (baseline)** |
| `git worktree add` (x5) | 452.39 ms | 448.39 | 534.21 | 10.9x slower |
| `cp -R` full copy (x5) | 911.56 ms | 875.40 | 976.58 | 22.0x slower |

* **Per-branch fork latency (1,000 files):** ~8.3 ms median, ~0 MB extra disk until written.
* **Small repo 5-branch fork (`cbox fork --count 5`):** `1.492 ms` (`1,492 us`).
* **WASI sandbox execution (`wasmtime` v51):** `13.68 ms` with deterministic infinite-loop termination via CPU fuel limits.

---

## Architecture

ChronoBox is organized as a modular Rust (Edition 2024) Cargo workspace:

* **`chronobox-cow`**: OS-native Copy-on-Write backend using APFS `clonefile(2)` on macOS and reflinks on Linux.
* **`chronobox-core`**: Persistent Snapshot DAG (`dag.json`), parallel `fork_many`, `blake3` content-addressed file diffing, and leaf `rollback`.
* **`chronobox-wasm`**: Wasmtime v51 WASI micro-sandbox mounting each snapshot at `/workspace` with hard CPU fuel limits, linear memory caps, and zero network access by default.
* **`chronobox-cli` (`cbox`)**: User-facing CLI binary for local workflows and benchmarking.
* **`chronobox-mcp` (`cbox-mcp`)**: Native JSON-RPC 2.0 `stdio` MCP server exposing `chronobox_init`, `chronobox_fork`, `chronobox_diff`, `chronobox_rollback`, and `chronobox_exec` to AI coding agents.

---

## Quickstart

### Build Release Binaries
```bash
cargo build --release --workspace
```

### CLI Usage (`cbox`)
```bash
./target/release/cbox init --repo /path/to/repo
./target/release/cbox fork --parent <ROOT_ID> --count 5 --label agent
./target/release/cbox exec --id <BRANCH_ID> --wasm task.wat --max-fuel 10000000
./target/release/cbox diff --base <ROOT_ID> --target <BRANCH_ID>
./target/release/cbox rollback --id <LOSER_ID>
```

### MCP Server (`cbox-mcp`)
Add ChronoBox to any MCP-compatible agent harness (Claude Code, Cursor, etc.):
```json
{
  "mcpServers": {
    "chronobox": {
      "command": "/path/to/chronobox/target/release/cbox-mcp"
    }
  }
}
```

---

## Reproducing Benchmarks
```bash
python3 benchmarks/run_bench.py
```

## License
MIT
