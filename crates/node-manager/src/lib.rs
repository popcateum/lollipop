//! Local process control for one Popcateum network profile.
mod autostart;
mod beacon_peers;
pub use autostart::{get_autostart, set_autostart};
mod console;
mod ipc;
mod launch;
mod logs;
pub mod network;
pub mod options;
mod probe;
pub mod profile_path;
pub mod query;
mod storage;
pub use storage::StorageUsage;
mod supervisor;
pub mod sync_reset;
mod validator_gate;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::time::{sleep, timeout};

pub use supervisor::{lock_idle_profile, recover, serve};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Hash, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Execution,
    Beacon,
    Validator,
}

impl Role {
    pub const ALL: [Self; 3] = [Self::Execution, Self::Beacon, Self::Validator];
    pub fn name(self) -> &'static str {
        match self {
            Self::Execution => "execution",
            Self::Beacon => "beacon",
            Self::Validator => "validator",
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct StartOptions {
    pub fee_recipient: Option<String>,
    pub wallet_password_file: Option<PathBuf>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub graffiti: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub doppelganger: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeState {
    pub role: Role,
    pub running: bool,
    #[serde(default)]
    pub waiting_for_sync: bool,
    #[serde(default)]
    pub ownership_uncertain: bool,
    pub pid: Option<u32>,
    pub last_error: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub nodes: Vec<NodeState>,
    #[serde(default)]
    pub storage_usage: Option<StorageUsage>,
    pub chain_id: Option<u64>,
    pub block_height: Option<u64>,
    pub execution_peers: Option<u64>,
    pub execution_syncing: Option<bool>,
    pub execution_sync_current_block: Option<u64>,
    pub execution_sync_highest_block: Option<u64>,
    pub head_slot: Option<u64>,
    pub beacon_peers: Option<u64>,
    pub beacon_syncing: Option<bool>,
    pub beacon_ready_for_signing: Option<bool>,
    pub finalized_epoch: Option<u64>,
    pub sync_distance: Option<u64>,
    pub latest_block_time: Option<u64>,
    pub last_attested_slot: Option<u64>,
    pub rpc_error: Option<String>,
    #[serde(default)]
    pub starting_apis: Vec<Role>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
enum Request {
    Status,
    Start {
        role: Role,
        options: StartOptions,
        release: String,
    },
    Stop {
        role: Role,
    },
    Logs {
        role: Role,
        limit: usize,
    },
    ResetSync {
        scope: sync_reset::SyncScope,
    },
    Configure {
        update: options::OptionsUpdate,
    },
    Query {
        query: query::NodeQuery,
    },
    Shutdown,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Status(Status),
    Logs(Vec<String>),
    Json(serde_json::Value),
    Ok,
    Error(String),
}

/// Shared by all desktop requests, including log streams. Pausing drains in-flight
/// requests before shutdown and prevents a late read from spawning a new manager.
#[derive(Clone, Default)]
pub struct RequestGate(Arc<RwLock<bool>>);
impl RequestGate {
    pub async fn pause(&self) {
        *self.0.write().await = true;
    }
    pub async fn resume(&self) {
        *self.0.write().await = false;
    }
}

#[derive(Clone)]
pub struct ManagerClient {
    data_root: PathBuf,
    manager_exe: PathBuf,
    binaries_dir: PathBuf,
    gate: RequestGate,
}

impl ManagerClient {
    pub fn new(data_root: PathBuf, manager_exe: PathBuf, binaries_dir: PathBuf) -> Self {
        Self {
            data_root,
            manager_exe,
            binaries_dir,
            gate: RequestGate::default(),
        }
    }

    pub fn with_request_gate(mut self, gate: RequestGate) -> Self {
        self.gate = gate;
        self
    }

    /// Does not launch a stopped manager. The returned lock keeps the profile idle
    /// until the caller exits or explicitly drops the lock.
    pub async fn shutdown_and_wait(&self) -> Result<std::fs::File> {
        if let Some(lock) = lock_idle_profile(&self.data_root)? {
            return Ok(lock);
        }
        self.shutdown().await?;
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(lock) = lock_idle_profile(&self.data_root)? {
                    return Ok(lock);
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("노드 관리자 종료 확인 시간 초과")?
    }

    async fn request(&self, request: Request) -> Result<Reply> {
        let _request = self.gate.0.read().await;
        anyhow::ensure!(
            !*_request || matches!(request, Request::Shutdown),
            "앱을 종료하고 있습니다."
        );
        let runtime = ipc::runtime(&self.data_root)?;
        let mut stream = match ipc::connect(&runtime).await {
            Ok(stream) => stream,
            Err(error) if matches!(request, Request::Shutdown) => {
                return Err(error).context("노드 관리자에 연결할 수 없습니다");
            }
            Err(_) => {
                let mut command = tokio::process::Command::new(&self.manager_exe);
                command
                    .arg("serve")
                    .arg("--data-dir")
                    .arg(&self.data_root)
                    .arg("--bin-dir")
                    .arg(&self.binaries_dir);
                command
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                ipc::detach(&mut command);
                let mut child = command.spawn().context("노드 관리자 실행 실패")?;
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
                timeout(Duration::from_secs(5), async {
                    loop {
                        if let Ok(stream) = ipc::connect(&runtime).await {
                            break stream;
                        }
                        sleep(Duration::from_millis(75)).await;
                    }
                })
                .await
                .context("노드 관리자 연결 시간 초과")?
            }
        };
        // Never replay a sent mutation. A lost reply may follow a successful start.
        let reset = matches!(request, Request::ResetSync { .. });
        let exchange = async {
            ipc::write(&mut stream, &request).await?;
            match ipc::read(&mut stream).await? {
                Reply::Error(error) => bail!("{error}"),
                reply => Ok(reply),
            }
        };
        if reset {
            exchange.await
        } else {
            timeout(Duration::from_secs(100), exchange)
                .await
                .context("노드 관리자 응답 시간 초과")?
        }
    }

    pub async fn status(&self) -> Result<Status> {
        match self.request(Request::Status).await? {
            Reply::Status(status) => Ok(status),
            _ => bail!("잘못된 상태 응답"),
        }
    }
    pub async fn start(&self, role: Role, options: StartOptions) -> Result<()> {
        match self
            .request(Request::Start {
                role,
                options,
                release: release_id().to_owned(),
            })
            .await?
        {
            Reply::Ok => Ok(()),
            _ => bail!("잘못된 시작 응답"),
        }
    }
    pub async fn start_group(
        &self,
        engine_port: u16,
        validator: Option<StartOptions>,
    ) -> Result<()> {
        self.start(Role::Execution, StartOptions::default()).await?;
        timeout(Duration::from_secs(40), async {
            loop {
                let snapshot = self.status().await?;
                let execution = snapshot
                    .nodes
                    .iter()
                    .find(|node| node.role == Role::Execution)
                    .context("실행 노드 상태를 확인할 수 없습니다.")?;
                anyhow::ensure!(
                    execution.running,
                    "{}",
                    execution
                        .last_error
                        .as_deref()
                        .unwrap_or("실행 노드가 종료되었습니다.")
                );
                if snapshot
                    .nodes
                    .iter()
                    .any(|node| node.role == Role::Beacon && node.running)
                    || (snapshot.block_height.is_some()
                        && tokio::net::TcpStream::connect(("127.0.0.1", engine_port))
                            .await
                            .is_ok())
                {
                    return Ok::<(), anyhow::Error>(());
                }
                sleep(Duration::from_millis(600)).await;
            }
        })
        .await
        .context("실행 노드 준비 시간이 길어지고 있습니다. 로그를 확인한 뒤 다시 시작하세요.")??;
        self.start(Role::Beacon, StartOptions::default()).await?;
        if let Some(options) = validator {
            self.start(Role::Validator, options)
                .await
                .context("검증자를 시작할 수 없습니다")?;
        }
        Ok(())
    }

    pub async fn reset_sync(&self, scope: sync_reset::SyncScope) -> Result<()> {
        match self
            .request(Request::ResetSync { scope })
            .await
            .context("동기화 데이터 초기화 실패")?
        {
            Reply::Ok => Ok(()),
            _ => bail!("잘못된 초기화 응답"),
        }
    }

    pub async fn configure(&self, update: options::OptionsUpdate) -> Result<()> {
        match self
            .request(Request::Configure { update })
            .await
            .context("옵션 저장 실패. 이전 버전의 관리자가 실행 중이면 완전 종료 후 다시 여세요.")?
        {
            Reply::Ok => Ok(()),
            _ => bail!("잘못된 옵션 저장 응답"),
        }
    }
    pub async fn query(&self, query: query::NodeQuery) -> Result<serde_json::Value> {
        match self
            .request(Request::Query { query })
            .await
            .context("노드 API 조회 실패")?
        {
            Reply::Json(value) => Ok(value),
            _ => bail!("잘못된 API 조회 응답"),
        }
    }
    pub async fn stop(&self, role: Role) -> Result<()> {
        match self.request(Request::Stop { role }).await? {
            Reply::Ok => Ok(()),
            _ => bail!("잘못된 정지 응답"),
        }
    }
    pub async fn logs(&self, role: Role, limit: usize) -> Result<Vec<String>> {
        match self.request(Request::Logs { role, limit }).await? {
            Reply::Logs(lines) => Ok(lines),
            _ => bail!("잘못된 로그 응답"),
        }
    }
    pub async fn shutdown(&self) -> Result<()> {
        match self.request(Request::Shutdown).await? {
            Reply::Ok => Ok(()),
            _ => bail!("잘못된 종료 응답"),
        }
    }
}

pub fn executable(directory: &Path, name: &str) -> PathBuf {
    directory.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn release_id() -> &'static str {
    use sha2::{Digest, Sha256};
    use std::sync::OnceLock;
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        hex::encode(Sha256::digest(include_bytes!(
            "../../../resources/releases.json"
        )))
    })
}

/// The genesis validators root observed alongside a verified mainnet checkpoint
/// and fully synced clients. Used to bind imported slashing history.
pub async fn verified_genesis_root(root: &Path) -> Result<String> {
    probe::verify_signing_network(&probe::client()?, &network::NetworkProfile::load(root)?).await
}

#[cfg(test)]
mod group_tests {
    use super::*;

    #[tokio::test]
    async fn group_starts_in_order_and_passes_saved_options_only_to_the_validator() -> Result<()> {
        let engine = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        for include_validator in [false, true] {
            let root = tempfile::tempdir()?;
            let path = ipc::runtime(root.path())?;
            let mut listener = ipc::Listener::bind(&path)?;
            let manager = ManagerClient::new(root.path().into(), PathBuf::new(), PathBuf::new());
            let validator = include_validator.then(|| StartOptions {
                graffiti: "group-test".into(),
                doppelganger: true,
                wallet_password_file: Some(root.path().join("unlock")),
                fee_recipient: Some(format!("0x{}", "12".repeat(20))),
            });
            let target = validator.clone();
            let server = async move {
                let mut starts = Vec::new();
                loop {
                    let mut stream = listener.accept().await?;
                    let reply = match ipc::read(&mut stream).await? {
                        Request::Start { role, options, .. } => {
                            assert!(
                                options
                                    == if role == Role::Validator {
                                        target.clone().unwrap()
                                    } else {
                                        StartOptions::default()
                                    }
                            );
                            starts.push(role);
                            Reply::Ok
                        }
                        Request::Status => Reply::Status(Status {
                            nodes: vec![NodeState {
                                role: Role::Execution,
                                running: true,
                                waiting_for_sync: false,
                                ownership_uncertain: false,
                                pid: Some(1),
                                last_error: None,
                            }],
                            block_height: Some(0),
                            execution_syncing: Some(true),
                            ..Status::default()
                        }),
                        _ => bail!("unexpected group request"),
                    };
                    ipc::write(&mut stream, &reply).await?;
                    if starts.last()
                        == Some(&if include_validator {
                            Role::Validator
                        } else {
                            Role::Beacon
                        })
                    {
                        break;
                    }
                }
                assert_eq!(
                    starts,
                    if include_validator {
                        Role::ALL.to_vec()
                    } else {
                        vec![Role::Execution, Role::Beacon]
                    }
                );
                Ok(())
            };
            let port = engine.local_addr()?.port();
            timeout(Duration::from_secs(5), async {
                tokio::try_join!(server, manager.start_group(port, validator))
            })
            .await??;
            #[cfg(unix)]
            std::fs::remove_dir_all(path.parent().unwrap())?;
        }
        Ok(())
    }
}
