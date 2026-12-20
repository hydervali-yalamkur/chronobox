use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use clonetree::{Options, clone_tree};
use thiserror::Error;

/// Errors returned by Copy-on-Write filesystem operations.
#[derive(Debug, Error)]
pub enum CowError {
    #[error("source workspace does not exist or is not a directory: {0}")]
    InvalidSource(PathBuf),

    #[error("destination workspace already exists: {0}")]
    DestinationExists(PathBuf),

    #[error("copy-on-write clone failed: {0}")]
    CloneFailed(#[from] clonetree::Error),

    #[error("filesystem I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, CowError>;

/// Telemetry captured for a single workspace clone operation.
#[derive(Debug, Clone)]
pub struct CloneStats {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub duration_us: u128,
}

/// Abstraction over OS-native Copy-on-Write directory cloning.
pub trait CowBackend: Send + Sync {
    /// Atomically clone `src` to `dst` using CoW primitives when available.
    fn clone_workspace(&self, src: &Path, dst: &Path) -> Result<CloneStats>;

    /// Remove a cloned workspace directory.
    fn destroy_workspace(&self, path: &Path) -> Result<()>;
}

/// Production CoW backend using APFS `clonefile(2)` on macOS
/// and reflink/block-cloning on Linux (Btrfs, XFS, overlayfs).
#[derive(Debug, Default, Clone)]
pub struct NativeCowBackend;

impl NativeCowBackend {
    pub fn new() -> Self {
        Self
    }
}

impl CowBackend for NativeCowBackend {
    fn clone_workspace(&self, src: &Path, dst: &Path) -> Result<CloneStats> {
        if !src.is_dir() {
            return Err(CowError::InvalidSource(src.to_path_buf()));
        }
        if dst.exists() {
            return Err(CowError::DestinationExists(dst.to_path_buf()));
        }

        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }

        let start = Instant::now();
        let options = Options::new();
        clone_tree(src, dst, &options)?;
        let duration_us = start.elapsed().as_micros();

        Ok(CloneStats {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            duration_us,
        })
    }

    fn destroy_workspace(&self, path: &Path) -> Result<()> {
        if path.exists() {
            fs::remove_dir_all(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_cow_clone_isolation() {
        let root = tempdir().unwrap();
        let src = root.path().join("repo");
        let dst = root.path().join("branch-1");

        fs::create_dir_all(src.join("src")).unwrap();
        fs::write(src.join("src/main.rs"), "fn main() { println!(\"v1\"); }").unwrap();

        let backend = NativeCowBackend::new();
        let stats = backend.clone_workspace(&src, &dst).unwrap();
        assert!(dst.join("src/main.rs").exists());

        // Mutate the clone and prove the original stays untouched (true CoW isolation).
        fs::write(dst.join("src/main.rs"), "fn main() { println!(\"v2\"); }").unwrap();

        let src_content = fs::read_to_string(src.join("src/main.rs")).unwrap();
        let dst_content = fs::read_to_string(dst.join("src/main.rs")).unwrap();
        assert_eq!(src_content, "fn main() { println!(\"v1\"); }");
        assert_eq!(dst_content, "fn main() { println!(\"v2\"); }");

        println!("Isolated clone completed in {} µs", stats.duration_us);

        backend.destroy_workspace(&dst).unwrap();
        assert!(!dst.exists());
    }

    #[test]
    fn test_cow_500_files_latency() {
        let root = tempdir().unwrap();
        let src = root.path().join("large-repo");
        fs::create_dir_all(&src).unwrap();

        // Generate 500 synthetic source files across 10 directories.
        let payload = "pub fn compute(x: u64) -> u64 { x.wrapping_mul(31) }\n".repeat(40);
        for dir_idx in 0..10 {
            let dir = src.join(format!("mod_{dir_idx}"));
            fs::create_dir_all(&dir).unwrap();
            for file_idx in 0..50 {
                fs::write(dir.join(format!("file_{file_idx}.rs")), &payload).unwrap();
            }
        }

        let backend = NativeCowBackend::new();
        let dst = root.path().join("fork-0");
        let stats = backend.clone_workspace(&src, &dst).unwrap();

        assert!(dst.join("mod_9/file_49.rs").exists());
        println!(
            "Cloned 500-file repo (~1 MB) in {} µs ({:.3} ms)",
            stats.duration_us,
            stats.duration_us as f64 / 1000.0
        );
    }
}
