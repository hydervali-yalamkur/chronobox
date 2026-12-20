use std::fs;
use std::path::PathBuf;

use chronobox_core::{ChangeKind, ChronoBox};
use chronobox_wasm::{SandboxLimits, WasmSandbox};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "cbox", about = "ChronoBox: Sub-millisecond CoW time-travel sandboxes for AI agents")]
struct Cli {
    /// Path to the ChronoBox store directory
    #[arg(long, default_value = ".chronobox")]
    store: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a ChronoBox store and capture the root snapshot
    Init {
        /// Source repository directory to snapshot
        #[arg(long)]
        repo: PathBuf,
    },
    /// Speculatively fork N isolated CoW branches from an existing snapshot
    Fork {
        /// Parent snapshot ID
        #[arg(long)]
        parent: String,
        /// Number of parallel branches to create
        #[arg(long, default_value_t = 1)]
        count: usize,
        /// Label prefix for forked branches
        #[arg(long, default_value = "branch")]
        label: String,
    },
    /// List all snapshots in the DAG
    List,
    /// Compute blake3 structural diff between two snapshots
    Diff {
        #[arg(long)]
        base: String,
        #[arg(long)]
        target: String,
    },
    /// Destroy a leaf snapshot and roll back its branch
    Rollback {
        #[arg(long)]
        id: String,
    },
    /// Execute a .wasm/.wat module inside an isolated snapshot sandbox
    Exec {
        /// Snapshot ID to mount as /workspace
        #[arg(long)]
        id: String,
        /// Path to .wasm or .wat file
        #[arg(long)]
        wasm: PathBuf,
        /// Maximum CPU fuel instructions
        #[arg(long, default_value_t = 10_000_000)]
        max_fuel: u64,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Init { repo } => {
            let (_engine, root) = ChronoBox::init(&repo, &cli.store)?;
            println!("Initialized ChronoBox store at {}", cli.store.display());
            println!("Root snapshot ID: {}", root.id);
            println!("Workspace path:   {}", root.path.display());
        }
        Commands::Fork { parent, count, label } => {
            let mut engine = ChronoBox::load(&cli.store)?;
            let (branches, total_us) = engine.fork_many(&parent, count, &label)?;
            println!(
                "Forked {} branch(es) in {} µs ({:.3} ms):",
                branches.len(),
                total_us,
                total_us as f64 / 1000.0
            );
            for b in branches {
                println!("  - {} [{}] -> {}", b.id, b.label, b.path.display());
            }
        }
        Commands::List => {
            let engine = ChronoBox::load(&cli.store)?;
            for snap in engine.list_snapshots() {
                let parent = snap.parent_id.as_deref().unwrap_or("none");
                println!("{} | label={} | parent={}", snap.id, snap.label, parent);
            }
        }
        Commands::Diff { base, target } => {
            let engine = ChronoBox::load(&cli.store)?;
            let diffs = engine.diff(&base, &target)?;
            if diffs.is_empty() {
                println!("No differences.");
            } else {
                for d in diffs {
                    let tag = match d.kind {
                        ChangeKind::Added => "+",
                        ChangeKind::Modified => "~",
                        ChangeKind::Deleted => "-",
                    };
                    println!("[{tag}] {}", d.relative_path.display());
                }
            }
        }
        Commands::Rollback { id } => {
            let mut engine = ChronoBox::load(&cli.store)?;
            engine.rollback(&id)?;
            println!("Rolled back and destroyed snapshot {id}");
        }
        Commands::Exec { id, wasm, max_fuel } => {
            let engine = ChronoBox::load(&cli.store)?;
            let snap = engine
                .list_snapshots()
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("snapshot not found: {id}"))?;

            let wasm_bytes = fs::read(&wasm)?;
            let sandbox = WasmSandbox::new()?;
            let limits = SandboxLimits {
                max_fuel,
                ..SandboxLimits::default()
            };

            let res = sandbox.run_bytes(&wasm_bytes, &snap.path, &["cbox-exec"], &limits)?;
            println!(
                "Exit: {} | Duration: {} µs | Fuel: {}",
                res.exit_code, res.duration_us, res.fuel_consumed
            );
            if !res.stdout.is_empty() {
                println!("--- stdout ---\n{}", res.stdout);
            }
            if !res.stderr.is_empty() {
                eprintln!("--- stderr ---\n{}", res.stderr);
            }
        }
    }

    Ok(())
}
