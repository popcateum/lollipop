pub(super) mod tracking;
pub(crate) mod withdrawal;
use crate::{
    execution_wallet::{atomic_write, connected, Account},
    message,
    pop_rpc::{mainnet, number, u64_value, Rpc, CHAIN},
    AppResult, Desktop,
};
use alloy_consensus::{transaction::SignerRecoverable, TxEnvelope, TxLegacy};
use alloy_eips::eip2718::Decodable2718;
use alloy_primitives::{keccak256, Address, Bytes, TxKind, B256, U256};
use alloy_sol_types::{sol, SolCall, SolEvent};
use anyhow::{ensure, Context, Result};
use lollipop_key_tools::{public_deposit_file, PublicDeposit};
use lollipop_node_manager::profile_path;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tauri::State;
use tracking::{status, Status};

// Popcateum deposit-page public/network.json and the deployed BatchDepositV2 artifact.
const STANDARD: &str = "0x909ca70000000000000000000000000000000001";
const BATCH: &str = "0xB58274b42eC0e792a95dBF97a3Fdbdaa3485cE5b";
const FIRST: u64 = 8_905_000;
const BATCH_BLOCK: u64 = 9_073_545;
const FIRST_HASH: &str = "0x6daf425e50f48a5baafa733fea0742784f58e8147d72668eed8331f38e66863e";
const BATCH_HASH: &str = "0xa3aec8561d85096e4d5b2b383b829bf4ffdbabe9957e5f538093a54f17924ffe";
const DEPLOY_TX: &str = "0x1bd73d9f23a2a792a47279ab1ca7f7ea245d26e55996cbbb7696397ac0a10d94";
const STANDARD_CODE: &str = "0x6c029a231254fadb724d63be769f75eedd66362df034a3e663252b49d062a666";
const BATCH_CODE: &str = "0x9f1e530e0836b6d73b0e95f5f205f874fcff381ee22816b63978a9d770198067";
const JOURNAL: &str = ".lollipop-deposit.json";
const CONFIRMATIONS: u64 = 3;

sol! {
    struct DepositData { bytes pubkey; bytes withdrawal_credentials; bytes signature; bytes32 deposit_data_root; uint64 amount; }
    function batchDeposit(DepositData[] deposits) external payable;
    function get_deposit_count() external view returns (bytes);
    event DepositEvent(bytes pubkey, bytes withdrawal_credentials, bytes amount, bytes signature, bytes index);
}

fn h(n: u64) -> String {
    format!("0x{n:x}")
}
fn bytes(v: &Value) -> Result<Vec<u8>> {
    hex::decode(
        v.as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .context("RPC 바이트 형식 오류")?,
    )
    .context("RPC 16진수 오류")
}
fn is_address(v: &Value, expected: &str) -> bool {
    v.as_str().is_some_and(|v| v.eq_ignore_ascii_case(expected))
}
fn le(v: &[u8]) -> Result<u64> {
    Ok(u64::from_le_bytes(
        v.try_into()
            .context("예치 계약의 8바이트 수량을 확인하세요.")?,
    ))
}
async fn contracts(rpc: &Rpc) -> Result<Value> {
    rpc.identity().await?;
    let replies = rpc
        .batch(&[
            ("eth_getBlockByNumber", json!([h(FIRST), false])),
            ("eth_getBlockByNumber", json!([h(BATCH_BLOCK), false])),
            ("eth_getTransactionReceipt", json!([DEPLOY_TX])),
            ("eth_getCode", json!([STANDARD, "latest"])),
            ("eth_getCode", json!([BATCH, "latest"])),
            ("eth_getBlockByNumber", json!(["latest", false])),
        ])
        .await?;
    let receipt = &replies[2];
    let head = &replies[5];
    ensure!(
        replies[0]["hash"] == FIRST_HASH
            && replies[1]["hash"] == BATCH_HASH
            && receipt["blockHash"] == BATCH_HASH
            && u64_value(&receipt["status"])? == 1
            && u64_value(&receipt["blockNumber"])? == BATCH_BLOCK
            && is_address(&receipt["contractAddress"], BATCH)
            && keccak256(bytes(&replies[3])?).to_string() == STANDARD_CODE
            && keccak256(bytes(&replies[4])?).to_string() == BATCH_CODE,
        "공식 예치 계약의 배포 이력 또는 코드가 일치하지 않습니다."
    );
    ensure!(
        u64_value(&head["number"])? >= BATCH_BLOCK + CONFIRMATIONS - 1
            && bytes(&head["requestsHash"])?.len() == 32,
        "공식 RPC에서 Prague 이후 블록을 확인할 수 없습니다."
    );
    Ok(head.clone())
}

#[derive(Clone, Deserialize, Serialize)]
struct Snapshot {
    height: u64,
    hash: B256,
    count: u64,
}
async fn history(
    rpc: &Rpc,
    head: &Value,
    previous: Option<&Snapshot>,
    keys: &BTreeSet<String>,
) -> Result<Snapshot> {
    let height = u64_value(&head["number"])?;
    let hash: B256 = head["hash"].as_str().context("블록 해시 누락")?.parse()?;
    let (mut start, mut count) = (FIRST, 0);
    if let Some(prev) = previous {
        let known = rpc
            .call("eth_getBlockByNumber", json!([h(prev.height), false]))
            .await?;
        ensure!(
            height >= prev.height && known["hash"] == json!(prev.hash),
            "체인이 재구성되었습니다. 거래를 다시 검토하세요."
        );
        start = prev.height + 1;
        count = prev.count;
    }
    while start <= height {
        let mut ranges = Vec::new();
        while start <= height && ranges.len() < 12 {
            let end = (start + 999).min(height);
            ranges.push(("eth_getLogs",json!([{"address":STANDARD,"topics":[DepositEvent::SIGNATURE_HASH],"fromBlock":h(start),"toBlock":h(end)}])));
            start = end + 1;
        }
        for range in rpc.batch(&ranges).await? {
            for log in range.as_array().context("예치 로그 응답 오류")? {
                let record = event(log)?;
                let pubkey = record.pubkey;
                let index = record.index;
                ensure!(index == count, "예치 이력이 누락되거나 중복되었습니다.");
                ensure!(
                    !keys.contains(&pubkey),
                    "이미 예치한 검증자입니다. 선택에서 제외하세요. 0x{pubkey}"
                );
                count += 1;
            }
        }
    }
    let result=rpc.batch(&[("eth_call",json!([{"to":STANDARD,"data":format!("0x{}",hex::encode(get_deposit_countCall::SELECTOR))},h(height)])),("eth_getBlockByNumber",json!([h(height),false]))]).await?;
    let contract_count = get_deposit_countCall::abi_decode_returns_validate(&bytes(&result[0])?)?;
    ensure!(
        count == le(&contract_count)? && result[1]["hash"] == json!(hash),
        "예치 이력 또는 기준 블록이 변경되었습니다. 다시 조회하세요."
    );
    Ok(Snapshot {
        height,
        hash,
        count,
    })
}

struct ChainDeposit {
    pubkey: String,
    credentials: String,
    amount: u64,
    signature: String,
    index: u64,
}
fn event(log: &Value) -> Result<ChainDeposit> {
    ensure!(
        is_address(&log["address"], STANDARD)
            && log["removed"] != true
            && log["topics"] == json!([DepositEvent::SIGNATURE_HASH]),
        "예치 로그 식별 오류"
    );
    let (key, cred, amount, sig, idx) =
        DepositEvent::abi_decode_data_validate(&bytes(&log["data"])?)?;
    ensure!(
        key.len() == 48 && cred.len() == 32 && sig.len() == 96,
        "예치 로그 길이 오류"
    );
    Ok(ChainDeposit {
        pubkey: hex::encode(key),
        credentials: hex::encode(cred),
        amount: le(&amount)?,
        signature: hex::encode(sig),
        index: le(&idx)?,
    })
}

fn transaction(rows: &[PublicDeposit]) -> Result<TxLegacy> {
    ensure!(
        (1..=100).contains(&rows.len()),
        "거래당 1~100개 검증자를 선택하세요."
    );
    let mut items = Vec::new();
    let mut total = U256::ZERO;
    for r in rows {
        items.push(DepositData {
            pubkey: hex::decode(&r.pubkey)?.into(),
            withdrawal_credentials: hex::decode(&r.withdrawal_credentials)?.into(),
            signature: hex::decode(&r.signature)?.into(),
            deposit_data_root: r.deposit_data_root.parse()?,
            amount: r.amount,
        });
        total += U256::from(r.amount) * U256::from(1_000_000_000u64);
    }
    Ok(TxLegacy {
        chain_id: Some(CHAIN),
        to: TxKind::Call(BATCH.parse()?),
        value: total,
        input: batchDepositCall { deposits: items }.abi_encode().into(),
        ..Default::default()
    })
}

async fn price(rpc: &Rpc, from: Address, tx: &mut TxLegacy, head: &Value) -> Result<()> {
    let data = rpc
        .batch(&[
            ("eth_getBalance", json!([from, "pending"])),
            ("eth_getTransactionCount", json!([from, "pending"])),
            ("eth_gasPrice", json!([])),
        ])
        .await?;
    let balance = number(&data[0])?;
    ensure!(balance >= tx.value, "거래 금액을 지불할 POP가 부족합니다.");
    tx.nonce = u64_value(&data[1])?;
    tx.gas_price = number(&data[2])?.try_into()?;
    let estimate = rpc
        .call(
            "eth_estimateGas",
            json!([{"from":from,"to":tx.to.to(),"value":format!("{:#x}",tx.value),"data":&tx.input}]),
        )
        .await?;
    let limit = (u128::from(u64_value(&estimate)?) * 120).div_ceil(100);
    ensure!(
        limit > 0
            && limit <= 16_777_216
            && limit <= u128::from(u64_value(&head["gasLimit"])?) * 9 / 10,
        "거래 가스 한도를 초과합니다. 검증자를 더 적게 선택하세요."
    );
    tx.gas_limit = limit as u64;
    ensure!(
        balance >= tx.value + fee(tx),
        "거래 금액과 최대 수수료를 지불할 POP가 부족합니다."
    );
    Ok(())
}
fn fee(tx: &TxLegacy) -> U256 {
    U256::from(tx.gas_limit) * U256::from(tx.gas_price)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    id: String,
    from: Address,
    file_name: String,
    to: String,
    chain_id: u64,
    nonce: String,
    gas_limit: String,
    gas_price: String,
    value: String,
    fee: String,
    data: Bytes,
    rows: Vec<PublicDeposit>,
}
pub(super) struct Review {
    id: String,
    profile: PathBuf,
    file_name: String,
    from: Address,
    tx: TxLegacy,
    snapshot: Snapshot,
    rows: Vec<PublicDeposit>,
    created: Instant,
}

async fn read_file(path: PathBuf, net: String) -> AppResult<Vec<PublicDeposit>> {
    tauri::async_runtime::spawn_blocking(move || public_deposit_file(&path, &net))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}
#[tauri::command]
pub async fn read_deposit_file(
    state: State<'_, Desktop>,
    profile: PathBuf,
    path: PathBuf,
) -> AppResult<Vec<PublicDeposit>> {
    let net = mainnet(&state, &profile).await?;
    read_file(path, net).await
}
fn payer(profile: &Path) -> Result<Account> {
    connected(profile)?.context("지갑 탭에서 예치금을 보낼 계정을 연결하세요.")
}
#[derive(Serialize, Deserialize)]
struct DepositIntent {
    hash: B256,
    from: Address,
    nonce: u64,
    rows: Vec<PublicDeposit>,
    #[serde(default)]
    rejected: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    #[serde(default)]
    history_removed: bool,
    // Flattening preserves the existing on-disk journal.
    #[serde(flatten)]
    intent: DepositIntent,
    raw: Bytes,
    snapshot: Snapshot,
}

fn verify_saved(p: &Pending) -> Result<()> {
    let mut data = p.raw.as_ref();
    let envelope = TxEnvelope::decode_2718(&mut data)?;
    let tx = envelope
        .as_legacy()
        .context("예치 기록의 거래 유형 오류")?
        .tx();
    let mut expected = transaction(&p.intent.rows)?;
    expected.nonce = p.intent.nonce;
    expected.gas_limit = tx.gas_limit;
    expected.gas_price = tx.gas_price;
    ensure!(
        decode_review(&p.raw, &expected, p.intent.from)? == p.intent.hash,
        "저장된 예치 거래가 서명과 다릅니다."
    );
    Ok(())
}
fn journal(profile: &Path) -> Result<Option<Pending>> {
    let Some(path) = profile_path::existing(profile, Path::new(JOURNAL), false)? else {
        return Ok(None);
    };
    ensure!(
        fs::metadata(&path)?.len() <= 1024 * 1024,
        "예치 거래 기록이 너무 큽니다."
    );
    let pending = serde_json::from_slice(&fs::read(path)?)?;
    verify_saved(&pending)?;
    Ok(Some(pending))
}

#[tauri::command]
pub async fn prepare_wallet_deposit(
    state: State<'_, Desktop>,
    profile: PathBuf,
    path: PathBuf,
    pubkeys: Vec<String>,
) -> AppResult<Quote> {
    let net = mainnet(&state, &profile).await?;
    let file = read_file(path, net).await?;
    async {
        let keys: BTreeSet<_> = pubkeys.iter().cloned().collect();
        ensure!(
            keys.len() == pubkeys.len() && (1..=100).contains(&keys.len()),
            "거래당 서로 다른 검증자 1~100개를 선택하세요."
        );
        let rows: Vec<_> = file
            .into_iter()
            .filter(|r| keys.contains(&r.pubkey))
            .collect();
        ensure!(
            rows.len() == keys.len(),
            "공개 예치 파일이 변경되었습니다. 파일을 다시 불러오세요."
        );
        let account = payer(&profile)?;
        let from = account.address.parse()?;
        let rpc = Rpc::new()?;
        let head = contracts(&rpc).await?;
        if let Some(p) = journal(&profile)? {
            ensure!(
                status(&rpc, &p.intent).await?.finalized(),
                "기존 예치 거래의 확인을 기다려 주세요."
            );
        }
        let mut tx = transaction(&rows)?;
        price(&rpc, from, &mut tx, &head).await?;
        let snapshot = history(&rpc, &head, None, &keys).await?;
        let id = uuid::Uuid::new_v4().to_string();
        let quote = Quote {
            id: id.clone(),
            file_name: account.file_name.clone(),
            from,
            to: BATCH.into(),
            chain_id: CHAIN,
            nonce: tx.nonce.to_string(),
            gas_limit: tx.gas_limit.to_string(),
            gas_price: tx.gas_price.to_string(),
            value: tx.value.to_string(),
            fee: fee(&tx).to_string(),
            data: tx.input.clone(),
            rows: rows.clone(),
        };
        *state.deposit_review.lock().await = Some(Review {
            id,
            profile,
            file_name: account.file_name,
            from,
            tx,
            snapshot,
            rows,
            created: Instant::now(),
        });
        Ok(quote)
    }
    .await
    .map_err(message)
}

fn decode_review(raw: &Bytes, tx: &TxLegacy, from: Address) -> Result<B256> {
    ensure!(raw.len() <= 160 * 1024, "서명된 거래가 너무 큽니다.");
    let mut input = raw.as_ref();
    let envelope = TxEnvelope::decode_2718(&mut input).context("서명된 거래 형식 오류")?;
    ensure!(
        input.is_empty()
            && envelope.as_legacy().is_some_and(|s| s.tx() == tx)
            && envelope.recover_signer()? == from,
        "서명한 계정 또는 거래 내용이 검토한 요청과 다릅니다."
    );
    let hash = keccak256(raw);
    ensure!(
        envelope.tx_hash() == &hash,
        "정규 거래 인코딩을 확인하세요."
    );
    Ok(hash)
}

async fn broadcast(rpc: &Rpc, p: &mut Pending, first_attempt: Option<&Path>) -> Result<Status> {
    let mut result = Status::new(&p.intent, "pending");
    let reply = rpc.call("eth_sendRawTransaction", json!([&p.raw])).await;
    match reply {
        Ok(value) if value == json!(p.intent.hash) => return Ok(result),
        Err(error) => {
            let rejection = error.downcast_ref::<crate::pop_rpc::Rejection>();
            if let (Some(profile), Some(_)) = (first_attempt, rejection.and_then(|r| r.reason)) {
                result.state = "rejected";
                result.detail = format!("{error} 예치 거래를 다시 검토하세요.");
                p.intent.rejected = Some(result.detail.clone());
                atomic_write(profile, JOURNAL, &serde_json::to_vec(p)?)?;
                return Ok(result);
            }
        }
        _ => (),
    }
    result.state = "unseen";
    result.detail = "공식 RPC의 접수 여부를 확인할 수 없습니다. 이 해시로 확인하거나 같은 거래를 다시 전송하세요.".into();
    Ok(result)
}
#[tauri::command]
pub async fn submit_wallet_deposit(
    state: State<'_, Desktop>,
    profile: PathBuf,
    id: String,
    signed: Bytes,
) -> AppResult<Status> {
    let _guard = state.mutation.lock().await;
    mainnet(&state, &profile).await?;
    async {
        let mut review = state.deposit_review.lock().await;
        let r = review
            .as_ref()
            .filter(|r| {
                r.id == id && r.profile == profile && r.created.elapsed() < Duration::from_secs(300)
            })
            .context("검토 시간이 만료되었거나 프로필이 변경되었습니다. 거래를 다시 준비하세요.")?;
        ensure!(
            payer(&profile)?.file_name == r.file_name,
            "연결된 계정이 변경되었습니다. 다시 검토하세요."
        );
        let hash = decode_review(&signed, &r.tx, r.from)?;
        let rpc = Rpc::new()?;
        let head = contracts(&rpc).await?;
        let previous = journal(&profile)?;
        if let Some(p) = &previous {
            ensure!(
                status(&rpc, &p.intent).await?.finalized(),
                "기존 예치 거래가 처리 중입니다."
            );
        }
        let mut fresh = r.tx.clone();
        price(&rpc, r.from, &mut fresh, &head).await?;
        ensure!(
            fresh.nonce == r.tx.nonce
                && fresh.gas_limit <= r.tx.gas_limit
                && fresh.gas_price <= r.tx.gas_price,
            "계정 순번 또는 수수료가 변경되었습니다. 다시 검토하세요."
        );
        let bal = number(
            &rpc.call("eth_getBalance", json!([r.from, "pending"]))
                .await?,
        )?;
        ensure!(
            bal >= r.tx.value + fee(&r.tx),
            "잔액이 부족합니다. 거래를 다시 확인하세요."
        );
        let keys = r.rows.iter().map(|v| v.pubkey.clone()).collect();
        let snapshot = history(&rpc, &head, Some(&r.snapshot), &keys).await?;
        let mut p = Pending {
            history_removed: false,
            intent: DepositIntent {
                hash,
                from: r.from,
                nonce: r.tx.nonce,
                rows: r.rows.clone(),
                rejected: None,
            },
            raw: signed,
            snapshot,
        };
        tracking::record_submission(&profile, previous.as_ref(), &p)?;
        *review = None;
        drop(review);
        broadcast(&rpc, &mut p, Some(&profile)).await
    }
    .await
    .map_err(message)
}
#[tauri::command]
pub async fn wallet_deposit_status(
    state: State<'_, Desktop>,
    profile: PathBuf,
) -> AppResult<Option<Status>> {
    mainnet(&state, &profile).await?;
    async {
        let Some(p) = journal(&profile)? else {
            return Ok(None);
        };
        let rpc = Rpc::new()?;
        let result = async {
            rpc.identity().await?;
            status(&rpc, &p.intent).await
        }
        .await;
        Ok(Some(result.unwrap_or_else(|e| {
            let mut s = Status::new(&p.intent, "unknown");
            s.detail = format!("영수증 조회 실패 · {e}");
            s
        })))
    }
    .await
    .map_err(message)
}
#[tauri::command]
pub async fn retry_wallet_deposit(
    state: State<'_, Desktop>,
    profile: PathBuf,
    hash: B256,
) -> AppResult<Status> {
    let _guard = state.mutation.lock().await;
    mainnet(&state, &profile).await?;
    async {
        let mut p = journal(&profile)?.context("재전송할 예치 거래가 없습니다.")?;
        ensure!(
            p.intent.hash == hash
                && keccak256(&p.raw) == hash
                && payer(&profile)?.address.parse::<Address>()? == p.intent.from,
            "거래 해시 또는 연결 계정이 다릅니다."
        );
        let rpc = Rpc::new()?;
        let head = contracts(&rpc).await?;
        let current = status(&rpc, &p.intent).await?;
        if current.state != "unseen"
            || !rpc
                .call("eth_getTransactionByHash", json!([p.intent.hash]))
                .await?
                .is_null()
        {
            return Ok(current);
        }
        ensure!(
            u64_value(
                &rpc.call("eth_getTransactionCount", json!([p.intent.from, "pending"]))
                    .await?
            )? == p.intent.nonce,
            "계정 순번이 변경되어 재전송을 보류했습니다."
        );
        let keys = p.intent.rows.iter().map(|r| r.pubkey.clone()).collect();
        history(&rpc, &head, Some(&p.snapshot), &keys).await?;
        broadcast(&rpc, &mut p, None).await
    }
    .await
    .map_err(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> Vec<PublicDeposit> {
        serde_json::from_str(include_str!(
            "../../crates/key-tools/tests/fixtures/popcateum-deposits.json"
        ))
        .unwrap()
    }

    #[test]
    fn signature_binds_sender_chain_destination_calldata_and_exact_wei() -> Result<()> {
        use alloy_consensus::{crypto::secp256k1::sign_message, SignableTransaction};
        use alloy_eips::eip2718::Encodable2718;
        let rows = fixtures();
        let tx = transaction(&rows)?;
        assert_eq!(tx.value, U256::from(80_123_456_789_000_000_000u128));
        // ethers Interface(batch-v2.json) from Popcateum deposit-page, on the same public fixture.
        assert_eq!(
            keccak256(&tx.input).to_string(),
            "0x9a8d06926648b4d1d220bdf73706a9033c18000256f37532bd3865936b3dfb6f"
        );
        let call = batchDepositCall::abi_decode_validate(&tx.input)?;
        assert_eq!(call.deposits[1].amount, 48_123_456_789);
        assert_eq!(
            call.deposits[0].pubkey.as_ref(),
            hex::decode(&rows[0].pubkey)?
        );
        let hash = tx.signature_hash();
        let signature = sign_message(B256::repeat_byte(0x12), hash)?;
        let from = signature.recover_address_from_prehash(&hash)?;
        let envelope: TxEnvelope = tx.clone().into_signed(signature).into();
        let raw: Bytes = envelope.encoded_2718().into();
        assert_eq!(decode_review(&raw, &tx, from)?, *envelope.tx_hash());
        for field in 0..6 {
            let mut altered = tx.clone();
            match field {
                0 => altered.chain_id = Some(1),
                1 => altered.value += U256::from(1),
                2 => altered.nonce += 1,
                3 => altered.to = TxKind::Call(Address::ZERO),
                4 => altered.gas_price += 1,
                _ => altered.input = Bytes::new(),
            }
            assert!(decode_review(&raw, &altered, from).is_err());
        }
        assert!(decode_review(&raw, &tx, Address::ZERO).is_err());
        Ok(())
    }
    fn simulated(handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> Result<Rpc> {
        Rpc::simulated(move |body| {
            let one = |v: &Value| json!({"id":v["id"],"jsonrpc":"2.0","result":handler(v["method"].as_str().unwrap(),&v["params"])});
            Ok(match body.as_array() {
                Some(batch) => json!(batch.iter().rev().map(one).collect::<Vec<_>>()),
                None => one(&body),
            })
        })
    }
    fn event_log(row: &PublicDeposit, index: u64) -> Result<Value> {
        let event = DepositEvent {
            pubkey: hex::decode(&row.pubkey)?.into(),
            withdrawal_credentials: hex::decode(&row.withdrawal_credentials)?.into(),
            signature: hex::decode(&row.signature)?.into(),
            amount: row.amount.to_le_bytes().to_vec().into(),
            index: index.to_le_bytes().to_vec().into(),
        };
        Ok(
            json!({"address":STANDARD,"topics":[DepositEvent::SIGNATURE_HASH],"data":Bytes::from(event.encode_data())}),
        )
    }
    fn signed_pending() -> Result<Pending> {
        signed_pending_with_nonce(0)
    }
    fn signed_pending_with_nonce(nonce: u64) -> Result<Pending> {
        use alloy_consensus::{crypto::secp256k1::sign_message, SignableTransaction};
        use alloy_eips::eip2718::Encodable2718;
        let rows = fixtures();
        let mut tx = transaction(&rows)?;
        tx.nonce = nonce;
        let signing_hash = tx.signature_hash();
        let sig = sign_message(B256::repeat_byte(9), signing_hash)?;
        let from = sig.recover_address_from_prehash(&signing_hash)?;
        let envelope: TxEnvelope = tx.into_signed(sig).into();
        Ok(Pending {
            history_removed: false,
            intent: DepositIntent {
                hash: *envelope.tx_hash(),
                from,
                nonce,
                rows,
                rejected: None,
            },
            raw: envelope.encoded_2718().into(),
            snapshot: Snapshot {
                height: FIRST,
                hash: B256::repeat_byte(1),
                count: 0,
            },
        })
    }
    #[tokio::test]
    async fn deposit_history_requires_complete_canonical_logs_and_excludes_existing_keys(
    ) -> Result<()> {
        let rows = fixtures();
        let log = event_log(&rows[0], 0)?;
        let head = json!({"number":h(FIRST),"hash":B256::repeat_byte(1)});
        let run = |count: u64| {
            let log = log.clone();
            let block = head.clone();
            simulated(move |m, _| match m {
                "eth_getLogs" => json!([log]),
                "eth_call" => json!(Bytes::from(get_deposit_countCall::abi_encode_returns(
                    &count.to_le_bytes().to_vec().into()
                ))),
                "eth_getBlockByNumber" => block.clone(),
                _ => panic!("unexpected test request"),
            })
        };
        let good = run(1)?;
        let snap = history(
            &good,
            &head,
            None,
            &BTreeSet::from([rows[1].pubkey.clone()]),
        )
        .await?;
        assert_eq!(snap.count, 1);
        assert!(history(
            &good,
            &head,
            None,
            &BTreeSet::from([rows[0].pubkey.clone()])
        )
        .await
        .is_err());
        assert!(history(&run(2)?, &head, None, &BTreeSet::new())
            .await
            .is_err());
        let stale = Snapshot {
            hash: B256::ZERO,
            ..snap
        };
        assert!(history(&good, &head, Some(&stale), &BTreeSet::new())
            .await
            .is_err());
        Ok(())
    }
    #[tokio::test]
    async fn records_broadcast_and_verifies_each_deposit_in_receipt() -> Result<()> {
        let mut p = signed_pending()?;
        let log: Vec<_> = p
            .intent
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| event_log(r, i as u64))
            .collect::<Result<_>>()?;
        let dir = tempfile::tempdir()?;
        atomic_write(dir.path(), JOURNAL, &serde_json::to_vec(&p)?)?;
        let mut recovered = journal(dir.path())?.unwrap();
        let hash = p.intent.hash;
        let raw = p.raw.clone();
        let send = simulated(move |m, params| {
            assert_eq!(m, "eth_sendRawTransaction");
            assert_eq!(params, &json!([raw]));
            json!(hash)
        })?;
        assert_eq!(
            broadcast(&send, &mut recovered, None).await?.hash,
            p.intent.hash
        );
        let receipt = json!({"transactionHash":p.intent.hash,"blockHash":B256::repeat_byte(7),"from":p.intent.from,"to":BATCH,
            "blockNumber":"0x10","status":"0x1","logs":log});
        let chain = |rec: Value, n: u64| {
            simulated(move |m, _| match m {
                "eth_getTransactionReceipt" => rec.clone(),
                "eth_getTransactionByHash" => Value::Null,
                "eth_getBlockByNumber" => json!({"hash":B256::repeat_byte(7)}),
                "eth_blockNumber" => json!(h(n)),
                "eth_getTransactionCount" => json!("0x0"),
                _ => panic!("unexpected test request"),
            })
        };
        assert_eq!(
            status(&chain(Value::Null, 16)?, &p.intent).await?.state,
            "unseen"
        );
        assert_eq!(
            status(&chain(receipt.clone(), 16)?, &p.intent).await?.state,
            "included"
        );
        assert_eq!(
            status(&chain(receipt.clone(), 18)?, &p.intent).await?.state,
            "confirmed"
        );
        let mut wrong = receipt;
        wrong["logs"] = json!([]);
        assert!(status(&chain(wrong.clone(), 18)?, &p.intent).await.is_err());
        wrong["status"] = json!("0x0");
        assert_eq!(
            status(&chain(wrong, 18)?, &p.intent).await?.state,
            "reverted"
        );
        let ambiguous = Rpc::simulated(|_| anyhow::bail!("transport unavailable"))?;
        assert_eq!(
            broadcast(&ambiguous, &mut p, Some(dir.path())).await?.state,
            "unseen"
        );
        let refusal = Rpc::simulated(|v| {
            Ok(
                json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32000,"message":"insufficient funds"}}),
            )
        })?;
        assert_eq!(
            broadcast(&refusal, &mut p, Some(dir.path())).await?.state,
            "rejected"
        );
        assert!(journal(dir.path())?.unwrap().intent.rejected.is_some());
        p.intent.rows[0].amount += 1;
        assert!(verify_saved(&p).is_err());
        Ok(())
    }

    #[test]
    fn previous_journal_and_new_submissions_keep_public_history() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let first = signed_pending_with_nonce(1)?;
        let second = signed_pending_with_nonce(2)?;
        let original = json!({"hash":first.intent.hash,"from":first.intent.from,"nonce":first.intent.nonce,
            "raw":first.raw,"rows":first.intent.rows,"snapshot":first.snapshot});
        atomic_write(profile.path(), JOURNAL, &serde_json::to_vec(&original)?)?;
        let old = journal(profile.path())?.unwrap();
        assert_eq!(tracking::history_hashes(profile.path())?, [old.intent.hash]);
        tracking::record_submission(profile.path(), Some(&old), &second)?;
        assert_eq!(
            tracking::history_hashes(profile.path())?,
            [second.intent.hash, first.intent.hash]
        );
        assert_eq!(
            tracking::stored_intent(profile.path(), first.intent.hash)?
                .unwrap()
                .nonce,
            1
        );
        assert!(tracking::stored_intent(profile.path(), B256::ZERO)?.is_none());
        let path = profile
            .path()
            .join(".lollipop-deposit-history")
            .join(format!("{}.json", first.intent.hash));
        let archived: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert!(archived.get("raw").is_none());
        // Repeating the archive write after an interruption leaves one record per transaction.
        tracking::record_submission(profile.path(), Some(&old), &second)?;
        assert_eq!(tracking::history_hashes(profile.path())?.len(), 2);
        assert_eq!(
            tracking::remove_history(profile.path(), &[first.intent.hash])?,
            [second.intent.hash]
        );
        assert!(tracking::remove_history(profile.path(), &[second.intent.hash])?.is_empty());
        let removed = journal(profile.path())?.unwrap();
        assert_eq!(removed.raw, second.raw);
        let third = signed_pending_with_nonce(3)?;
        tracking::record_submission(profile.path(), Some(&removed), &third)?;
        assert_eq!(
            tracking::history_hashes(profile.path())?,
            [third.intent.hash]
        );
        assert!(tracking::stored_intent(profile.path(), second.intent.hash)?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn hash_lookup_distinguishes_deposit_calls_events_and_reorgs() -> Result<()> {
        let p = signed_pending()?;
        let tx = transaction(&p.intent.rows)?;
        let hash = p.intent.hash;
        let block = B256::repeat_byte(7);
        let body = json!({"hash":hash,"to":BATCH,"from":p.intent.from,"input":tx.input,
            "chainId":"0x4bd","value":format!("{:#x}",tx.value),"nonce":"0x0"});
        let logs: Vec<_> = p
            .intent
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| event_log(r, 70 + i as u64))
            .collect::<Result<_>>()?;
        let mined = json!({"transactionHash":hash,"blockHash":block,"blockNumber":"0x10","from":p.intent.from,"to":BATCH,
            "status":"0x1","gasUsed":"0x5208","effectiveGasPrice":"0x4","logs":logs});
        let chain = |tx: Value, receipt: Value, canonical: B256, head: u64| {
            simulated(move |m, _| match m {
                "eth_getTransactionByHash" => tx.clone(),
                "eth_getTransactionReceipt" => receipt.clone(),
                "eth_getBlockByNumber" => json!({"hash":canonical,"number":"0x10"}),
                "eth_blockNumber" => json!(h(head)),
                _ => panic!("unexpected test RPC"),
            })
        };
        let read = |tx, receipt, canonical, head| async move {
            let rpc = chain(tx, receipt, canonical, head)?;
            tracking::lookup(&rpc, hash, None).await
        };
        assert!(matches!(
            read(Value::Null, Value::Null, block, 18).await?,
            tracking::Lookup::NotFound
        ));
        let mut transfer = body.clone();
        transfer["to"] = json!(Address::ZERO);
        transfer["input"] = json!("0x");
        assert!(matches!(
            read(transfer.clone(), Value::Null, block, 18).await?,
            tracking::Lookup::NotDeposit
        ));
        let tracking::Lookup::Found { status: pending } =
            read(body.clone(), Value::Null, block, 18).await?
        else {
            panic!("deposit not recognized")
        };
        assert_eq!(pending.state, "pending");
        let tracking::Lookup::Found { status: done } =
            read(body.clone(), mined.clone(), block, 18).await?
        else {
            panic!("deposit not recognized")
        };
        let visible = serde_json::to_value(done)?;
        assert_eq!(visible["blockNumber"], 16);
        assert_eq!(visible["confirmations"], 3);
        assert_eq!(visible["feeWei"], "84000");
        assert_eq!(visible["entries"][0]["depositIndex"], "70");
        assert_eq!(visible["entries"][1]["amountGwei"], "48123456789");
        assert!(read(body.clone(), mined.clone(), B256::ZERO, 18)
            .await
            .is_err());
        let mut wrong = mined.clone();
        wrong["logs"][0]["transactionHash"] = json!(B256::ZERO);
        assert!(read(body.clone(), wrong, block, 18).await.is_err());
        let mut failed = mined.clone();
        failed["status"] = json!("0x0");
        failed["logs"] = json!([]);
        let tracking::Lookup::Found { status: failed } =
            read(body.clone(), failed, block, 16).await?
        else {
            panic!("missing failure")
        };
        assert_eq!(failed.state, "reverting");
        assert!(!failed.finalized());
        let mut unrelated = mined.clone();
        unrelated["to"] = transfer["to"].clone();
        unrelated["logs"] = json!([]);
        assert!(matches!(
            read(transfer.clone(), unrelated.clone(), block, 18).await?,
            tracking::Lookup::NotDeposit
        ));
        unrelated["logs"] = mined["logs"].clone();
        // A contract wallet can forward its own balance while the outer transaction has zero value.
        transfer["value"] = json!("0x0");
        let tracking::Lookup::Found { status: routed } =
            read(transfer, unrelated, block, 18).await?
        else {
            panic!("missing forwarded deposit")
        };
        assert_eq!(serde_json::to_value(routed)?["value"], visible["value"]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "read-only lookup of a public historical mainnet deposit"]
    async fn official_historical_deposit_by_hash() -> Result<()> {
        let hash =
            "0x3a792a73e1d48f855ca45cd56e6ca1e44e6813272ee2b7b7d37e6f2c7130531d".parse::<B256>()?;
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        let tracking::Lookup::Found { status } = tracking::lookup(&rpc, hash, None).await? else {
            anyhow::bail!("missing historical deposit")
        };
        let result = serde_json::to_value(status)?;
        ensure!(
            result["state"] == "confirmed"
                && result["blockNumber"] == 8938624
                && result["entries"].as_array().is_some_and(|v| v.len() == 64)
        );
        Ok(())
    }
    #[tokio::test]
    #[ignore = "requires an isolated local Anvil with Popcateum deposit runtimes"]
    async fn isolated_evm_deposit_submission_and_confirmation() -> Result<()> {
        use alloy_consensus::{crypto::secp256k1::sign_message, SignableTransaction};
        use alloy_eips::eip2718::Encodable2718;
        let port = std::env::var("LOLLIPOP_TEST_ANVIL_PORT")?.parse::<u16>()?;
        let rpc = Rpc::isolated_anvil(port)?;
        let who = rpc.call("web3_clientVersion", json!([])).await?;
        ensure!(
            who.as_str()
                .is_some_and(|v| v.to_lowercase().contains("anvil")),
            "expected local Anvil"
        );
        let genesis = rpc
            .call("eth_getBlockByNumber", json!(["0x0", false]))
            .await?;
        ensure!(
            genesis["hash"].is_string() && genesis["hash"] != crate::pop_rpc::GENESIS,
            "expected disposable genesis"
        );
        ensure!(u64_value(&rpc.call("eth_chainId", json!([])).await?)? == CHAIN);
        for (addr, expected) in [(STANDARD, STANDARD_CODE), (BATCH, BATCH_CODE)] {
            ensure!(
                keccak256(bytes(
                    &rpc.call("eth_getCode", json!([addr, "latest"])).await?
                )?)
                .to_string()
                    == expected
            );
        }
        let dir = tempfile::tempdir()?;
        let head = rpc
            .call("eth_getBlockByNumber", json!(["latest", false]))
            .await?;
        let rows = fixtures();
        let snapshot = history(
            &rpc,
            &head,
            None,
            &rows.iter().map(|r| r.pubkey.clone()).collect(),
        )
        .await?;
        let secret = keccak256(uuid::Uuid::new_v4().as_bytes());
        let from = sign_message(secret, B256::ZERO)?.recover_address_from_prehash(&B256::ZERO)?;
        rpc.call("anvil_setBalance", json!([from, "0xd3c21bcecceda1000000"]))
            .await?;
        let mut tx = transaction(&rows)?;
        price(&rpc, from, &mut tx, &head).await?;
        let sig = sign_message(secret, tx.signature_hash())?;
        let signed: TxEnvelope = tx.clone().into_signed(sig).into();
        let raw: Bytes = signed.encoded_2718().into();
        let hash = decode_review(&raw, &tx, from)?;
        let mut p = Pending {
            history_removed: false,
            intent: DepositIntent {
                hash,
                from,
                rows,
                nonce: tx.nonce,
                rejected: None,
            },
            raw,
            snapshot,
        };
        tracking::record_submission(dir.path(), None, &p)?;
        rpc.call("evm_setAutomine", json!([false])).await?;
        ensure!(broadcast(&rpc, &mut p, Some(dir.path())).await?.state == "pending");
        ensure!(status(&rpc, &p.intent).await?.state == "pending");
        rpc.call("anvil_mine", json!(["0x1"])).await?;
        ensure!(status(&rpc, &p.intent).await?.state == "included");
        rpc.call("anvil_mine", json!(["0x2"])).await?;
        let restored = journal(dir.path())?.unwrap();
        let confirmed = status(&rpc, &restored.intent).await?;
        ensure!(confirmed.state == "confirmed" && confirmed.confirmations == 3);
        let tracking::Lookup::Found { status: by_hash } =
            tracking::lookup(&rpc, hash, None).await?
        else {
            anyhow::bail!("예치 해시 조회 실패")
        };
        let value = serde_json::to_value(by_hash)?;
        ensure!(
            value["entries"].as_array().unwrap().len() == 2
                && value["feeWei"].as_str().is_some_and(|v| v != "0")
        );
        ensure!(
            value["entries"][0]["amountGwei"] == "32000000000"
                && value["entries"][1]["amountGwei"] == "48123456789"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "read-only check against the official Popcateum RPC"]
    async fn official_contracts_and_complete_history() -> Result<()> {
        let rpc = Rpc::new()?;
        let head = contracts(&rpc).await?;
        let balances = rpc
            .batch(&[
                ("eth_getBalance", json!([STANDARD, "latest"])),
                ("eth_getBalance", json!([Address::ZERO, "latest"])),
            ])
            .await?;
        for value in balances {
            number(&value)?;
        }
        let verified = history(&rpc, &head, None, &BTreeSet::new()).await?;
        ensure!(verified.height >= BATCH_BLOCK);
        Ok(())
    }
}
