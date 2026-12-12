use crate::{AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State, Url};
use tauri_plugin_opener::OpenerExt;
#[cfg(not(target_os = "macos"))]
use tauri_plugin_updater::{Update, UpdaterExt};

#[cfg(not(target_os = "macos"))]
const FEED: &str = "https://github.com/popcateum/lollipop/releases/latest/download/latest.json";
#[cfg(not(target_os = "macos"))]
const KEY: &str = include_str!("../../resources/updates/tauri.pub");
const DEPOSIT_PAGE: Option<&str> = option_env!("LOLLIPOP_DEPOSIT_URL");

fn https(value: Option<&str>) -> Option<Url> {
    let url: Url = value?.parse().ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distribution {
    version: &'static str,
    updates_enabled: bool,
    deposit_page_enabled: bool,
}

#[tauri::command]
pub fn get_distribution() -> Distribution {
    Distribution {
        version: env!("CARGO_PKG_VERSION"),
        updates_enabled: updates_enabled(),
        deposit_page_enabled: https(DEPOSIT_PAGE).is_some(),
    }
}

#[tauri::command]
pub async fn open_deposit_page(app: AppHandle, state: State<'_, Desktop>) -> AppResult<()> {
    let prefs = state.settings.lock().await.clone();
    if !prefs.network().map_err(crate::message)?.is_mainnet() {
        return Err("운영 예치 페이지는 메인넷 프로필에서만 열 수 있습니다.".into());
    }
    let url = https(DEPOSIT_PAGE).ok_or("이 배포에는 예치 페이지가 설정되어 있지 않습니다.")?;
    app.opener()
        .open_url(url.to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn sparkle_paths() -> Result<(std::path::PathBuf, std::path::PathBuf)> {
    let executable = std::env::current_exe()?;
    let bin = executable
        .parent()
        .context("Missing application directory")?;
    let bundle = bin
        .parent()
        .and_then(|contents| contents.parent())
        .context("Missing macOS bundle")?;
    let helper = bin.join("lollipop-update");
    ensure!(
        bundle.extension().is_some_and(|ext| ext == "app") && helper.is_file(),
        "Sparkle requires the installed Lollipop.app"
    );
    Ok((helper, bundle.to_owned()))
}

fn updates_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        sparkle_paths().is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

#[cfg(target_os = "macos")]
async fn sparkle(approved: Option<&str>) -> Result<Option<String>> {
    let (helper, bundle) = sparkle_paths()?;
    let mut cmd = tokio::process::Command::new(helper);
    cmd.arg(bundle);
    let output = match approved {
        Some(version) => cmd.arg(version).output().await?,
        None => tokio::time::timeout(
            std::time::Duration::from_secs(60),
            cmd.kill_on_drop(true).output(),
        )
        .await
        .context("Sparkle update check timed out")??,
    };
    ensure!(
        output.status.success(),
        "Sparkle: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let version = std::str::from_utf8(&output.stdout)?.trim();
    Ok((!version.is_empty()).then(|| version.to_owned()))
}

#[cfg(not(target_os = "macos"))]
async fn candidate(app: &AppHandle) -> Result<Option<Update>> {
    let update = app
        .updater_builder()
        .pubkey(KEY.trim())
        .endpoints(vec![FEED.parse()?])?
        .timeout(std::time::Duration::from_secs(60))
        .build()?
        .check()
        .await?;
    if let Some(update) = &update {
        ensure!(
            update.download_url.scheme() == "https",
            "업데이트에는 HTTPS가 필요합니다."
        );
    }
    Ok(update)
}
#[tauri::command]
pub async fn check_update(app: AppHandle) -> AppResult<Option<String>> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        sparkle(None).await.map_err(crate::message)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(candidate(&app)
            .await
            .map_err(crate::message)?
            .map(|update| update.version))
    }
}

#[tauri::command]
pub async fn apply_update(
    app: AppHandle,
    state: State<'_, Desktop>,
    version: String,
) -> AppResult<()> {
    let _lock = state.mutation.lock().await;
    state.ensure_available().map_err(crate::message)?;
    if state.has_session() {
        return Err("열려 있는 키 작업을 먼저 닫으세요.".into());
    }
    #[cfg(target_os = "macos")]
    if sparkle(None).await.map_err(crate::message)?.as_deref() != Some(&version) {
        return Err("배포 버전이 바뀌었습니다. 다시 확인하세요.".into());
    }
    #[cfg(not(target_os = "macos"))]
    let (update, bytes) = {
        let update = candidate(&app)
            .await
            .map_err(crate::message)?
            .ok_or("설치 가능한 업데이트가 없습니다.")?;
        if update.version != version {
            return Err("배포 버전이 바뀌었습니다. 다시 확인하세요.".into());
        }
        let bytes = update
            .download(|_, _| {}, || {})
            .await
            .map_err(|e| e.to_string())?;
        (update, bytes)
    };
    let prefs = state.settings.lock().await.clone();
    let client = state.client(&prefs).map_err(crate::message)?;
    state.maintenance.store(true, Ordering::Release);
    let result: Result<()> = async {
        let status = client.status().await?;
        ensure!(
            !status.nodes.iter().any(|node| node.ownership_uncertain),
            "이전 서명기의 소유권을 확인한 뒤 업데이트하세요."
        );
        // Drain outstanding polls before shutdown. Hold the exclusive lock across
        // the installer handoff so a late poll or boot service cannot relaunch a node.
        state.manager_gate.pause().await;
        let _idle = client.shutdown_and_wait().await?;
        state.lifecycle.allow_exit.store(true, Ordering::Release);
        #[cfg(target_os = "macos")]
        {
            sparkle(Some(&version)).await?;
            // Sparkle owns termination and relaunch of the old process.
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            update.install(bytes)?;
            app.restart()
        }
    }
    .await;
    state.lifecycle.allow_exit.store(false, Ordering::Release);
    state.manager_gate.resume().await;
    state.maintenance.store(false, Ordering::Release);
    #[cfg(target_os = "macos")]
    let _ = app;
    result.map_err(crate::message)
}
