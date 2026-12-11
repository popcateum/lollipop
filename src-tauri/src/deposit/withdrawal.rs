//! Mainnet EIP-7002 requests are paid and signed by the execution withdrawal address.
use super::{bytes, decode_review, fee, price};
use crate::{
    execution_wallet::connected,
    message,
    pop_rpc::{mainnet, u64_value, Rpc, CHAIN},
    AppResult, Desktop,
};
use alloy_consensus::TxLegacy;
use alloy_primitives::{keccak256, Address, Bytes, FixedBytes, TxKind, B256, U256};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tauri::State;

const BEACON: &str = "https://dataseed.popcateum.org/beacon-api/eth/v1";
const GENESIS_ROOT: &str = "0x4ac30c0a8a8e768aa9c1d22ce6cc750dccc5dd7e36d6914c98a72e2b6a93c6d8";
const CONTRACT: &str = "0x00000961Ef480Eb55e80D19ad83579A64c007002";
const CODE_HASH: &str = "0x0345a365d2f4c5975b9f1599abe0a2ee76b7a3a731bc68781bd04c84e4858f50";
type Pubkey = FixedBytes<48>;

fn dec(v: &Value) -> Result<u64> {
    Ok(v.as_str()
        .context("비콘 응답에서 수치를 확인할 수 없습니다.")?
        .parse()?)
}

async fn beacon(http: &reqwest::Client, path: &str) -> Result<Value> {
    let mut res = http
        .get(format!("{BEACON}/{path}"))
        .send()
        .await?
        .error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= 16 * 1024 * 1024,
            "비콘 응답이 너무 큽니다."
        );
        body.extend_from_slice(&chunk);
    }
    let reply: Value = serde_json::from_slice(&body)?;
    ensure!(
        !reply["data"].is_null() && reply["execution_optimistic"] != true,
        "비콘 검증이 완료된 뒤 다시 조회하세요."
    );
    Ok(reply["data"].clone())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    status: String,
    owner: Option<Address>,
    prefix: u8,
    current_epoch: u64,
    request_epoch: Option<u64>,
    exit_epoch: Option<u64>,
    withdrawable_epoch: Option<u64>,
    pending_epoch: Option<u64>,
    delay_epochs: u64,
    genesis_time: u64,
    epoch_seconds: u64,
    balance: String,
    available: String,
    can_exit: bool,
    can_partial: bool,
}

fn eligibility(
    row: &Value,
    spec: &Value,
    queue: &[Value],
    genesis_time: u64,
    slot: u64,
) -> Result<Info> {
    let v = &row["validator"];
    let credentials: B256 = v["withdrawal_credentials"]
        .as_str()
        .context("출금 자격 증명을 확인하세요.")?
        .parse()?;
    let prefix = credentials[0];
    let owner = matches!(prefix, 1 | 2).then(|| Address::from_slice(&credentials[12..]));
    let slots = dec(&spec["SLOTS_PER_EPOCH"])?;
    let seconds = dec(&spec["SECONDS_PER_SLOT"])?;
    ensure!(slots > 0 && seconds > 0, "비콘 시간 설정을 확인하세요.");
    let current_epoch = slot / slots;
    let activation = dec(&v["activation_epoch"])?;
    let request_epoch = (activation != u64::MAX)
        .then(|| -> Result<u64> {
            Ok(activation
                .checked_add(dec(&spec["SHARD_COMMITTEE_PERIOD"])?)
                .context("에폭 범위 오류")?
                .max(dec(&spec["ELECTRA_FORK_EPOCH"])?))
        })
        .transpose()?;
    let epoch = |k: &str| -> Result<Option<u64>> {
        let n = dec(&v[k])?;
        Ok((n != u64::MAX).then_some(n))
    };
    let exit_epoch = epoch("exit_epoch")?;
    let index = dec(&row["index"])?;
    let mut pending = 0u64;
    let mut pending_epoch: Option<u64> = None;
    for entry in queue {
        if dec(&entry["validator_index"])? == index {
            pending = pending
                .checked_add(dec(&entry["amount"])?)
                .context("출금 금액 범위 오류")?;
            let n = dec(&entry["withdrawable_epoch"])?;
            pending_epoch = Some(pending_epoch.map_or(n, |prev| prev.min(n)));
        }
    }
    let status = row["status"]
        .as_str()
        .context("검증자 상태를 확인하세요.")?;
    let ready = owner.is_some()
        && status == "active_ongoing"
        && exit_epoch.is_none()
        && request_epoch.is_some_and(|e| current_epoch >= e);
    let balance = dec(&row["balance"])?;
    let minimum = dec(&spec["MIN_ACTIVATION_BALANCE"])?;
    let available = if prefix == 2 && dec(&v["effective_balance"])? >= minimum {
        balance.saturating_sub(minimum).saturating_sub(pending)
    } else {
        0
    };
    Ok(Info {
        status: status.into(),
        prefix,
        owner,
        current_epoch,
        request_epoch,
        exit_epoch,
        withdrawable_epoch: epoch("withdrawable_epoch")?,
        pending_epoch,
        delay_epochs: dec(&spec["MIN_VALIDATOR_WITHDRAWABILITY_DELAY"])?,
        genesis_time,
        epoch_seconds: slots.checked_mul(seconds).context("에폭 범위 오류")?,
        balance: balance.to_string(),
        available: available.to_string(),
        can_exit: ready && pending == 0,
        can_partial: ready
            && available > 0
            && (queue.len() as u64) < dec(&spec["PENDING_PARTIAL_WITHDRAWALS_LIMIT"])?,
    })
}

async fn snapshot(key: Pubkey, rpc: &Rpc) -> Result<Info> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let genesis = beacon(&http, "beacon/genesis").await?;
    ensure!(
        genesis["genesis_validators_root"] == GENESIS_ROOT,
        "비콘 메인넷 제네시스가 일치하지 않습니다."
    );
    let sync = beacon(&http, "node/syncing").await?;
    ensure!(
        ["is_syncing", "el_offline", "is_optimistic"]
            .iter()
            .all(|k| sync[k] == false),
        "비콘 검증이 완료된 뒤 다시 조회하세요."
    );
    let spec = beacon(&http, "config/spec").await?;
    let head = beacon(&http, "beacon/headers/head").await?;
    let header = &head["header"]["message"];
    let slot = dec(&header["slot"])?;
    let base = format!("beacon/states/{slot}");
    // The public API permits the validator list for a slot, but not individual keys at that slot.
    let rows = beacon(&http, &format!("{base}/validators")).await?;
    let pubkey = key.to_string();
    let row = rows
        .as_array()
        .and_then(|items| {
            items.iter().find(|r| {
                r["validator"]["pubkey"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&pubkey))
            })
        })
        .context("비콘 체인에서 확인되지 않음")?;
    let queue = beacon(&http, &format!("{base}/pending_partial_withdrawals")).await?;
    let root = beacon(&http, &format!("{base}/root")).await?;
    let head_root: B256 = head["root"]
        .as_str()
        .context("비콘 헤드 슬롯을 확인할 수 없습니다.")?
        .parse()?;
    let block = beacon(&http, &format!("beacon/blinded_blocks/{head_root}")).await?;
    let payload = &block["message"]["body"]["execution_payload_header"];
    let number = dec(&payload["block_number"])?;
    let canonical = rpc
        .call(
            "eth_getBlockByNumber",
            json!([format!("0x{number:x}"), false]),
        )
        .await?;
    ensure!(
        canonical["hash"].is_string()
            && canonical["hash"] == payload["block_hash"]
            && root["root"].is_string()
            && root["root"] == header["state_root"],
        "체인이 재구성되었습니다. 다시 조회하세요."
    );
    eligibility(
        row,
        &spec,
        queue
            .as_array()
            .context("출금 대기열을 확인할 수 없습니다.")?,
        dec(&genesis["genesis_time"])?,
        slot,
    )
}

#[tauri::command]
pub async fn withdrawal_info(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkey: Pubkey,
) -> AppResult<Info> {
    mainnet(&state, &profile).await?;
    async {
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        snapshot(pubkey, &rpc).await
    }
    .await
    .map_err(message)
}

pub(crate) struct Review {
    id: String,
    profile: PathBuf,
    key: Pubkey,
    amount: u64,
    from: Address,
    file: String,
    tx: TxLegacy,
    created: Instant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    id: String,
    from: Address,
    to: Address,
    file_name: String,
    chain_id: u64,
    nonce: String,
    gas_price: String,
    gas_limit: String,
    value: String,
    fee: String,
    data: Bytes,
}

fn calldata(info: &Info, from: Address, key: Pubkey, amount: u64) -> Result<Bytes> {
    ensure!(
        info.owner == Some(from),
        "검증자에 등록된 출금 지갑을 연결하세요."
    );
    if amount == 0 {
        ensure!(info.can_exit, "현재 전액 종료를 요청할 수 없습니다.");
    } else {
        ensure!(
            info.can_partial && amount <= info.available.parse::<u64>()?,
            "현재 가능한 부분 출금 금액을 확인하세요."
        );
    }
    let mut data = key.to_vec();
    data.extend_from_slice(&amount.to_be_bytes());
    Ok(data.into())
}

async fn transaction(rpc: &Rpc, from: Address, key: Pubkey, amount: u64) -> Result<TxLegacy> {
    rpc.identity().await?;
    let info = snapshot(key, rpc).await?;
    let input = calldata(&info, from, key, amount)?;
    price_request(rpc, from, input).await
}

async fn price_request(rpc: &Rpc, from: Address, input: Bytes) -> Result<TxLegacy> {
    let address: Address = CONTRACT.parse()?;
    let replies = rpc
        .batch(&[
            ("eth_getCode", json!([address, "latest"])),
            ("eth_call", json!([{"to":address, "data":"0x"},"latest"])),
            ("eth_getBlockByNumber", json!(["latest", false])),
        ])
        .await?;
    ensure!(
        keccak256(bytes(&replies[0])?).to_string() == CODE_HASH
            && bytes(&replies[2]["requestsHash"])?.len() == 32,
        "출금 요청 계약을 검증할 수 없습니다."
    );
    let raw_fee = bytes(&replies[1])?;
    ensure!(
        raw_fee.len() == 32,
        "출금 요청 수수료를 확인할 수 없습니다."
    );
    let mut tx = TxLegacy {
        chain_id: Some(CHAIN),
        to: TxKind::Call(address),
        input,
        value: U256::from_be_slice(&raw_fee),
        ..Default::default()
    };
    price(rpc, from, &mut tx, &replies[2]).await?;
    Ok(tx)
}

fn account(profile: &Path) -> Result<crate::execution_wallet::Account> {
    connected(profile)?.context("검증자에 등록된 출금 지갑을 연결하세요.")
}

#[tauri::command]
pub async fn prepare_withdrawal(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkey: Pubkey,
    amount_gwei: String,
    full_exit: bool,
) -> AppResult<Quote> {
    mainnet(&state, &profile).await?;
    async {
        let amount = amount_gwei.parse::<u64>()?;
        ensure!(
            full_exit == (amount == 0),
            "출금 요청 종류와 금액을 확인하세요."
        );
        let account = account(&profile)?;
        let from = account.address.parse()?;
        let rpc = Rpc::new()?;
        let tx = transaction(&rpc, from, pubkey, amount).await?;
        check_pending(&rpc, &profile, pubkey, from, tx.nonce).await?;
        let id = uuid::Uuid::new_v4().to_string();
        let quote = Quote {
            id: id.clone(),
            from,
            to: CONTRACT.parse()?,
            chain_id: CHAIN,
            file_name: account.file_name.clone(),
            gas_price: tx.gas_price.to_string(),
            gas_limit: tx.gas_limit.to_string(),
            nonce: tx.nonce.to_string(),
            fee: fee(&tx).to_string(),
            value: tx.value.to_string(),
            data: tx.input.clone(),
        };
        *state.withdrawal_review.lock().await = Some(Review {
            id,
            profile,
            key: pubkey,
            amount,
            from,
            file: account.file_name,
            tx,
            created: Instant::now(),
        });
        Ok(quote)
    }
    .await
    .map_err(message)
}

// Persist the public hash before broadcasting so a closed window or lost RPC
// acknowledgement cannot discard the reference needed to check this request.
#[derive(Serialize, Deserialize)]
struct Attempt {
    hash: B256,
    from: Address,
    nonce: u64,
}

fn attempt_file(key: Pubkey) -> String {
    format!(".lollipop-withdrawal-{key}.json")
}

fn last_attempt(profile: &Path, key: Pubkey) -> Result<Option<Attempt>> {
    let file = attempt_file(key);
    let Some(path) =
        lollipop_node_manager::profile_path::existing(profile, Path::new(&file), false)?
    else {
        return Ok(None);
    };
    ensure!(
        std::fs::metadata(&path)?.len() <= 1024,
        "출금 기록을 확인하세요."
    );
    Ok(Some(serde_json::from_slice(&std::fs::read(path)?)?))
}

#[tauri::command]
pub async fn latest_withdrawal(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkey: Pubkey,
) -> AppResult<Option<B256>> {
    mainnet(&state, &profile).await?;
    Ok(last_attempt(&profile, pubkey)
        .map_err(message)?
        .map(|attempt| attempt.hash))
}

async fn check_pending(
    rpc: &Rpc,
    profile: &Path,
    key: Pubkey,
    from: Address,
    nonce: u64,
) -> Result<()> {
    if let Some(last) = last_attempt(profile, key)? {
        if last.from == from {
            let tx = rpc
                .call("eth_getTransactionByHash", json!([last.hash]))
                .await?;
            ensure!(
                tx.is_null() || !tx["blockNumber"].is_null(),
                "이 검증자의 이전 출금 요청이 처리 중입니다."
            );
            if tx.is_null() && nonce > last.nonce {
                let mined = rpc
                    .call("eth_getTransactionCount", json!([from, "latest"]))
                    .await?;
                ensure!(
                    u64_value(&mined)? > last.nonce,
                    "이 검증자의 이전 출금 요청이 처리 중입니다."
                );
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Submission {
    hash: B256,
    acknowledged: bool,
}

#[tauri::command]
pub async fn submit_withdrawal(
    state: State<'_, Desktop>,
    profile: PathBuf,
    id: String,
    signed: Bytes,
) -> AppResult<Submission> {
    let _guard = state.mutation.lock().await;
    mainnet(&state, &profile).await?;
    async {
        let mut lock = state.withdrawal_review.lock().await;
        ensure!(
            lock.as_ref()
                .is_some_and(|r| r.id == id && r.profile == profile),
            "출금 요청을 다시 검토하세요."
        );
        let r = lock.take().unwrap();
        drop(lock);
        ensure!(
            r.created.elapsed() < Duration::from_secs(300)
                && account(&profile)?.file_name == r.file,
            "출금 요청을 다시 검토하세요."
        );
        let hash = decode_review(&signed, &r.tx, r.from)?;
        let rpc = Rpc::new()?;
        let fresh = transaction(&rpc, r.from, r.key, r.amount).await?;
        ensure!(
            fresh.value == r.tx.value
                && fresh.nonce == r.tx.nonce
                && fresh.gas_price <= r.tx.gas_price
                && fresh.gas_limit <= r.tx.gas_limit,
            "계정 순번 또는 수수료가 변경되었습니다. 다시 검토하세요."
        );
        let balance = crate::pop_rpc::number(
            &rpc.call("eth_getBalance", json!([r.from, "pending"]))
                .await?,
        )?;
        ensure!(
            balance >= r.tx.value + fee(&r.tx),
            "잔액이 부족합니다. 거래를 다시 확인하세요."
        );
        check_pending(&rpc, &profile, r.key, r.from, fresh.nonce).await?;
        let attempt = Attempt {
            hash,
            from: r.from,
            nonce: fresh.nonce,
        };
        crate::execution_wallet::atomic_write(
            &profile,
            &attempt_file(r.key),
            &serde_json::to_vec(&attempt)?,
        )?;
        broadcast(&rpc, &signed, hash).await
    }
    .await
    .map_err(message)
}

async fn broadcast(rpc: &Rpc, signed: &Bytes, hash: B256) -> Result<Submission> {
    let acknowledged = match rpc.call("eth_sendRawTransaction", json!([signed])).await {
        Ok(v) => v.as_str().and_then(|s| s.parse::<B256>().ok()) == Some(hash),
        Err(e)
            if e.downcast_ref::<crate::pop_rpc::Rejection>()
                .is_some_and(|r| r.reason.is_some()) =>
        {
            return Err(e)
        }
        Err(_) => false,
    };
    Ok(Submission { hash, acknowledged })
}

#[tauri::command]
pub async fn withdrawal_receipt(
    state: State<'_, Desktop>,
    profile: PathBuf,
    hash: B256,
) -> AppResult<&'static str> {
    mainnet(&state, &profile).await?;
    async {
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        let r = rpc.call("eth_getTransactionReceipt", json!([hash])).await?;
        if r.is_null() {
            return Ok("unconfirmed");
        }
        ensure!(
            r["transactionHash"]
                .as_str()
                .and_then(|v| v.parse::<B256>().ok())
                == Some(hash)
                && super::is_address(&r["to"], CONTRACT),
            "출금 요청 영수증이 일치하지 않습니다."
        );
        match u64_value(&r["status"])? {
            0 => Ok("reverted"),
            1 => Ok("included"),
            _ => anyhow::bail!("지원하지 않는 거래 영수증 상태입니다."),
        }
    }
    .await
    .map_err(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(prefix: u8, slot: u64, queue: &[Value]) -> Result<Info> {
        let row = json!({"index":"7","status":"active_ongoing","balance":"50123456789","validator":{
            "withdrawal_credentials":format!("0x{prefix:02x}{}{}", "00".repeat(11),"ab".repeat(20)),
            "effective_balance":"50000000000","activation_epoch":"100","exit_epoch":u64::MAX.to_string(),"withdrawable_epoch":u64::MAX.to_string()}});
        let spec = json!({"SLOTS_PER_EPOCH":"32","SECONDS_PER_SLOT":"6","SHARD_COMMITTEE_PERIOD":"256","ELECTRA_FORK_EPOCH":"0",
            "MIN_ACTIVATION_BALANCE":"32000000000","PENDING_PARTIAL_WITHDRAWALS_LIMIT":"4","MIN_VALIDATOR_WITHDRAWABILITY_DELAY":"256"});
        eligibility(&row, &spec, queue, 1795942338, slot)
    }

    #[test]
    fn eligibility_and_signed_payload_boundaries() -> Result<()> {
        let slot = 356 * 32;
        let key = Pubkey::repeat_byte(0xaa);
        let from = Address::repeat_byte(0xab);
        let early = fixture(2, slot - 1, &[])?;
        assert_eq!(early.request_epoch, Some(356));
        assert!(early.withdrawable_epoch.is_none() && !early.can_exit && !early.can_partial);
        let legacy = fixture(1, slot, &[])?;
        assert!(legacy.can_exit && !legacy.can_partial);
        let raw = calldata(&legacy, from, key, 0)?;
        assert_eq!(raw.len(), 56);
        assert_eq!(&raw[..48], key.as_slice());
        assert_eq!(&raw[48..], &[0; 8]);
        assert!(calldata(&legacy, Address::ZERO, key, 0).is_err());
        assert!(!fixture(0, slot, &[])?.can_exit);
        let pending =
            json!({"validator_index":"7","amount":"123456789","withdrawable_epoch":"800"});
        let partial = fixture(2, slot, &[pending])?;
        assert_eq!(partial.pending_epoch, Some(800));
        assert!(!partial.can_exit && partial.can_partial);
        assert_eq!(partial.available, "18000000000");
        assert!(calldata(&partial, from, key, 0).is_err());
        assert!(calldata(&partial, from, key, 18_000_000_001).is_err());
        assert_eq!(
            &calldata(&partial, from, key, 18_000_000_000)?[48..],
            &18_000_000_000u64.to_be_bytes()
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "read-only check of a public validator against Popcateum mainnet"]
    async fn official_withdrawal_info() -> Result<()> {
        let key = std::env::var("LOLLIPOP_TEST_VALIDATOR_PUBKEY")?.parse()?;
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        let info = snapshot(key, &rpc).await?;
        assert!(info.epoch_seconds > 0 && info.current_epoch > 0);
        let code = rpc.call("eth_getCode", json!([CONTRACT, "latest"])).await?;
        assert_eq!(keccak256(bytes(&code)?).to_string(), CODE_HASH);
        assert_eq!(
            bytes(
                &rpc.call("eth_call", json!([{"to":CONTRACT,"data":"0x"},"latest"]))
                    .await?
            )?
            .len(),
            32
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a disposable loopback Anvil with the EIP-7002 predeploy"]
    async fn local_signed_withdrawal_requests() -> Result<()> {
        use alloy_consensus::{crypto::secp256k1::sign_message, SignableTransaction, TxEnvelope};
        use alloy_eips::eip2718::Encodable2718;
        let rpc = Rpc::isolated_anvil(std::env::var("LOLLIPOP_TEST_ANVIL_PORT")?.parse()?)?;
        let who = rpc.call("web3_clientVersion", json!([])).await?;
        ensure!(who
            .as_str()
            .is_some_and(|s| s.to_lowercase().contains("anvil")));
        let genesis = rpc
            .call("eth_getBlockByNumber", json!(["0x0", false]))
            .await?;
        ensure!(genesis["hash"].is_string() && genesis["hash"] != crate::pop_rpc::GENESIS);
        ensure!(u64_value(&rpc.call("eth_chainId", json!([])).await?)? == CHAIN);
        let secret = keccak256(uuid::Uuid::new_v4().as_bytes());
        let from = sign_message(secret, B256::ZERO)?.recover_address_from_prehash(&B256::ZERO)?;
        rpc.call("anvil_setBalance", json!([from, "0x100000000000000000"]))
            .await?;
        let mut info = fixture(2, 356 * 32, &[])?;
        info.owner = Some(from);
        for amount in [1_123_456_789, 0] {
            let input = calldata(&info, from, Pubkey::repeat_byte(0xcc), amount)?;
            let tx = price_request(&rpc, from, input).await?;
            let sig = sign_message(secret, tx.signature_hash())?;
            let env: TxEnvelope = tx.clone().into_signed(sig).into();
            let raw: Bytes = env.encoded_2718().into();
            let hash = decode_review(&raw, &tx, from)?;
            assert!(broadcast(&rpc, &raw, hash).await?.acknowledged);
            let receipt = rpc.call("eth_getTransactionReceipt", json!([hash])).await?;
            assert_eq!(receipt["status"], "0x1");
            assert!(super::super::is_address(&receipt["to"], CONTRACT));
        }
        Ok(())
    }
}
