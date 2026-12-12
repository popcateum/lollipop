use crate::Role;
use anyhow::Result;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

const FILE_BYTES: u64 = 2 * 1024 * 1024;
const TAIL_BYTES: u64 = 96 * 1024;
fn paths(root: &Path, role: Role) -> (PathBuf, PathBuf) {
    let dir = root.join("logs");
    (
        dir.join(format!("{}.log", role.name())),
        dir.join(format!("{}.log.1", role.name())),
    )
}
pub struct Writer {
    role: Role,
    fatal: Option<String>,
    beacon_stderr: String,
    path: PathBuf,
    previous: PathBuf,
    file: Option<File>,
    size: u64,
    pub error: Option<String>,
}
impl Writer {
    pub fn open(root: &Path, role: Role) -> Result<Arc<Mutex<Self>>> {
        let (path, previous) = paths(root, role);
        crate::ipc::private_dir(path.parent().unwrap())?;
        let file = OpenOptions::new().append(true).create(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Arc::new(Mutex::new(Self {
            role,
            fatal: None,
            beacon_stderr: String::new(),
            path,
            previous,
            file: Some(file),
            size,
            error: None,
        })))
    }
    fn line(&mut self, source: &str, bytes: &[u8]) -> Result<()> {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\r', '\n']);
        if matches!(self.role, Role::Execution | Role::Beacon) {
            // gpop's Fatalf writes plain text to stdout/stderr even in JSON log mode.
            if let Some(reason) = text
                .strip_prefix("Fatal: ")
                .or_else(|| text.strip_prefix("panic: "))
                .or_else(|| text.strip_prefix("Incorrect Usage: "))
            {
                self.fatal = Some(
                    reason
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(512)
                        .collect(),
                );
            } else if self.role == Role::Beacon && source == "stderr" && !text.trim().is_empty() {
                // Poprysm also prints plain CLI/startup errors directly to stderr.
                self.beacon_stderr.clear();
                self.beacon_stderr
                    .extend(text.trim().chars().filter(|c| !c.is_control()).take(512));
            }
        }
        if self.file.is_none() {
            let current = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?;
            self.size = current.metadata()?.len();
            self.file = Some(current);
        }
        if self.size >= FILE_BYTES {
            self.file.take();
            if self.previous.exists() {
                fs::remove_file(&self.previous)?;
            }
            fs::rename(&self.path, &self.previous)?;
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
            self.size = 0;
        }
        let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let line = format!("{time} [{source}] {text}\n");
        if let Some(file) = self.file.as_mut() {
            file.write_all(line.as_bytes())?;
            self.size += line.len() as u64;
        }
        Ok(())
    }
}

pub(crate) struct ProcessLog {
    writer: Arc<Mutex<Writer>>,
    readers: tokio::task::JoinHandle<()>,
}

impl ProcessLog {
    pub(crate) fn capture(
        writer: Arc<Mutex<Writer>>,
        stdout: tokio::process::ChildStdout,
        stderr: tokio::process::ChildStderr,
    ) -> Self {
        let output = writer.clone();
        let readers = tokio::spawn(async move {
            tokio::join!(
                drain(stdout, "stdout", output.clone()),
                drain(stderr, "stderr", output)
            );
        });
        Self { writer, readers }
    }

    pub(crate) fn write_error(&self) -> Option<String> {
        self.writer.lock().ok()?.error.clone()
    }

    pub(crate) async fn finish(mut self) -> Option<String> {
        // try_wait can observe the exit before the final pipe bytes have been logged.
        // A descendant holding a pipe open must not block the supervisor indefinitely.
        if tokio::time::timeout(std::time::Duration::from_secs(1), &mut self.readers)
            .await
            .is_err()
        {
            self.readers.abort();
        }
        let mut writer = self.writer.lock().ok()?;
        writer.fatal.take().or_else(|| {
            (!writer.beacon_stderr.is_empty()).then(|| std::mem::take(&mut writer.beacon_stderr))
        })
    }
}

async fn drain(reader: impl AsyncRead + Unpin, source: &str, writer: Arc<Mutex<Writer>>) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match (&mut reader)
            .take(8 * 1024)
            .read_until(b'\n', &mut buf)
            .await
        {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(mut writer) = writer.lock() {
                    writer.error = writer
                        .line(source, &buf)
                        .err()
                        .map(|error| format!("로그 기록 오류: {error:#}"));
                }
            }
        }
    }
}
pub fn tail(root: &Path, role: Role, limit: usize) -> Result<Vec<String>> {
    let limit = limit.min(500);
    if limit == 0 {
        return Ok(Vec::new());
    }
    let (current, previous) = paths(root, role);
    let mut result = Vec::new();
    for path in [previous, current] {
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let cut = file.metadata()?.len().saturating_sub(TAIL_BYTES);
        file.seek(SeekFrom::Start(cut))?;
        let mut bytes = Vec::new();
        file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
        result.extend(
            String::from_utf8_lossy(&bytes)
                .lines()
                .skip(usize::from(cut > 0))
                .map(str::to_owned),
        );
    }
    if result.len() > limit {
        result.drain(..result.len() - limit);
    }
    Ok(result)
}
