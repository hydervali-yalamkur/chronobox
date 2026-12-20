use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chronobox_cow::{CowBackend, CowError, NativeCowBackend};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("snapshot not found: {0}")]
    SnapshotNotFound(String),

    #[error("cannot rollback snapshot {0}: it still has active child branches")]
    HasActiveChildren(String),

    #[error("copy-on-write error: {0}")]
    Cow(#[from] CowError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// A single node in the ChronoBox Snapshot DAG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub label: String,
    pub path: PathBuf,
    pub created_at_ms: u128,
}

/// Type of filesystem mutation detected between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

/// A single file-level diff computed via `blake3` content hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub relative_path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedDag {
    nodes: HashMap<String, SnapshotNode>,
}

/// Core orchestrator managing Copy-on-Write snapshots, parallel forks, diffs, and rollbacks.
pub struct ChronoBox {
    store_root: PathBuf,
    nodes: HashMap<String, SnapshotNode>,
    backend: NativeCowBackend,
}

impl ChronoBox {
    /// Initialize a new ChronoBox store and capture the initial root snapshot from `source_repo`.
    pub fn init(source_repo: &Path, store_root: &Path) -> Result<(Self, SnapshotNode)> {
        fs::create_dir_all(store_root.join("snapshots"))?;

        let mut engine = Self {
            store_root: store_root.to_path_buf(),
            nodes: HashMap::new(),
            backend: NativeCowBackend::new(),
        };

        let root_id = Uuid::new_v4().to_string();
        let root_path = store_root.join("snapshots").join(&root_id);
        engine.backend.clone_workspace(source_repo, &root_path)?;

        let root_node = SnapshotNode {
            id: root_id.clone(),
            parent_id: None,
            label: "root".to_string(),
            path: root_path,
            created_at_ms: now_ms(),
        };

        engine.nodes.insert(root_id, root_node.clone());
        engine.save_state()?;

        Ok((engine, root_node))
    }

    /// Load an existing ChronoBox store from disk.
    pub fn load(store_root: &Path) -> Result<Self> {
        let raw = fs::read_to_string(store_root.join("dag.json"))?;
        let persisted: PersistedDag = serde_json::from_str(&raw)?;

        Ok(Self {
            store_root: store_root.to_path_buf(),
            nodes: persisted.nodes,
            backend: NativeCowBackend::new(),
        })
    }

    /// Fork a single isolated CoW branch from an existing snapshot.
    pub fn fork(&mut self, parent_id: &str, label: impl Into<String>) -> Result<SnapshotNode> {
        let parent = self
            .nodes
            .get(parent_id)
            .ok_or_else(|| CoreError::SnapshotNotFound(parent_id.to_string()))?
            .clone();

        let child_id = Uuid::new_v4().to_string();
        let child_path = self.store_root.join("snapshots").join(&child_id);

        self.backend.clone_workspace(&parent.path, &child_path)?;

        let node = SnapshotNode {
            id: child_id.clone(),
            parent_id: Some(parent.id),
            label: label.into(),
            path: child_path,
            created_at_ms: now_ms(),
        };

        self.nodes.insert(child_id, node.clone());
        self.save_state()?;

        Ok(node)
    }

    /// Speculatively fork `count` parallel branches from `parent_id`.
    pub fn fork_many(
        &mut self,
        parent_id: &str,
        count: usize,
        label_prefix: &str,
    ) -> Result<(Vec<SnapshotNode>, u128)> {
        let start = Instant::now();
        let mut branches = Vec::with_capacity(count);
        for i in 0..count {
            let branch = self.fork(parent_id, format!("{label_prefix}-{i}"))?;
            branches.push(branch);
        }
        Ok((branches, start.elapsed().as_micros()))
    }

    /// Compute a deterministic `blake3` file diff between `base_id` and `target_id`.
    pub fn diff(&self, base_id: &str, target_id: &str) -> Result<Vec<FileDiff>> {
        let base = self
            .nodes
            .get(base_id)
            .ok_or_else(|| CoreError::SnapshotNotFound(base_id.to_string()))?;
        let target = self
            .nodes
            .get(target_id)
            .ok_or_else(|| CoreError::SnapshotNotFound(target_id.to_string()))?;

        let base_hashes = hash_tree(&base.path)?;
        let target_hashes = hash_tree(&target.path)?;

        let mut diffs = Vec::new();

        for (rel_path, target_hash) in &target_hashes {
            match base_hashes.get(rel_path) {
                None => diffs.push(FileDiff {
                    relative_path: rel_path.clone(),
                    kind: ChangeKind::Added,
                }),
                Some(base_hash) if base_hash != target_hash => diffs.push(FileDiff {
                    relative_path: rel_path.clone(),
                    kind: ChangeKind::Modified,
                }),
                _ => {}
            }
        }

        for rel_path in base_hashes.keys() {
            if !target_hashes.contains_key(rel_path) {
                diffs.push(FileDiff {
                    relative_path: rel_path.clone(),
                    kind: ChangeKind::Deleted,
                });
            }
        }

        diffs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(diffs)
    }

    /// Destroy a leaf branch and remove it from the Snapshot DAG.
    pub fn rollback(&mut self, snapshot_id: &str) -> Result<()> {
        let has_children = self
            .nodes
            .values()
            .any(|n| n.parent_id.as_deref() == Some(snapshot_id));
        if has_children {
            return Err(CoreError::HasActiveChildren(snapshot_id.to_string()));
        }

        let node = self
            .nodes
            .remove(snapshot_id)
            .ok_or_else(|| CoreError::SnapshotNotFound(snapshot_id.to_string()))?;

        self.backend.destroy_workspace(&node.path)?;
        self.save_state()?;
        Ok(())
    }

    /// List all active snapshots in the DAG.
    pub fn list_snapshots(&self) -> Vec<&SnapshotNode> {
        self.nodes.values().collect()
    }

    fn save_state(&self) -> Result<()> {
        let persisted = PersistedDag {
            nodes: self.nodes.clone(),
        };
        let json = serde_json::to_string_pretty(&persisted)?;
        fs::write(self.store_root.join("dag.json"), json)?;
        Ok(())
    }
}

fn hash_tree(root: &Path) -> Result<BTreeMap<PathBuf, blake3::Hash>> {
    let mut map = BTreeMap::new();
    for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file() {
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .to_path_buf();
            let bytes = fs::read(entry.path())?;
            map.insert(rel, blake3::hash(&bytes));
        }
    }
    Ok(map)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_speculative_fork_diff_and_rollback() {
        let tmp = tempdir().unwrap();
        let repo = tmp.path().join("my-app");
        let store = tmp.path().join(".chronobox");

        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/lib.rs"), "pub fn add(a: i32, b: i32) -> i32 { a - b }").unwrap();
        fs::write(repo.join("README.md"), "# My App").unwrap();

        // 1. Capture root snapshot
        let (mut engine, root) = ChronoBox::init(&repo, &store).unwrap();

        // 2. Speculatively fork 5 parallel agent branches
        let (branches, total_us) = engine.fork_many(&root.id, 5, "agent-fix").unwrap();
        assert_eq!(branches.len(), 5);
        println!(
            "Forked 5 isolated agent branches in {} µs ({:.3} ms)",
            total_us,
            total_us as f64 / 1000.0
        );

        // 3. Agent 0 fixes the bug, adds a test, and deletes README.md
        let winner = &branches[0];
        fs::write(
            winner.path.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }",
        )
        .unwrap();
        fs::write(winner.path.join("src/test.rs"), "#[test] fn it_works() {}").unwrap();
        fs::remove_file(winner.path.join("README.md")).unwrap();

        // 4. Compute blake3 structural diff between root and Agent 0
        let diffs = engine.diff(&root.id, &winner.id).unwrap();
        assert_eq!(diffs.len(), 3);
        assert!(diffs.contains(&FileDiff {
            relative_path: PathBuf::from("src/lib.rs"),
            kind: ChangeKind::Modified,
        }));
        assert!(diffs.contains(&FileDiff {
            relative_path: PathBuf::from("src/test.rs"),
            kind: ChangeKind::Added,
        }));
        assert!(diffs.contains(&FileDiff {
            relative_path: PathBuf::from("README.md"),
            kind: ChangeKind::Deleted,
        }));

        // 5. Roll back the 4 losing branches
        for loser in &branches[1..] {
            engine.rollback(&loser.id).unwrap();
            assert!(!loser.path.exists());
        }

        // 6. Reload from disk and verify DAG persistence (root + winner remain)
        let reloaded = ChronoBox::load(&store).unwrap();
        assert_eq!(reloaded.list_snapshots().len(), 2);
    }
}
