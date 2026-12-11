use anyhow::{ensure, Context, Result};
#[cfg(target_os = "macos")]
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

// AppImage's mount disappears after the last process exits. A service must use
// a persistent copy of the manager, paired with exactly this component set.
pub fn export(manager: &Path, bins: &Path, profile: &Path, output: &Path) -> Result<PathBuf> {
    ensure!(
        output.is_absolute() && output.is_dir(),
        "기존 내보내기 폴더를 선택하세요."
    );
    fs::create_dir_all(bins)?;
    let installed = bins.join(
        manager
            .file_name()
            .context("노드 관리자 파일명을 확인하세요.")?,
    );
    let mut tmp = NamedTempFile::new_in(bins)?;
    std::io::copy(&mut fs::File::open(manager)?, &mut tmp)?;
    tmp.as_file()
        .set_permissions(fs::metadata(manager)?.permissions())?;
    tmp.as_file().sync_all()?;
    // Windows does not allow replacing a running executable. Keep an identical copy.
    if !installed.is_file() || !same_file(&installed, tmp.path())? {
        tmp.persist(&installed)?;
    }
    let (name, body) = render(&installed, bins, profile)?;
    let mut draft = NamedTempFile::new_in(output)?;
    draft.write_all(&body)?;
    draft.as_file().sync_all()?;
    let dest = output.join(name);
    draft
        .persist_noclobber(&dest)
        .context("동일한 서비스 파일이 이미 있거나 저장할 수 없습니다")?;
    Ok(dest)
}

fn same_file(a: &Path, b: &Path) -> Result<bool> {
    use sha2::{Digest, Sha256};
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    fn hash(path: &Path) -> Result<Vec<u8>> {
        let mut hasher = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut hasher)?;
        Ok(hasher.finalize().to_vec())
    }
    Ok(hash(a)? == hash(b)?)
}

#[cfg(unix)]
fn username() -> Result<String> {
    let out = std::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()?;
    ensure!(out.status.success(), "운영 계정을 확인할 수 없습니다.");
    let user = String::from_utf8(out.stdout)?.trim().to_owned();
    ensure!(
        !user.is_empty()
            && user != "root"
            && user
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        "일반 사용자 계정으로 내보내세요."
    );
    Ok(user)
}

#[cfg(target_os = "macos")]
fn render(exe: &Path, bins: &Path, profile: &Path) -> Result<(&'static str, Vec<u8>)> {
    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct LaunchDaemon<'a> {
        label: &'a str,
        user_name: String,
        program_arguments: Vec<&'a str>,
        run_at_load: bool,
        exit_time_out: u32,
    }
    let item = LaunchDaemon {
        label: "org.popcateum.lollipop.manager",
        user_name: username()?,
        program_arguments: vec![
            exe.to_str().context("UTF-8 경로 필요")?,
            "serve",
            "--data-dir",
            profile.to_str().context("UTF-8 경로 필요")?,
            "--bin-dir",
            bins.to_str().context("UTF-8 경로 필요")?,
        ],
        run_at_load: true,
        exit_time_out: 150,
    };
    let mut xml = Vec::new();
    plist::to_writer_xml(&mut xml, &item)?;
    Ok(("org.popcateum.lollipop.manager.plist", xml))
}

#[cfg(target_os = "linux")]
fn render(exe: &Path, bins: &Path, profile: &Path) -> Result<(&'static str, Vec<u8>)> {
    fn unit_arg(path: &Path) -> Result<String> {
        let s = path.to_str().context("UTF-8 경로 필요")?;
        ensure!(
            !s.chars().any(char::is_control),
            "제어 문자가 포함된 경로입니다."
        );
        Ok(format!(
            "\"{}\"",
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('%', "%%")
                .replace('$', "$$")
        ))
    }
    let text = format!("[Unit]\nDescription=Lollipop Popcateum node manager\nAfter=network.target\n\n[Service]\nType=simple\nUser={}\nExecStart={} serve --data-dir {} --bin-dir {}\nKillMode=mixed\nTimeoutStopSec=150\nUMask=0077\n\n[Install]\nWantedBy=multi-user.target\n",
        username()?, unit_arg(exe)?, unit_arg(profile)?, unit_arg(bins)?);
    Ok(("lollipop-node-manager.service", text.into_bytes()))
}

#[cfg(windows)]
fn render(exe: &Path, bins: &Path, profile: &Path) -> Result<(&'static str, Vec<u8>)> {
    fn arg(path: &Path) -> Result<String> {
        let s = path.to_str().context("유니코드 경로 필요")?;
        ensure!(
            !s.chars().any(char::is_control) && !s.contains('"'),
            "잘못된 Windows 경로"
        );
        Ok(format!(
            "\"{}\"",
            s.trim_end_matches('\\').replace('\'', "''")
        ))
    }
    // Give New-Service a credential object; the account password is never written.
    let script = format!("$ErrorActionPreference = 'Stop'\r\n$account = Get-Credential -Message 'Use the Windows account that owns this Lollipop profile'\r\nNew-Service -Name 'LollipopNodeManager' -DisplayName 'Lollipop Node Manager' -BinaryPathName '{} service --data-dir {} --bin-dir {}' -Credential $account -StartupType Automatic\r\nStart-Service -Name 'LollipopNodeManager'\r\n",
        arg(exe)?, arg(profile)?, arg(bins)?);
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend(script.as_bytes());
    Ok(("install-lollipop-service.ps1", bytes))
}
