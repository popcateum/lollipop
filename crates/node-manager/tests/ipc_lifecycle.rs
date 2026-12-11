use fs2::FileExt;
use lollipop_node_manager::{get_autostart, set_autostart, ManagerClient, Role, StartOptions};
use std::{fs, path::PathBuf, time::Duration};
use tempfile::tempdir;

#[tokio::test]
async fn detached_manager_reconnects_and_shuts_down_without_starting_any_nodes() {
    let dir = tempdir().unwrap();
    let client = ManagerClient::new(
        dir.path().into(),
        PathBuf::from(env!("CARGO_BIN_EXE_lollipop-node-manager")),
        dir.path().join("empty-binaries"),
    );
    let second = client.clone();
    let (left, right) = tokio::join!(client.status(), second.status());
    for status in [left.unwrap(), right.unwrap()] {
        assert_eq!(status.nodes.len(), 3);
        assert!(status
            .nodes
            .iter()
            .all(|n| !n.running && !n.ownership_uncertain));
        assert_eq!(status.chain_id, None);
    }
    let try_start = client.start(Role::Validator, StartOptions::default()).await;
    assert!(try_start.is_err());
    let validator = client
        .status()
        .await
        .unwrap()
        .nodes
        .into_iter()
        .find(|n| n.role == Role::Validator)
        .unwrap();
    assert!(validator.last_error.is_some());
    assert!(!validator.ownership_uncertain);
    assert!(client
        .logs(Role::Validator, usize::MAX)
        .await
        .unwrap()
        .is_empty());
    client.shutdown().await.unwrap();
    let profile_lock = fs::File::options()
        .read(true)
        .write(true)
        .open(dir.path().join(".manager.lock"))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while FileExt::try_lock_exclusive(&profile_lock).is_err() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
}

#[test]
fn boot_roles_are_explicit_and_respect_the_dependency_order() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    assert!(get_autostart(root).unwrap().is_empty());
    assert!(set_autostart(root, &[Role::Validator], StartOptions::default()).is_err());
    set_autostart(
        root,
        &[Role::Beacon, Role::Execution],
        StartOptions::default(),
    )
    .unwrap();
    assert_eq!(
        get_autostart(root).unwrap(),
        vec![Role::Execution, Role::Beacon]
    );
    set_autostart(root, &[], StartOptions::default()).unwrap();
    assert!(get_autostart(root).unwrap().is_empty());
}

#[tokio::test]
async fn shutdown_gate_prevents_background_reads_from_restarting_manager() {
    use lollipop_node_manager::RequestGate;
    let root = tempdir().unwrap();
    let gate = RequestGate::default();
    let client = ManagerClient::new(
        root.path().into(),
        PathBuf::from(env!("CARGO_BIN_EXE_lollipop-node-manager")),
        root.path().join("empty-binaries"),
    )
    .with_request_gate(gate.clone());
    client.status().await.unwrap();
    let reader = client.clone();
    let polling = tokio::spawn(async move {
        loop {
            if reader.logs(Role::Execution, 10).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    gate.pause().await;
    let idle = client.shutdown_and_wait().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), polling)
        .await
        .unwrap()
        .unwrap();
    for _ in 0..3 {
        assert!(client
            .status()
            .await
            .unwrap_err()
            .to_string()
            .contains("종료"));
    }
    assert!(lollipop_node_manager::lock_idle_profile(root.path())
        .unwrap()
        .is_none());
    drop(idle);
    gate.resume().await;
    // Recovery from a cancelled/failed desktop shutdown can use the profile again.
    assert!(client
        .status()
        .await
        .unwrap()
        .nodes
        .iter()
        .all(|node| !node.running));
    client.shutdown_and_wait().await.unwrap();
}

#[tokio::test]
async fn complete_shutdown_of_idle_profile_does_not_spawn_manager() {
    let root = tempdir().unwrap();
    let client = ManagerClient::new(
        root.path().into(),
        root.path().join("missing-manager"),
        root.path().join("missing-bins"),
    );
    let idle = client.shutdown_and_wait().await.unwrap();
    assert!(lollipop_node_manager::lock_idle_profile(root.path())
        .unwrap()
        .is_none());
    drop(idle);
    // Unresolved child ownership must not be reported as a successful full exit.
    fs::write(root.path().join(".validator.owner"), "unknown owner").unwrap();
    assert!(client.shutdown_and_wait().await.is_err());
}

#[tokio::test]
async fn stopped_nodes_report_their_allocated_storage_and_refresh_it_after_reset(
) -> anyhow::Result<()> {
    use lollipop_node_manager::{sync_reset::SyncScope, StorageUsage};
    use std::path::Path;

    fn store(root: &Path, name: &str, bytes: usize) -> anyhow::Result<u64> {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, vec![9; bytes])?;
        Ok(fs::File::open(path)?.allocated_size()?)
    }
    async fn measured(client: &ManagerClient) -> anyhow::Result<StorageUsage> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = client.status().await?;
                assert!(status.nodes.iter().all(|n| !n.running));
                if let Some(usage) = status.storage_usage.filter(|s| s.measured_at.is_some()) {
                    return Ok(usage);
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await?
    }

    let dir = tempdir()?;
    let root = dir.path();
    let el = store(
        root,
        "execution/gpop/chaindata/ancient/chain/headers",
        16000,
    )? + store(root, "execution/gpop/lightchaindata/data", 8000)?;
    let beacon = store(root, "beacon/beaconchaindata/beaconchain.db", 32000)?
        + store(root, "beacon/blobs/sub/blob", 12000)?
        + store(root, "beacon/data-columns/sub/column", 28000)?;
    let validator = store(root, "validator/validator.db", 8000)?;
    for excluded in [
        "wallet/direct/accounts/keystore",
        "execution/keystore/key",
        "beacon/network-keys",
        "beacon/beaconchaindata/operator-backup",
        "validator/backup",
        "logs/beacon.log",
    ] {
        store(root, excluded, 24000)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root, root.join("beacon/blobs/profile-link"))?;
    let client = ManagerClient::new(
        root.into(),
        PathBuf::from(env!("CARGO_BIN_EXE_lollipop-node-manager")),
        root.join("no-clients"),
    );
    let before = measured(&client).await?;
    client.reset_sync(SyncScope::Both).await?;
    let after = measured(&client).await?;
    client.shutdown().await?;
    assert_eq!(
        (before.execution, before.beacon, before.validator),
        (Some(el), Some(beacon), Some(validator))
    );
    assert_eq!(
        (after.execution, after.beacon, after.validator),
        (Some(0), Some(0), Some(validator))
    );
    Ok(())
}
