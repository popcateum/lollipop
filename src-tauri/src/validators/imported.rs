use crate::{message, settings::Settings, AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use lollipop_node_manager::{profile_path, Role};
use regex::Regex;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};
use tauri::State;
use tokio::process::Command;

#[tauri::command]
pub async fn list_imported_validator_keys(
    state: State<'_, Desktop>,
    profile: PathBuf,
) -> AppResult<Vec<String>> {
    let settings = wallet_settings(&state, &profile).await?;
    if !has_wallet(&profile).map_err(message)? {
        return Ok(Vec::new());
    }
    let password = unlock_file(&settings)?;
    let binary = state.components.prepare("poprysm").await.map_err(message)?;
    read_public_keys(&binary, &profile.join("wallet"), password)
        .await
        .map_err(message)
}

async fn wallet_settings(state: &Desktop, profile: &Path) -> AppResult<Settings> {
    state.ensure_available().map_err(message)?;
    let settings = state.settings.lock().await.clone();
    if profile != settings.data_dir {
        return Err("프로필이 변경되었습니다. 검증자 화면을 다시 여세요.".into());
    }
    settings.check_identity().map_err(message)?;
    Ok(settings)
}

fn has_wallet(profile: &Path) -> Result<bool> {
    let accounts = Path::new("wallet").join(lollipop_key_tools::ACCOUNTS_FILE);
    Ok(profile_path::existing(profile, &accounts, false)?.is_some())
}

fn unlock_file(settings: &Settings) -> AppResult<&Path> {
    settings
        .wallet_password_file
        .as_deref()
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| "검증자 설정에서 이 지갑의 암호 파일을 선택하세요.".into())
}

#[tauri::command]
pub async fn remove_imported_validator_key(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkey: String,
) -> AppResult<Vec<String>> {
    remove_imported_validator_keys(state, profile, vec![pubkey], false).await
}

#[tauri::command]
pub async fn remove_imported_validator_keys(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkeys: Vec<String>,
    all: bool,
) -> AppResult<Vec<String>> {
    let _mutation = state.mutation.lock().await;
    let settings = wallet_settings(&state, &profile).await?;
    if state.has_session() {
        return Err("키 생성 또는 가져오기를 마친 뒤 키를 제거하세요.".into());
    }
    let status = state
        .client(&settings)
        .map_err(message)?
        .status()
        .await
        .map_err(message)?;
    if !status.nodes.iter().any(|n| {
        n.role == Role::Validator
            && !n.running
            && !n.waiting_for_sync
            && n.pid.is_none()
            && !n.ownership_uncertain
    }) {
        return Err("검증자를 완전히 중지한 뒤 키를 제거하세요.".into());
    }
    let password = unlock_file(&settings)?;
    let binary = state.components.prepare("poprysm").await.map_err(message)?;
    remove_keys(&binary, &profile, password, &pubkeys, all)
        .await
        .map_err(message)
}

async fn remove_keys(
    binary: &Path,
    profile: &Path,
    password: &Path,
    pubkeys: &[String],
    all: bool,
) -> Result<Vec<String>> {
    let targets: BTreeSet<_> = pubkeys.iter().map(|key| key.to_ascii_lowercase()).collect();
    ensure!(
        !targets.is_empty()
            && targets.len() == pubkeys.len()
            && targets.iter().all(|key| key
                .strip_prefix("0x")
                .is_some_and(|hex| hex.len() == 96 && hex.bytes().all(|b| b.is_ascii_hexdigit()))),
        "제거할 검증자 공개키를 확인하세요."
    );
    ensure!(has_wallet(profile)?, "검증자 지갑에 가져온 키가 없습니다.");
    let root = profile.to_owned();
    let edit =
        tokio::task::spawn_blocking(move || lollipop_key_tools::WalletEdit::for_removal(&root))
            .await??;
    let wallet = edit.wallet();
    let mut expected = read_public_keys(binary, &wallet, password).await?;
    ensure!(
        (!all || expected.len() == targets.len())
            && targets
                .iter()
                .all(|key| expected.binary_search(key).is_ok()),
        "지갑의 키 목록이 변경되었습니다. 새로고침한 뒤 다시 선택하세요."
    );
    expected.retain(|key| !targets.contains(key));
    // Keep every invocation below Windows' command-line limit. Publish once after all chunks.
    for chunk in pubkeys.chunks(64) {
        run_accounts(
            binary,
            &wallet,
            password,
            &[
                "delete",
                "--delete-public-keys",
                &chunk.join(",").to_ascii_lowercase(),
            ],
        )
        .await?;
    }
    let remaining = read_public_keys(binary, &wallet, password).await?;
    ensure!(
        remaining == expected,
        "선택한 키의 제거 결과를 확인할 수 없습니다."
    );
    ensure!(
        has_wallet(profile)?,
        "작업 중 지갑이 변경되었습니다. 다시 시도하세요."
    );
    let empty = remaining.is_empty();
    tokio::task::spawn_blocking(move || edit.commit_removal(empty)).await??;
    Ok(remaining)
}

async fn read_public_keys(binary: &Path, wallet: &Path, password: &Path) -> Result<Vec<String>> {
    let output = run_accounts(binary, wallet, password, &["list"]).await?;
    parse_public_keys(std::str::from_utf8(&output)?)
}

async fn run_accounts(
    binary: &Path,
    wallet: &Path,
    password: &Path,
    action: &[&str],
) -> Result<Vec<u8>> {
    // Poprysm writes a terms marker to --datadir even for an accounts listing.
    let scratch = tempfile::tempdir()?;
    let mut cmd = Command::new(binary);
    cmd.current_dir(scratch.path())
        .args(["validator", "--datadir"])
        .arg(scratch.path())
        .arg("accounts")
        .args(action)
        .args(["--accept-terms-of-use", "--wallet-dir"])
        .arg(wallet)
        .arg("--wallet-password-file")
        .arg(password)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let child = cmd
        .spawn()
        .context("Poprysm 지갑 도구를 시작할 수 없습니다.")?;
    let output = tokio::time::timeout(Duration::from_secs(90), child.wait_with_output())
        .await
        .context("지갑 작업 시간이 초과되었습니다. 다시 시도하세요.")??;
    ensure!(
        output.status.success(),
        "Poprysm 지갑 작업에 실패했습니다. 지갑 암호 파일과 키스토어를 확인하세요."
    );
    Ok(output.stdout)
}

fn parse_public_keys(output: &str) -> Result<Vec<String>> {
    static SGR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
    const FORMAT_ERROR: &str = "Poprysm의 검증자 공개키 목록을 확인할 수 없습니다.";
    let plain = SGR.replace_all(output, "");
    let mut count = None;
    let mut keys = BTreeSet::new();
    for line in plain.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix("Showing ") {
            let number = header
                .strip_suffix(" validator accounts")
                .or_else(|| header.strip_suffix(" validator account"))
                .context(FORMAT_ERROR)?;
            ensure!(count.is_none(), FORMAT_ERROR);
            count = Some(number.parse::<usize>().context(FORMAT_ERROR)?);
        } else if let Some(key) = line.strip_prefix("[validating public key] ") {
            let hex = key.strip_prefix("0x").context(FORMAT_ERROR)?;
            ensure!(
                hex.len() == 96 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
                FORMAT_ERROR
            );
            ensure!(keys.insert(key.to_ascii_lowercase()), FORMAT_ERROR);
        }
    }
    ensure!(count == Some(keys.len()), FORMAT_ERROR);
    Ok(keys.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lollipop_key_tools::{
        KeySessions, WalletEdit, WalletPasswords, ACCOUNTS_FILE, MAINNET_DEPOSIT_PROFILE,
    };
    use std::fs;

    const FIXTURE_PASSWORD: &str = "Disposable-Removal-Test";

    async fn import_fixtures(
        binary: &Path,
        keys: &Path,
        wallet: &Path,
        password: &Path,
    ) -> Result<()> {
        let sessions = KeySessions::default();
        let id = sessions.import_wallet(
            binary,
            keys,
            wallet,
            MAINNET_DEPOSIT_PROFILE,
            None,
            Some(WalletPasswords {
                wallet_file: password,
                account: FIXTURE_PASSWORD,
            }),
        )?;
        tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                let result = sessions.read(&id)?;
                if let Some(code) = result.exit_code {
                    sessions.close(&id)?;
                    ensure!(
                        code == 0 && result.pubkeys.len() == 2,
                        "Fixture import failed"
                    );
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
        })
        .await?
    }

    #[tokio::test]
    #[ignore = "requires the bundled Poprysm binary for the host"]
    async fn removes_only_the_selected_key_and_can_reimport_after_last_removal() -> Result<()> {
        let binary = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(format!(
                "poprysm-{}{}",
                env!("LOLLIPOP_TARGET"),
                std::env::consts::EXE_SUFFIX
            ));
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let wallet = profile.join("wallet");
        let source = profile.join("source");
        fs::create_dir(&source)?;
        let fixtures: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../tests/fixtures/disposable-validator-keys.json"
        ))?;
        for (index, fixture) in fixtures.iter().enumerate() {
            fs::write(
                source.join(format!("keystore-{index}.json")),
                serde_json::to_vec(fixture)?,
            )?;
        }
        let password = profile.join("password.txt");
        fs::write(&password, FIXTURE_PASSWORD)?;
        let history = profile.join("validator/validator.db");
        fs::create_dir(history.parent().unwrap())?;
        fs::write(&history, b"untouched signing history")?;
        import_fixtures(&binary, &source, &wallet, &password).await?;
        let keys = read_public_keys(&binary, &wallet, &password).await?;
        assert_eq!(keys.len(), 2);
        let store = wallet.join(ACCOUNTS_FILE);
        let initial = fs::read(&store)?;
        let owner = profile.join(".validator.owner");
        fs::write(&owner, b"orphaned owner")?;
        assert!(remove_keys(
            &binary,
            profile,
            &password,
            std::slice::from_ref(&keys[0]),
            false
        )
        .await
        .is_err());
        fs::remove_file(owner)?;
        let locked = WalletEdit::for_removal(profile)?;
        assert!(remove_keys(
            &binary,
            profile,
            &password,
            std::slice::from_ref(&keys[0]),
            false
        )
        .await
        .is_err());
        drop(locked);
        let incorrect = profile.join("incorrect.txt");
        fs::write(&incorrect, "incorrect-fixture-password")?;
        assert!(remove_keys(
            &binary,
            profile,
            &incorrect,
            std::slice::from_ref(&keys[0]),
            false
        )
        .await
        .is_err());
        assert_eq!(fs::read(&store)?, initial);
        assert_eq!(
            remove_keys(
                &binary,
                profile,
                &password,
                std::slice::from_ref(&keys[0]),
                false
            )
            .await?,
            keys[1..]
        );
        assert_eq!(
            read_public_keys(&binary, &wallet, &password).await?,
            keys[1..]
        );
        let after = fs::read(&store)?;
        assert!(remove_keys(
            &binary,
            profile,
            &password,
            std::slice::from_ref(&keys[0]),
            false
        )
        .await
        .is_err());
        assert_eq!(fs::read(&store)?, after);
        assert!(remove_keys(
            &binary,
            profile,
            &password,
            std::slice::from_ref(&keys[1]),
            false
        )
        .await?
        .is_empty());
        assert!(!has_wallet(profile)?);
        import_fixtures(&binary, &source, &wallet, &password).await?;
        assert_eq!(read_public_keys(&binary, &wallet, &password).await?, keys);
        assert!(remove_keys(&binary, profile, &password, &keys[..1], true)
            .await
            .is_err());
        assert_eq!(read_public_keys(&binary, &wallet, &password).await?, keys);
        assert!(remove_keys(&binary, profile, &password, &keys, true)
            .await?
            .is_empty());
        assert_eq!(fs::read(history)?, b"untouched signing history");
        Ok(())
    }

    #[test]
    fn reads_only_complete_wallet_listings() {
        let key = format!("0x{}", "AB".repeat(48));
        let header = "Showing \x1b[93m1\x1b[0m validator account\r\n";
        let row = format!("\x1b[1;95m[validating public key]\x1b[0m {key}\r\n");
        assert_eq!(
            parse_public_keys(&format!("{header}{row}")).unwrap(),
            [key.to_lowercase()]
        );
        assert!(parse_public_keys("Showing 0 validator accounts\n")
            .unwrap()
            .is_empty());
        for invalid in [
            "",
            header,
            &row,
            &format!("{header}{row}{row}"),
            &format!("{header}[validating public key] 0x1234"),
            &format!("{header}[validating private key] {key}"),
        ] {
            assert!(parse_public_keys(invalid).is_err());
        }
    }
}
