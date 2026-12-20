#set page(
  paper: "us-letter",
  margin: (x: 0.65in, y: 0.75in),
  columns: 2,
  numbering: "1",
)
#set text(font: "Times New Roman", size: 9.5pt)
#set par(justify: true, leading: 0.55em, first-line-indent: 1em)
#set heading(numbering: "I.A.")
#show heading.where(level: 1): it => [
  #set align(center)
  #set text(size: 10pt, weight: "bold")
  #v(0.6em)
  #smallcaps(it)
  #v(0.3em)
]
#show heading.where(level: 2): it => [
  #set text(size: 9.5pt, style: "italic", weight: "regular")
  #v(0.4em)
  #it
  #v(0.2em)
]

#place(
  top + center,
  scope: "parent",
  float: true,
  [
    #text(size: 18pt, weight: "bold")[
      ChronoBox: Sub-Millisecond Copy-on-Write Time-Travel Sandboxes for Speculative AI Coding Agents
    ]
    #v(0.8em)
    #text(size: 11pt)[Hydervali Yalamkur] \
    #text(size: 9.5pt, style: "italic")[Independent Systems Research — Atlanta, GA, USA] \
    #text(size: 9pt)[github.com/hydervali-yalamkur/chronobox]
    #v(1.2em)
  ]
)

#text(weight: "bold", style: "italic")[Abstract—]
Autonomous software engineering agents are transitioning from sequential edit-test loops to parallel speculative execution, where multiple candidate patches are evaluated concurrently before committing a winning state. Existing isolation primitives are ill-suited for this workload: container runtimes incur multi-second cold-start latency and significant storage amplification, while Git worktrees lack execution sandboxing and degrade linearly with repository size. We present ChronoBox, a Rust-based runtime combining OS-native Copy-on-Write (CoW) filesystem cloning (APFS clonefile and Linux reflinks), a persistent Snapshot Directed Acyclic Graph (DAG), BLAKE3 structural diffing, Wasmtime v51 WASI micro-sandboxes with deterministic CPU fuel metering, and a native JSON-RPC 2.0 Model Context Protocol (MCP) server. Evaluated on a 1,000-file Rust repository on Apple Silicon, ChronoBox forks five isolated parallel branches in 41.49 ms median (8.3 ms/branch)—10.9x faster than git worktree and 22.0x faster than full directory copies—while enforcing sub-20 ms sandboxed execution with deterministic infinite-loop termination.

#v(0.5em)
#text(weight: "bold", style: "italic")[Index Terms—] Copy-on-Write, WebAssembly, WASI, AI Coding Agents, Sandboxing, Model Context Protocol, Rust.

= Introduction
Modern AI coding agents increasingly rely on tree-search and parallel sampling strategies to solve complex repository-level engineering tasks. Rather than mutating a single working tree sequentially, an orchestrator forks $N$ isolated workspaces, applies competing patches, runs verification suites, and discards losing branches.

Traditional isolation mechanisms impose severe bottlenecks on this pattern. Docker and OCI containers require image layering, daemon round-trips, and overlay mounts that routinely exceed 1–3 seconds per branch. Conversely, lightweight version-control primitives such as `git worktree` avoid container overhead but materialize full file copies on disk and provide zero process or resource isolation against runaway agent code.

ChronoBox addresses both gaps by decoupling workspace state cloning from execution isolation:
- *Zero-copy branching:* Delegates directory cloning to OS-native CoW syscalls (`clonefile(2)` on macOS APFS; `FICLONE` reflinks on Linux Btrfs/XFS).
- *Deterministic state management:* Tracks lineage in a persistent Snapshot DAG with `blake3` content-addressed diffing and $O(1)$ leaf rollback.
- *Fuel-metered execution:* Runs untrusted agent workloads inside Wasmtime v51 WASI micro-sandboxes with hard CPU instruction (fuel) and linear memory ceilings.
- *Agent-native interface:* Exposes all primitives over `stdio` via a zero-dependency JSON-RPC 2.0 MCP server.

= System Architecture
ChronoBox is implemented in Rust (Edition 2024) as a five-crate Cargo workspace designed for minimal runtime overhead and strict separation of concerns.

== Copy-on-Write Engine (`chronobox-cow`)
The CoW layer wraps OS-native reflinks via `clonetree`. On macOS APFS, cloning a directory tree creates new directory entries pointing to identical underlying storage extents without duplicating data blocks until a write occurs. This reduces branching complexity from $O("bytes")$ to $O("metadata")$.

== Snapshot DAG & Diffing (`chronobox-core`)
`chronobox-core` maintains a persistent `dag.json` manifest mapping each UUID snapshot to its parent ID, label, and isolated workspace path. Speculative branching is exposed via `fork_many(parent, count, label)`. Structural diffs between any two snapshots walk both trees and compare 256-bit `blake3` digests to classify files as Added, Modified, or Deleted. Losing branches are reclaimed atomically via `rollback(id)`.

== WASI Micro-Sandbox (`chronobox-wasm`)
To prevent rogue or hallucinated agent code from exhausting host resources or escaping the workspace, `chronobox-wasm` embeds Wasmtime v51 with WASI Preview 1. Each execution mounts only the target snapshot directory at `/workspace` (`FsPerms::ReadWrite`), enforces a hard linear memory cap (default 64 MiB), disables host networking, and enables instruction-level fuel metering. If a guest enters an infinite loop, Wasmtime traps deterministically with `Trap::OutOfFuel`.

== CLI & MCP Server (`chronobox-cli`, `chronobox-mcp`)
`cbox` provides a local developer CLI (`init`, `fork`, `list`, `diff`, `rollback`, `exec`). `cbox-mcp` exposes the same five operations as Model Context Protocol tools over `stdio` JSON-RPC 2.0, enabling direct integration with autonomous coding harnesses.

= Evaluation
All benchmarks were executed on an Apple Silicon MacBook Pro running macOS (APFS) using release-compiled Rust binaries (`cargo build --release`).

== Parallel Branching Latency
We generated a synthetic 1,000-file Rust repository (20 modules × 50 files) and measured wall-clock latency to fork 5 isolated parallel branches across 5 independent runs (`benchmarks/run_bench.py`).

#figure(
  table(
    columns: (auto, auto, auto, auto),
    inset: 5pt,
    align: (left, center, center, center),
    [*Method (5 Branches, 1k Files)*], [*Median*], [*Min / Max*], [*Relative*],
    [*ChronoBox (APFS CoW)*], [*41.49 ms*], [38.53 / 42.28], [*1.0×*],
    [`git worktree add` (×5)], [452.39 ms], [448.39 / 534.21], [10.9× slower],
    [`cp -R` full copy (×5)], [911.56 ms], [875.40 / 976.58], [22.0× slower],
  ),
  caption: [Wall-clock latency for forking 5 isolated branches of a 1,000-file repository on macOS APFS.]
)

ChronoBox achieves a median latency of 41.49 ms (8.30 ms per branch), outperforming `git worktree` by 10.9× and `cp -R` by 22.0× while incurring near-zero immediate disk amplification. On small repositories, 5-branch forks complete in 1.492 ms (1,492 µs).

== WASI Sandbox Overhead & Safety
In release mode, instantiating and executing a WASI module (`_start` loop consuming 8,001 fuel units) mounted on a forked snapshot completes in 13.682 ms. Under a 5,000-instruction fuel budget, an adversarial infinite-loop module is deterministically terminated without host CPU starvation.

= Conclusion & Future Work
ChronoBox demonstrates that pairing OS-native Copy-on-Write filesystems with fuel-metered WebAssembly sandboxes eliminates the latency and storage bottlenecks of parallel AI agent execution. Future work includes Linux `io_uring`-accelerated DAG diffing, WASI Preview 2 component-model support, and multi-agent conflict resolution for merging concurrent winning branches.

= References
#set text(size: 8.5pt)
#set par(first-line-indent: 0em)
[1] Apple Inc., "Apple File System Reference — clonefile(2)," macOS Developer Documentation. \
[2] Bytecode Alliance, "Wasmtime: A fast and secure runtime for WebAssembly," v51.0.2, 2026. \
[3] J. O'Connor et al., "BLAKE3: One function, fast everywhere," 2020. \
[4] Anthropic, "Model Context Protocol (MCP) Specification," 2024.
