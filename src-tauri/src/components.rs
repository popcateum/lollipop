use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use lollipop_key_tools::verify_binary;
use lollipop_node_manager::executable;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub struct Components {
    pub directory: PathBuf,
    payload: PathBuf,
}

impl Components {
    pub fn new(data: &Path, resources: &Path) -> Self {
        let release = Sha256::digest(lollipop_key_tools::BUNDLED_RELEASES.as_bytes());
        let directory = data
            .join("components")
            .join(format!("{}-{release:x}", env!("LOLLIPOP_TARGET")));
        Self {
            directory,
            payload: resources.join("payload"),
        }
    }

    pub async fn prepare(&self, name: &'static str) -> Result<PathBuf> {
        let components = self.clone();
        tauri::async_runtime::spawn_blocking(move || components.unpack(name)).await?
    }

    fn unpack(&self, name: &str) -> Result<PathBuf> {
        let dest = executable(&self.directory, name);
        let repairing = dest.try_exists()?;
        if repairing && verify_binary(name, &dest).is_ok() {
            return Ok(dest);
        }
        fs::create_dir_all(&self.directory)?;
        let input = File::open(self.payload.join(format!("{name}.gz")))
            .with_context(|| format!("{name} 패키지를 열 수 없습니다"))?;
        let mut temp = NamedTempFile::new_in(&self.directory)?;
        io::copy(&mut GzDecoder::new(input), &mut temp)?;
        temp.as_file().sync_all()?;
        verify_binary(name, temp.path())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        if repairing {
            temp.persist(&dest)
                .context("실행 중인 구성품을 중지한 뒤 다시 시도하세요.")?;
        } else if let Err(e) = temp.persist_noclobber(&dest) {
            if e.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(e.error.into());
            }
            verify_binary(name, &dest)?;
        }
        Ok(dest)
    }
}
