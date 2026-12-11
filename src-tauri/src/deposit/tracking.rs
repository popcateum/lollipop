use super::{
    atomic_write, batchDepositCall, event, h, is_address, journal, mainnet, message, number,
    transaction, u64_value, AppResult, ChainDeposit, DepositEvent, DepositIntent, Desktop, Pending,
    Rpc, BATCH, CONFIRMATIONS, JOURNAL, STANDARD,
};
use crate::execution_wallet::private_subdir;
use alloy_primitives::{Address, Bytes, B256, U256};
use alloy_sol_types::{sol, SolCall, SolEvent};
use anyhow::{bail, ensure, Context, Result};
use lollipop_node_manager::profile_path;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use tauri::State;

const ARCHIVE: &str = ".lollipop-deposit-history";
const BATCH_V1: &str = "0x909ca70000000000000000000000000000000002";
sol! {
    function deposit(bytes pubkey, bytes withdrawal_credentials, bytes signature, bytes32 deposit_data_root) external payable;
    interface BatchV1 {
        struct Row { bytes pubkey; bytes withdrawal_credentials; bytes signature; bytes32 deposit_data_root; }
        function batchDeposit(Row[] deposits) external payable;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptEntry {
    pubkey: String,
    withdrawal_credentials: String,
    amount_gwei: String,
    deposit_index: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub(super) hash: B256,
    pub(super) state: &'static str,
    pub(super) confirmations: u64,
    from: Address,
    value: String,
    pub(super) detail: String,
    block_number: Option<u64>,
    fee_wei: Option<String>,
    entries: Vec<ReceiptEntry>,
}

impl Status {
    pub(super) fn new(intent: &DepositIntent, state: &'static str) -> Self {
        let gwei: u128 = intent.rows.iter().map(|r| u128::from(r.amount)).sum();
        Self::base(
            intent.hash,
            intent.from,
            U256::from(gwei * 1_000_000_000),
            state,
        )
    }
    fn base(hash: B256, from: Address, value: U256, state: &'static str) -> Self {
        Self {
            hash,
            from,
            value: value.to_string(),
            state,
            confirmations: 0,
            block_number: None,
            fee_wei: None,
            entries: Vec::new(),
            detail: String::new(),
        }
    }
    pub(super) fn finalized(&self) -> bool {
        matches!(
            self.state,
            "confirmed" | "reverted" | "replaced" | "rejected"
        )
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Lookup {
    Found { status: Status },
    NotFound,
    NotDeposit,
}

pub(super) fn record_submission(
    profile: &Path,
    previous: Option<&Pending>,
    next: &Pending,
) -> Result<()> {
    // Archive the public intent first. Either file can be the last completed write after a crash.
    if let Some(p) = previous.filter(|p| !p.history_removed) {
        let dir = private_subdir(profile, ARCHIVE)?;
        atomic_write(
            &dir,
            &format!("{}.json", p.intent.hash),
            &serde_json::to_vec(&p.intent)?,
        )?;
    }
    atomic_write(profile, JOURNAL, &serde_json::to_vec(next)?)
}

pub(super) fn stored_intent(profile: &Path, hash: B256) -> Result<Option<DepositIntent>> {
    if let Some(p) = journal(profile)? {
        if p.intent.hash == hash {
            return Ok(Some(p.intent));
        }
    }
    let name = Path::new(ARCHIVE).join(format!("{hash}.json"));
    let Some(file) = profile_path::existing(profile, &name, false)? else {
        return Ok(None);
    };
    let mut content = Vec::new();
    fs::File::open(file)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut content)?;
    ensure!(content.len() <= 1024 * 1024, "예치 기록이 너무 큽니다.");
    let intent: DepositIntent = serde_json::from_slice(&content)?;
    ensure!(
        intent.hash == hash && (1..=100).contains(&intent.rows.len()),
        "저장된 예치 기록을 확인하세요."
    );
    Ok(Some(intent))
}

pub(super) fn history_hashes(profile: &Path) -> Result<Vec<B256>> {
    let pending = journal(profile)?;
    let latest = pending.as_ref().map(|p| p.intent.hash);
    let mut files = Vec::new();
    if let Some(dir) = profile_path::existing(profile, Path::new(ARCHIVE), true)? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let hash = name
                .to_str()
                .and_then(|n| n.strip_suffix(".json"))
                .and_then(|s| s.parse::<B256>().ok());
            if let Some(hash) = hash.filter(|v| Some(*v) != latest) {
                files.push((entry.metadata()?.modified()?, hash));
            }
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    Ok(pending
        .filter(|p| !p.history_removed)
        .map(|p| p.intent.hash)
        .into_iter()
        .chain(files.into_iter().map(|(_, hash)| hash))
        .collect())
}

pub(super) fn remove_history(profile: &Path, hashes: &[B256]) -> Result<Vec<B256>> {
    for hash in hashes {
        let name = Path::new(ARCHIVE).join(format!("{hash}.json"));
        if let Some(path) = profile_path::existing(profile, &name, false)? {
            fs::remove_file(path)?;
        }
    }
    // The current signed submission is still needed for recovery and duplicate-deposit checks.
    if let Some(mut current) = journal(profile)? {
        if !current.history_removed && hashes.contains(&current.intent.hash) {
            current.history_removed = true;
            atomic_write(profile, JOURNAL, &serde_json::to_vec(&current)?)?;
        }
    }
    history_hashes(profile)
}

#[tauri::command]
pub async fn remove_deposit_history(
    state: State<'_, Desktop>,
    profile: PathBuf,
    hashes: Vec<B256>,
) -> AppResult<Vec<B256>> {
    let _guard = state.mutation.lock().await;
    mainnet(&state, &profile).await?;
    tauri::async_runtime::spawn_blocking(move || remove_history(&profile, &hashes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}

#[tauri::command]
pub async fn list_deposit_transactions(
    state: State<'_, Desktop>,
    profile: PathBuf,
) -> AppResult<Vec<B256>> {
    mainnet(&state, &profile).await?;
    tauri::async_runtime::spawn_blocking(move || history_hashes(&profile))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}

#[tauri::command]
pub async fn lookup_deposit_transaction(
    state: State<'_, Desktop>,
    profile: PathBuf,
    hash: String,
) -> AppResult<Lookup> {
    mainnet(&state, &profile).await?;
    async {
        let value = hash.trim();
        ensure!(
            value.len() == 66 && value.starts_with("0x"),
            "0x로 시작하는 32바이트 예치 거래 해시를 입력하세요."
        );
        let hash = value
            .parse::<B256>()
            .context("예치 거래 해시의 16진수를 확인하세요.")?;
        let intent = stored_intent(&profile, hash)?;
        let rpc = Rpc::new()?;
        rpc.identity().await?;
        lookup(&rpc, hash, intent.as_ref()).await
    }
    .await
    .map_err(message)
}

fn is_official_call(to: &Value, input: &Bytes) -> bool {
    if is_address(to, STANDARD) {
        return depositCall::abi_decode_validate(input).is_ok();
    }
    if is_address(to, BATCH) {
        return batchDepositCall::abi_decode_validate(input).is_ok();
    }
    is_address(to, BATCH_V1) && BatchV1::batchDepositCall::abi_decode_validate(input).is_ok()
}

async fn missing(rpc: &Rpc, intent: Option<&DepositIntent>) -> Result<Lookup> {
    let Some(p) = intent else {
        return Ok(Lookup::NotFound);
    };
    let mut report = Status::new(p, "unseen");
    if let Some(reason) = &p.rejected {
        report.state = "rejected";
        report.detail = reason.clone();
    } else {
        let head = u64_value(&rpc.call("eth_blockNumber", json!([])).await?)?;
        let at = h(head.saturating_sub(CONFIRMATIONS - 1));
        let nonce = u64_value(
            &rpc.call("eth_getTransactionCount", json!([p.from, at]))
                .await?,
        )?;
        if nonce > p.nonce {
            report.state = "replaced";
        }
    }
    Ok(Lookup::Found { status: report })
}

fn receipt_entries(
    receipt: &Value,
    hash: B256,
    block_hash: B256,
    height: u64,
) -> Result<Vec<ChainDeposit>> {
    let mut entries = Vec::new();
    let mut prev: Option<u64> = None;
    for log in receipt["logs"]
        .as_array()
        .context("영수증의 예치 로그 누락")?
    {
        if !is_address(&log["address"], STANDARD)
            || log["topics"][0] != json!(DepositEvent::SIGNATURE_HASH)
        {
            continue;
        }
        ensure!(
            log.get("transactionHash").is_none_or(|v| *v == json!(hash))
                && log.get("blockHash").is_none_or(|v| *v == json!(block_hash)),
            "예치 이벤트의 거래 또는 블록 해시가 다릅니다."
        );
        if let Some(n) = log.get("blockNumber") {
            ensure!(
                u64_value(n)? == height,
                "예치 이벤트의 블록 높이가 다릅니다."
            );
        }
        let record = event(log)?;
        ensure!(
            prev.is_none_or(|i| i.checked_add(1) == Some(record.index)),
            "예치 이벤트 인덱스가 누락되거나 중복되었습니다."
        );
        prev = Some(record.index);
        entries.push(record);
    }
    Ok(entries)
}

fn receipt_fee(receipt: &Value, tx: &Value) -> Result<Option<String>> {
    if receipt["gasUsed"].is_null() {
        return Ok(None);
    }
    let tx_type = tx
        .get("type")
        .filter(|v| !v.is_null())
        .or_else(|| receipt.get("type").filter(|v| !v.is_null()))
        .map(u64_value)
        .transpose()?
        .unwrap_or(0);
    let price = if !receipt["effectiveGasPrice"].is_null() {
        &receipt["effectiveGasPrice"]
    } else if tx_type <= 1 {
        &tx["gasPrice"]
    } else {
        return Ok(None);
    };
    if price.is_null() {
        return Ok(None);
    }
    let mut fee = number(&receipt["gasUsed"])?
        .checked_mul(number(price)?)
        .context("거래 수수료 범위 오류")?;
    let blob_gas = &receipt["blobGasUsed"];
    let blob_price = &receipt["blobGasPrice"];
    // Some peers include the block's blob gas price on ordinary legacy receipts.
    if tx_type == 3 {
        if blob_gas.is_null() || blob_price.is_null() {
            return Ok(None);
        }
        let extra = number(blob_gas)?
            .checked_mul(number(blob_price)?)
            .context("블롭 수수료 범위 오류")?;
        fee = fee.checked_add(extra).context("거래 수수료 범위 오류")?;
    }
    Ok(Some(fee.to_string()))
}

pub(super) async fn status(rpc: &Rpc, intent: &DepositIntent) -> Result<Status> {
    match lookup(rpc, intent.hash, Some(intent)).await? {
        Lookup::Found { status } => Ok(status),
        _ => bail!("저장된 검증자 예치 요청과 RPC의 거래 내용이 다릅니다."),
    }
}

pub(super) async fn lookup(
    rpc: &Rpc,
    hash: B256,
    intent: Option<&DepositIntent>,
) -> Result<Lookup> {
    let replies = rpc
        .batch(&[
            ("eth_getTransactionByHash", json!([hash])),
            ("eth_getTransactionReceipt", json!([hash])),
        ])
        .await?;
    let (tx, receipt) = (&replies[0], &replies[1]);
    if tx.is_null() && receipt.is_null() {
        return missing(rpc, intent).await;
    }

    // A saved signed intent also identifies a receipt if a peer omits the transaction body.
    let (mut report, direct) = if tx.is_null() {
        let p = intent.context("RPC에서 거래 본문을 아직 확인할 수 없습니다. 다시 조회하세요.")?;
        (Status::new(p, "pending"), true)
    } else {
        ensure!(
            tx["hash"] == json!(hash),
            "요청한 해시와 RPC 거래가 다릅니다."
        );
        if !tx["chainId"].is_null() {
            ensure!(
                u64_value(&tx["chainId"])? == super::CHAIN,
                "예치 거래의 체인 ID가 다릅니다."
            );
        }
        let from: Address = serde_json::from_value(tx["from"].clone())?;
        let value = number(&tx["value"])?;
        let input: Bytes = serde_json::from_value(tx["input"].clone())
            .context("거래 입력 데이터를 읽을 수 없습니다.")?;
        let direct = is_official_call(&tx["to"], &input);
        if let Some(p) = intent {
            let expected = transaction(&p.rows)?;
            ensure!(
                from == p.from
                    && is_address(&tx["to"], BATCH)
                    && u64_value(&tx["nonce"])? == p.nonce
                    && value == expected.value
                    && input == expected.input,
                "거래가 저장된 예치 요청과 다릅니다."
            );
        }
        (Status::base(hash, from, value, "pending"), direct)
    };
    if receipt.is_null() {
        return Ok(if direct {
            Lookup::Found { status: report }
        } else {
            Lookup::NotDeposit
        });
    }

    let height = u64_value(&receipt["blockNumber"])?;
    let block_hash: B256 = serde_json::from_value(receipt["blockHash"].clone())
        .context("영수증의 블록 해시를 확인하세요.")?;
    ensure!(
        receipt["transactionHash"] == json!(hash)
            && is_address(&receipt["from"], &report.from.to_string()),
        "예치 영수증의 거래 해시 또는 발신 계정이 다릅니다."
    );
    if let Some(p) = intent {
        ensure!(
            is_address(&receipt["to"], BATCH) && report.from == p.from,
            "저장된 예치 계약과 영수증이 다릅니다."
        );
    }
    if !tx.is_null() {
        let tx_to: Option<Address> = serde_json::from_value(tx["to"].clone())?;
        let receipt_to: Option<Address> = serde_json::from_value(receipt["to"].clone())?;
        ensure!(
            tx_to == receipt_to
                && (tx["blockHash"].is_null() || tx["blockHash"] == json!(block_hash)),
            "거래와 영수증의 포함 블록 또는 대상 계약이 다릅니다. 다시 조회하세요."
        );
        if !tx["blockNumber"].is_null() {
            ensure!(
                u64_value(&tx["blockNumber"])? == height,
                "거래의 포함 블록이 변경되었습니다."
            );
        }
    }
    let outcome = u64_value(&receipt["status"])?;
    ensure!(outcome <= 1, "예치 거래의 성공 여부를 확인할 수 없습니다.");
    let records = receipt_entries(receipt, hash, block_hash, height)?;
    // A contract wallet may forward a deposit to the official contract inside its transaction.
    if !direct && records.is_empty() {
        return Ok(Lookup::NotDeposit);
    }
    let blocks = rpc
        .batch(&[
            ("eth_getBlockByNumber", json!([h(height), false])),
            ("eth_blockNumber", json!([])),
        ])
        .await?;
    ensure!(
        blocks[0]["hash"] == json!(block_hash),
        "체인이 재구성되었습니다. 다시 조회하세요."
    );
    report.confirmations = u64_value(&blocks[1])?
        .checked_sub(height)
        .and_then(|n| n.checked_add(1))
        .context("확인 블록 수를 다시 조회하세요.")?;
    report.block_number = Some(height);
    report.fee_wei = receipt_fee(receipt, tx)?;
    if outcome == 0 {
        ensure!(
            records.is_empty(),
            "실패한 거래에 예치 이벤트가 포함되었습니다."
        );
        report.state = if report.confirmations < CONFIRMATIONS {
            "reverting"
        } else {
            "reverted"
        };
        return Ok(Lookup::Found { status: report });
    }
    ensure!(
        !records.is_empty(),
        "공식 계약의 예치 이벤트를 확인할 수 없습니다."
    );
    if let Some(p) = intent {
        ensure!(
            records.len() == p.rows.len()
                && records
                    .iter()
                    .zip(&p.rows)
                    .all(|(e, r)| e.pubkey == r.pubkey
                        && e.credentials == r.withdrawal_credentials
                        && e.amount == r.amount
                        && e.signature == r.signature),
            "검증자별 예치 이벤트와 서명한 내역이 일치하지 않습니다."
        );
    }
    let amount = records.iter().map(|r| u128::from(r.amount)).sum::<u128>() * 1_000_000_000;
    if direct {
        ensure!(
            report.value == amount.to_string(),
            "예치 원금과 이벤트 합계가 일치하지 않습니다."
        );
    }
    report.value = amount.to_string();
    report.entries = records
        .into_iter()
        .map(|r| ReceiptEntry {
            pubkey: format!("0x{}", r.pubkey),
            withdrawal_credentials: format!("0x{}", r.credentials),
            amount_gwei: r.amount.to_string(),
            deposit_index: r.index.to_string(),
        })
        .collect();
    report.state = if report.confirmations < CONFIRMATIONS {
        "included"
    } else {
        "confirmed"
    };
    Ok(Lookup::Found { status: report })
}

#[cfg(test)]
mod fee_tests {
    use super::*;
    #[test]
    fn fees_use_the_paid_gas_price_and_only_charge_blobs_for_blob_transactions() -> Result<()> {
        let mut receipt = json!({"gasUsed":"0x10","effectiveGasPrice":"0x2","blobGasPrice":"0x4"});
        assert_eq!(
            receipt_fee(&receipt, &json!({"type":"0x0"}))?.as_deref(),
            Some("32")
        );
        receipt["blobGasUsed"] = json!("0x5");
        assert_eq!(
            receipt_fee(&receipt, &json!({"type":"0x3"}))?.as_deref(),
            Some("52")
        );
        assert_eq!(
            receipt_fee(
                &json!({"gasUsed":"0x10"}),
                &json!({"type":"0x2","gasPrice":"0x99"})
            )?,
            None
        );
        Ok(())
    }
}
