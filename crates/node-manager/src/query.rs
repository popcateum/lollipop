//! API operations on the selected profile's managed clients.
use crate::{network::NetworkProfile, probe, Role};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeQuery {
    ClientVersion,
    ChainId,
    LatestBlock,
    ExecutionPeers,
    ExecutionSync,
    Accounts,
    Console { command: String },
    Balance { address: String },
    BeaconVersion,
    BeaconSync,
    BeaconPeers,
    Finality,
    Genesis,
    Header { slot: String },
}
impl NodeQuery {
    pub(crate) fn role(&self) -> Role {
        match self {
            Self::ClientVersion
            | Self::ChainId
            | Self::LatestBlock
            | Self::ExecutionPeers
            | Self::ExecutionSync
            | Self::Accounts
            | Self::Console { .. }
            | Self::Balance { .. } => Role::Execution,
            _ => Role::Beacon,
        }
    }
    pub(crate) async fn run(
        self,
        client: &reqwest::Client,
        profile: &NetworkProfile,
    ) -> Result<Value> {
        let rpc =
            |method, params| probe::rpc(client, profile.clients.execution.rpc(), method, params);
        let rest = profile.clients.beacon.rest();
        match self {
            Self::ClientVersion => rpc("web3_clientVersion", json!([])).await,
            Self::ChainId => rpc("eth_chainId", json!([])).await,
            Self::LatestBlock => rpc("eth_getBlockByNumber", json!(["latest", false])).await,
            Self::ExecutionPeers => rpc("net_peerCount", json!([])).await,
            Self::ExecutionSync => rpc("eth_syncing", json!([])).await,
            Self::Accounts => rpc("eth_accounts", json!([])).await,
            Self::Console { command } => {
                let (method, params) = parse_command(&command)?;
                probe::rpc_result(client, profile.clients.execution.rpc(), method, params).await
            }
            Self::Balance { address } => {
                ensure!(
                    address
                        .strip_prefix("0x")
                        .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())),
                    "0x로 시작하는 20바이트 계정 주소를 입력하세요."
                );
                rpc("eth_getBalance", json!([address, "latest"])).await
            }
            Self::BeaconVersion => probe::rest(client, rest, "/eth/v1/node/version").await,
            Self::BeaconSync => probe::rest(client, rest, "/eth/v1/node/syncing").await,
            Self::BeaconPeers => probe::rest(client, rest, "/eth/v1/node/peer_count").await,
            Self::Finality => {
                probe::rest(
                    client,
                    rest,
                    "/eth/v1/beacon/states/head/finality_checkpoints",
                )
                .await
            }
            Self::Genesis => probe::rest(client, rest, "/eth/v1/beacon/genesis").await,
            Self::Header { slot } => {
                let slot = slot
                    .parse::<u64>()
                    .context("슬롯은 0 이상의 정수여야 합니다.")?;
                probe::rest(client, rest, &format!("/eth/v1/beacon/headers/{slot}")).await
            }
        }
    }
}

fn parse_command(command: &str) -> Result<(&str, Value)> {
    ensure!(
        command.len() <= 128 * 1024,
        "RPC 명령은 128 KiB까지 입력할 수 있습니다."
    );
    let (method, args) = command
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((command.trim(), ""));
    ensure!(
        !method.is_empty()
            && method.len() <= 128
            && method.contains('_')
            && method
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "RPC 메서드와 JSON 배열을 입력하세요. 예: eth_getBlockByNumber [\"latest\", false]"
    );
    let params = if args.trim().is_empty() {
        json!([])
    } else {
        serde_json::from_str(args).context("RPC 매개변수의 JSON 형식을 확인하세요")?
    };
    ensure!(params.is_array(), "매개변수는 JSON 배열로 입력하세요.");
    Ok((method, params))
}
