//! Run on isolated test hosts with the staged native sidecars. EthStaker explicitly
//! clears the OS clipboard; suppress access to the real user's clipboard or use a VM.
use anyhow::{bail, ensure, Context, Result};
use lollipop_key_tools::{KeySessions, SigningHistory, WalletPasswords, MAINNET_DEPOSIT_PROFILE};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

fn component(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../src-tauri/binaries")
        .join(format!(
            "{name}-{}{}",
            env!("LOLLIPOP_TARGET"),
            std::env::consts::EXE_SUFFIX
        ))
}

fn send_if(
    sessions: &KeySessions,
    id: &str,
    screen: &mut String,
    marker: &str,
    answer: &str,
) -> Result<bool> {
    if screen.contains(marker) {
        // Never record the terminal transcript or the input.
        screen.zeroize();
        thread::sleep(Duration::from_millis(300));
        if answer.contains("Disposable-") || answer.contains("wrong-on-purpose") {
            for c in answer.chars() {
                sessions.write(id, c.to_string())?;
                thread::sleep(Duration::from_millis(35));
            }
        } else {
            sessions.write(id, answer.to_owned())?;
        }
        return Ok(true);
    }
    Ok(false)
}

fn import(sessions: &KeySessions, keys: &Path, wallet: &Path, correct: bool) -> Result<u32> {
    let (dir, path) =
        lollipop_key_tools::new_unlock_file(wallet.parent().unwrap(), "Disposable-Wallet-12345!")?;
    let passwords = WalletPasswords {
        wallet_file: &path,
        account: if correct {
            "Disposable-Keys-12345!"
        } else {
            "wrong-on-purpose"
        },
    };
    let id = sessions.import_wallet(
        &component("poprysm"),
        keys,
        wallet,
        MAINNET_DEPOSIT_PROFILE,
        None,
        Some(passwords),
    )?;
    let code = wait_wallet(sessions, id, correct)?;
    drop(dir);
    Ok(code)
}

fn wait_wallet(sessions: &KeySessions, id: String, correct: bool) -> Result<u32> {
    let deadline = Instant::now() + Duration::from_secs(75);
    while Instant::now() < deadline {
        let out = sessions.read(&id)?;
        if let Some(code) = out.exit_code {
            if correct {
                ensure!(
                    code == 0 && out.pubkeys.len() == 1,
                    "Guided import failed: {:?}",
                    out.error
                );
            }
            sessions.close(&id)?;
            return Ok(code);
        }
        thread::sleep(Duration::from_millis(100));
    }
    bail!("Timed out waiting for noninteractive wallet import")
}

#[test]
#[ignore = "requires bundled CLI binaries and an isolated clipboard"]
fn disposable_generation_and_import() -> Result<()> {
    let sessions = KeySessions::default();
    let root = tempfile::tempdir()?;
    let id = sessions.start_generation(
        &component("ethstaker-deposit"),
        MAINNET_DEPOSIT_PROFILE,
        root.path(),
        "0x1234567890123456789012345678901234567890",
        1,
        lollipop_key_tools::DepositTerms {
            compounding: true,
            amount_gwei: 48_123_456_789,
        },
    )?;
    let mut buffer = Zeroizing::new(String::new());
    let mut mnemonic = Zeroizing::new(String::new());
    let limit = Instant::now() + Duration::from_secs(80);
    let mut answered = Vec::new();
    let keys = loop {
        if Instant::now() >= limit {
            let known: Vec<_> = [
                "password",
                "phrase",
                "mnemonic",
                "confirm",
                "Error",
                "press",
                "Disposable-",
                "withdrawal",
                "WARNING",
                "[y/N]",
                ":",
                "Press",
                "enter",
            ]
            .into_iter()
            .filter(|w| buffer.contains(w))
            .collect();
            bail!(
                "Generation timed out at {answered:?}, output {} bytes, indicators {known:?}",
                buffer.len()
            );
        }
        let out = sessions.read(&id)?;
        buffer.push_str(&String::from_utf8_lossy(&out.bytes));
        if let Some(code) = out.exit_code {
            ensure!(
                code == 0 && out.pubkeys.len() == 1,
                "Generation failed, code {code}, at {answered:?}: {:?}",
                out.error
            );
            let deposit = out
                .deposit_file
                .as_deref()
                .context("Missing public output")?;
            ensure!(deposit.is_file());
            break deposit.parent().unwrap().to_owned();
        }
        if buffer.contains("Press any key when you have written down") {
            let phrase = buffer
                .lines()
                .map(str::trim)
                .find(|line| {
                    line.split_whitespace().count() == 24
                        && line.chars().all(|c| c.is_ascii_lowercase() || c == ' ')
                })
                .context("Disposable recovery prompt has unexpected format")?;
            mnemonic.push_str(phrase);
            buffer.zeroize();
            thread::sleep(Duration::from_millis(350));
            sessions.write(&id, "\r".to_owned())?;
            answered.push("backup");
        } else {
            for (prompt, answer) in [
                (
                    "Please choose the language of the mnemonic word list",
                    "English\r",
                ),
                (
                    "decrypt them when you setup your Ethereum validators.",
                    "Disposable-Keys-12345!\r",
                ),
                (
                    "Repeat your keystore password for confirmation",
                    "Disposable-Keys-12345!\r",
                ),
                (
                    "Repeat your withdrawal address for confirmation",
                    "0x1234567890123456789012345678901234567890\r",
                ),
                ("Press any key to continue", "\r"),
                ("Please press enter", "\r"),
                ("Please type your mnemonic", mnemonic.as_str()),
                ("Press any key to clear the clipboard", "\r"),
                ("Press any key.", "\r"),
            ] {
                let answer = if prompt == "Please type your mnemonic" {
                    Zeroizing::new(format!("{answer}\r"))
                } else {
                    Zeroizing::new(answer.to_owned())
                };
                if send_if(&sessions, &id, &mut buffer, prompt, &answer)? {
                    answered.push(prompt);
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    };
    sessions.close(&id)?;
    let wallet = root.path().join("wallet");
    ensure!(import(&sessions, &keys, &wallet, true)? == 0);
    let aggregate = wallet.join("direct/accounts/all-accounts.keystore.json");
    let original = std::fs::read(&aggregate)?;
    ensure!(import(&sessions, &keys, &wallet, false)? != 0);
    ensure!(
        std::fs::read(aggregate)? == original,
        "Failed import modified the original wallet"
    );
    // A migrating signer may have encrypted keystores and an EIP-3076 export
    // without the original public deposit file.
    let source = root.path().join("previous-signer");
    std::fs::create_dir(&source)?;
    let key = std::fs::read_dir(&keys)?
        .filter_map(|entry| entry.ok())
        .find(|entry| entry.file_name().to_string_lossy().starts_with("keystore-"))
        .context("Missing generated key")?;
    std::fs::copy(key.path(), source.join(key.file_name()))?;
    let pubkey: serde_json::Value = serde_json::from_slice(&std::fs::read(key.path())?)?;
    let genesis = format!("0x{}", "11".repeat(32));
    let history = serde_json::json!({"metadata":{"interchange_format_version":"5","genesis_validators_root":genesis},
        "data":[{"pubkey":format!("0x{}",pubkey["pubkey"].as_str().unwrap()),"signed_blocks":[{"slot":"38"}],
        "signed_attestations":[{"source_epoch":"1","target_epoch":"2","signing_root":format!("0x{}","13".repeat(32))}]}]});
    let file = root.path().join("slashing.json");
    std::fs::write(&file, serde_json::to_vec(&history)?)?;
    let destination = root.path().join("migrated-wallet");
    let db = root.path().join("validator");
    let (_unlock, wallet_file) =
        lollipop_key_tools::new_unlock_file(root.path(), "Disposable-Wallet-12345!")?;
    let migration = sessions.import_wallet(
        &component("poprysm"),
        &source,
        &destination,
        MAINNET_DEPOSIT_PROFILE,
        Some(SigningHistory {
            validator_dir: &db,
            file: &file,
            genesis_root: &genesis,
        }),
        Some(WalletPasswords {
            wallet_file: &wallet_file,
            account: "Disposable-Keys-12345!",
        }),
    )?;
    ensure!(!destination
        .join("direct/accounts/all-accounts.keystore.json")
        .exists());
    ensure!(wait_wallet(&sessions, migration, true)? == 0);
    ensure!(db.join("validator.db").is_file());
    ensure!(destination
        .join("direct/accounts/all-accounts.keystore.json")
        .is_file());
    Ok(())
}

#[test]
fn declines_untrusted_key_executable() -> Result<()> {
    let root = tempfile::tempdir()?;
    let fake = root.path().join("deposit");
    std::fs::write(&fake, "not the release executable")?;
    let sessions = KeySessions::default();
    let result = sessions.start_generation(
        &fake,
        MAINNET_DEPOSIT_PROFILE,
        root.path(),
        "0x1234567890123456789012345678901234567890",
        1,
        lollipop_key_tools::DepositTerms {
            compounding: true,
            amount_gwei: 48_123_456_789,
        },
    );
    ensure!(result.is_err() && std::fs::read_dir(root.path())?.count() == 1);
    Ok(())
}
