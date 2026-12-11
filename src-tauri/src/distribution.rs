use crate::{AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State, Url};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::{Update, UpdaterExt};

const FEED: Option<&str> = option_env!("LOLLIPOP_UPDATE_URL");
const KEY: Option<&str> = option_env!("LOLLIPOP_UPDATE_PUBLIC_KEY");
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
        updates_enabled: https(FEED).is_some() && KEY.is_some_and(|k| !k.trim().is_empty()),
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

async fn candidate(app: &AppHandle) -> Result<Option<Update>> {
    let feed = https(FEED).context("서명된 업데이트 피드가 설정되어 있지 않습니다.")?;
    let key = KEY
        .filter(|key| !key.trim().is_empty())
        .context("업데이트 공개키가 필요합니다.")?;
    let update = app
        .updater_builder()
        .pubkey(key)
        .endpoints(vec![feed])?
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
    Ok(candidate(&app)
        .await
        .map_err(crate::message)?
        .map(|update| update.version))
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
    let update = candidate(&app)
        .await
        .map_err(crate::message)?
        .ok_or("설치 가능한 업데이트가 없습니다.")?;
    if update.version != version {
        return Err("배포 버전이 바뀌었습니다. 다시 확인하세요.".into());
    }
    // The updater verifies the pinned publisher signature during download, before any node downtime.
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    let prefs = state.settings.lock().await.clone();
    let client = state.client(&prefs).map_err(crate::message)?;
    state.maintenance.store(true, Ordering::Release);
    state.logs.clear();
    let result: Result<()> = async {
        let status = client.status().await?;
        ensure!(
            !status.nodes.iter().any(|node| node.ownership_uncertain),
            "이전 서명기의 소유권을 확인한 뒤 업데이트하세요."
        );
        client.shutdown().await?;
        update.install(bytes)?;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        state.maintenance.store(false, Ordering::Release);
        return Err(crate::message(e));
    }
    app.restart()
}
