use crate::{
    artifacts::file_hash,
    deposits::{KeyFiles, Requirements},
};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir};

use crate::ACCOUNTS_FILE;

/// Kept only after the new setting has been committed. A failed save removes the secret.
pub fn new_unlock_file(profile: &Path, password: &str) -> Result<(TempDir, PathBuf)> {
    ensure!(
        password.chars().count() >= 8
            && !password.chars().any(char::is_control)
            && password.trim() == password,
        "지갑 암호는 앞뒤 공백과 제어문자 없이 8자 이상 입력하세요."
    );
    let dir = private_temp(profile, "validator-unlock-")?;
    let path = dir.path().join("wallet.txt");
    write_secret(&path, password)?;
    Ok((dir, path))
}

pub(crate) fn write_secret(path: &Path, password: &str) -> Result<()> {
    ensure!(
        !password.is_empty() && !password.contains(['\r', '\n', '\0']),
        "한 줄짜리 암호를 입력하세요."
    );
    let mut options = File::options();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(password.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub(crate) fn private_temp(parent: &Path, prefix: &str) -> Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let scratch = builder.tempdir_in(parent)?;
    #[cfg(windows)]
    restrict_new_path(scratch.path())?;
    Ok(scratch)
}

#[cfg(windows)]
fn restrict_new_path(path: &Path) -> io::Result<()> {
    use std::{mem, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            GetTokenInformation, SetFileSecurityW, TokenUser, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY,
            TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // An elevated launch can create objects owned by Administrators. Pin both
    // the owner and inheritable access to the actual user, plus LocalSystem.
    let user = unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut size = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0usize; (size as usize).div_ceil(mem::size_of::<usize>())];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        );
        let err = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(err);
        }
        let sid = (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid;
        let mut wide = ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut wide) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0;
        while *wide.add(len) != 0 {
            len += 1;
        }
        let user = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        LocalFree(wide.cast());
        user
    };
    let sddl: Vec<u16> = format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let result = if SetFileSecurityW(
            path.as_ptr(),
            PROTECTED_DACL_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | OWNER_SECURITY_INFORMATION,
            descriptor,
        ) == 0
        {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        LocalFree(descriptor);
        result
    }
}

// Poprysm may exit successfully after reporting a per-key decryption failure. Its
// pinned local wallet rewrites one encrypted aggregate file. Work on a private
// copy until the entire CLI operation has succeeded, then atomically replace it.
pub(crate) struct Import {
    edit: WalletEdit,
    pub keys: Vec<String>,
    pub migration: Option<crate::migration::Migration>,
}

pub struct WalletEdit {
    stage: TempDir,
    wallet: PathBuf,
    previous_hash: Option<String>,
    _lock: File,
}

pub(crate) fn lock_wallet(wallet: &Path) -> Result<File> {
    let parent = wallet.parent().context("Invalid wallet directory")?;
    let name = wallet
        .file_name()
        .context("Invalid wallet name")?
        .to_string_lossy();
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(format!(".{name}.lollipop-import.lock")))?;
    lock.try_lock_exclusive()
        .context("검증자가 실행 중이거나 지갑 또는 서명 이력 작업이 진행 중입니다.")?;
    Ok(lock)
}

impl Import {
    pub fn prepare(source: &Path, wallet: &Path, requirements: &Requirements) -> Result<Self> {
        ensure!(
            source.is_absolute() && wallet.is_absolute(),
            "Select absolute key and wallet directories"
        );
        let edit = WalletEdit::stage(wallet)?;
        let verified = edit.stage.path().join("verified");
        private_dir(&verified)?;
        let files = KeyFiles::stage_keys(source, requirements, &verified)?;
        Ok(Self {
            edit,
            keys: files.pubkeys.into_iter().collect(),
            migration: None,
        })
    }

    pub fn input(&self) -> PathBuf {
        self.working_dir().join("verified")
    }
    pub fn wallet(&self) -> PathBuf {
        self.edit.wallet()
    }
    pub fn working_dir(&self) -> &Path {
        self.edit.stage.path()
    }
    pub fn publish(&self) -> Result<()> {
        self.edit.publish(self.migration.as_ref())
    }
}

impl WalletEdit {
    fn stage(wallet: &Path) -> Result<Self> {
        let parent = wallet.parent().context("Invalid wallet directory")?;
        private_dir(parent)?;
        let lock = lock_wallet(wallet)?;
        let stage = private_temp(parent, ".lollipop-import-")?;
        let old = wallet.join(ACCOUNTS_FILE);
        let stage_accounts = stage.path().join("wallet").join(ACCOUNTS_FILE);
        let previous_hash = if old.try_exists()? {
            private_dir(stage_accounts.parent().unwrap())?;
            fs::copy(&old, &stage_accounts)?;
            Some(file_hash(&stage_accounts)?)
        } else {
            check_vacant_wallet(wallet)?;
            None
        };
        Ok(Self {
            stage,
            wallet: wallet.to_owned(),
            previous_hash,
            _lock: lock,
        })
    }

    pub fn for_removal(profile: &Path) -> Result<Self> {
        let edit = Self::stage(&profile.join("wallet"))?;
        ensure!(
            edit.previous_hash.is_some(),
            "검증자 지갑에 가져온 키가 없습니다."
        );
        ensure!(
            !profile.join(".validator.owner").try_exists()?,
            "검증자를 완전히 중지한 뒤 키를 제거하세요."
        );
        Ok(edit)
    }

    pub fn wallet(&self) -> PathBuf {
        self.stage.path().join("wallet")
    }

    pub fn commit_removal(self, empty: bool) -> Result<()> {
        if empty {
            // The supervisor uses the aggregate's presence to decide whether signing can start.
            let path = self.wallet.join(ACCOUNTS_FILE);
            self.check_original(&path)?;
            fs::remove_file(path)?;
            return Ok(());
        }
        self.publish(None)
    }

    fn publish(&self, migration: Option<&crate::migration::Migration>) -> Result<()> {
        let path = self.wallet.join(ACCOUNTS_FILE);
        let staged = self.wallet().join(ACCOUNTS_FILE);
        let aggregate: serde_json::Value = serde_json::from_slice(
            &fs::read(&staged).context("Poprysm produced no imported wallet")?,
        )?;
        ensure!(
            aggregate["crypto"]["cipher"].is_object(),
            "Poprysm produced an invalid wallet"
        );
        if let Some(migration) = migration {
            migration.apply(self.stage.path())?;
        }
        let parent = path.parent().unwrap();
        private_dir(parent)?;
        let mut temporary = NamedTempFile::new_in(parent)?;
        #[cfg(windows)]
        restrict_new_path(temporary.path())?;
        io::copy(&mut File::open(staged)?, &mut temporary)?;
        temporary.as_file().sync_all()?;
        self.check_original(&path)?;
        if self.previous_hash.is_some() {
            temporary.persist(path)?;
        } else {
            temporary.persist_noclobber(path)?;
        }
        Ok(())
    }

    fn check_original(&self, path: &Path) -> Result<()> {
        let current = if path.try_exists()? {
            Some(file_hash(path)?)
        } else {
            None
        };
        ensure!(
            current == self.previous_hash,
            "작업 중 지갑이 변경되었습니다. 목록을 새로고침한 뒤 다시 시도하세요."
        );
        Ok(())
    }
}

// A direct wallet can retain its directories and user files after its final key is removed.
fn check_vacant_wallet(wallet: &Path) -> Result<()> {
    if !wallet.try_exists()? {
        return Ok(());
    }
    let mut entries = fs::read_dir(wallet)?.peekable();
    if entries.peek().is_none() {
        return Ok(());
    }
    const WRONG_LAYOUT: &str = "기존 검증자 지갑의 형식이나 폴더 구조를 확인하세요.";
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().to_ascii_lowercase();
        ensure!(
            !matches!(
                name.as_str(),
                "derived" | "web3signer" | "imported" | "local"
            ),
            WRONG_LAYOUT
        );
    }
    let local_accounts = Path::new(ACCOUNTS_FILE).parent().unwrap();
    let dir = wallet.join(local_accounts);
    let canonical_wallet = wallet
        .parent()
        .context(WRONG_LAYOUT)?
        .canonicalize()?
        .join(wallet.file_name().context(WRONG_LAYOUT)?);
    ensure!(
        dir.is_dir() && dir.canonicalize()? == canonical_wallet.join(local_accounts),
        WRONG_LAYOUT
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_removal_cannot_replace_or_unlink_a_changed_wallet() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let aggregate = profile.path().join("wallet").join(ACCOUNTS_FILE);
        private_dir(aggregate.parent().unwrap())?;
        for empty in [false, true] {
            fs::write(&aggregate, br#"{"crypto":{"cipher":{}}}"#)?;
            let edit = WalletEdit::for_removal(profile.path())?;
            fs::write(&aggregate, b"concurrent update")?;
            assert!(edit.commit_removal(empty).is_err());
            assert_eq!(fs::read(&aggregate)?, b"concurrent update");
        }
        Ok(())
    }
}
