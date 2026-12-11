use anyhow::{anyhow, bail, ensure, Context, Result};
use blst::{
    min_pk::{PublicKey, Signature},
    BLST_ERROR,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

const ZERO: [u8; 32] = [0; 32];
const DST: &[u8] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";

fn decode<const N: usize>(value: &str) -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    hex::decode_to_slice(value.strip_prefix("0x").unwrap_or(value), &mut bytes)
        .map_err(|_| anyhow!("Invalid hexadecimal field in key data"))?;
    Ok(bytes)
}

pub(crate) fn address(value: &str) -> Result<[u8; 20]> {
    ensure!(
        value.starts_with("0x"),
        "Use a 0x-prefixed withdrawal address"
    );
    let bytes = decode::<20>(value)?;
    ensure!(bytes != [0; 20], "A nonzero withdrawal address is required");
    Ok(bytes)
}

fn hash(a: &[u8], b: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(a)
        .chain_update(b)
        .finalize()
        .into()
}

const GWEI: u64 = 1_000_000_000;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DepositTerms {
    pub compounding: bool,
    pub amount_gwei: u64,
}

impl Default for DepositTerms {
    fn default() -> Self {
        Self {
            compounding: true,
            amount_gwei: 32 * GWEI,
        }
    }
}

impl DepositTerms {
    pub fn validate(&self, activation: u64) -> Result<()> {
        let valid = if self.compounding {
            (activation..=2048 * GWEI).contains(&self.amount_gwei)
        } else {
            self.amount_gwei == activation
        };
        ensure!(
            valid,
            "신규 예치 수량을 확인하세요. 0x01은 32 POP, 0x02는 32~2,048 POP입니다."
        );
        Ok(())
    }

    pub(crate) fn cli_amount(self) -> String {
        let amount = self.amount_gwei;
        format!("{}.{:09}", amount / GWEI, amount % GWEI)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PublicDeposit {
    pub pubkey: String,
    pub withdrawal_credentials: String,
    pub signature: String,
    #[serde(deserialize_with = "gwei")]
    pub amount: u64,
    pub fork_version: String,
    pub deposit_message_root: String,
    pub deposit_data_root: String,
    #[serde(
        default,
        skip_serializing,
        rename = "crypto",
        alias = "mnemonic",
        alias = "private_key",
        alias = "secret",
        deserialize_with = "reject_secret"
    )]
    _private_field: (),
}

fn reject_secret<'de, D: serde::Deserializer<'de>>(_: D) -> std::result::Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "공개 예치 파일에 비밀 키 필드가 있습니다.",
    ))
}

fn gwei<'de, D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Amount {
        Integer(u64),
        Decimal(String),
    }
    match Amount::deserialize(decoder)? {
        Amount::Integer(v) => Ok(v),
        Amount::Decimal(s) if s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map_err(serde::de::Error::custom)
        }
        _ => Err(serde::de::Error::custom(
            "예치 수량은 정수 Gwei여야 합니다.",
        )),
    }
}

pub(crate) struct Requirements {
    pub fork: [u8; 4],
    pub activation: u64,
    pub requested: Option<DepositTerms>,
    pub withdrawal: Option<[u8; 20]>,
}

impl Requirements {
    pub fn profile(json: &str) -> Result<Self> {
        let profile: serde_json::Value = serde_json::from_str(json)?;
        let fork = decode(
            profile["genesis_fork_version"]
                .as_str()
                .context("Missing genesis fork version")?,
        )?;
        let activation = profile["min_activation_amount"]
            .as_u64()
            .context("Missing activation amount")?;
        let amount = activation
            .checked_mul(1_000_000_000)
            .context("Invalid deposit amount")?;
        ensure!(
            activation > 0 && profile["multiplier"].as_u64().unwrap_or(1) == 1,
            "Unsupported profile denomination"
        );
        Ok(Self {
            fork,
            activation: amount,
            requested: None,
            withdrawal: None,
        })
    }

    fn validate(&self, row: &PublicDeposit) -> Result<String> {
        let pubkey = decode::<48>(&row.pubkey)?;
        let credentials = decode::<32>(&row.withdrawal_credentials)?;
        let sig = decode::<96>(&row.signature)?;
        ensure!(
            decode::<4>(&row.fork_version)? == self.fork,
            "예치 파일의 포크 버전이 현재 네트워크와 다릅니다."
        );
        let compounding = credentials[0] == 2;
        if let Some(terms) = self.requested {
            ensure!(
                terms.compounding == compounding && terms.amount_gwei == row.amount,
                "생성된 출금 자격 또는 예치 수량이 요청값과 다릅니다."
            );
        }
        // Previously signed compounding keys can have an initial deposit below activation.
        if compounding {
            ensure!(
                (GWEI..=2048 * GWEI).contains(&row.amount),
                "잘못된 0x02 예치 수량"
            );
        } else {
            ensure!(row.amount == self.activation, "잘못된 0x00/0x01 예치 수량");
        }
        match credentials[0] {
            0 if self.withdrawal.is_none() => {
                ensure!(credentials[1..] != [0; 31], "Empty withdrawal credentials")
            }
            1 | 2 => {
                ensure!(
                    credentials[1..12] == [0; 11] && credentials[12..] != [0; 20],
                    "Invalid withdrawal credentials"
                );
                if let Some(expected) = self.withdrawal {
                    ensure!(credentials[12..] == expected, "Withdrawal address mismatch");
                }
            }
            _ => bail!("Unexpected withdrawal credential type"),
        }
        let pub_root = hash(&pubkey, &[0; 16]);
        let left = hash(&pub_root, &credentials);
        let mut amount = ZERO;
        amount[..8].copy_from_slice(&row.amount.to_le_bytes());
        let message_root = hash(&left, &hash(&amount, &ZERO));
        let sig_root = hash(&Sha256::digest(&sig[..64]), &hash(&sig[64..], &ZERO));
        ensure!(
            message_root == decode(&row.deposit_message_root)?
                && hash(&left, &hash(&amount, &sig_root)) == decode(&row.deposit_data_root)?,
            "Deposit SSZ root mismatch"
        );
        let mut fork_chunk = ZERO;
        fork_chunk[..4].copy_from_slice(&self.fork);
        let mut domain = ZERO;
        domain[0] = 3;
        domain[4..].copy_from_slice(&hash(&fork_chunk, &ZERO)[..28]);
        let key = PublicKey::key_validate(&pubkey)
            .map_err(|_| anyhow!("Invalid validator public key"))?;
        let signature =
            Signature::sig_validate(&sig, true).map_err(|_| anyhow!("Invalid BLS signature"))?;
        ensure!(
            signature.verify(true, &hash(&message_root, &domain), DST, &[], &key, true)
                == BLST_ERROR::BLST_SUCCESS,
            "Deposit BLS signature verification failed"
        );
        Ok(hex::encode(pubkey))
    }
}

/// Read only signed public deposit records. No keystore or mnemonic is returned to the UI.
pub fn public_deposit_file(path: &Path, profile: &str) -> Result<Vec<PublicDeposit>> {
    use std::io::Read;
    let file = File::open(path).context("공개 예치 JSON 파일을 열 수 없습니다.")?;
    ensure!(
        file.metadata()?.is_file(),
        "공개 예치 JSON 파일을 선택하세요."
    );
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "공개 예치 파일은 16 MiB 이하여야 합니다."
    );
    let mut rows: Vec<PublicDeposit> = serde_json::from_slice(&bytes)
        .context("키스토어 대신 공개 deposit_data JSON 배열을 선택하세요.")?;
    ensure!(!rows.is_empty(), "예치 파일이 비어 있습니다.");
    let requirements = Requirements::profile(profile)?;
    let mut seen = BTreeSet::new();
    for row in &mut rows {
        let key = requirements.validate(row)?;
        ensure!(
            seen.insert(key.clone()),
            "예치 파일에 중복된 검증자 공개키가 있습니다."
        );
        row.pubkey = key;
        for v in [
            &mut row.withdrawal_credentials,
            &mut row.signature,
            &mut row.fork_version,
            &mut row.deposit_message_root,
            &mut row.deposit_data_root,
        ] {
            *v = v.trim_start_matches("0x").to_ascii_lowercase();
        }
        DepositTerms {
            compounding: row.withdrawal_credentials.starts_with("02"),
            amount_gwei: row.amount,
        }
        .validate(requirements.activation)?;
    }
    Ok(rows)
}

pub(crate) struct KeyFiles {
    pub pubkeys: BTreeSet<String>,
    pub deposits: Vec<PathBuf>,
}

impl KeyFiles {
    pub fn read(dir: &Path, expected: &Requirements) -> Result<Self> {
        Self::inspect(dir, expected, None)
    }

    pub fn stage_keys(dir: &Path, expected: &Requirements, destination: &Path) -> Result<Self> {
        Self::inspect(dir, expected, Some(destination))
    }

    fn inspect(dir: &Path, expected: &Requirements, destination: Option<&Path>) -> Result<Self> {
        ensure!(
            dir.is_dir(),
            "Choose a folder containing EIP-2335 keystores"
        );
        let mut deposits = Vec::new();
        let mut pubkeys = BTreeSet::new();
        let mut deposit_keys = BTreeSet::new();
        for item in fs::read_dir(dir)? {
            let item = item?;
            if !item.file_type()?.is_file() {
                continue;
            }
            let path = item.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            ensure!(
                item.metadata()?.len() <= 16 * 1024 * 1024,
                "Key or deposit JSON file is too large"
            );
            let blob = zeroize::Zeroizing::new(fs::read(&path)?);
            let name = item.file_name();
            if name.to_string_lossy().starts_with("deposit_data") {
                let rows: Vec<PublicDeposit> =
                    serde_json::from_slice(&blob).context("Invalid public deposit JSON")?;
                ensure!(!rows.is_empty(), "Empty deposit file");
                for row in rows {
                    ensure!(
                        deposit_keys.insert(expected.validate(&row)?),
                        "Duplicate public key in deposit files"
                    );
                }
                deposits.push(path);
                continue;
            }
            let value: serde_json::Value =
                serde_json::from_slice(&blob).context("Invalid JSON in the keystore directory")?;
            if value.get("crypto").is_none() && !name.to_string_lossy().starts_with("keystore") {
                continue;
            }
            ensure!(
                value["version"] == 4
                    && value["crypto"]["cipher"].is_object()
                    && value["crypto"]["kdf"].is_object()
                    && value["crypto"]["checksum"].is_object(),
                "Invalid EIP-2335 keystore"
            );
            let key = decode::<48>(
                value["pubkey"]
                    .as_str()
                    .context("Missing keystore public key")?,
            )?;
            PublicKey::key_validate(&key)
                .map_err(|_| anyhow!("Invalid keystore BLS public key"))?;
            ensure!(
                pubkeys.insert(hex::encode(key)),
                "Duplicate public key in keystores"
            );
            if let Some(destination) = destination {
                // Work from the bytes just inspected. Keep extraneous user metadata,
                // other JSON, and original filenames out of crash-recoverable storage.
                let key = hex::encode(key);
                let snapshot = encrypted_keystore(&key, &value)?;
                serde_json::to_writer(
                    File::create(destination.join(format!("{key}.json")))?,
                    &snapshot,
                )?;
            }
        }
        ensure!(
            !pubkeys.is_empty(),
            "No EIP-2335 keystores found in the selected directory"
        );
        if !deposits.is_empty() {
            ensure!(
                deposit_keys == pubkeys,
                "Public deposit keys differ from the selected keystores"
            );
        }
        Ok(Self { pubkeys, deposits })
    }
}

// The pinned local wallet consumes the encrypted secret and its public key.
// Only persist those EIP-2335 fields. In particular, user-defined description,
// path, and extension fields on exported keys can contain private annotations.
fn encrypted_keystore(pubkey: &str, value: &serde_json::Value) -> Result<serde_json::Value> {
    use serde_json::json;
    let crypto = &value["crypto"];
    let cipher = &crypto["cipher"];
    let checksum = &crypto["checksum"];
    let kdf = &crypto["kdf"];
    let params = &kdf["params"];
    ensure!(
        cipher["function"] == "aes-128-ctr"
            && checksum["function"] == "sha256"
            && params["dklen"] == 32,
        "Unsupported EIP-2335 encryption"
    );
    let number = |name: &str| {
        params[name]
            .as_u64()
            .context("Invalid EIP-2335 KDF parameter")
    };
    let salt = params["salt"].as_str().context("Missing KDF salt")?;
    ensure!(
        !salt.is_empty() && hex::decode(salt).is_ok(),
        "Invalid KDF salt"
    );
    let parameters = match kdf["function"].as_str() {
        Some("scrypt") => {
            json!({"dklen":32, "n":number("n")?, "r":number("r")?, "p":number("p")?, "salt":salt})
        }
        Some("pbkdf2") if params["prf"] == "hmac-sha256" => {
            json!({"dklen":32, "c":number("c")?, "prf":"hmac-sha256", "salt":salt})
        }
        _ => bail!("Unsupported EIP-2335 KDF"),
    };
    let cipher_text = decode::<32>(
        cipher["message"]
            .as_str()
            .context("Missing encrypted secret")?,
    )?;
    let iv = decode::<16>(
        cipher["params"]["iv"]
            .as_str()
            .context("Missing cipher IV")?,
    )?;
    let check = decode::<32>(
        checksum["message"]
            .as_str()
            .context("Missing keystore checksum")?,
    )?;
    let id = uuid::Uuid::parse_str(value["uuid"].as_str().context("Missing keystore UUID")?)
        .context("Invalid keystore UUID")?;
    Ok(
        json!({"version":4, "pubkey":pubkey, "uuid":id.to_string(), "crypto":{
            "kdf":{"function":kdf["function"], "params":parameters, "message":""},
            "cipher":{"function":"aes-128-ctr","params":{"iv":hex::encode(iv)},"message":hex::encode(cipher_text)},
            "checksum":{"function":"sha256","params":{},"message":hex::encode(check)}
        }}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signed_terms_and_amount_boundaries() -> Result<()> {
        // Public-only outputs of the bundled CLI from disposable isolated wallets.
        let fixture = include_str!("../tests/fixtures/popcateum-deposits.json");
        let file = tempfile::NamedTempFile::new()?;
        fs::write(file.path(), fixture)?;
        let rows = public_deposit_file(file.path(), crate::MAINNET_DEPOSIT_PROFILE)?;
        let mut requirements = Requirements::profile(crate::MAINNET_DEPOSIT_PROFILE)?;
        for (row, compounding, expected, cli_amount) in [
            (&rows[0], false, 32 * GWEI, "32"),
            (&rows[1], true, 48_123_456_789, "48.123456789"),
        ] {
            let terms = DepositTerms {
                compounding,
                amount_gwei: expected,
            };
            assert_eq!(terms.cli_amount(), cli_amount);
            requirements.requested = Some(terms);
            requirements.validate(row)?;
            let mut altered = row.clone();
            altered.amount += 1;
            assert!(requirements.validate(&altered).is_err());
            requirements.requested = None;
            assert!(requirements.validate(&altered).is_err());
            altered = row.clone();
            altered.signature = "00".repeat(96);
            assert!(requirements.validate(&altered).is_err());
        }
        for (compounding, amount, valid) in [
            (true, 32 * GWEI - 1, false),
            (true, 32 * GWEI, true),
            (true, 2048 * GWEI, true),
            (true, 2048 * GWEI + 1, false),
            (false, 32 * GWEI + 1, false),
        ] {
            assert_eq!(
                DepositTerms {
                    compounding,
                    amount_gwei: amount
                }
                .validate(32 * GWEI)
                .is_ok(),
                valid
            );
        }
        let mut docs: serde_json::Value = serde_json::from_str(fixture)?;
        docs[0]["amount"] = json!("32000000000");
        fs::write(file.path(), serde_json::to_vec(&docs)?)?;
        public_deposit_file(file.path(), crate::MAINNET_DEPOSIT_PROFILE)?;
        docs[0]["mnemonic"] = json!("test");
        fs::write(file.path(), serde_json::to_vec(&docs)?)?;
        assert!(public_deposit_file(file.path(), crate::MAINNET_DEPOSIT_PROFILE).is_err());
        fs::write(file.path(), serde_json::to_vec(&vec![&rows[0], &rows[0]])?)?;
        assert!(public_deposit_file(file.path(), crate::MAINNET_DEPOSIT_PROFILE).is_err());
        Ok(())
    }

    #[test]
    fn stages_only_encrypted_key_material() -> Result<()> {
        let source = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        let pubkey = hex::encode(
            blst::min_pk::SecretKey::key_gen(&[3; 32], &[])
                .unwrap()
                .sk_to_pk()
                .to_bytes(),
        );
        let value = json!({
            "version":4, "uuid":"61be6598-9d41-4c34-8a93-8e328be708ec","pubkey":pubkey,
            "description":"private annotation", "crypto":{
                "kdf":{"function":"pbkdf2","params":{"dklen":32,"c":262144,"prf":"hmac-sha256","salt":"aa".repeat(32),"private":"private annotation"},"message":""},
                "cipher":{"function":"aes-128-ctr","params":{"iv":"bb".repeat(16)},"message":"cc".repeat(32)},
                "checksum":{"function":"sha256","params":{},"message":"dd".repeat(32)}
            }
        });
        fs::write(
            source.path().join("confidential-name.json"),
            serde_json::to_vec(&value)?,
        )?;
        fs::write(
            source.path().join("notes.json"),
            br#"{"notes":"private annotation"}"#,
        )?;
        let profile = Requirements::profile(crate::MAINNET_DEPOSIT_PROFILE)?;
        let files = KeyFiles::stage_keys(source.path(), &profile, stage.path())?;
        assert_eq!(files.pubkeys.len(), 1);
        assert_eq!(fs::read_dir(stage.path())?.count(), 1);
        let contents = fs::read_to_string(stage.path().join(format!("{pubkey}.json")))?;
        assert!(!contents.contains("private annotation"));
        assert!(contents.contains(&"cc".repeat(32)));
        Ok(())
    }
}
