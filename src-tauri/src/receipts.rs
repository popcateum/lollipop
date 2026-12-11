use crate::{AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use lollipop_node_manager::Role;
use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::State;

// keccak256("DepositEvent(bytes,bytes,bytes,bytes,bytes)")
const DEPOSIT_TOPIC: &str = "0x649bbc62d0e31342afea4e5cd82d4049e7e1ee912fc0889aa790803be39038c5";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DepositReceipt {
    state: ReceiptState,
    block_number: Option<u64>,
    confirmations: Option<u64>,
}

#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
enum ReceiptState {
    Unknown,
    AwaitingReceipt,
    Reverted,
    NoMatchingDeposit,
    DepositIncluded,
}

fn hex_bytes(value: &str, bytes: usize) -> Option<&str> {
    value
        .strip_prefix("0x")
        .filter(|s| s.len() == bytes * 2 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn quantity(v: &Value) -> Result<u64> {
    let hex = v
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .context("실행 RPC의 수치 형식이 잘못되었습니다.")?;
    Ok(u64::from_str_radix(hex, 16)?)
}

fn deposit_matches(log: &Value, address: &str, key_hex: &str) -> bool {
    if log["removed"].as_bool() == Some(true)
        || !log["address"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(address))
        || !log["topics"].as_array().is_some_and(|topics| {
            topics.len() == 1
                && topics[0]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(DEPOSIT_TOPIC))
        })
    {
        return false;
    }
    // All five fields are dynamic ABI bytes with lengths fixed by the deposit contract.
    let Some(data) = log["data"].as_str().and_then(|s| hex_bytes(s, 576)) else {
        return false;
    };
    let mut cursor = 5 * 32;
    let word = |at: usize| usize::from_str_radix(&data[2 * at..2 * (at + 32)], 16).ok();
    for (field, length) in [48_usize, 32, 8, 96, 8].into_iter().enumerate() {
        if word(field * 32) != Some(cursor) || word(cursor) != Some(length) {
            return false;
        }
        let start = cursor + 32;
        if field == 0 && !data[start * 2..(start + length) * 2].eq_ignore_ascii_case(key_hex) {
            return false;
        }
        cursor = start + length.next_multiple_of(32);
        if !data[(start + length) * 2..cursor * 2]
            .bytes()
            .all(|b| b == b'0')
        {
            return false;
        }
    }
    true
}

async fn rpc(http: &Client, url: &str, method: &str, params: Value) -> Result<Value> {
    let mut response = http
        .post(url)
        .json(&json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "실행 RPC 응답이 너무 큽니다."
        );
        bytes.extend_from_slice(&chunk);
    }
    let mut body: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        body["error"].is_null(),
        "실행 RPC 오류 ({method}): {}",
        body["error"]
    );
    Ok(body
        .get_mut("result")
        .context("실행 RPC 응답에 result가 없습니다.")?
        .take())
}

async fn lookup(state: &Desktop, tx_hash: &str, pubkey: &str) -> Result<DepositReceipt> {
    ensure!(
        hex_bytes(tx_hash, 32).is_some(),
        "0x로 시작하는 32바이트 거래 해시를 입력하세요."
    );
    let key_hex =
        hex_bytes(pubkey, 48).context("0x로 시작하는 48바이트 검증자 공개키를 입력하세요.")?;
    let prefs = state.settings.lock().await;
    let status = state.client(&prefs)?.status().await?;
    ensure!(
        status
            .nodes
            .iter()
            .any(|n| n.role == Role::Execution && n.running && !n.ownership_uncertain),
        "이 프로필의 실행 노드를 시작한 뒤 예치 거래를 조회하세요."
    );
    let profile = prefs.network()?;
    let url = format!("http://{}", profile.clients.execution.rpc());
    let http = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?;
    ensure!(
        quantity(&rpc(&http, &url, "eth_chainId", json!([])).await?)? == profile.chain_id,
        "실행 RPC의 체인 ID가 프로필과 다릅니다."
    );
    let receipt = rpc(&http, &url, "eth_getTransactionReceipt", json!([tx_hash])).await?;
    if receipt.is_null() {
        let tx = rpc(&http, &url, "eth_getTransactionByHash", json!([tx_hash])).await?;
        let state = if tx.is_null() {
            ReceiptState::Unknown
        } else {
            ensure!(
                tx["hash"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(tx_hash)),
                "실행 RPC가 다른 거래를 반환했습니다."
            );
            ReceiptState::AwaitingReceipt
        };
        return Ok(DepositReceipt {
            state,
            block_number: None,
            confirmations: None,
        });
    }
    ensure!(
        receipt["transactionHash"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(tx_hash)),
        "영수증의 거래 해시가 다릅니다."
    );
    let block = quantity(&receipt["blockNumber"])?;
    let hash = receipt["blockHash"]
        .as_str()
        .filter(|s| hex_bytes(s, 32).is_some())
        .context("영수증의 블록 해시가 잘못되었습니다.")?;
    let (canonical, head) = tokio::try_join!(
        rpc(
            &http,
            &url,
            "eth_getBlockByNumber",
            json!([receipt["blockNumber"], false])
        ),
        rpc(&http, &url, "eth_blockNumber", json!([]))
    )?;
    ensure!(
        canonical["hash"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(hash)),
        "영수증의 블록이 현재 체인에 없습니다. 다시 조회하세요."
    );
    let confirmations = quantity(&head)?
        .checked_sub(block)
        .and_then(|n| n.checked_add(1))
        .context("최신 블록 높이가 변경되었습니다. 다시 조회하세요.")?;
    let state = match quantity(&receipt["status"])? {
        0 => ReceiptState::Reverted,
        1 => {
            let logs = receipt["logs"]
                .as_array()
                .context("영수증에 로그 목록이 없습니다.")?;
            if block >= profile.deposit_block
                && logs
                    .iter()
                    .any(|l| deposit_matches(l, &profile.deposit_address, key_hex))
            {
                ReceiptState::DepositIncluded
            } else {
                ReceiptState::NoMatchingDeposit
            }
        }
        _ => anyhow::bail!("지원하지 않는 거래 영수증 상태입니다."),
    };
    Ok(DepositReceipt {
        state,
        block_number: Some(block),
        confirmations: Some(confirmations),
    })
}

#[tauri::command]
pub async fn get_deposit_receipt(
    state: State<'_, Desktop>,
    tx_hash: String,
    pubkey: String,
) -> AppResult<DepositReceipt> {
    tokio::time::timeout(Duration::from_secs(15), lookup(&state, &tx_hash, &pubkey))
        .await
        .map_err(|_| "예치 거래 조회 시간이 초과되었습니다.".to_string())?
        .map_err(crate::message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deposit_event_requires_matching_emitter_topic_and_abi_public_key() {
        let address = lollipop_node_manager::network::NetworkProfile::default().deposit_address;
        let key = "ab".repeat(48);
        let mut data = String::from("0x");
        for offset in [160, 256, 320, 384, 512] {
            data += &format!("{offset:064x}");
        }
        for (i, len) in [48_usize, 32, 8, 96, 8].into_iter().enumerate() {
            data += &format!("{len:064x}");
            let value = if i == 0 {
                key.clone()
            } else {
                "00".repeat(len)
            };
            data.push_str(&value);
            data += &"00".repeat(len.next_multiple_of(32) - len);
        }
        let mut log = json!({"address":address,"topics":[DEPOSIT_TOPIC],"data":data});
        assert!(deposit_matches(&log, &address, &key.to_ascii_uppercase()));
        assert!(!deposit_matches(
            &log,
            "0x0000000000000000000000000000000000000000",
            &key
        ));
        assert!(!deposit_matches(&log, &address, &"00".repeat(48)));
        log["topics"] = json!(["0x00"]);
        assert!(!deposit_matches(&log, &address, &key));
        log["topics"] = json!([DEPOSIT_TOPIC]);
        data.replace_range(2..66, &format!("{:064x}", 256));
        log["data"] = json!(data);
        assert!(!deposit_matches(&log, &address, &key));
    }
}
