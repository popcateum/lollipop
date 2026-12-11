use crate::{message, AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use lollipop_node_manager::profile_path;
use serde::Serialize;
use std::io::{Read, Write};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::State;
use tauri_plugin_opener::OpenerExt;
use tokio::{io::AsyncWriteExt, process::Command};
use zeroize::Zeroizing;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub(super) address: String,
    pub(super) file_name: String,
}

#[tauri::command]
pub async fn create_execution_account(
    state: State<'_, Desktop>,
    profile: PathBuf,
    password: String,
) -> AppResult<Account> {
    let password = Zeroizing::new(password);
    let _guard = state.mutation.lock().await;
    check_profile(&state, &profile).await?;
    let binary = state.components.prepare("gpop").await.map_err(message)?;
    generate(&binary, &profile, &password)
        .await
        .map_err(message)
}

pub(super) async fn check_profile(state: &Desktop, profile: &Path) -> AppResult<()> {
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    if profile != prefs.data_dir {
        return Err("프로필이 변경되었습니다. 지갑 화면을 다시 여세요.".into());
    }
    prefs.check_identity().map_err(message)
}

fn file_address(name: &str) -> Option<&str> {
    let (stamp, address) = name.strip_prefix("UTC--")?.rsplit_once("--")?;
    (!stamp.is_empty()
        && stamp
            .bytes()
            .all(|c| c.is_ascii_digit() || b"-TZ.".contains(&c))
        && address.len() == 40
        && address.bytes().all(|c| c.is_ascii_hexdigit()))
    .then_some(address)
}

fn encrypted_key(path: &Path, expected: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "키 파일이 너무 큽니다.");
    let json: serde_json::Value = serde_json::from_slice(&bytes)?;
    ensure!(
        json["version"] == 3
            && json["address"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(expected))
            && json
                .get("crypto")
                .or_else(|| json.get("Crypto"))
                .unwrap_or(&serde_json::Value::Null)["ciphertext"]
                .as_str()
                .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit())),
        "암호화된 gpop 키 파일을 확인하세요."
    );
    Ok(bytes)
}

fn key_path(profile: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        file_address(name).is_some(),
        "올바른 지갑 파일을 선택하세요."
    );
    profile_path::existing(profile, &Path::new("execution/keystore").join(name), false)?
        .context("이 프로필에서 선택한 지갑을 찾을 수 없습니다.")
}

fn list(profile: &Path) -> Result<Vec<Account>> {
    let mut accounts = Vec::new();
    if let Some(dir) = profile_path::existing(profile, Path::new("execution/keystore"), true)? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Some(address) = file_address(&name) else {
                continue;
            };
            if entry.file_type()?.is_file()
                && key_path(profile, &name)
                    .and_then(|p| encrypted_key(&p, address))
                    .is_ok()
            {
                accounts.push(Account {
                    address: format!("0x{address}"),
                    file_name: name,
                });
            }
        }
    }
    accounts.sort_by(|a, b| b.file_name.cmp(&a.file_name));
    Ok(accounts)
}

const CONNECTION: &str = ".lollipop-connected-account";

pub(super) fn connected(profile: &Path) -> Result<Option<Account>> {
    let Some(path) = profile_path::existing(profile, Path::new(CONNECTION), false)? else {
        return Ok(None);
    };
    let mut name = String::new();
    fs::File::open(path)?.take(256).read_to_string(&mut name)?;
    if name.is_empty() {
        return Ok(None);
    }
    let Some(address) = file_address(&name) else {
        return Ok(None);
    };
    if profile_path::existing(profile, &Path::new("execution/keystore").join(&name), false)?
        .is_none()
    {
        return Ok(None);
    }
    Ok(Some(Account {
        address: format!("0x{address}"),
        file_name: name,
    }))
}

pub(super) fn atomic_write(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(dir.join(name))?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[tauri::command]
pub async fn funding_connection(
    state: State<'_, Desktop>,
    profile: PathBuf,
) -> AppResult<Option<Account>> {
    check_profile(&state, &profile).await?;
    connected(&profile).map_err(message)
}
#[tauri::command]
pub async fn connect_funding_wallet(
    state: State<'_, Desktop>,
    profile: PathBuf,
    file_name: Option<String>,
) -> AppResult<()> {
    let _guard = state.mutation.lock().await;
    check_profile(&state, &profile).await?;
    if let Some(name) = &file_name {
        let path = key_path(&profile, name).map_err(message)?;
        encrypted_key(&path, file_address(name).unwrap()).map_err(message)?;
    }
    atomic_write(
        &profile,
        CONNECTION,
        file_name.as_deref().unwrap_or("").as_bytes(),
    )
    .map_err(message)
}
#[tauri::command]
pub async fn read_funding_key(
    state: State<'_, Desktop>,
    profile: PathBuf,
    file_name: String,
) -> AppResult<String> {
    check_profile(&state, &profile).await?;
    let path = key_path(&profile, &file_name).map_err(message)?;
    let buf = encrypted_key(&path, file_address(&file_name).unwrap()).map_err(message)?;
    String::from_utf8(buf).map_err(|_| "키 파일 인코딩 오류".into())
}

fn save_key(profile: &Path, encrypted: &str) -> Result<Account> {
    use serde_json::{json, Value};
    ensure!(encrypted.len() <= 65536, "키 파일이 너무 큽니다.");
    let data: Value = serde_json::from_str(encrypted).context("암호화된 키 파일을 확인하세요.")?;
    fn exact(v: &Value, n: usize) -> Result<&str> {
        v.as_str()
            .filter(|s| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("키 파일의 암호화 필드가 잘못되었습니다.")
    }
    let address = exact(&data["address"], 40)?.to_ascii_lowercase();
    let id = uuid::Uuid::parse_str(data["id"].as_str().unwrap_or(""))?;
    let c = data.get("Crypto").unwrap_or(&data["crypto"]);
    let k = &c["kdfparams"];
    ensure!(
        data["version"] == 3
            && c["cipher"] == "aes-128-ctr"
            && c["kdf"] == "scrypt"
            && k["dklen"] == 32
            && k["n"] == 131072
            && k["r"] == 8
            && k["p"] == 1,
        "지원하지 않는 암호화 형식입니다."
    );
    // Store only the canonical V3 fields. Recovery words never go on disk.
    let canonical = json!({"version":3,"id":id.to_string(),"address":address,"crypto":{
        "cipher":"aes-128-ctr","cipherparams":{"iv":exact(&c["cipherparams"]["iv"],32)?},
        "ciphertext":exact(&c["ciphertext"],64)?,"mac":exact(&c["mac"],64)?,"kdf":"scrypt",
        "kdfparams":{"dklen":32,"n":131072,"r":8,"p":1,"salt":exact(&k["salt"],64)?}}});
    if let Some(a) = list(profile)?
        .into_iter()
        .find(|a| a.address[2..].eq_ignore_ascii_case(&address))
    {
        return Ok(a);
    }
    let dir = private_subdir(&private_subdir(profile, "execution")?, "keystore")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let name = format!("UTC--{stamp}--{address}");
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    file.write_all(&serde_json::to_vec(&canonical)?)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(&name))?;
    Ok(Account {
        address: format!("0x{address}"),
        file_name: name,
    })
}
#[tauri::command]
pub async fn save_funding_key(
    state: State<'_, Desktop>,
    profile: PathBuf,
    encrypted: String,
) -> AppResult<Account> {
    let _guard = state.mutation.lock().await;
    check_profile(&state, &profile).await?;
    save_key(&profile, &encrypted).map_err(message)
}

fn export(profile: &Path, name: &str, destination: &Path) -> Result<()> {
    let source = key_path(profile, name)?;
    let encrypted = encrypted_key(&source, file_address(name).unwrap())?;
    ensure!(
        destination.is_absolute() && destination.is_dir(),
        "내보낼 폴더를 선택하세요."
    );
    let mut copy = tempfile::NamedTempFile::new_in(destination)?;
    copy.write_all(&encrypted)?;
    copy.as_file().sync_all()?;
    copy.persist_noclobber(destination.join(name))
        .map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                anyhow::anyhow!("같은 이름의 파일이 있습니다. 다른 폴더를 선택하세요.")
            } else {
                e.error.into()
            }
        })?;
    Ok(())
}

#[tauri::command]
pub async fn list_execution_accounts(
    state: State<'_, Desktop>,
    profile: PathBuf,
) -> AppResult<Vec<Account>> {
    check_profile(&state, &profile).await?;
    tauri::async_runtime::spawn_blocking(move || list(&profile))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}

#[tauri::command]
pub async fn export_execution_account(
    state: State<'_, Desktop>,
    profile: PathBuf,
    file_name: String,
    destination: PathBuf,
) -> AppResult<()> {
    let _guard = state.mutation.lock().await;
    check_profile(&state, &profile).await?;
    tauri::async_runtime::spawn_blocking(move || export(&profile, &file_name, &destination))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}

#[tauri::command]
pub async fn reveal_execution_account(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    profile: PathBuf,
    file_name: String,
) -> AppResult<()> {
    let _guard = state.mutation.lock().await;
    check_profile(&state, &profile).await?;
    let path = key_path(&profile, &file_name).map_err(message)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| e.to_string())
}

pub(super) fn private_subdir(parent: &Path, name: &str) -> Result<PathBuf> {
    let dir = parent.join(name);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    profile_path::existing(parent, Path::new(name), true)?
        .context("실행 지갑 폴더 경로를 확인하세요.")
}

async fn generate(binary: &Path, profile: &Path, password: &str) -> Result<Account> {
    ensure!(
        !password.is_empty() && password.len() <= 1024 && !password.chars().any(char::is_control),
        "암호는 제어 문자 없이 1~1024바이트로 입력하세요."
    );
    let execution = private_subdir(profile, "execution")?;
    let keystore = private_subdir(&execution, "keystore")?;
    let stage = tempfile::tempdir_in(&execution)?;
    let output = stage.path().join("keystore");
    let mut cmd = Command::new(binary);
    cmd.args(["account", "new", "--datadir"])
        .arg(stage.path())
        .arg("--keystore")
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // In particular, GETH_PASSWORD and GETH_LIGHTKDF must not override the form.
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GETH_")
        {
            cmd.env_remove(key);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().context("gpop 계정 도구를 시작할 수 없습니다")?;
    let mut input = child
        .stdin
        .take()
        .context("gpop 암호 입력을 열 수 없습니다")?;
    let status = tokio::time::timeout(Duration::from_secs(90), async {
        for _ in 0..2 {
            input.write_all(password.as_bytes()).await?;
            input.write_all(b"\n").await?;
        }
        drop(input);
        child.wait().await
    })
    .await
    .context("gpop 계정 생성 시간 초과")??;
    ensure!(
        status.success(),
        "gpop이 지갑을 생성하지 못했습니다 ({status})."
    );
    let entry = fs::read_dir(output)?
        .next()
        .context("생성된 키 파일이 없습니다")??;
    ensure!(
        entry.file_type()?.is_file(),
        "생성된 키 파일을 확인할 수 없습니다."
    );
    let file_name = entry
        .file_name()
        .into_string()
        .map_err(|_| anyhow::anyhow!("gpop 키 파일 이름을 확인하세요."))?;
    let address = file_address(&file_name).context("gpop 공개 주소가 없습니다")?;
    encrypted_key(&entry.path(), address)?;
    let key_file = keystore.join(&file_name);
    tempfile::TempPath::try_from_path(entry.path())?
        .persist_noclobber(&key_file)
        .context("프로필에 암호화 키 파일을 저장할 수 없습니다")?;
    Ok(Account {
        address: format!("0x{address}"),
        file_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_key_is_canonical_reused_and_connected_per_profile() -> Result<()> {
        use serde_json::json;
        let source = tempfile::tempdir()?;
        let address = "ab".repeat(20);
        let input = json!({"version":3,"id":"2af0ca70-05d3-4a64-ac76-a02026905eac","address":address,
            "mnemonic":"annotation-to-discard","Crypto":{"cipher":"aes-128-ctr","cipherparams":{"iv":"01".repeat(16)},
            "ciphertext":"02".repeat(32),"mac":"ab".repeat(32),"kdf":"scrypt","kdfparams":{"dklen":32,"n":131072,"r":8,"p":1,"salt":"04".repeat(32)}}});
        let saved = save_key(source.path(), &input.to_string())?;
        assert_eq!(list(source.path())?.len(), 1);
        assert_eq!(
            save_key(source.path(), &input.to_string())?.file_name,
            saved.file_name
        );
        let stored = fs::read_to_string(key_path(source.path(), &saved.file_name)?)?;
        assert!(!stored.contains("annotation"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&stored)?["crypto"]["cipher"],
            "aes-128-ctr"
        );
        atomic_write(source.path(), CONNECTION, saved.file_name.as_bytes())?;
        assert_eq!(
            connected(source.path())?.unwrap().address,
            format!("0x{address}")
        );
        assert!(connected(tempfile::tempdir()?.path())?.is_none());
        atomic_write(source.path(), CONNECTION, b"")?;
        assert!(connected(source.path())?.is_none());
        assert!(key_path(source.path(), "../../elsewhere").is_err());
        Ok(())
    }
    #[tokio::test]
    #[ignore = "requires the bundled gpop for the host in LOLLIPOP_TEST_GPOP"]
    async fn gpop_unlocks_an_exported_execution_account() {
        let binary = PathBuf::from(std::env::var_os("LOLLIPOP_TEST_GPOP").unwrap());
        let temp = tempfile::tempdir().unwrap();
        let password = "임시 fixture passphrase";
        assert!(generate(&binary, temp.path(), "bad\ninput").await.is_err());
        let account = generate(&binary, temp.path(), password).await.unwrap();
        let path = key_path(temp.path(), &account.file_name).unwrap();
        let keys = fs::read_to_string(&path).unwrap();
        assert!(!keys.contains(password));
        assert_eq!(list(temp.path()).unwrap()[0].address, account.address);
        let backup = tempfile::tempdir().unwrap();
        export(temp.path(), &account.file_name, backup.path()).unwrap();
        assert_eq!(
            keys,
            fs::read_to_string(backup.path().join(&account.file_name)).unwrap()
        );
        assert!(export(temp.path(), &account.file_name, backup.path()).is_err());
        let mut child = Command::new(binary)
            .args(["account", "update", "--datadir"])
            .arg(temp.path().join("restore"))
            .arg("--keystore")
            .arg(backup.path())
            .arg(&account.address)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(format!("changed fixture\nchanged fixture\n{password}\n").as_bytes())
            .await
            .unwrap();
        drop(input);
        assert!(tokio::time::timeout(Duration::from_secs(90), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        assert_ne!(
            keys,
            fs::read_to_string(backup.path().join(account.file_name)).unwrap()
        );
        assert_eq!(keys, fs::read_to_string(path).unwrap());
    }
}
