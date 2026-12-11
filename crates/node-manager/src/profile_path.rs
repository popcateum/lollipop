//! Resolve managed entries without traversing links below a selected profile.
use anyhow::{ensure, Result};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        return meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(unix)]
    meta.is_symlink()
}

pub fn existing(root: &Path, relative: &Path, directory: bool) -> Result<Option<PathBuf>> {
    let mut path = root.to_owned();
    let mut parts = relative.components().peekable();
    ensure!(parts.peek().is_some(), "프로필 항목을 지정하세요.");
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("잘못된 프로필 상대 경로입니다.")
        };
        path.push(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let valid = if directory || parts.peek().is_some() {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        ensure!(
            valid && !is_link(&meta),
            "프로필 항목의 종류 또는 링크를 확인하세요 ({})",
            relative.display()
        );
    }
    Ok(Some(path))
}
