import os
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

CBOX = Path("./target/release/cbox").resolve()
NUM_DIRS = 20
FILES_PER_DIR = 50
BRANCH_COUNT = 5
RUNS = 5

def create_synthetic_repo(repo_dir: Path):
    repo_dir.mkdir(parents=True, exist_ok=True)
    payload = "pub fn compute(x: u64) -> u64 { x.wrapping_mul(31).wrapping_add(7) }\n" * 60
    for d in range(NUM_DIRS):
        sub = repo_dir / f"module_{d:02d}"
        sub.mkdir()
        for f in range(FILES_PER_DIR):
            (sub / f"file_{f:02d}.rs").write_text(payload)
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=repo_dir, check=True)
    subprocess.run(["git", "config", "user.email", "bench@chronobox.dev"], cwd=repo_dir, check=True)
    subprocess.run(["git", "config", "user.name", "ChronoBox Bench"], cwd=repo_dir, check=True)
    subprocess.run(["git", "add", "."], cwd=repo_dir, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=repo_dir, check=True)

def bench_chronobox(repo_dir: Path, tmp_root: Path):
    latencies = []
    for r in range(RUNS):
        store = tmp_root / f"cbox_store_{r}"
        out = subprocess.check_output(
            [str(CBOX), "--store", str(store), "init", "--repo", str(repo_dir)],
            text=True,
        )
        root_id = [l.split()[-1] for l in out.splitlines() if "Root snapshot ID:" in l][0]

        t0 = time.perf_counter()
        subprocess.run(
            [str(CBOX), "--store", str(store), "fork", "--parent", root_id, "--count", str(BRANCH_COUNT), "--label", "agent"],
            stdout=subprocess.DEVNULL,
            check=True,
        )
        latencies.append((time.perf_counter() - t0) * 1000.0)
        shutil.rmtree(store)
    return latencies

def bench_full_copy(repo_dir: Path, tmp_root: Path):
    latencies = []
    for r in range(RUNS):
        dest_root = tmp_root / f"copy_run_{r}"
        dest_root.mkdir()
        t0 = time.perf_counter()
        for i in range(BRANCH_COUNT):
            subprocess.run(["cp", "-R", str(repo_dir), str(dest_root / f"branch_{i}")], check=True)
        latencies.append((time.perf_counter() - t0) * 1000.0)
        shutil.rmtree(dest_root)
    return latencies

def bench_git_worktree(repo_dir: Path, tmp_root: Path):
    latencies = []
    for r in range(RUNS):
        wt_root = tmp_root / f"wt_run_{r}"
        wt_root.mkdir()
        t0 = time.perf_counter()
        for i in range(BRANCH_COUNT):
            subprocess.run(
                ["git", "worktree", "add", "-q", "--detach", str(wt_root / f"branch_{i}"), "HEAD"],
                cwd=repo_dir,
                check=True,
            )
        latencies.append((time.perf_counter() - t0) * 1000.0)
        for i in range(BRANCH_COUNT):
            subprocess.run(["git", "worktree", "remove", "--force", str(wt_root / f"branch_{i}")], cwd=repo_dir, check=True)
        shutil.rmtree(wt_root)
    return latencies

def main():
    if not CBOX.exists():
        raise SystemExit("Release binary not found. Run: cargo build --release -p chronobox-cli")

    with tempfile.TemporaryDirectory(prefix="chronobox-bench-") as tmp:
        tmp_root = Path(tmp)
        repo_dir = tmp_root / "synthetic-repo"
        print(f"Generating {NUM_DIRS * FILES_PER_DIR}-file synthetic repository...")
        create_synthetic_repo(repo_dir)

        print(f"Benchmarking {BRANCH_COUNT} parallel branches ({RUNS} runs each)...\n")
        cbox_ms = bench_chronobox(repo_dir, tmp_root)
        wt_ms = bench_git_worktree(repo_dir, tmp_root)
        cp_ms = bench_full_copy(repo_dir, tmp_root)

        cbox_med = statistics.median(cbox_ms)
        wt_med = statistics.median(wt_ms)
        cp_med = statistics.median(cp_ms)

        print("| Method (5 Parallel Branches, 1,000 Files) | Median (ms) | Min (ms) | Max (ms) | Speedup vs ChronoBox |")
        print("| :--- | :---: | :---: | :---: | :---: |")
        print(f"| **ChronoBox (APFS CoW)** | **{cbox_med:.2f} ms** | {min(cbox_ms):.2f} | {max(cbox_ms):.2f} | **1.0x (baseline)** |")
        print(f"| `git worktree add` (x5) | {wt_med:.2f} ms | {min(wt_ms):.2f} | {max(wt_ms):.2f} | {wt_med / cbox_med:.1f}x slower |")
        print(f"| `cp -R` full copy (x5) | {cp_med:.2f} ms | {min(cp_ms):.2f} | {max(cp_ms):.2f} | {cp_med / cbox_med:.1f}x slower |")

if __name__ == "__main__":
    main()
