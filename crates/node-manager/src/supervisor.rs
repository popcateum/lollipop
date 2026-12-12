use crate::validator_gate::{StartupConfig, ValidatorGate};
use crate::{executable, ipc, logs, probe, NodeState, Reply, Request, Role, StartOptions, Status};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::process::{Child, Command};
use tokio::sync::{watch, Mutex};

struct Manager {
    root: PathBuf,
    bins: PathBuf,
    network: crate::network::NetworkProfile,
    definition: Option<[u8; 32]>,
    http: reqwest::Client,
    children: HashMap<Role, Child>,
    errors: HashMap<Role, String>,
    retries: HashMap<Role, (u8, Instant)>,
    stop_requested: HashSet<Role>,
    awaiting_api: HashMap<Role, Instant>,
    log_writers: HashMap<Role, logs::ProcessLog>,
    attempts: HashMap<Role, u8>,
    pending_boot: HashMap<Role, StartOptions>,
    next_boot: Instant,
    wallet_lock: Option<fs::File>,
    storage: crate::storage::StorageCache,
    validator_gate: Option<ValidatorGate>,
    stopping: bool,
    resetting: bool,
}

#[cfg(windows)]
use crate::ipc::private_file;
#[cfg(unix)]
fn private_file(path: &Path) -> Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
fn jwt(root: &Path) -> Result<(PathBuf, Vec<u8>)> {
    let path = root.join("jwt.hex");
    if !path.exists() {
        let mut bytes = [0u8; 48];
        getrandom::getrandom(&mut bytes).map_err(|e| anyhow::anyhow!("JWT 난수 생성 실패: {e}"))?;
        let temporary = root.join(format!(".jwt-{}.tmp", hex::encode(&bytes[32..])));
        let mut file = private_file(&temporary)?;
        let temporary = tempfile::TempPath::try_from_path(temporary)?;
        file.write_all(hex::encode(&bytes[..32]).as_bytes())?;
        file.sync_all()?;
        drop(file);
        temporary.persist_noclobber(&path)?;
    }
    let text = fs::read_to_string(&path)?;
    let key = hex::decode(text.trim().trim_start_matches("0x")).context("JWT 파일 형식 오류")?;
    ensure!(key.len() == 32, "JWT는 32바이트여야 합니다");
    Ok((path, key))
}
fn available(ip: IpAddr, ports: &[u16]) -> Result<()> {
    for &port in ports {
        std::net::TcpListener::bind((ip, port))
            .with_context(|| format!("로컬 포트 {port} 사용 중"))?;
    }
    Ok(())
}

fn definition_digest(root: &Path) -> Result<Option<[u8; 32]>> {
    use sha2::{Digest, Sha256};
    let path = root.join("network").join("network.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    Ok(Some(Sha256::digest(fs::read(path)?).into()))
}

impl Manager {
    fn new(data_root: PathBuf, binaries_dir: PathBuf) -> Result<Self> {
        let data_root = data_root.canonicalize()?;
        Ok(Self {
            root: data_root.clone(),
            bins: binaries_dir,
            definition: definition_digest(&data_root)?,
            network: crate::network::NetworkProfile::load(&data_root)?,
            http: probe::client()?,
            children: HashMap::new(),
            errors: HashMap::new(),
            retries: HashMap::new(),
            stop_requested: HashSet::new(),
            awaiting_api: HashMap::new(),
            log_writers: HashMap::new(),
            attempts: HashMap::new(),
            pending_boot: crate::autostart::pending(&data_root)?,
            next_boot: Instant::now(),
            stopping: false,
            resetting: false,
            wallet_lock: None,
            storage: Default::default(),
            validator_gate: None,
        })
    }

    fn marker(&self, role: Role) -> PathBuf {
        self.root.join(format!(".{}.owner", role.name()))
    }
    async fn finish_log(&mut self, role: Role) -> Option<String> {
        self.log_writers.remove(&role)?.finish().await
    }

    async fn refresh(&mut self) -> Result<()> {
        for role in Role::ALL {
            let Some(child) = self.children.get_mut(&role) else {
                let marker = self.marker(role);
                if let Ok(data) = fs::read_to_string(&marker) {
                    if let Some(pid) = data.lines().nth(1).and_then(|s| s.parse::<u32>().ok()) {
                        if process_gone(pid)? {
                            fs::remove_file(marker)?;
                            self.errors.insert(
                                role,
                                format!("이전 {} 프로세스가 종료되었습니다", role.name()),
                            );
                        }
                    }
                }
                continue;
            };
            let Some(exit) = child.try_wait()? else {
                continue;
            };
            self.children.remove(&role);
            self.awaiting_api.remove(&role);
            let fatal = self.finish_log(role).await;
            if role == Role::Validator {
                self.wallet_lock.take();
                self.validator_gate.take();
            }
            fs::remove_file(self.marker(role))?;
            if self.stop_requested.remove(&role) {
                self.errors.remove(&role);
                continue;
            }
            let history_conflict = role == Role::Execution
                && fatal
                    .as_deref()
                    .is_some_and(|reason| reason.ends_with("history pruning required"));
            let error = match fatal {
                Some(reason) if history_conflict => format!(
                    "gpop 종료 ({exit}): {reason}. 현재 DB의 이력과 --history.chain 설정이 맞지 않습니다. 기존 데이터를 이어서 동기화하려면 실행 설정의 ‘체인 이력 보관 기준’을 all로 저장한 뒤 다시 시작하세요."
                ),
                Some(reason) if role == Role::Execution => format!("gpop 종료 ({exit}): {reason}"),
                Some(reason) if role == Role::Beacon && !exit.success() => format!("비콘 노드 종료 ({exit}). 마지막 로그: {reason}"),
                None if role == Role::Execution => format!("gpop 프로세스 종료 ({exit}). 실행 노드의 운영 로그를 확인하세요."),
                _ => format!("{} 프로세스 종료 ({exit})", role.name()),
            };
            self.errors.insert(role, error);
            if role != Role::Validator && !exit.success() && !history_conflict {
                let attempt = self.attempts.entry(role).or_default();
                if *attempt < 3 {
                    *attempt += 1;
                    self.retries.insert(
                        role,
                        (
                            *attempt,
                            Instant::now() + Duration::from_secs(2u64.pow(*attempt as u32)),
                        ),
                    );
                }
            }
        }
        Ok(())
    }
    fn snapshot(&self) -> Status {
        let mut nodes = Vec::with_capacity(Role::ALL.len());
        for role in Role::ALL {
            let child = self.children.get(&role);
            let ownership_uncertain = child.is_none() && self.marker(role).exists();
            let last_error = if ownership_uncertain {
                Some(format!("이전 {} 프로세스 소유권이 불명확합니다. 기존 프로세스 종료 후 관리자 recover 명령을 사용하세요.", role.name()))
            } else {
                self.errors.get(&role).cloned().or_else(|| {
                    self.log_writers
                        .get(&role)
                        .and_then(logs::ProcessLog::write_error)
                })
            };
            nodes.push(NodeState {
                role,
                running: child.is_some(),
                waiting_for_sync: role == Role::Validator && self.validator_gate.is_some(),
                pid: child.and_then(Child::id),
                last_error,
                ownership_uncertain,
            });
        }
        Status {
            nodes,
            ..Default::default()
        }
    }
    async fn start(&mut self, role: Role, options: StartOptions) -> Result<()> {
        ensure!(!self.stopping, "노드 관리자가 종료 중입니다");
        self.refresh().await?;
        if self.children.contains_key(&role) {
            ensure!(
                !self.stop_requested.contains(&role),
                "{} 프로세스가 종료 중입니다",
                role.name()
            );
            return Ok(());
        }
        ensure!(
            !self.resetting && !crate::sync_reset::pending(&self.root)?,
            "동기화 데이터 초기화를 마친 뒤 시작하세요."
        );
        let marker = self.marker(role);
        ensure!(
            !marker.exists(),
            "이전 {} 프로세스의 소유권을 확인해야 합니다",
            role.name()
        );
        let binary = executable(
            &self.bins,
            if role == Role::Execution {
                "gpop"
            } else {
                "poprysm"
            },
        );
        ensure!(
            binary.is_file(),
            "번들에 {} 실행 파일이 없습니다",
            binary.display()
        );
        let dir = self.root.join(role.name());
        ipc::private_dir(&dir)?;
        ensure!(
            fs::symlink_metadata(&dir)?.file_type().is_dir(),
            "역할 데이터 경로는 프로필 내 실제 디렉터리여야 합니다"
        );
        let mut wallet_lock = None;
        let mut startup_config = None;
        let mut cmd = Command::new(&binary);
        let network = &self.network;
        ensure!(
            crate::network::NetworkProfile::load(&self.root)? == *network
                && definition_digest(&self.root)? == self.definition,
            "네트워크 프로필이 변경되었습니다. 기존 노드를 중지하고 관리자를 다시 시작하세요"
        );
        let el = &network.clients.execution;
        let bn = &network.clients.beacon;
        let localhost = Ipv4Addr::LOCALHOST.into();
        match role {
            Role::Execution => {
                available(el.http_ip, &[el.rpc_port])?;
                available(localhost, &[el.engine_port])?;
                let (jwt_path, _) = jwt(&self.root)?;
                crate::launch::execution(&mut cmd, network, &dir, &jwt_path);
            }
            Role::Beacon => {
                ensure!(
                    self.children.contains_key(&Role::Execution),
                    "먼저 실행 노드를 시작하세요"
                );
                let (jwt_path, secret) = jwt(&self.root)?;
                probe::check_engine(&self.http,el.engine_port,&secret).await.context("JWT 인증 Engine API에 연결할 수 없습니다. 실행 노드 준비 상태를 확인하세요")?;
                available(bn.http_ip, &[bn.rest_port])?;
                available(localhost, &[bn.grpc_port, bn.metrics_port])?;
                crate::launch::beacon(&mut cmd, network, &dir, &jwt_path);
            }
            Role::Validator => {
                ensure!(
                    self.children.contains_key(&Role::Beacon)
                        && self.children.contains_key(&Role::Execution),
                    "먼저 실행·비콘 노드를 시작하세요"
                );
                let fee = options
                    .fee_recipient
                    .as_deref()
                    .context("수수료 수령 주소가 필요합니다")?;
                ensure!(
                    crate::autostart::valid_recipient(fee),
                    "올바른 실행 주소를 입력하세요"
                );
                let password = options
                    .wallet_password_file
                    .as_deref()
                    .context("지갑 잠금 해제 파일을 선택하세요")?;
                ensure!(
                    password.is_absolute() && password.is_file(),
                    "지갑 잠금 해제 파일을 확인하세요"
                );
                let wallet = self.root.join("wallet");
                let lock = OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(self.root.join(".wallet.lollipop-import.lock"))?;
                FileExt::try_lock_exclusive(&lock).context("검증자 지갑 작업이 진행 중입니다")?;
                ensure!(
                    wallet.join(lollipop_key_tools::ACCOUNTS_FILE).is_file(),
                    "검증자 지갑에 키를 먼저 가져오세요"
                );
                wallet_lock = Some(lock);
                available(localhost, &[network.validator_metrics])?;
                ensure!(
                    options.graffiti.len() <= 32 && !options.graffiti.chars().any(char::is_control),
                    "블록 메시지는 32바이트까지 입력하세요"
                );
                crate::launch::validator(&mut cmd, network, &dir, &wallet, password, fee, &options);
                if probe::signing_readiness(&self.http, network)
                    .await?
                    .is_none()
                {
                    let config = StartupConfig::bind().await?;
                    cmd.arg("--config-file")
                        .arg(config.url()?)
                        .kill_on_drop(true);
                    startup_config = Some(config);
                }
            }
        }
        let name = if role == Role::Execution {
            "gpop"
        } else {
            "poprysm"
        };
        let verified = binary.clone();
        tokio::task::spawn_blocking(move || lollipop_key_tools::verify_binary(name, &verified))
            .await??;
        if role == Role::Execution {
            if let Some(genesis) = &network.el_genesis {
                crate::launch::init_rehearsal(&binary, &dir, genesis).await?;
            }
        }
        self.spawn_owned(role, cmd, wallet_lock)?;
        if let Some(config) = startup_config {
            match config.handshake().await {
                Ok(gate) => {
                    self.validator_gate = Some(gate);
                    self.awaiting_api.remove(&role);
                }
                Err(error) => {
                    self.stop(role).await?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    fn spawn_owned(
        &mut self,
        role: Role,
        mut cmd: Command,
        wallet_lock: Option<fs::File>,
    ) -> Result<()> {
        let marker = self.marker(role);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_child(&mut cmd);
        let log = logs::Writer::open(&self.root, role)?;
        // Reserve ownership BEFORE spawning. A manager crash in this small window
        // must fail closed even if the child's PID has not yet been recorded.
        let mut owner = private_file(&marker)?;
        if let Err(error) = owner.write_all(b"pending\n").and_then(|_| owner.sync_all()) {
            drop(owner);
            fs::remove_file(&marker)?;
            return Err(error).context("프로세스 소유권을 저장할 수 없습니다");
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                drop(owner);
                fs::remove_file(marker)?;
                return Err(e).context("클라이언트 실행 실패");
            }
        };
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        self.log_writers
            .insert(role, logs::ProcessLog::capture(log, stdout, stderr));
        let pid = child.id().context("프로세스 ID를 얻지 못했습니다")?;
        self.children.insert(role, child);
        self.awaiting_api.insert(role, Instant::now());
        if role == Role::Validator {
            self.wallet_lock = wallet_lock;
        }
        writeln!(owner, "{pid}")?;
        owner.sync_all()?;
        self.errors.remove(&role);
        Ok(())
    }
    async fn stop(&mut self, role: Role) -> Result<()> {
        self.refresh().await?;
        self.pending_boot.remove(&role);
        self.retries.remove(&role);
        self.attempts.remove(&role);
        if !self.children.contains_key(&role) {
            ensure!(
                !self.marker(role).exists(),
                "기존 프로세스 소유권이 불명확하여 중지할 수 없습니다"
            );
            return Ok(());
        }
        let dependencies: &[Role] = match role {
            Role::Execution => &[Role::Validator, Role::Beacon],
            Role::Beacon => &[Role::Validator],
            Role::Validator => &[],
        };
        for dep in dependencies {
            ensure!(
                !self.children.contains_key(dep) && !self.marker(*dep).exists(),
                "먼저 {}을(를) 중지하세요",
                dep.name()
            );
        }
        let child = self.children.get_mut(&role).unwrap();
        if !self.stop_requested.contains(&role) {
            if let Err(error) = signal_child(child.id().context("프로세스 식별 오류")?) {
                // A waiting child will also exit when its config response is interrupted.
                if role != Role::Validator || self.validator_gate.take().is_none() {
                    return Err(error);
                }
            }
            self.stop_requested.insert(role);
        }
        tokio::time::timeout(Duration::from_secs(25), child.wait())
            .await
            .context("정상 종료 대기 중입니다. 클라이언트 로그를 확인하세요")??;
        self.children.remove(&role);
        self.awaiting_api.remove(&role);
        self.finish_log(role).await;
        self.stop_requested.remove(&role);
        if role == Role::Validator {
            self.wallet_lock.take();
            self.validator_gate.take();
        }
        fs::remove_file(self.marker(role))?;
        self.errors.remove(&role);
        Ok(())
    }
    async fn stop_all(&mut self) -> Result<()> {
        ensure!(!self.resetting, "동기화 데이터 초기화가 진행 중입니다.");
        self.retries.clear();
        self.pending_boot.clear();
        for role in [Role::Validator, Role::Beacon, Role::Execution] {
            if self.children.contains_key(&role) {
                self.stop(role).await?;
            }
        }
        Ok(())
    }
    async fn advance_validator(&mut self) {
        let Some(gate) = &mut self.validator_gate else {
            return;
        };
        if gate.next_check > Instant::now()
            || [Role::Execution, Role::Beacon, Role::Validator]
                .iter()
                .any(|role| !self.children.contains_key(role) || self.stop_requested.contains(role))
        {
            return;
        }
        gate.next_check = Instant::now() + Duration::from_secs(4);
        let result: Result<()> = async {
            if probe::signing_readiness(&self.http, &self.network)
                .await?
                .is_none()
            {
                return Ok(());
            }
            ensure!(
                crate::network::NetworkProfile::load(&self.root)? == self.network
                    && definition_digest(&self.root)? == self.definition,
                "대기 중 네트워크 프로필이 변경되었습니다"
            );
            if let Some(gate) = self.validator_gate.take() {
                gate.release().await?;
                self.awaiting_api.insert(Role::Validator, Instant::now());
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            let mut message = format!("검증자 시작 중단: {error:#}");
            if let Err(stop_error) = self.stop(Role::Validator).await {
                message.push_str(&format!(" · 중지 실패: {stop_error:#}"));
            }
            self.errors.insert(Role::Validator, message);
        }
    }

    async fn tick(&mut self) -> Result<()> {
        self.refresh().await?;
        if self.stopping || self.resetting {
            return Ok(());
        }
        self.advance_validator().await;
        if !self.pending_boot.is_empty() && self.next_boot <= Instant::now() {
            self.next_boot = Instant::now() + Duration::from_secs(15);
            let latest = match crate::autostart::pending(&self.root) {
                Ok(plan) => plan,
                Err(error) => {
                    for &role in self.pending_boot.keys() {
                        self.errors
                            .insert(role, format!("자동 시작 설정 오류: {error:#}"));
                    }
                    return Ok(());
                }
            };
            self.pending_boot
                .retain(|role, _| latest.contains_key(role));
            for role in Role::ALL {
                if !self.pending_boot.contains_key(&role) {
                    continue;
                }
                let Some(options) = latest.get(&role).cloned() else {
                    continue;
                };
                match self.start(role, options).await {
                    Ok(()) => {
                        self.pending_boot.remove(&role);
                    }
                    Err(error) => {
                        self.errors
                            .insert(role, format!("자동 시작 대기: {error:#}"));
                    }
                }
            }
        }
        for role in [Role::Execution, Role::Beacon] {
            let Some(&(attempt, when)) = self.retries.get(&role) else {
                continue;
            };
            if when > Instant::now() {
                continue;
            }
            self.retries.remove(&role);
            if let Err(error) = self.start(role, StartOptions::default()).await {
                self.errors
                    .insert(role, format!("재시작 {attempt}/3 실패: {error:#}"));
                if attempt < 3 {
                    *self.attempts.entry(role).or_default() = attempt + 1;
                    self.retries.insert(
                        role,
                        (
                            attempt + 1,
                            Instant::now() + Duration::from_secs(2u64.pow((attempt + 1) as u32)),
                        ),
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn configure_child(cmd: &mut Command) {
    cmd.process_group(0);
}
#[cfg(unix)]
fn signal_child(pid: u32) -> Result<()> {
    if unsafe { libc::kill(pid.try_into()?, libc::SIGINT) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(windows)]
fn configure_child(cmd: &mut Command) {
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
}
#[cfg(windows)]
fn signal_child(pid: u32) -> Result<()> {
    use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
    if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn profile_lock(root: &Path) -> Result<fs::File> {
    ipc::private_dir(root)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".manager.lock"))?;
    FileExt::try_lock_exclusive(&lock).context("이 프로필의 노드 관리자가 이미 실행 중입니다")?;
    Ok(lock)
}

/// Hold an unused profile while switching away from a damaged network definition.
pub fn lock_idle_profile(root: &Path) -> Result<Option<fs::File>> {
    ensure!(
        root.is_dir(),
        "기존 프로필 장치를 연결한 뒤 폴더를 변경하세요"
    );
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".manager.lock"))?;
    match FileExt::try_lock_exclusive(&lock) {
        Ok(()) => {
            for role in Role::ALL {
                ensure!(
                    !root.join(format!(".{}.owner", role.name())).try_exists()?,
                    "기존 프로필의 프로세스 소유권을 먼저 확인하세요"
                );
            }
            Ok(Some(lock))
        }
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

async fn reply(manager: &Mutex<Manager>, request: Request) -> Result<Reply> {
    match request {
        Request::Status => {
            let (mut status, client, network, awaiting) = {
                let mut guard = manager.lock().await;
                let mgr = &mut *guard;
                mgr.refresh().await?;
                let mut status = mgr.snapshot();
                if !mgr.resetting {
                    status.storage_usage = Some(mgr.storage.sample(&mgr.root));
                }
                (
                    status,
                    mgr.http.clone(),
                    mgr.network.clone(),
                    mgr.awaiting_api.clone(),
                )
            };
            let within_grace = |role| {
                // Poprysm can fetch a checkpoint and initialize its database
                // before it starts serving the syncing endpoint.
                let grace = if role == Role::Beacon { 120 } else { 30 };
                awaiting
                    .get(&role)
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(grace))
            };
            probe::fill(
                &client,
                &network,
                &mut status,
                within_grace(Role::Execution),
                within_grace(Role::Beacon),
                within_grace(Role::Validator),
            )
            .await;
            let mut mgr = manager.lock().await;
            for (role, started) in awaiting {
                if !status.starting_apis.contains(&role)
                    && mgr.awaiting_api.get(&role) == Some(&started)
                {
                    mgr.awaiting_api.remove(&role);
                }
            }
            Ok(Reply::Status(status))
        }
        Request::Logs { role, limit } => {
            let root = manager.lock().await.root.clone();
            Ok(Reply::Logs(logs::tail(&root, role, limit)?))
        }
        Request::Start {
            role,
            options,
            release,
        } => {
            ensure!(release==crate::release_id(), "구성품 릴리스가 변경되었습니다. 기존 노드를 중지하고 노드 관리자를 다시 시작하세요");
            let mut mgr = manager.lock().await;
            mgr.pending_boot.remove(&role);
            mgr.retries.remove(&role);
            mgr.attempts.remove(&role);
            if let Err(err) = mgr.start(role, options).await {
                mgr.errors.insert(role, format!("{err:#}"));
                return Err(err);
            }
            Ok(Reply::Ok)
        }
        Request::Stop { role } => {
            manager.lock().await.stop(role).await?;
            Ok(Reply::Ok)
        }
        Request::ResetSync { scope } => {
            let root = {
                let mut mgr = manager.lock().await;
                ensure!(
                    !mgr.stopping && !mgr.resetting,
                    "관리자가 다른 작업을 진행하고 있습니다."
                );
                mgr.refresh().await?;
                for role in Role::ALL
                    .into_iter()
                    .filter(|role| scope.needs_stopped(*role))
                {
                    ensure!(
                        !mgr.children.contains_key(&role) && !mgr.marker(role).try_exists()?,
                        "{} 노드가 중지되었는지 확인한 뒤 초기화하세요.",
                        role.name()
                    );
                }
                ensure!(
                    definition_digest(&mgr.root)? == mgr.definition,
                    "네트워크 프로필이 변경되었습니다."
                );
                mgr.resetting = true;
                mgr.storage = Default::default();
                mgr.root.clone()
            };
            let result =
                tokio::task::spawn_blocking(move || crate::sync_reset::reset(&root, scope)).await;
            let mut mgr = manager.lock().await;
            mgr.resetting = false;
            result??;
            // A reset leaves the selected nodes stopped until their next explicit start or boot.
            for role in Role::ALL
                .into_iter()
                .filter(|role| scope.needs_stopped(*role))
            {
                mgr.pending_boot.remove(&role);
                mgr.retries.remove(&role);
                mgr.attempts.remove(&role);
                mgr.errors.remove(&role);
            }
            Ok(Reply::Ok)
        }
        Request::Configure { update } => {
            let mut mgr = manager.lock().await;
            ensure!(!mgr.stopping, "관리자가 종료 중입니다.");
            mgr.refresh().await?;
            let mut next = mgr.network.clients.clone();
            let can_change = |role| -> Result<()> {
                ensure!(
                    !mgr.children.contains_key(&role)
                        && !mgr.marker(role).try_exists()?
                        && !mgr.pending_boot.contains_key(&role)
                        && !mgr.retries.contains_key(&role),
                    "{} 노드를 중지한 뒤 실행 옵션을 변경하세요.",
                    role.name()
                );
                Ok(())
            };
            if let Some(options) = update.execution {
                if next.execution != options {
                    can_change(Role::Execution)?;
                    next.execution = options;
                }
            }
            if let Some(options) = update.beacon {
                if next.beacon != options {
                    can_change(Role::Beacon)?;
                    next.beacon = options;
                }
            }
            mgr.network.validate_clients(&next)?;
            if next != mgr.network.clients {
                ensure!(
                    crate::network::NetworkProfile::load(&mgr.root)? == mgr.network,
                    "프로필 설정이 변경되었습니다. 관리자를 다시 시작하세요."
                );
                next.save(&mgr.root)?;
                mgr.network.clients = next;
            }
            Ok(Reply::Ok)
        }
        Request::Query { query } => {
            let (http, profile) = {
                let mut mgr = manager.lock().await;
                mgr.refresh().await?;
                ensure!(
                    mgr.children.contains_key(&query.role()),
                    "이 프로필의 노드를 먼저 시작하세요."
                );
                (mgr.http.clone(), mgr.network.clone())
            };
            Ok(Reply::Json(query.run(&http, &profile).await?))
        }
        Request::Shutdown => {
            let mut mgr = manager.lock().await;
            mgr.stop_all().await?;
            mgr.stopping = true;
            Ok(Reply::Ok)
        }
    }
}

pub async fn serve(data_root: PathBuf, binaries_dir: PathBuf) -> Result<()> {
    let _lock = profile_lock(&data_root)?;
    let path = ipc::runtime(&data_root)?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            System::Console::{AllocConsole, GetConsoleWindow},
            UI::WindowsAndMessaging::{ShowWindow, SW_HIDE},
        };
        // The unattached desktop/service manager needs a shared console for graceful
        // CTRL_BREAK delivery to its children's process groups.
        unsafe {
            if AllocConsole() != 0 {
                ShowWindow(GetConsoleWindow(), SW_HIDE);
            }
        }
    }
    let mut listener = ipc::Listener::bind(&path)?;
    let manager = Arc::new(Mutex::new(Manager::new(data_root, binaries_dir)?));
    let (quit, mut shutdown) = watch::channel(false);
    let signal = termination();
    tokio::pin!(signal);
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    let clients = Arc::new(tokio::sync::Semaphore::new(24));
    let mut system_shutdown = false;
    loop {
        tokio::select! {
            result = listener.accept() => {
                let mut stream = result?;
                let Ok(permit) = clients.clone().try_acquire_owned() else { continue };
                let manager = manager.clone();
                let quit = quit.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let read = tokio::time::timeout(Duration::from_secs(5), ipc::read(&mut stream)).await;
                    let Ok(Ok(request)) = read else { return };
                    let exiting = matches!(request, Request::Shutdown);
                    let response = match reply(&manager, request).await {
                        Ok(reply) => reply,
                        Err(error) => Reply::Error(format!("{error:#}")),
                    };
                    let stopped = exiting && matches!(response, Reply::Ok);
                    let _ = tokio::time::timeout(Duration::from_secs(4), ipc::write(&mut stream, &response)).await;
                    if stopped { let _ = quit.send(true); }
                });
            }
            _ = interval.tick() => {
                let mut manager = manager.lock().await;
                if system_shutdown {
                    if manager.stop_all().await.is_ok() { break; }
                } else {
                    manager.tick().await?;
                }
            }
            _ = shutdown.changed() => break,
            _ = &mut signal, if !system_shutdown => {
                system_shutdown = true;
                let mut manager = manager.lock().await;
                manager.stopping = true;
                if manager.stop_all().await.is_ok() { break; }
            }
        }
    }
    #[cfg(unix)]
    {
        let _ = fs::remove_file(path);
    }
    Ok(())
}
async fn termination() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM");
        tokio::select! {_=term.recv()=>(), _=tokio::signal::ctrl_c()=>()}
    }
    #[cfg(windows)]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub fn recover(data_root: &Path, role: Role, confirmed: bool) -> Result<()> {
    ensure!(
        confirmed,
        "기존 클라이언트를 중지하고 --confirm-stopped를 지정하세요"
    );
    let _lock = profile_lock(data_root).context("먼저 노드 관리자를 종료하세요")?;
    let marker = data_root.join(format!(".{}.owner", role.name()));
    let mut data = String::new();
    fs::File::open(&marker)?
        .take(80)
        .read_to_string(&mut data)?;
    if let Some(pid) = data.lines().nth(1) {
        let pid: u32 = pid.parse().context("소유권 기록 형식 오류")?;
        ensure!(
            process_gone(pid)?,
            "기록된 PID {pid}가 아직 실행 중이거나 상태를 확인할 수 없습니다"
        );
    }
    fs::remove_file(marker)?;
    Ok(())
}
#[cfg(unix)]
fn process_gone(pid: u32) -> Result<bool> {
    Ok(unsafe { libc::kill(pid.try_into()?, 0) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
}
#[cfg(windows)]
fn process_gone(pid: u32) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return Ok(
            std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32)
        );
    }
    let done = unsafe { WaitForSingleObject(h, 0) == WAIT_OBJECT_0 };
    unsafe { CloseHandle(h) };
    Ok(done)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn execution_exit_uses_this_attempts_fatal_and_skips_retries_for_history_conflicts() {
        let root = tempdir().unwrap();
        let mut manager = Manager::new(root.path().into(), root.path().into()).unwrap();
        for (script, expected, retry) in [
            ("echo 'Fatal: Failed to register the Ethereum service: history pruning required'; exit 1", "all", false),
            ("echo 'Fatal: database is read-only' >&2; exit 1", "database is read-only", true),
            ("exit 1", "운영 로그", true),
        ] {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script]);
            manager.spawn_owned(Role::Execution, cmd, None).unwrap();
            manager.children.get_mut(&Role::Execution).unwrap().wait().await.unwrap();
            manager.refresh().await.unwrap();
            let reason = &manager.errors[&Role::Execution];
            assert!(reason.contains(expected), "{reason}");
            assert_eq!(manager.retries.contains_key(&Role::Execution), retry);
            manager.retries.clear();
        }
    }

    #[tokio::test]
    async fn beacon_exit_reports_the_child_diagnostic() {
        let root = tempdir().unwrap();
        let mut manager = Manager::new(root.path().into(), root.path().into()).unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo 'could not open beacon database' >&2; exit 1"]);
        manager.spawn_owned(Role::Beacon, cmd, None).unwrap();
        manager
            .children
            .get_mut(&Role::Beacon)
            .unwrap()
            .wait()
            .await
            .unwrap();
        manager.refresh().await.unwrap();
        let error = &manager.errors[&Role::Beacon];
        assert!(
            error.contains("비콘 노드 종료") && error.contains("could not open beacon database"),
            "{error}"
        );
        assert!(!manager.awaiting_api.contains_key(&Role::Beacon));
    }

    #[tokio::test]
    async fn child_logs_pid_lock_and_graceful_stop_follow_the_same_process() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let mut manager = Manager::new(root.into(), root.into()).unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "trap 'exit 0' INT; echo ready; echo diagnostic >&2; while :; do sleep 0.05; done",
        ]);
        cmd.kill_on_drop(true);
        manager.spawn_owned(Role::Execution, cmd, None).unwrap();
        let pid = manager.children[&Role::Execution].id();
        let result = manager
            .start(Role::Execution, StartOptions::default())
            .await;
        assert!(result.is_ok());
        assert_eq!(manager.children[&Role::Execution].id(), pid);
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let logs = logs::tail(root, Role::Execution, 10).unwrap();
                if logs.iter().any(|l| l.contains("[stdout] ready"))
                    && logs.iter().any(|l| l.contains("[stderr] diagnostic"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        manager.stop(Role::Execution).await.unwrap();
        assert!(!manager.marker(Role::Execution).exists());
        assert!(!manager.snapshot().nodes[0].running);
        fs::write(
            manager.marker(Role::Validator),
            format!("pending\n{}\n", std::process::id()),
        )
        .unwrap();
        manager.refresh().await.unwrap();
        assert!(manager.snapshot().nodes[2].ownership_uncertain);
        assert!(recover(root, Role::Validator, true).is_err());
    }
}

#[cfg(all(test, unix))]
mod validator_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires LOLLIPOP_BUNDLED_NODES with native pinned poprysm"]
    async fn prestarted_validator_cancels_or_opens_its_wallet_with_the_same_pid() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let bins = PathBuf::from(
            std::env::var_os("LOLLIPOP_BUNDLED_NODES").context("set LOLLIPOP_BUNDLED_NODES")?,
        );
        let mut network = crate::network::NetworkProfile::default();
        let (el, sync) =
            probe::tests::controlled_endpoint(Some(json!({"currentBlock":"0x1"}))).await;
        network.clients.execution.rpc_port = el;
        let grpc = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        network.clients.beacon.grpc_port = grpc.local_addr()?.port();
        network.clients.beacon.rest_port = probe::tests::controlled_endpoint(None).await.0;
        network.clients.save(dir.path())?;

        let mut manager = Manager::new(dir.path().into(), bins.clone())?;
        let wallet = dir.path().join("wallet");
        let password = dir.path().join("test-password");
        fs::write(&password, "Disposable-Empty-Wallet")?;
        let created = Command::new(executable(&bins, "poprysm"))
            .args([
                "validator",
                "wallet",
                "create",
                "--accept-terms-of-use",
                "--keymanager-kind",
                "imported",
                "--wallet-dir",
            ])
            .arg(&wallet)
            .arg("--wallet-password-file")
            .arg(&password)
            .output()
            .await?;
        ensure!(
            created.status.success(),
            "could not create an empty test wallet"
        );
        let options = StartOptions {
            fee_recipient: Some(format!("0x{}", "11".repeat(20))),
            wallet_password_file: Some(password),
            ..Default::default()
        };
        // Pin dependency lifetimes separately from the two controlled loopback APIs.
        for role in [Role::Execution, Role::Beacon] {
            let mut child = Command::new("sleep");
            child.arg("120").kill_on_drop(true);
            manager.spawn_owned(role, child, None)?;
        }
        let state = |m: &Manager| {
            m.snapshot()
                .nodes
                .into_iter()
                .find(|n| n.role == Role::Validator)
                .unwrap()
        };
        let started_db = dir.path().join("validator/validator.db");
        manager.start(Role::Validator, options.clone()).await?;
        let waiting = state(&manager);
        assert!(waiting.running && waiting.waiting_for_sync && waiting.pid.is_some());
        manager.tick().await?;
        assert!(state(&manager).waiting_for_sync && !started_db.exists());
        manager.start(Role::Validator, options.clone()).await?;
        assert_eq!(state(&manager).pid, waiting.pid);
        manager.stop(Role::Validator).await?;
        sync.send_replace(Some(json!(false)));
        manager.tick().await?;
        assert!(!state(&manager).running && !started_db.exists());

        sync.send_replace(Some(json!({"currentBlock":"0x2"})));
        manager.start(Role::Validator, options).await?;
        let waiting = state(&manager);
        assert!(waiting.waiting_for_sync);
        sync.send_replace(Some(json!(false)));
        manager.tick().await?;
        assert!(!state(&manager).waiting_for_sync && state(&manager).pid == waiting.pid);
        // A real Poprysm creates its slashing database only after consuming the completed config.
        tokio::time::timeout(Duration::from_secs(12), async {
            while !started_db.exists() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        manager.stop_all().await?;
        Ok(())
    }
}
