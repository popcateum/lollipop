use crate::{AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use lollipop_node_manager::Role;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::State;

pub mod imported;
pub mod participation;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatorInfo {
    index: Option<String>,
    status: String,
    balance_gwei: Option<String>,
    observed_at: u64,
}
#[derive(Deserialize)]
struct Entry {
    index: String,
    status: String,
    balance: String,
}
#[derive(Deserialize)]
struct Reply {
    data: Entry,
}

async fn lookup(state: &Desktop, pubkey: String) -> Result<ValidatorInfo> {
    let key = pubkey
        .strip_prefix("0x")
        .context("0x로 시작하는 검증자 공개키를 입력하세요.")?;
    ensure!(
        key.len() == 96 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "검증자 공개키는 48바이트여야 합니다."
    );
    let prefs = state.settings.lock().await.clone();
    let status = state.client(&prefs)?.status().await?;
    ensure!(
        status
            .nodes
            .iter()
            .any(|n| n.role == Role::Beacon && n.running),
        "프로필의 비콘 노드를 시작한 뒤 조회하세요."
    );
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?;
    let endpoint = prefs.network()?.clients.beacon.rest();
    let response = http
        .get(format!(
            "http://{endpoint}/eth/v1/beacon/states/head/validators/{pubkey}"
        ))
        .send()
        .await?;
    let observed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(ValidatorInfo {
            index: None,
            status: "unknown".into(),
            balance_gwei: None,
            observed_at,
        });
    }
    let value = response.error_for_status()?.json::<Reply>().await?.data;
    Ok(ValidatorInfo {
        index: Some(value.index),
        status: value.status,
        balance_gwei: Some(value.balance),
        observed_at,
    })
}

#[tauri::command]
pub async fn get_validator_status(
    state: State<'_, Desktop>,
    pubkey: String,
) -> AppResult<ValidatorInfo> {
    lookup(&state, pubkey).await.map_err(crate::message)
}

#[tauri::command]
pub async fn export_slashing_history(
    state: State<'_, Desktop>,
    profile: PathBuf,
    destination: PathBuf,
) -> AppResult<PathBuf> {
    let _mutation = state.mutation.lock().await;
    let prefs = state.settings.lock().await.clone();
    if prefs.data_dir != profile {
        return Err("프로필이 변경되었습니다. 저장 폴더를 다시 선택하세요.".into());
    }
    if state.has_session() {
        return Err("검증자 키 작업을 마친 뒤 서명 이력을 내보내세요.".into());
    }
    let status = state
        .client(&prefs)
        .map_err(crate::message)?
        .status()
        .await
        .map_err(crate::message)?;
    if !status.nodes.iter().any(|n| {
        n.role == Role::Validator && !n.running && n.pid.is_none() && !n.ownership_uncertain
    }) {
        return Err("검증자가 완전히 중지되었는지 확인한 뒤 이력을 내보내세요.".into());
    }
    let genesis = prefs
        .network()
        .map_err(crate::message)?
        .genesis_validators_root;
    let binary = state
        .components
        .prepare("poprysm")
        .await
        .map_err(crate::message)?;
    tauri::async_runtime::spawn_blocking(move || {
        lollipop_key_tools::export_slashing_history(
            &binary,
            &profile,
            &destination,
            genesis.as_deref(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(crate::message)
}
