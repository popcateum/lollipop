#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod components;
mod deposit;
mod distribution;
mod execution_wallet;
mod lifecycle;
mod log_stream;
#[cfg(target_os = "macos")]
mod macos_exit;
mod pop_rpc;
mod receipts;
mod service;
mod settings;
mod validators;

use anyhow::{Context, Result};
use components::Components;
use lollipop_key_tools::{KeyOutput, KeySessions};
use lollipop_node_manager::{
    executable, network::NetworkProfile, ManagerClient, Role, StartOptions, Status,
};
use settings::{prepare_profile, Settings};
use std::path::PathBuf;
use tauri::{Manager, State};
use tokio::sync::Mutex;

struct ActiveKeySession {
    id: String,
    // Keep ownership while the recovery words are available for pasting on Linux.
    clipboard: Option<arboard::Clipboard>,
}

struct Desktop {
    lifecycle: lifecycle::Controls,
    manager_gate: lollipop_node_manager::RequestGate,
    config_file: PathBuf,
    maintenance: std::sync::atomic::AtomicBool,
    renderer_generation: std::sync::atomic::AtomicU64,
    settings: Mutex<Settings>,
    components: Components,
    manager_exe: PathBuf,
    keys: std::sync::Arc<KeySessions>,
    // Serializes profile switches, mutation and wallet import in this app.
    mutation: Mutex<()>,
    logs: log_stream::LogStreams,
    deposit_review: Mutex<Option<deposit::Review>>,
    withdrawal_review: Mutex<Option<deposit::withdrawal::Review>>,
    key_session: std::sync::Mutex<Option<ActiveKeySession>>,
}
impl Desktop {
    fn ensure_available(&self) -> Result<()> {
        anyhow::ensure!(
            !self
                .lifecycle
                .exiting
                .load(std::sync::atomic::Ordering::Acquire),
            "앱을 종료하고 있습니다."
        );
        anyhow::ensure!(
            !self.maintenance.load(std::sync::atomic::Ordering::Acquire),
            "업데이트를 적용하고 있습니다."
        );
        Ok(())
    }
    fn client(&self, prefs: &Settings) -> Result<ManagerClient> {
        self.ensure_available()?;
        prefs.check_identity()?;
        Ok(self.manager(prefs))
    }
    fn manager(&self, prefs: &Settings) -> ManagerClient {
        ManagerClient::new(
            prefs.data_dir.clone(),
            self.manager_exe.clone(),
            self.components.directory.clone(),
        )
        .with_request_gate(self.manager_gate.clone())
    }
    async fn release_profile(&self, prefs: &Settings) -> Result<Option<std::fs::File>> {
        anyhow::ensure!(
            !self.has_session(),
            "키 작업을 닫은 뒤 프로필을 변경하세요."
        );
        anyhow::ensure!(
            lollipop_node_manager::get_autostart(&prefs.data_dir)?.is_empty(),
            "기존 프로필의 자동 시작을 끈 뒤 폴더를 변경하세요."
        );
        if let Some(lock) = lollipop_node_manager::lock_idle_profile(&prefs.data_dir)? {
            return Ok(Some(lock));
        }
        let manager = self.manager(prefs);
        let status = manager.status().await?;
        anyhow::ensure!(
            !status
                .nodes
                .iter()
                .any(|n| n.running || n.pid.is_some() || n.ownership_uncertain),
            "기존 노드를 정지하고 프로세스 소유권을 확인한 뒤 폴더를 변경하세요."
        );
        manager.shutdown().await?;
        Ok(None)
    }
    fn has_session(&self) -> bool {
        self.key_session.lock().unwrap().is_some()
    }
    fn finish_session_start(&self, id: String, generation: u64) -> AppResult<String> {
        let mut current = self.key_session.lock().unwrap();
        if self
            .renderer_generation
            .load(std::sync::atomic::Ordering::Acquire)
            != generation
        {
            self.keys.close(&id).map_err(message)?;
            return Err("키 화면이 닫혀 작업을 취소했습니다.".into());
        }
        *current = Some(ActiveKeySession {
            id: id.clone(),
            clipboard: None,
        });
        Ok(id)
    }
    fn clear_sessions(&self) {
        let mut active = self.key_session.lock().unwrap();
        self.renderer_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.logs.clear();
        self.keys.close_all();
        *active = None;
    }
}

type AppResult<T> = std::result::Result<T, String>;
fn message(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[tauri::command]
async fn get_settings(state: State<'_, Desktop>) -> AppResult<Settings> {
    Ok(state.settings.lock().await.clone())
}
#[tauri::command]
async fn save_settings(
    state: State<'_, Desktop>,
    settings: Settings,
    new_wallet_password: Option<String>,
    expected_profile: Option<PathBuf>,
) -> AppResult<Settings> {
    let password = new_wallet_password.map(zeroize::Zeroizing::new);
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let mut new = settings.validated().map_err(message)?;
    let mut prev = state.settings.lock().await;
    let validator_changed =
        new.validator_options() != prev.validator_options() || password.is_some();
    let only_group_changed = new.data_dir == prev.data_dir
        && !validator_changed
        && new.group_start_validator != prev.group_start_validator;
    if !only_group_changed
        && new
            .wallet_password_file
            .as_ref()
            .is_some_and(|path| !path.is_file())
    {
        return Err("지갑 암호 파일을 찾을 수 없습니다.".into());
    }
    if expected_profile
        .as_ref()
        .is_some_and(|p| p != &prev.data_dir)
    {
        return Err("현재 프로필이 변경되었습니다. 설정을 다시 여세요.".into());
    }
    if password.is_some() && (new.data_dir != prev.data_dir || state.has_session()) {
        return Err("현재 프로필의 키 작업을 닫고 암호 파일을 생성하세요.".into());
    }
    let _old_lock;
    if new.data_dir != prev.data_dir {
        new.group_start_validator = false;
        _old_lock = state.release_profile(&prev).await.map_err(message)?;
        prepare_profile(&new.data_dir).map_err(message)?;
        new.pin_profile().map_err(message)?;
        new.network().map_err(message)?;
        state.logs.clear();
    } else {
        new.network_id = prev.network_id.clone();
        new.check_identity().map_err(message)?;
    }
    if new.data_dir == prev.data_dir
        && validator_changed
        && lollipop_node_manager::get_autostart(&prev.data_dir)
            .map_err(message)?
            .contains(&Role::Validator)
    {
        return Err("검증자 자동 시작을 끈 뒤 지갑 설정을 변경하고 다시 켜세요.".into());
    }
    let unlock = if let Some(password) = password {
        let (dir, path) =
            lollipop_key_tools::new_unlock_file(&new.data_dir, &password).map_err(message)?;
        new.wallet_password_file = Some(path);
        Some(dir)
    } else {
        None
    };
    new.save(&state.config_file).map_err(message)?;
    if let Some(dir) = unlock {
        let _ = dir.keep();
    }
    *prev = new.clone();
    Ok(new)
}
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkSummary {
    clients: lollipop_node_manager::options::ClientOptions,
    beacon_advanced_flags: &'static [lollipop_node_manager::options::BeaconFlag],
    isolated_execution: bool,
    isolated_beacon: bool,
    name: String,
    chain_id: u64,
    mainnet: bool,
    wallet_ready: bool,
}

#[tauri::command]
async fn get_network(state: State<'_, Desktop>) -> AppResult<NetworkSummary> {
    let prefs = state.settings.lock().await.clone();
    let n = prefs.network().map_err(message)?;
    Ok(NetworkSummary {
        beacon_advanced_flags: lollipop_node_manager::options::BEACON_ADVANCED_FLAGS,
        mainnet: n.is_mainnet(),
        wallet_ready: prefs
            .data_dir
            .join("wallet")
            .join(lollipop_key_tools::ACCOUNTS_FILE)
            .is_file(),
        isolated_execution: !n.is_mainnet() && n.execution_bootnodes.is_empty(),
        isolated_beacon: !n.is_mainnet() && n.beacon_bootnodes.is_empty(),
        clients: n.clients,
        name: n.name,
        chain_id: n.chain_id,
    })
}

#[tauri::command]
async fn configure_rehearsal(
    state: State<'_, Desktop>,
    data_dir: PathBuf,
    manifest_file: PathBuf,
) -> AppResult<Settings> {
    let _guard = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    if state.has_session() {
        return Err("열려 있는 키 작업을 먼저 닫으세요.".into());
    }
    let mut prev = state.settings.lock().await;
    if data_dir == prev.data_dir {
        return Err("새 리허설 데이터 폴더를 선택하세요.".into());
    }
    let _old_lock = state.release_profile(&prev).await.map_err(message)?;
    let mut next = Settings {
        data_dir: data_dir.clone(),
        network_id: None,
        fee_recipient: None,
        wallet_password_file: None,
        graffiti: String::new(),
        doppelganger: false,
        group_start_validator: false,
    }
    .validated()
    .map_err(message)?;
    tauri::async_runtime::spawn_blocking(move || {
        NetworkProfile::install_rehearsal(&data_dir, &manifest_file)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(message)?;
    next.pin_profile().map_err(message)?;
    state.logs.clear();
    next.save(&state.config_file).map_err(message)?;
    *prev = next.clone();
    Ok(next)
}

#[tauri::command]
async fn get_snapshot(state: State<'_, Desktop>) -> AppResult<Status> {
    let settings = state.settings.lock().await.clone();
    state
        .client(&settings)
        .map_err(message)?
        .status()
        .await
        .map_err(message)
}
#[tauri::command]
async fn reset_sync_data(
    state: State<'_, Desktop>,
    profile: PathBuf,
    scope: lollipop_node_manager::sync_reset::SyncScope,
) -> AppResult<()> {
    let _guard = state.mutation.lock().await;
    let prefs = state.settings.lock().await.clone();
    if profile != prefs.data_dir {
        return Err("프로필이 변경되었습니다. 초기화 대상을 다시 확인하세요.".into());
    }
    state
        .client(&prefs)
        .map_err(message)?
        .reset_sync(scope)
        .await
        .map_err(message)
}

#[tauri::command]
async fn save_launch_options(
    state: State<'_, Desktop>,
    profile: PathBuf,
    options: lollipop_node_manager::options::OptionsUpdate,
) -> AppResult<()> {
    let _mutation = state.mutation.lock().await;
    let prefs = state.settings.lock().await.clone();
    if profile != prefs.data_dir {
        return Err("프로필이 변경되었습니다. 실행 설정을 다시 여세요.".into());
    }
    state
        .client(&prefs)
        .map_err(message)?
        .configure(options)
        .await
        .map_err(message)
}

#[tauri::command]
async fn execute_rpc(
    state: State<'_, Desktop>,
    profile: PathBuf,
    command: String,
) -> AppResult<String> {
    let query = lollipop_node_manager::query::NodeQuery::Console { command };
    let result = query_node_api(state, profile, query).await?;
    serde_json::to_string_pretty(&result).map_err(|e| e.to_string())
}

#[tauri::command]
async fn query_node_api(
    state: State<'_, Desktop>,
    profile: PathBuf,
    query: lollipop_node_manager::query::NodeQuery,
) -> AppResult<serde_json::Value> {
    let prefs = state.settings.lock().await.clone();
    if profile != prefs.data_dir {
        return Err("프로필이 변경되었습니다.".into());
    }
    state
        .client(&prefs)
        .map_err(message)?
        .query(query)
        .await
        .map_err(message)
}
#[tauri::command]
async fn start_node(state: State<'_, Desktop>, role: Role) -> AppResult<()> {
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    if matches!(role, Role::Validator) && state.has_session() {
        return Err("키 작업을 닫은 뒤 검증자를 시작하세요.".into());
    }
    let name = if role == Role::Execution {
        "gpop"
    } else {
        "poprysm"
    };
    state.components.prepare(name).await.map_err(message)?;
    let manager = state.client(&prefs).map_err(message)?;
    let options = if role == Role::Validator {
        prefs.validator_options()
    } else {
        StartOptions::default()
    };
    manager.start(role, options).await.map_err(message)
}
#[tauri::command]
async fn control_node_group(state: State<'_, Desktop>, start: bool) -> AppResult<()> {
    let _guard = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    let manager = state.client(&prefs).map_err(message)?;
    if !start {
        for role in [Role::Validator, Role::Beacon, Role::Execution] {
            manager.stop(role).await.map_err(message)?;
        }
        return Ok(());
    }
    let validator_options = if prefs.group_start_validator {
        if state.has_session() {
            return Err("키 작업을 마친 뒤 검증자를 포함해 시작하세요.".into());
        }
        Some(prefs.checked_validator_options().map_err(message)?)
    } else {
        None
    };
    state.components.prepare("gpop").await.map_err(message)?;
    state.components.prepare("poprysm").await.map_err(message)?;
    let port = prefs
        .network()
        .map_err(message)?
        .clients
        .execution
        .engine_port;
    manager
        .start_group(port, validator_options)
        .await
        .map_err(message)
}

#[tauri::command]
async fn stop_node(state: State<'_, Desktop>, role: Role) -> AppResult<()> {
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    state
        .client(&prefs)
        .map_err(message)?
        .stop(role)
        .await
        .map_err(message)
}
#[tauri::command]
async fn get_logs(state: State<'_, Desktop>, role: Role, limit: usize) -> AppResult<Vec<String>> {
    let prefs = state.settings.lock().await.clone();
    state
        .client(&prefs)
        .map_err(message)?
        .logs(role, limit.clamp(1, 500))
        .await
        .map_err(message)
}

#[tauri::command]
async fn subscribe_logs(
    state: State<'_, Desktop>,
    role: Role,
    channel: tauri::ipc::Channel<Vec<String>>,
) -> AppResult<String> {
    let prefs = state.settings.lock().await.clone();
    let client = state.client(&prefs).map_err(message)?;
    Ok(state.logs.subscribe(client, role, channel).to_string())
}
#[tauri::command]
fn unsubscribe_logs(state: State<'_, Desktop>, id: String) {
    if let Ok(id) = id.parse() {
        state.logs.remove(id);
    }
}

#[tauri::command]
async fn get_boot_roles(state: State<'_, Desktop>) -> AppResult<&'static str> {
    let prefs = state.settings.lock().await.clone();
    if !prefs.data_dir.is_dir() {
        return Err("프로필 장치를 연결한 뒤 자동 시작 설정을 확인하세요.".into());
    }
    let roles = lollipop_node_manager::get_autostart(&prefs.data_dir).map_err(message)?;
    Ok(if roles.contains(&Role::Validator) {
        "validator"
    } else if roles.is_empty() {
        "off"
    } else {
        "node"
    })
}

#[tauri::command]
async fn set_boot_roles(state: State<'_, Desktop>, mode: String) -> AppResult<()> {
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    let roles = match mode.as_str() {
        "off" => vec![],
        "node" => vec![Role::Execution, Role::Beacon],
        "validator" => {
            prefs.checked_validator_options().map_err(message)?;
            Role::ALL.to_vec()
        }
        _ => return Err("알 수 없는 자동 시작 모드".into()),
    };
    if roles.is_empty() {
        if !prefs.data_dir.is_dir() {
            return Err("기존 프로필 장치를 연결한 뒤 자동 시작을 끄세요.".into());
        }
    } else {
        prefs.network().map_err(message)?;
    }
    if !roles.is_empty() {
        state.components.prepare("gpop").await.map_err(message)?;
        state.components.prepare("poprysm").await.map_err(message)?;
    }
    lollipop_node_manager::set_autostart(&prefs.data_dir, &roles, prefs.validator_options())
        .map_err(message)
}

#[tauri::command]
async fn export_boot_service(state: State<'_, Desktop>, output_dir: PathBuf) -> AppResult<PathBuf> {
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    prefs.network().map_err(message)?;
    let manager = state.manager_exe.clone();
    let bins = state.components.directory.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service::export(&manager, &bins, &prefs.data_dir, &output_dir)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(message)
}

#[tauri::command]
async fn start_key_session(
    state: State<'_, Desktop>,
    output_dir: PathBuf,
    withdrawal_address: String,
    count: u16,
    terms: Option<lollipop_key_tools::DepositTerms>,
) -> AppResult<String> {
    let generation = state
        .renderer_generation
        .load(std::sync::atomic::Ordering::Acquire);
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    if state.has_session() {
        return Err("열려 있는 키 작업을 먼저 닫으세요.".into());
    }
    let binary = state
        .components
        .prepare("ethstaker-deposit")
        .await
        .map_err(message)?;
    let prefs = state.settings.lock().await.clone();
    let profile = prefs
        .network()
        .and_then(|p| p.deposit_json())
        .map_err(message)?;
    let keys = state.keys.clone();
    let id = tauri::async_runtime::spawn_blocking(move || {
        keys.start_generation(
            &binary,
            &profile,
            &output_dir,
            &withdrawal_address,
            count,
            terms.unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(message)?;
    state.finish_session_start(id, generation)
}
#[tauri::command]
async fn start_import_session(
    state: State<'_, Desktop>,
    keys_dir: PathBuf,
    previously_signed: bool,
    history_file: Option<PathBuf>,
    previous_signer_stopped: bool,
    account_password: String,
) -> AppResult<String> {
    let account_password = zeroize::Zeroizing::new(account_password);
    let generation = state
        .renderer_generation
        .load(std::sync::atomic::Ordering::Acquire);
    let _mutation = state.mutation.lock().await;
    state.ensure_available().map_err(message)?;
    if state.has_session() {
        return Err("열려 있는 키 작업을 먼저 닫으세요.".into());
    }
    let prefs = state.settings.lock().await.clone();
    let snapshot = state
        .client(&prefs)
        .map_err(message)?
        .status()
        .await
        .map_err(message)?;
    if snapshot.nodes.iter().any(|n| {
        n.role == Role::Validator && (n.running || n.pid.is_some() || n.ownership_uncertain)
    }) {
        return Err("검증자 정지 및 서명기 상태를 확인한 뒤 키를 가져오세요.".into());
    }
    let binary = state.components.prepare("poprysm").await.map_err(message)?;
    let profile = prefs
        .network()
        .and_then(|p| p.deposit_json())
        .map_err(message)?;
    let wallet = prefs.data_dir.join("wallet");
    let migration = if previously_signed {
        if !previous_signer_stopped {
            return Err("기존 서명기를 먼저 중지하세요.".into());
        }
        if !snapshot
            .nodes
            .iter()
            .filter(|n| n.role == Role::Beacon || n.role == Role::Execution)
            .all(|n| n.running)
        {
            return Err("이 프로필의 실행·비콘 노드를 동기화한 후 이력을 가져오세요.".into());
        }
        let history = history_file.ok_or("기존 서명기의 EIP-3076 파일이 필요합니다.")?;
        let root = lollipop_node_manager::verified_genesis_root(&prefs.data_dir)
            .await
            .map_err(message)?;
        Some((history, root))
    } else {
        None
    };
    let keys = state.keys.clone();
    let password_file = prefs
        .wallet_password_file
        .ok_or("검증자 설정에서 지갑 암호 파일을 먼저 저장하세요.")?;
    let validator_dir = prefs.data_dir.join("validator");
    let id = tauri::async_runtime::spawn_blocking(move || {
        let history = migration
            .as_ref()
            .map(|(file, root)| lollipop_key_tools::SigningHistory {
                validator_dir: &validator_dir,
                file,
                genesis_root: root,
            });
        keys.import_wallet(
            &binary,
            &keys_dir,
            &wallet,
            &profile,
            history,
            Some(lollipop_key_tools::WalletPasswords {
                wallet_file: &password_file,
                account: &account_password,
            }),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(message)?;
    state.finish_session_start(id, generation)
}
#[tauri::command]
async fn read_key_session(state: State<'_, Desktop>, id: String) -> AppResult<KeyOutput> {
    let keys = state.keys.clone();
    tauri::async_runtime::spawn_blocking(move || keys.read(&id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}
#[tauri::command]
async fn write_key_session(state: State<'_, Desktop>, id: String, input: String) -> AppResult<()> {
    state.keys.write(&id, input).map_err(message)
}
#[tauri::command]
fn copy_recovery_phrase(state: State<'_, Desktop>, id: String, phrase: String) -> AppResult<()> {
    #[cfg(target_os = "macos")]
    use arboard::SetExtApple;
    #[cfg(target_os = "linux")]
    use arboard::SetExtLinux;
    #[cfg(windows)]
    use arboard::SetExtWindows;

    let phrase = zeroize::Zeroizing::new(phrase);
    let words = phrase.split(' ');
    if words.clone().count() != 24
        || !words
            .into_iter()
            .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return Err("복구 문구 24개를 확인할 수 없습니다.".into());
    }
    let mut active = state.key_session.lock().unwrap();
    let session = active
        .as_mut()
        .filter(|s| s.id == id)
        .ok_or("키 작업이 종료되었습니다.")?;
    if session.clipboard.is_none() {
        session.clipboard =
            Some(arboard::Clipboard::new().map_err(|_| "클립보드를 열 수 없습니다.")?);
    }
    let write = session
        .clipboard
        .as_mut()
        .unwrap()
        .set()
        .exclude_from_history();
    #[cfg(windows)]
    let write = write.exclude_from_cloud();
    write
        .text(phrase.as_str())
        .map_err(|_| "복구 문구를 복사하지 못했습니다.".into())
}

#[tauri::command]
async fn close_key_session(state: State<'_, Desktop>, id: String) -> AppResult<()> {
    let mut session = state.key_session.lock().unwrap();
    if session.as_ref().is_some_and(|s| s.id == id) {
        state.keys.close(&id).map_err(message)?;
        *session = None;
    }
    Ok(())
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            lifecycle::show(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_file = app.path().app_config_dir()?.join("settings.json");
            let data = app.path().app_local_data_dir()?;
            let prefs = Settings::load(&config_file, &data)?.validated()?;
            let program = std::env::current_exe()?;
            let manager_exe = executable(
                program.parent().context("앱 디렉터리를 찾을 수 없습니다")?,
                "lollipop-node-manager",
            );
            // AppImage places external binaries next to the application binary too.
            app.manage(Desktop {
                lifecycle: Default::default(),
                manager_gate: Default::default(),
                config_file,
                maintenance: Default::default(),
                renderer_generation: Default::default(),
                settings: Mutex::new(prefs),
                components: Components::new(&data, &app.path().resource_dir()?),
                manager_exe,
                keys: Default::default(),
                mutation: Mutex::new(()),
                logs: Default::default(),
                deposit_review: Default::default(),
                withdrawal_review: Default::default(),
                key_session: Default::default(),
            });
            lifecycle::install(app.handle())?;
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                if let Some(state) = webview.try_state::<Desktop>() {
                    state.clear_sessions();
                }
            }
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                lifecycle::close_window(window.app_handle());
                return;
            }
            if matches!(event, tauri::WindowEvent::Destroyed) {
                if let Some(state) = window.try_state::<Desktop>() {
                    state.clear_sessions();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            lifecycle::get_runtime_controls,
            lifecycle::get_system_language,
            lifecycle::set_ui_language,
            lifecycle::request_complete_exit,
            lifecycle::hide_to_tray,
            get_network,
            query_node_api,
            execute_rpc,
            save_launch_options,
            reset_sync_data,
            pop_rpc::pop_balances,
            deposit::withdrawal::withdrawal_info,
            deposit::withdrawal::latest_withdrawal,
            deposit::withdrawal::prepare_withdrawal,
            deposit::withdrawal::submit_withdrawal,
            deposit::withdrawal::withdrawal_receipt,
            execution_wallet::funding_connection,
            execution_wallet::connect_funding_wallet,
            execution_wallet::save_funding_key,
            execution_wallet::read_funding_key,
            deposit::read_deposit_file,
            deposit::prepare_wallet_deposit,
            deposit::submit_wallet_deposit,
            deposit::wallet_deposit_status,
            deposit::tracking::list_deposit_transactions,
            deposit::tracking::remove_deposit_history,
            deposit::tracking::lookup_deposit_transaction,
            deposit::retry_wallet_deposit,
            execution_wallet::create_execution_account,
            execution_wallet::list_execution_accounts,
            execution_wallet::export_execution_account,
            execution_wallet::reveal_execution_account,
            configure_rehearsal,
            get_settings,
            save_settings,
            get_snapshot,
            start_node,
            control_node_group,
            stop_node,
            distribution::get_distribution,
            distribution::check_update,
            distribution::apply_update,
            distribution::open_deposit_page,
            validators::get_validator_status,
            validators::participation::get_validator_participation,
            validators::imported::list_imported_validator_keys,
            validators::imported::remove_imported_validator_key,
            validators::imported::remove_imported_validator_keys,
            validators::export_slashing_history,
            receipts::get_deposit_receipt,
            get_logs,
            subscribe_logs,
            unsubscribe_logs,
            get_boot_roles,
            set_boot_roles,
            export_boot_service,
            start_key_session,
            start_import_session,
            read_key_session,
            write_key_session,
            copy_recovery_phrase,
            close_key_session
        ])
        .build(tauri::generate_context!())
        .expect("Lollipop desktop runtime")
        .run(lifecycle::run_event);
}
