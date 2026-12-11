//! Validate and merge EIP-3076 data before exposing any migrated wallet keys.
use crate::wallet::{lock_wallet, private_dir, private_temp};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Default, Debug, PartialEq, Eq)]
struct Records {
    blocks: BTreeMap<u64, Option<String>>,
    attestations: BTreeMap<u64, (u64, Option<String>)>,
}
type History = BTreeMap<String, Records>;
const HISTORY_FILE: &str = "slashing_protection.json";

fn hex_field(value: &Value, size: usize) -> Result<String> {
    let text = value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .context("Missing 0x-prefixed EIP-3076 field")?;
    ensure!(
        text.len() == size * 2 && text.bytes().all(|b| b.is_ascii_hexdigit()),
        "Malformed EIP-3076 hex field"
    );
    Ok(text.to_ascii_lowercase())
}

fn number(value: &Value) -> Result<u64> {
    value
        .as_str()
        .context("Expected a decimal string in the signing history")?
        .parse()
        .context("Invalid slot or epoch")
}

fn root(record: &Value) -> Result<Option<String>> {
    match record.get("signing_root") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(hex_field(v, 32)?).filter(|s| s.bytes().any(|c| c != b'0'))),
    }
}

fn add<T: Eq>(map: &mut BTreeMap<u64, T>, at: u64, value: T) -> Result<()> {
    if let Some(previous) = map.get(&at) {
        ensure!(
            *previous == value,
            "Conflicting signatures in EIP-3076 history"
        );
    } else {
        map.insert(at, value);
    }
    Ok(())
}

fn rows(value: Option<&Value>) -> Result<&[Value]> {
    // Poprysm v3 also emits null for an empty list in some historical exports.
    match value {
        Some(Value::Null) => Ok(&[]),
        Some(Value::Array(rows)) => Ok(rows),
        _ => anyhow::bail!("Incomplete signing-history entry"),
    }
}

fn load_history(path: &Path, expected_genesis: Option<&str>) -> Result<History> {
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Choose an EIP-3076 JSON file");
    let doc: Value =
        serde_json::from_reader(BufReader::new(file)).context("Invalid EIP-3076 JSON")?;
    ensure!(
        doc["metadata"]["interchange_format_version"] == "5",
        "Expected EIP-3076 version 5"
    );
    let genesis = hex_field(&doc["metadata"]["genesis_validators_root"], 32)?;
    ensure!(
        genesis.bytes().any(|b| b != b'0'),
        "Invalid beacon genesis root"
    );
    if let Some(expected) = expected_genesis {
        ensure!(
            expected.eq_ignore_ascii_case(&format!("0x{genesis}")),
            "Signing history belongs to another beacon genesis"
        );
    }
    let mut history = History::new();
    for row in doc["data"]
        .as_array()
        .context("Missing slashing protection data")?
    {
        let records = history.entry(hex_field(&row["pubkey"], 48)?).or_default();
        for block in rows(row.get("signed_blocks"))? {
            add(&mut records.blocks, number(&block["slot"])?, root(block)?)?;
        }
        for att in rows(row.get("signed_attestations"))? {
            let source = number(&att["source_epoch"])?;
            let target = number(&att["target_epoch"])?;
            ensure!(
                source <= target,
                "Invalid attestation epochs in signing history"
            );
            add(&mut records.attestations, target, (source, root(att)?))?;
        }
    }
    for record in history.values() {
        let mut previous = 0;
        for (source, _) in record.attestations.values() {
            ensure!(
                *source >= previous,
                "Signing history contains surrounding attestations"
            );
            previous = *source;
        }
    }
    Ok(history)
}

fn preserves<T: Eq>(previous: &BTreeMap<u64, T>, incoming: &BTreeMap<u64, T>) -> bool {
    previous.is_empty()
        || (previous.keys().next() == incoming.keys().next()
            && previous
                .iter()
                .all(|(key, item)| incoming.get(key) == Some(item)))
}

fn history_command(
    binary: &Path,
    db_dir: &Path,
    action: &str,
    flag: &str,
    file: &Path,
) -> Result<std::process::Output> {
    let mut cmd = Command::new(binary);
    cmd.args([
        "validator",
        "slashing-protection-history",
        action,
        "--accept-terms-of-use",
        "--datadir",
    ])
    .arg(db_dir)
    .arg(flag)
    .arg(file)
    .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd.output()?)
}

fn export_history(
    binary: &Path,
    db_dir: &Path,
    destination: &Path,
    expected_genesis: Option<&str>,
    allow_empty: bool,
) -> Result<History> {
    let output = history_command(
        binary,
        db_dir,
        "export",
        "--slashing-protection-export-dir",
        destination,
    )?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        if err.contains("No slashing protection data was found in your database") {
            ensure!(allow_empty, "이 프로필에 내보낼 서명 이력이 없습니다.");
            return Ok(History::new());
        }
        anyhow::bail!("Poprysm이 서명 이력을 내보내지 못했습니다. 검증자의 중지 상태와 데이터베이스를 확인하세요.");
    }
    load_history(&destination.join(HISTORY_FILE), expected_genesis)
}

pub fn export_slashing_history(
    binary: &Path,
    profile: &Path,
    destination: &Path,
    expected_genesis: Option<&str>,
) -> Result<PathBuf> {
    ensure!(
        destination.is_absolute() && destination.is_dir(),
        "저장할 폴더를 선택하세요."
    );
    let _lock = lock_wallet(&profile.join("wallet"))?;
    // A crashed manager releases the wallet lock but leaves the signer's ownership marker.
    ensure!(
        !profile.join(".validator.owner").try_exists()?,
        "검증자가 완전히 중지되었는지 확인한 뒤 이력을 내보내세요."
    );
    let db_dir = profile.join("validator");
    let database = db_dir.join("validator.db");
    ensure!(
        database.is_file(),
        "현재 프로필에 내보낼 검증자 서명 데이터베이스가 없습니다."
    );
    ensure!(
        database.canonicalize()?
            == profile
                .canonicalize()?
                .join("validator")
                .join("validator.db"),
        "현재 프로필의 검증자 데이터베이스 경로를 확인하세요."
    );
    let target = destination.join(HISTORY_FILE);
    let stage = private_temp(destination, ".lollipop-history-")?;
    let history = export_history(binary, &db_dir, stage.path(), expected_genesis, false)
        .context("슬래싱 방지 이력을 내보낼 수 없습니다")?;
    ensure!(
        history
            .values()
            .any(|r| !r.blocks.is_empty() || !r.attestations.is_empty()),
        "이 프로필에 내보낼 서명 이력이 없습니다."
    );
    let output = tempfile::TempPath::try_from_path(stage.path().join(HISTORY_FILE))?;
    File::options().write(true).open(&output)?.sync_all()?;
    if let Err(err) = output.persist_noclobber(&target) {
        if err.error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::bail!(
                "선택한 폴더에 {HISTORY_FILE} 파일이 이미 있습니다. 다른 폴더를 선택하세요."
            );
        }
        return Err(err.error).context("선택한 폴더에 이력을 저장할 수 없습니다");
    }
    Ok(target)
}

pub(crate) struct Migration {
    binary: PathBuf,
    db_dir: PathBuf,
    genesis: String,
    history: PathBuf,
}

impl Migration {
    pub fn prepare(
        binary: &Path,
        db_dir: &Path,
        file: &Path,
        root: &str,
        keys: &[String],
        stage: &Path,
    ) -> Result<Self> {
        ensure!(
            file.is_absolute() && db_dir.is_absolute(),
            "Choose an absolute database and history path"
        );
        let records = load_history(file, Some(root))?;
        let mut data = Vec::new();
        for key in keys {
            let history = records
                .get(key)
                .context("History is missing a selected validator")?;
            ensure!(
                !history.blocks.is_empty() || !history.attestations.is_empty(),
                "A previously signing validator has no signing records"
            );
            // Serialize only the standardized signing fields for selected signers.
            // Exports may carry private client-specific annotations.
            let signing_root = |root: &Option<String>| root.as_ref().map(|r| format!("0x{r}"));
            let blocks: Vec<_> = history.blocks.iter().map(|(slot, root)| {
                serde_json::json!({"slot":slot.to_string(), "signing_root":signing_root(root)})
            }).collect();
            let attestations: Vec<_> = history.attestations.iter().map(|(target, (source, root))| {
                serde_json::json!({"source_epoch":source.to_string(),"target_epoch":target.to_string(),"signing_root":signing_root(root)})
            }).collect();
            data.push(
                serde_json::json!({"pubkey":format!("0x{key}"), "signed_blocks":blocks,
                                      "signed_attestations":attestations}),
            );
        }
        let doc = serde_json::json!({"metadata":{"interchange_format_version":"5",
                                     "genesis_validators_root":root}, "data":data});
        let history = stage.join("migration.json");
        serde_json::to_writer(File::create(&history)?, &doc)?;
        Ok(Self {
            binary: binary.to_owned(),
            db_dir: db_dir.to_owned(),
            genesis: root.to_owned(),
            history,
        })
    }

    pub fn apply(&self, stage: &Path) -> Result<()> {
        private_dir(&self.db_dir)?;
        let genesis = Some(self.genesis.as_str());
        let incoming = load_history(&self.history, genesis)?;
        if self.db_dir.join("validator.db").try_exists()? {
            let existing = export_history(
                &self.binary,
                &self.db_dir,
                &stage.join("history-before"),
                genesis,
                true,
            )?;
            for (key, old) in existing {
                if let Some(new) = incoming.get(&key) {
                    ensure!(preserves(&old.blocks, &new.blocks) && preserves(&old.attestations, &new.attestations),
                            "Incoming signing history conflicts with existing records or would lower protection watermarks");
                }
            }
        }
        let status = history_command(
            &self.binary,
            &self.db_dir,
            "import",
            "--slashing-protection-json-file",
            &self.history,
        )?;
        ensure!(
            status.status.success(),
            "Poprysm rejected the signing history; the wallet was not updated"
        );
        let result = export_history(
            &self.binary,
            &self.db_dir,
            &stage.join("history-after"),
            genesis,
            false,
        )?;
        for (key, history) in incoming {
            ensure!(
                result.get(&key) == Some(&history),
                "Poprysm could not confirm every imported signing record"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn rejects_stale_or_conflicting_history() {
        let old = BTreeMap::from([(2, None), (4, Some("root"))]);
        assert!(!preserves(&old, &BTreeMap::from([(3, Some("other root"))])));
        assert!(!preserves(
            &old,
            &BTreeMap::from([(1, None), (2, None), (4, Some("root"))])
        ));
        assert!(preserves(
            &old,
            &BTreeMap::from([(2, None), (4, Some("root")), (9, None)])
        ));
    }

    #[test]
    fn requires_chain_and_all_selected_keys() -> Result<()> {
        let stage = tempfile::tempdir()?;
        let root = format!("0x{}", "11".repeat(32));
        let key = "12".repeat(48);
        let file = stage.path().join("source.json");
        let data = json!({"private":"secret annotation","metadata": {"interchange_format_version":"5","genesis_validators_root":root},
            "data":[{"pubkey":format!("0x{key}"),"signed_blocks":[{"slot":"9"}],"signed_attestations":[]}]});
        fs::write(&file, serde_json::to_vec(&data)?)?;
        let db = stage.path().join("db");
        assert!(Migration::prepare(
            Path::new("tool"),
            &db,
            &file,
            &format!("0x{}", "99".repeat(32)),
            std::slice::from_ref(&key),
            stage.path()
        )
        .is_err());
        assert!(Migration::prepare(
            Path::new("tool"),
            &db,
            &file,
            &root,
            &[key.clone(), "13".repeat(48)],
            stage.path()
        )
        .is_err());
        Migration::prepare(Path::new("tool"), &db, &file, &root, &[key], stage.path())?;
        assert!(
            !fs::read_to_string(stage.path().join("migration.json"))?.contains("secret annotation")
        );
        assert!(!db.exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires a staged native Poprysm executable"]
    fn native_history_roundtrip() -> Result<()> {
        let stage = tempfile::tempdir()?;
        let db_dir = stage.path().join("validator");
        let binary = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(format!(
                "poprysm-{}{}",
                env!("LOLLIPOP_TARGET"),
                std::env::consts::EXE_SUFFIX
            ));
        crate::verify_binary("poprysm", &binary)?;
        let key = hex::encode(
            blst::min_pk::SecretKey::key_gen(&[7; 32], &[])
                .unwrap()
                .sk_to_pk()
                .to_bytes(),
        );
        let root = format!("0x{}", "ba".repeat(32));
        let metadata = json!({"interchange_format_version":"5","genesis_validators_root":root});
        let data = json!([{"pubkey":format!("0x{key}"),"signed_blocks":[{"slot":"38"}],
            "signed_attestations":[{"source_epoch":"1","target_epoch":"2","signing_root":format!("0x{}","13".repeat(32))}]}]);
        let file = stage.path().join("source.json");
        fs::write(
            &file,
            serde_json::to_vec(&json!({"metadata":metadata,"data":data}))?,
        )?;
        let migration = Migration::prepare(
            &binary,
            &db_dir,
            &file,
            &root,
            std::slice::from_ref(&key),
            stage.path(),
        )?;
        migration.apply(stage.path())?;
        migration.apply(stage.path())?;
        assert!(db_dir.join("validator.db").is_file());
        let destination = tempfile::tempdir()?;
        let wrong_root = format!("0x{}", "32".repeat(32));
        assert!(export_slashing_history(
            &binary,
            stage.path(),
            destination.path(),
            Some(&wrong_root)
        )
        .is_err());
        assert_eq!(destination.path().read_dir()?.count(), 0);
        let exported = export_slashing_history(&binary, stage.path(), destination.path(), None)?;
        assert_eq!(exported, destination.path().join(HISTORY_FILE));
        assert_eq!(
            load_history(&exported, Some(&root))?,
            load_history(&file, Some(&root))?
        );
        let new_profile = tempfile::tempdir()?;
        Migration::prepare(
            &binary,
            &new_profile.path().join("validator"),
            &exported,
            &root,
            std::slice::from_ref(&key),
            new_profile.path(),
        )?
        .apply(new_profile.path())?;
        fs::write(&exported, b"existing backup")?;
        assert!(
            export_slashing_history(&binary, stage.path(), destination.path(), Some(&root))
                .is_err()
        );
        assert_eq!(fs::read(&exported)?, b"existing backup");
        assert_eq!(destination.path().read_dir()?.count(), 1);
        let mut stale = data;
        stale[0]["signed_blocks"][0]["slot"] = json!("20");
        fs::write(
            &file,
            serde_json::to_vec(&json!({"metadata":metadata,"data":stale}))?,
        )?;
        let conflicting = Migration::prepare(&binary, &db_dir, &file, &root, &[key], stage.path())?;
        assert!(conflicting.apply(stage.path()).is_err());
        Ok(())
    }

    #[test]
    fn export_requires_stopped_signer_and_existing_database() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let export = || {
            export_slashing_history(
                Path::new("unused"),
                profile.path(),
                destination.path(),
                None,
            )
        };
        let lock = lock_wallet(&profile.path().join("wallet"))?;
        assert!(export().unwrap_err().to_string().contains("작업이 진행 중"));
        drop(lock);
        let marker = profile.path().join(".validator.owner");
        fs::write(&marker, "123")?;
        assert!(export().unwrap_err().to_string().contains("완전히 중지"));
        fs::remove_file(marker)?;
        assert!(export()
            .unwrap_err()
            .to_string()
            .contains("데이터베이스가 없습니다"));
        assert!(!profile.path().join("validator").exists());
        assert_eq!(destination.path().read_dir()?.count(), 0);
        Ok(())
    }
}
