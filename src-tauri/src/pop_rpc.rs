use crate::{execution_wallet, AppResult, Desktop};
use alloy_primitives::U256;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::State;

const RPC: &str = "https://dataseed.popcateum.org";
pub const CHAIN: u64 = 1213;
pub const GENESIS: &str = "0x07fd751edea3b3a2d790002e4712b14e2d0e43670f25952d4734ee31b526fa1b";

pub async fn mainnet(state: &Desktop, profile: &Path) -> AppResult<String> {
    execution_wallet::check_profile(state, profile).await?;
    let prefs = state.settings.lock().await;
    let net = prefs.network().map_err(crate::message)?;
    if prefs.data_dir != profile || !net.is_mainnet() {
        return Err("Popcateum 메인넷 프로필에서 사용할 수 있습니다.".into());
    }
    net.deposit_json().map_err(crate::message)
}

pub fn number(value: &Value) -> Result<U256> {
    let s = value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .context("RPC 수량 형식 오류")?;
    ensure!(!s.is_empty() && s.len() <= 64, "RPC 수량 범위 오류");
    U256::from_str_radix(s, 16).context("RPC 수량 형식 오류")
}
pub fn u64_value(v: &Value) -> Result<u64> {
    Ok(number(v)?.try_into()?)
}

pub struct Rpc {
    client: reqwest::Client,
    #[cfg(test)]
    simulation: Option<Box<dyn Fn(Value) -> Result<Value> + Send + Sync>>,
    #[cfg(test)]
    loopback: Option<String>,
}
impl Rpc {
    pub fn new() -> Result<Self> {
        Ok(Self {
            #[cfg(test)]
            simulation: None,
            #[cfg(test)]
            loopback: None,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(25))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    #[cfg(test)]
    pub(super) fn simulated(
        f: impl Fn(Value) -> Result<Value> + Send + Sync + 'static,
    ) -> Result<Self> {
        let mut rpc = Self::new()?;
        rpc.simulation = Some(Box::new(f));
        Ok(rpc)
    }
    #[cfg(test)]
    pub(super) fn isolated_anvil(port: u16) -> Result<Self> {
        let mut rpc = Self::new()?;
        rpc.client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        rpc.loopback = Some(format!("http://127.0.0.1:{port}"));
        Ok(rpc)
    }

    async fn request(&self, body: Value) -> Result<Value> {
        #[cfg(test)]
        if let Some(f) = &self.simulation {
            return f(body);
        }
        let endpoint = RPC;
        #[cfg(test)]
        let endpoint = self.loopback.as_deref().unwrap_or(endpoint);
        let mut reply = self
            .client
            .post(endpoint)
            .json(&body)
            .send()
            .await
            .context("공식 RPC에 연결할 수 없습니다.")?
            .error_for_status()?;
        let mut buf = Vec::new();
        while let Some(chunk) = reply.chunk().await? {
            ensure!(
                buf.len() + chunk.len() <= 12 * 1024 * 1024,
                "RPC 응답이 너무 큽니다."
            );
            buf.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&buf).context("공식 RPC 응답을 읽을 수 없습니다.")
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let item = self
            .request(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .await?;
        ensure!(item["id"] == 1, "RPC 응답 번호가 다릅니다.");
        result(&item, method)
    }
    pub async fn batch(&self, calls: &[(&str, Value)]) -> Result<Vec<Value>> {
        if calls.is_empty() {
            return Ok(vec![]);
        }
        let body: Vec<_> = calls
            .iter()
            .enumerate()
            .map(|(i, (m, p))| json!({"jsonrpc":"2.0","id":i+1,"method":m,"params":p}))
            .collect();
        let reply = self.request(json!(body)).await?;
        ordered(&reply, calls)
    }
    pub async fn identity(&self) -> Result<()> {
        let v = self
            .batch(&[
                ("eth_chainId", json!([])),
                ("eth_getBlockByNumber", json!(["0x0", false])),
            ])
            .await?;
        ensure!(
            u64_value(&v[0])? == CHAIN && v[1]["hash"] == GENESIS,
            "공식 RPC의 Popcateum 메인넷 식별값이 다릅니다."
        );
        Ok(())
    }
}
#[derive(Debug)]
pub struct Rejection {
    method: String,
    code: i64,
    pub reason: Option<&'static str>,
}
impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "공식 RPC {} 오류 ({}) · {}",
            self.method,
            self.code,
            self.reason.unwrap_or("요청을 처리하지 못했습니다.")
        )
    }
}
impl std::error::Error for Rejection {}
fn result(item: &Value, method: &str) -> Result<Value> {
    ensure!(item["jsonrpc"] == "2.0", "JSON-RPC 응답 형식 오류");
    if let Some(err) = item.get("error") {
        let code = err["code"].as_i64().unwrap_or(0);
        let msg = err["message"].as_str().unwrap_or("").to_ascii_lowercase();
        let reason = match code {
            -32601 => Some("공식 RPC에서 이 메서드를 제공하지 않습니다."),
            -32602 => Some("공식 RPC가 거래 인자를 거절했습니다."),
            _ if msg.contains("insufficient funds") => {
                Some("가스 수수료를 포함한 POP 잔액이 부족합니다.")
            }
            _ if msg.contains("underpriced")
                || msg.contains("fee cap less than block base fee") =>
            {
                Some("현재 가스 가격으로 접수할 수 없습니다.")
            }
            _ if msg.contains("intrinsic gas too low") => Some("거래의 가스 한도가 부족합니다."),
            _ => None,
        };
        return Err(Rejection {
            method: method.into(),
            code,
            reason,
        }
        .into());
    }
    item.get("result")
        .cloned()
        .context("RPC 결과가 누락되었습니다.")
}
fn ordered(reply: &Value, calls: &[(&str, Value)]) -> Result<Vec<Value>> {
    let items = reply.as_array().context("공식 RPC 일괄 요청 실패")?;
    ensure!(items.len() == calls.len(), "RPC 결과 수가 다릅니다.");
    let mut out = vec![None; calls.len()];
    for item in items {
        let i = item["id"]
            .as_u64()
            .and_then(|v| v.checked_sub(1))
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v < calls.len())
            .context("RPC 응답 번호 오류")?;
        ensure!(out[i].is_none(), "중복 RPC 응답");
        out[i] = Some(result(item, calls[i].0)?);
    }
    out.into_iter()
        .map(|v| v.context("누락된 RPC 응답"))
        .collect()
}

#[tauri::command]
pub async fn pop_balances(
    state: State<'_, Desktop>,
    profile: PathBuf,
    addresses: Vec<String>,
) -> AppResult<Vec<String>> {
    mainnet(&state, &profile).await?;
    async {
        ensure!(
            addresses.len() <= 100,
            "한 번에 최대 100개 주소를 조회할 수 있습니다."
        );
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        let mut out = Vec::new();
        for chunk in addresses.chunks(20) {
            let mut calls = Vec::new();
            for a in chunk {
                let address: alloy_primitives::Address = a.parse().context("잘못된 지갑 주소")?;
                calls.push(("eth_getBalance", json!([address, "latest"])));
            }
            for v in rpc.batch(&calls).await? {
                out.push(number(&v)?.to_string());
            }
        }
        Ok(out)
    }
    .await
    .map_err(crate::message)
}
