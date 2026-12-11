//! Allocated bytes of the managed databases in one profile, sampled outside the supervisor lock.
use crate::{
    profile_path,
    sync_reset::{BEACON_DB, BEACON_SYNC_DIRS, EXECUTION_SYNC_DIRS},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    pub measured_at: Option<u64>,
    pub execution: Option<u64>,
    pub beacon: Option<u64>,
    pub validator: Option<u64>,
}

#[derive(Default)]
pub(crate) struct StorageCache {
    latest: Option<(Instant, StorageUsage)>,
    pending: Option<oneshot::Receiver<(Instant, StorageUsage)>>,
}

impl StorageCache {
    pub fn sample(&mut self, root: &Path) -> StorageUsage {
        if let Some(pending) = &mut self.pending {
            let result = match pending.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => {
                    return self.latest.map(|(_, usage)| usage).unwrap_or_default()
                }
                Err(oneshot::error::TryRecvError::Closed) => (
                    Instant::now(),
                    StorageUsage {
                        measured_at: Some(timestamp()),
                        ..Default::default()
                    },
                ),
            };
            self.latest = Some(result);
            self.pending = None;
        }
        if self
            .latest
            .is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(60))
        {
            let root = root.to_owned();
            let (send, receive) = oneshot::channel();
            self.pending = Some(receive);
            tokio::task::spawn_blocking(move || {
                let usage = measure(&root, || send.is_closed());
                let _ = send.send((Instant::now(), usage));
            });
        }
        self.latest.map(|(_, usage)| usage).unwrap_or_default()
    }
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn measure(root: &Path, cancelled: impl Fn() -> bool) -> StorageUsage {
    StorageUsage {
        execution: store_size(root, EXECUTION_SYNC_DIRS, &[], &cancelled).ok(),
        beacon: store_size(root, BEACON_SYNC_DIRS, &[BEACON_DB], &cancelled).ok(),
        validator: store_size(root, &[], &["validator/validator.db"], &cancelled).ok(),
        measured_at: Some(timestamp()),
    }
}

fn present<T>(entry: io::Result<T>) -> io::Result<Option<T>> {
    match entry {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn store_size(
    root: &Path,
    directories: &[&str],
    files: &[&str],
    cancelled: &impl Fn() -> bool,
) -> Result<u64> {
    let mut total = 0;
    let mut dirs = Vec::new();
    for relative in files {
        let Some(path) = profile_path::existing(root, Path::new(relative), false)? else {
            continue;
        };
        let Some(meta) = present(fs::symlink_metadata(&path))? else {
            continue;
        };
        if meta.is_file() && !profile_path::is_link(&meta) {
            total += present(allocated_bytes(&path, &meta))?.unwrap_or(0);
        }
    }
    for relative in directories {
        if let Some(path) = profile_path::existing(root, Path::new(relative), true)? {
            dirs.push(path);
        }
    }
    while let Some(dir) = dirs.pop() {
        anyhow::ensure!(!cancelled(), "용량 집계 취소");
        let Some(meta) = present(fs::symlink_metadata(&dir))? else {
            continue;
        };
        if profile_path::is_link(&meta) {
            continue;
        }
        let Some(entries) = present(fs::read_dir(dir))? else {
            continue;
        };
        for entry in entries {
            anyhow::ensure!(!cancelled(), "용량 집계 취소");
            let Some(entry) = present(entry)? else {
                continue;
            };
            let Some(meta) = present(entry.metadata())? else {
                continue;
            };
            if profile_path::is_link(&meta) {
                continue;
            }
            if meta.is_dir() {
                dirs.push(entry.path());
            } else if meta.is_file() {
                total += present(allocated_bytes(&entry.path(), &meta))?.unwrap_or(0);
            }
        }
    }
    Ok(total)
}

#[cfg(unix)]
fn allocated_bytes(_: &Path, meta: &fs::Metadata) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(meta.blocks() * 512)
}

#[cfg(windows)]
fn allocated_bytes(path: &Path, _: &fs::Metadata) -> io::Result<u64> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    fs2::FileExt::allocated_size(&file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_store_does_not_become_zero_or_hide_other_roles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join("beacon/beaconchaindata/beaconchain.db"))?;
        let usage = measure(dir.path(), || false);
        assert_eq!(usage.execution, Some(0));
        assert_eq!(usage.beacon, None);
        assert_eq!(usage.validator, Some(0));
        Ok(())
    }

    #[tokio::test]
    async fn slow_scan_reuses_the_previous_sample_and_refreshes_after_expiry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let old = StorageUsage {
            measured_at: Some(1),
            execution: Some(42),
            ..Default::default()
        };
        let mut cache = StorageCache {
            latest: Some((Instant::now(), old)),
            pending: None,
        };
        assert_eq!(cache.sample(root.path()).execution, Some(42));
        assert!(cache.pending.is_none());

        cache.latest.as_mut().unwrap().0 -= Duration::from_secs(61);
        assert_eq!(cache.sample(root.path()).execution, Some(42));
        assert!(cache.pending.is_some());
        tokio::time::timeout(Duration::from_secs(3), async {
            while cache.sample(root.path()).execution != Some(0) {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(cache.pending.is_none());
        Ok(())
    }
}
