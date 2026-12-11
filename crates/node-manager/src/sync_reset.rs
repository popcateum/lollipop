//! Delete selected sync stores and, when requested, the beacon's P2P key. An interrupted reset must
//! finish before clients can open a partially deleted database.
use crate::{profile_path, Role};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) const EXECUTION_SYNC_DIRS: &[&str] =
    &["execution/gpop/chaindata", "execution/gpop/lightchaindata"];
pub(crate) const BEACON_DB: &str = "beacon/beaconchaindata/beaconchain.db";
pub(crate) const BEACON_SYNC_DIRS: &[&str] = &["beacon/blobs", "beacon/data-columns"];

const MARKER: &str = ".lollipop-sync-reset";
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum SyncScope {
    Execution,
    Beacon,
    Both,
    WithBeaconPeerId { execution: bool, beacon: bool },
}
impl SyncScope {
    fn execution_data(self) -> bool {
        matches!(
            self,
            Self::Execution
                | Self::Both
                | Self::WithBeaconPeerId {
                    execution: true,
                    ..
                }
        )
    }
    fn beacon_data(self) -> bool {
        matches!(
            self,
            Self::Beacon | Self::Both | Self::WithBeaconPeerId { beacon: true, .. }
        )
    }
    fn beacon_peer_id(self) -> bool {
        matches!(self, Self::WithBeaconPeerId { .. })
    }
    pub(crate) fn needs_stopped(self, role: Role) -> bool {
        role != Role::Execution || self.execution_data()
    }
    fn label(self) -> String {
        let mut targets = Vec::new();
        if self.execution_data() {
            targets.push("실행 노드 동기화 데이터");
        }
        if self.beacon_data() {
            targets.push("비콘 노드 동기화 데이터");
        }
        if self.beacon_peer_id() {
            targets.push("비콘 피어 ID");
        }
        targets.join(", ")
    }
}
pub(crate) fn pending(root: &Path) -> Result<bool> {
    Ok(profile_path::existing(root, Path::new(MARKER), false)?.is_some())
}
fn existing(root: &Path, path: &str, directory: bool) -> Result<Option<PathBuf>> {
    profile_path::existing(root, Path::new(path), directory)
}
pub(crate) fn reset(root: &Path, scope: SyncScope) -> Result<()> {
    let marker = root.join(MARKER);
    let resume = pending(root)?;
    if resume {
        ensure!(marker.metadata()?.len() <= 64, "초기화 기록을 확인하세요.");
        let previous: SyncScope = serde_json::from_slice(&fs::read(&marker)?)?;
        ensure!(
            previous == scope,
            "이전 초기화를 마치려면 ‘{}’을 선택하세요.",
            previous.label()
        );
    }
    let mut targets = Vec::new();
    let mut locks = Vec::new();
    let mut genesis = None;
    if scope.execution_data() {
        for name in EXECUTION_SYNC_DIRS {
            if let Some(path) = existing(root, name, true)? {
                targets.push((path, true));
            }
        }
        if let Some(path) = existing(root, "execution/gpop/LOCK", false)? {
            let file = fs::OpenOptions::new().read(true).write(true).open(path)?;
            FileExt::try_lock_exclusive(&file)
                .context("실행 노드가 데이터 폴더를 사용하고 있습니다.")?;
            locks.push(file);
        }
        let ready = existing(root, "execution/.lollipop-genesis", false)?;
        let pending = existing(root, "execution/.lollipop-genesis-pending", false)?;
        ensure!(
            ready.is_none() || pending.is_none(),
            "리허설 제네시스 초기화 기록이 충돌합니다."
        );
        genesis = ready;
    }
    if scope.beacon_data() || scope.beacon_peer_id() {
        if let Some(db) = existing(root, BEACON_DB, false)? {
            let file = fs::OpenOptions::new().read(true).write(true).open(&db)?;
            FileExt::try_lock_exclusive(&file)
                .context("비콘 노드가 데이터베이스를 사용하고 있습니다.")?;
            locks.push(file);
            if scope.beacon_data() {
                targets.push((db, false));
            }
        }
    }
    if scope.beacon_data() {
        for name in BEACON_SYNC_DIRS {
            if let Some(path) = existing(root, name, true)? {
                targets.push((path, true));
            }
        }
    }
    if scope.beacon_peer_id() {
        if let Some(key) = existing(root, "beacon/network-keys", false)? {
            targets.push((key, false));
        }
    }
    if !resume {
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut tmp, &scope)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&marker)?;
    }
    if let Some(ready) = genesis {
        fs::rename(ready, root.join("execution/.lollipop-genesis-pending"))?;
    }
    for (path, directory) in targets {
        if directory {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        }
        .with_context(|| {
            format!(
                "{} 삭제 실패. 원인을 해결하고 같은 범위로 다시 초기화하세요.",
                path.display()
            )
        })?;
    }
    fs::remove_file(marker)?;
    drop(locks);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store(root: &Path, name: &str) {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, b"fixture").unwrap();
    }

    #[test]
    fn selected_sync_stores_can_be_reset_and_resumed_without_losing_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let protected = [
            "execution/keystore/account",
            "execution/gpop/nodekey",
            "beacon/network-keys",
            "beacon/beaconchaindata/operator-backup",
            "validator/slashing-protection.db",
            "wallet/keys",
            "network/genesis.json",
            "jwt.hex",
            "logs/execution.log",
            "client-options.json",
        ];
        let beacon = [
            "beacon/beaconchaindata/beaconchain.db",
            "beacon/blobs/blob",
            "beacon/data-columns/column",
        ];
        let execution = "execution/gpop/chaindata/ancient/chain/data";
        for name in protected
            .into_iter()
            .chain(beacon)
            .chain([execution, "execution/.lollipop-genesis"])
        {
            store(root, name);
        }

        reset(root, SyncScope::Execution).unwrap();
        assert!(!root.join(execution).exists());
        assert_eq!(
            fs::read(root.join("execution/.lollipop-genesis-pending")).unwrap(),
            b"fixture"
        );
        assert!(beacon.iter().all(|p| root.join(p).exists()));
        fs::write(root.join(MARKER), br#""beacon""#).unwrap();
        assert!(reset(root, SyncScope::Both).is_err());
        reset(root, SyncScope::Beacon).unwrap();
        assert!(!pending(root).unwrap());
        assert!(beacon.iter().all(|p| !root.join(p).exists()));
        assert!(protected
            .iter()
            .all(|p| fs::read(root.join(p)).unwrap() == b"fixture"));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_linked_parent_before_removing_any_store() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        store(root.path(), "execution/gpop/chaindata/data");
        store(other.path(), "beaconchaindata/beaconchain.db");
        std::os::unix::fs::symlink(other.path(), root.path().join("beacon")).unwrap();
        assert!(reset(root.path(), SyncScope::Both).is_err());
        assert!(root.path().join("execution/gpop/chaindata/data").exists());
        assert!(other.path().join("beaconchaindata/beaconchain.db").exists());
        assert!(!pending(root.path()).unwrap());
    }

    #[test]
    fn peer_id_reset_resumes_only_the_selected_combination() {
        const KEY: &str = "beacon/network-keys";
        const BEACON: &str = "beacon/beaconchaindata/beaconchain.db";
        const EXECUTION: &str = "execution/gpop/chaindata/data";
        for (execution, beacon) in [(false, false), (true, false), (false, true), (true, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            for path in [
                KEY,
                BEACON,
                EXECUTION,
                "execution/gpop/nodekey",
                "validator/keys",
            ] {
                store(root, path);
            }
            let scope = SyncScope::WithBeaconPeerId { execution, beacon };
            let marker =
                serde_json::json!({"withBeaconPeerId": {"execution": execution, "beacon": beacon}});
            fs::write(root.join(MARKER), marker.to_string()).unwrap();
            assert!(reset(root, SyncScope::Both).is_err());
            assert!(root.join(KEY).is_file());
            assert_eq!(scope.needs_stopped(Role::Execution), execution);
            assert!(scope.needs_stopped(Role::Beacon) && scope.needs_stopped(Role::Validator));
            reset(root, scope).unwrap();
            reset(root, scope).unwrap();
            assert!(!root.join(KEY).exists());
            assert_eq!(root.join(EXECUTION).exists(), !execution);
            assert_eq!(root.join(BEACON).exists(), !beacon);
            assert!(root.join("execution/gpop/nodekey").is_file());
            assert!(root.join("validator/keys").is_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_peer_key_is_rejected_before_any_chain_data_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        store(outside.path(), "other-key");
        store(root.path(), "beacon/beaconchaindata/beaconchain.db");
        std::os::unix::fs::symlink(
            outside.path().join("other-key"),
            root.path().join("beacon/network-keys"),
        )
        .unwrap();
        let scope = SyncScope::WithBeaconPeerId {
            execution: false,
            beacon: true,
        };
        assert!(reset(root.path(), scope).is_err());
        assert!(root
            .path()
            .join("beacon/beaconchaindata/beaconchain.db")
            .is_file());
        assert!(outside.path().join("other-key").is_file());
        assert!(!pending(root.path()).unwrap());
    }
}
