use crate::{
    deposits::{address, KeyFiles, Requirements},
    verify_binary,
    wallet::{private_dir, private_temp, Import},
    MAINNET_DEPOSIT_PROFILE,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
};
use tempfile::TempDir;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyOutput {
    pub bytes: Vec<u8>,
    pub exit_code: Option<u32>,
    pub deposit_file: Option<PathBuf>,
    pub pubkeys: Vec<String>,
    pub error: Option<String>,
}

impl Drop for KeyOutput {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

enum Operation {
    Generate {
        directory: TempDir,
        expected: Requirements,
        count: u16,
    },
    Import(Import),
}

impl Operation {
    fn finish(self, result: &mut KeyOutput) -> Result<()> {
        match self {
            Self::Generate {
                directory,
                expected,
                count,
            } => {
                let files = KeyFiles::read(&directory.path().join("validator_keys"), &expected)?;
                ensure!(
                    files.deposits.len() == 1 && files.pubkeys.len() == usize::from(count),
                    "Generated outputs did not match the requested validator count"
                );
                result.pubkeys = files.pubkeys.into_iter().collect();
                result.deposit_file = files.deposits.into_iter().next();
                let _ = directory.keep();
            }
            Self::Import(import) => {
                import.publish()?;
                result.pubkeys = import.keys.clone();
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Stream {
    pending: Vec<u8>,
    overflow: bool,
    closed: bool,
    import_error: bool,
    import_match: usize,
}

impl Stream {
    fn append(&mut self, bytes: &[u8], importing: bool) {
        if importing {
            // This marker is emitted for each per-key rejection in the pinned client,
            // which may otherwise return exit code 0 and print a success count.
            const FAILED: &[u8] = b"Could not import keystore for";
            for byte in bytes {
                if *byte == FAILED[self.import_match] {
                    self.import_match += 1;
                    if self.import_match == FAILED.len() {
                        self.import_error = true;
                        self.import_match = 0;
                    }
                } else {
                    self.import_match = usize::from(*byte == FAILED[0]);
                }
            }
        }
        if self.pending.len() + bytes.len() > 512 * 1024 {
            self.pending.zeroize();
            self.overflow = true;
        }
        self.pending.extend_from_slice(bytes);
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.pending.zeroize();
    }
}

struct Session {
    id: String,
    child: Box<dyn Child + Send + Sync>,
    master: Option<Box<dyn MasterPty + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    stream: Arc<Mutex<Stream>>,
    operation: Option<Operation>,
    result: Option<KeyOutput>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.writer.take();
        if matches!(self.child.try_wait(), Ok(None)) {
            #[cfg(unix)]
            if let Some(pid) = self.child.process_id() {
                // portable-pty created a new session. Terminate the PyInstaller
                // bootloader and its worker together when cancelling a key session.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
        }
        // On Windows closing the ConPTY closes all attached console clients.
        self.master.take();
        let _ = self.child.wait();
    }
}

pub struct WalletPasswords<'a> {
    pub wallet_file: &'a Path,
    pub account: &'a str,
}
pub struct SigningHistory<'a> {
    pub validator_dir: &'a Path,
    pub file: &'a Path,
    pub genesis_root: &'a str,
}

#[derive(Default)]
pub struct KeySessions(Mutex<Option<Session>>);

impl KeySessions {
    fn state(&self) -> Result<MutexGuard<'_, Option<Session>>> {
        self.0
            .lock()
            .map_err(|_| anyhow!("Key session is unavailable"))
    }

    pub fn start_generation(
        &self,
        binary: &Path,
        profile_json: &str,
        output_dir: &Path,
        withdrawal_address: &str,
        count: u16,
        terms: crate::DepositTerms,
    ) -> Result<String> {
        verify_binary("ethstaker-deposit", binary)?;
        ensure!(count > 0, "Choose at least one validator");
        ensure!(
            output_dir.is_absolute(),
            "Choose an absolute output directory"
        );
        let mut expected = Requirements::profile(profile_json)?;
        terms.validate(expected.activation)?;
        expected.requested = Some(terms);
        expected.withdrawal = Some(address(withdrawal_address)?);
        private_dir(output_dir)?;
        let directory = private_temp(output_dir, "lollipop-keys-")?;
        let mut cmd = key_command(binary, directory.path());
        // v1.3.0 specifically uses the hyphenated withdrawal flag.
        cmd.args([
            "--language",
            "English",
            "new-mnemonic",
            "--mnemonic_language",
            "English",
            "--devnet_chain_setting",
            profile_json,
            "--num_validators",
            &count.to_string(),
            "--withdrawal_address",
            withdrawal_address,
            "--folder",
        ]);
        cmd.arg(directory.path());
        if terms.compounding {
            cmd.args(["--compounding", "--amount", &terms.cli_amount()]);
        } else {
            cmd.arg("--regular-withdrawal");
        }
        self.start(
            cmd,
            Operation::Generate {
                directory,
                expected,
                count,
            },
        )
    }

    pub fn start_import(
        &self,
        binary: &Path,
        keys_dir: &Path,
        wallet_dir: &Path,
    ) -> Result<String> {
        self.start_import_for_profile(binary, keys_dir, wallet_dir, MAINNET_DEPOSIT_PROFILE)
    }

    pub fn start_import_for_profile(
        &self,
        binary: &Path,
        keys_dir: &Path,
        wallet_dir: &Path,
        profile_json: &str,
    ) -> Result<String> {
        self.import_wallet(binary, keys_dir, wallet_dir, profile_json, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_migration(
        &self,
        binary: &Path,
        keys_dir: &Path,
        wallet_dir: &Path,
        validator_dir: &Path,
        history_file: &Path,
        expected_genesis_root: &str,
        profile_json: &str,
    ) -> Result<String> {
        let history = SigningHistory {
            validator_dir,
            file: history_file,
            genesis_root: expected_genesis_root,
        };
        self.import_wallet(
            binary,
            keys_dir,
            wallet_dir,
            profile_json,
            Some(history),
            None,
        )
    }

    pub fn import_wallet(
        &self,
        binary: &Path,
        keys_dir: &Path,
        wallet_dir: &Path,
        profile_json: &str,
        history: Option<SigningHistory<'_>>,
        passwords: Option<WalletPasswords<'_>>,
    ) -> Result<String> {
        verify_binary("poprysm", binary)?;
        let mut import =
            Import::prepare(keys_dir, wallet_dir, &Requirements::profile(profile_json)?)?;
        if let Some(history) = history {
            import.migration = Some(crate::migration::Migration::prepare(
                binary,
                history.validator_dir,
                history.file,
                history.genesis_root,
                &import.keys,
                import.working_dir(),
            )?);
        }
        let mut cmd = key_command(binary, import.working_dir());
        cmd.args(["validator", "--datadir"]);
        cmd.arg(import.working_dir().join("validator"));
        cmd.args(["accounts", "import", "--keys-dir"]);
        cmd.arg(import.input());
        cmd.arg("--wallet-dir");
        cmd.arg(import.wallet());
        if let Some(passwords) = passwords {
            ensure!(
                passwords.wallet_file.is_absolute() && passwords.wallet_file.is_file(),
                "검증자 설정에서 지갑 암호 파일을 확인하세요."
            );
            let account_file = import.working_dir().join("account-password.txt");
            crate::wallet::write_secret(&account_file, passwords.account)?;
            cmd.args(["--accept-terms-of-use", "--wallet-password-file"]);
            cmd.arg(passwords.wallet_file);
            cmd.arg("--account-password-file");
            cmd.arg(account_file);
        }
        self.start(cmd, Operation::Import(import))
    }

    fn start(&self, cmd: CommandBuilder, operation: Operation) -> Result<String> {
        let mut slot = self.state()?;
        ensure!(slot.is_none(), "Close the previous key session first");
        let pair = native_pty_system().openpty(PtySize {
            rows: 30,
            cols: 512,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let stream = Arc::new(Mutex::new(Stream::default()));
        let sink = stream.clone();
        let importing = matches!(&operation, Operation::Import(_));
        let id = Uuid::new_v4().to_string();
        let session = Session {
            id: id.clone(),
            child,
            master: Some(pair.master),
            writer: Some(writer),
            stream,
            operation: Some(operation),
            result: None,
        };
        thread::Builder::new()
            .name("key-tool-output".to_owned())
            .spawn(move || {
                let mut buffer = Zeroizing::new([0u8; 4096]);
                loop {
                    match reader.read(&mut buffer[..]) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut out) = sink.lock() {
                                out.append(&buffer[..n], importing);
                            }
                            buffer[..n].zeroize();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                if let Ok(mut out) = sink.lock() {
                    out.closed = true;
                }
            })?;
        *slot = Some(session);
        Ok(id)
    }

    pub fn write(&self, id: &str, input: String) -> Result<()> {
        let input = Zeroizing::new(input);
        ensure!(input.len() <= 4096, "Input is too long for the key prompt");
        let mut slot = self.state()?;
        let session = selected(&mut slot, id)?;
        let writer = session.writer.as_mut().context("Key session has exited")?;
        writer.write_all(input.as_bytes())?;
        writer.flush()?;
        Ok(())
    }

    pub fn read(&self, id: &str) -> Result<KeyOutput> {
        let mut slot = self.state()?;
        let session = selected(&mut slot, id)?;
        let exit = session.child.try_wait()?;
        if exit.is_some() {
            session.writer.take();
            session.master.take();
        }
        let mut stream = session
            .stream
            .lock()
            .map_err(|_| anyhow!("Key output is unavailable"))?;
        let mut output = KeyOutput::default();
        std::mem::swap(&mut output.bytes, &mut stream.pending);
        if stream.overflow {
            bail!("Key display buffer filled. Cancel this session and try again.");
        }
        let finished = stream.closed && exit.is_some();
        let import_error = stream.import_error;
        drop(stream);
        if finished && session.result.is_none() {
            let mut result = KeyOutput::default();
            let code = exit.unwrap().exit_code();
            result.exit_code = Some(code);
            let op = session.operation.take().context("Missing key operation")?;
            if import_error {
                result.error = Some(
                    "Poprysm rejected one or more keystores. The wallet was not updated."
                        .to_owned(),
                );
            } else if code == 0 {
                if let Err(err) = op.finish(&mut result) {
                    result.error = Some(err.to_string());
                }
            }
            if result.error.is_some() {
                result.exit_code = Some(1);
            }
            session.result = Some(result);
        }
        if let Some(result) = &session.result {
            output.exit_code = result.exit_code;
            output.error.clone_from(&result.error);
            output.pubkeys.clone_from(&result.pubkeys);
            output.deposit_file.clone_from(&result.deposit_file);
        }
        Ok(output)
    }

    pub fn close(&self, id: &str) -> Result<()> {
        let mut slot = self.state()?;
        selected(&mut slot, id)?;
        slot.take();
        Ok(())
    }

    pub fn close_all(&self) {
        if let Ok(mut slot) = self.0.lock() {
            slot.take();
        }
    }
}

fn selected<'a>(slot: &'a mut Option<Session>, id: &str) -> Result<&'a mut Session> {
    slot.as_mut()
        .filter(|s| s.id == id)
        .context("Unknown or closed key session")
}

fn key_command(binary: &Path, dir: &Path) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(binary);
    cmd.cwd(dir);
    cmd.env_clear();
    for key in [
        "HOME",
        "USER",
        "LANG",
        "LC_ALL",
        "TMPDIR",
        "TEMP",
        "TMP",
        "SystemRoot",
        "WINDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PATHEXT",
        "SystemDrive",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    // EthStaker invokes clear/reset and, on some platforms, clipboard helpers.
    // Resolve those against OS utilities rather than shell or project shims.
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    #[cfg(windows)]
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        cmd.env("PATH", Path::new(&system_root).join("System32"));
    }
    cmd.env("TERM", "xterm-256color");
    #[cfg(unix)]
    cmd.umask(Some(0o077));
    cmd
}
