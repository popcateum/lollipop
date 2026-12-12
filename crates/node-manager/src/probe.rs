use super::{network::NetworkProfile, Role, Status};
use anyhow::{bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;

const BEACON_STATUS_TIMEOUT: Duration = Duration::from_secs(6);

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?)
}
async fn json_body(response: reqwest::Response) -> Result<Value> {
    let mut response = response.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            bytes.len() + chunk.len() <= 1024 * 1024,
            "API 응답이 1 MiB를 초과했습니다"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
pub(crate) async fn rpc(
    client: &Client,
    endpoint: std::net::SocketAddr,
    method: &str,
    params: Value,
) -> Result<Value> {
    let value = rpc_result(client, endpoint, method, params).await?;
    anyhow::ensure!(!value.is_null(), "{method} 응답이 없습니다");
    Ok(value)
}

pub(crate) async fn rpc_result(
    client: &Client,
    endpoint: std::net::SocketAddr,
    method: &str,
    params: Value,
) -> Result<Value> {
    let response = client
        .post(format!("http://{endpoint}"))
        .json(&json!({"jsonrpc":"2.0","method":method,"params":params,"id":1}))
        .send()
        .await?;
    let mut reply = json_body(response).await?;
    anyhow::ensure!(reply["error"].is_null(), "{method}: {}", reply["error"]);
    reply
        .get_mut("result")
        .map(Value::take)
        .with_context(|| format!("{method} 응답이 없습니다"))
}
pub(crate) async fn rest(
    client: &Client,
    endpoint: std::net::SocketAddr,
    path: &str,
) -> Result<Value> {
    rest_data(client.get(format!("http://{endpoint}{path}"))).await
}

async fn rest_data(request: reqwest::RequestBuilder) -> Result<Value> {
    json_body(request.send().await?)
        .await?
        .get_mut("data")
        .map(Value::take)
        .context("비콘 API 응답이 없습니다")
}
fn hex_number(value: &Value) -> Option<u64> {
    u64::from_str_radix(value.as_str()?.strip_prefix("0x")?, 16).ok()
}
fn integer(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}
fn api_warming_up(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<reqwest::Error>().is_some_and(|e| {
            e.is_timeout() || e.status() == Some(reqwest::StatusCode::SERVICE_UNAVAILABLE)
        }) || cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
            )
        })
    })
}
fn probe_error<const N: usize>(
    status: &mut Status,
    role: Role,
    starting: bool,
    source: &str,
    values: [(&str, &Result<Value>); N],
) {
    status.rpc_error = values.iter().find_map(|(method, result)| {
        result
            .as_ref()
            .err()
            .filter(|e| !starting || !api_warming_up(e))
            .map(|error| format!("{source} {method}: {error:#}"))
    });
    // The primary probe (chain ID or syncing) establishes readiness. Secondary
    // endpoints can already be serving while the primary still times out.
    if starting && status.rpc_error.is_none() && values[0].1.is_err() {
        status.starting_apis.push(role);
    }
}
async fn execution(c: &Client, endpoint: std::net::SocketAddr, s: &mut Status, starting: bool) {
    let (chain, block, peers, sync) = tokio::join!(
        rpc(c, endpoint, "eth_chainId", json!([])),
        rpc(
            c,
            endpoint,
            "eth_getBlockByNumber",
            json!(["latest", false])
        ),
        rpc(c, endpoint, "net_peerCount", json!([])),
        rpc(c, endpoint, "eth_syncing", json!([]))
    );
    probe_error(
        s,
        Role::Execution,
        starting,
        "실행 RPC",
        [
            ("eth_chainId", &chain),
            ("eth_getBlockByNumber", &block),
            ("net_peerCount", &peers),
            ("eth_syncing", &sync),
        ],
    );
    s.chain_id = chain.ok().as_ref().and_then(hex_number);
    if let Ok(block) = block {
        s.block_height = hex_number(&block["number"]);
        s.latest_block_time = hex_number(&block["timestamp"]);
    }
    s.execution_peers = peers.ok().as_ref().and_then(hex_number);
    let sync = sync.unwrap_or(Value::Null);
    s.execution_syncing = if sync.is_object() {
        Some(true)
    } else {
        sync.as_bool()
    };
    s.execution_sync_current_block = hex_number(&sync["currentBlock"]);
    s.execution_sync_highest_block = hex_number(&sync["highestBlock"]);
}
async fn beacon(c: &Client, endpoint: std::net::SocketAddr, s: &mut Status, starting: bool) {
    let get = |path: &str| {
        rest_data(
            c.get(format!("http://{endpoint}{path}"))
                .timeout(BEACON_STATUS_TIMEOUT),
        )
    };
    let (sync, peers, finality) = tokio::join!(
        get("/eth/v1/node/syncing"),
        get("/eth/v1/node/peer_count"),
        get("/eth/v1/beacon/states/head/finality_checkpoints")
    );
    let sync = sync.map_err(|error| {
        if !starting && api_warming_up(&error) {
            error.context("비콘 프로세스가 실행 중이지만 REST API가 응답할 준비가 되지 않았습니다. 비콘 운영 로그를 확인하세요.")
        } else {
            error
        }
    });
    probe_error(
        s,
        Role::Beacon,
        starting,
        "비콘 REST",
        [
            ("syncing", &sync),
            ("peer_count", &peers),
            ("finality_checkpoints", &finality),
        ],
    );
    if let Ok(v) = sync {
        s.head_slot = integer(&v["head_slot"]);
        s.sync_distance = integer(&v["sync_distance"]);
        s.beacon_syncing = v["is_syncing"].as_bool();
        s.beacon_ready_for_signing = Some(beacon_ready_for_signing(&v));
    }
    s.beacon_peers = peers.ok().and_then(|v| integer(&v["connected"]));
    s.finalized_epoch = finality
        .ok()
        .and_then(|v| integer(&v["finalized"]["epoch"]));
}

fn latest_attested_slot(metrics: &str) -> Option<u64> {
    metrics
        .lines()
        .filter(|line| line.starts_with("validator_last_attested_slot{"))
        .filter_map(|line| {
            // The Go client may use scientific notation for a Prometheus Gauge.
            let (_, sample) = line.split_once("} ")?;
            let value = sample.split_whitespace().next()?.parse::<f64>().ok()?;
            (value >= 0.0 && value <= (1u64 << 53) as f64 && value.fract() == 0.0)
                .then_some(value as u64)
        })
        .max()
}
async fn validator(c: &Client, port: u16) -> Result<Option<u64>> {
    let mut response = c
        .get(format!("http://127.0.0.1:{port}/metrics"))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
            bail!("검증자 메트릭 응답 크기 초과");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(latest_attested_slot(std::str::from_utf8(&bytes)?))
}

pub async fn fill(
    c: &Client,
    network: &NetworkProfile,
    s: &mut Status,
    starting_el: bool,
    starting_bn: bool,
    starting_vc: bool,
) {
    let running = |role| s.nodes.iter().any(|n| n.role == role && n.running);
    let (el, bn, vc) = (
        running(Role::Execution),
        running(Role::Beacon),
        s.nodes
            .iter()
            .any(|n| n.role == Role::Validator && n.running && !n.waiting_for_sync),
    );
    let mut b = Status::default();
    let (_, (), validator_status) = tokio::join!(
        async {
            if el {
                execution(c, network.clients.execution.rpc(), s, starting_el).await
            }
        },
        async {
            if bn {
                beacon(c, network.clients.beacon.rest(), &mut b, starting_bn).await
            }
        },
        async {
            if vc {
                validator(c, network.validator_metrics).await
            } else {
                Ok(None)
            }
        }
    );
    s.starting_apis.extend(b.starting_apis);
    s.head_slot = b.head_slot;
    s.beacon_peers = b.beacon_peers;
    s.beacon_syncing = b.beacon_syncing;
    s.beacon_ready_for_signing = b.beacon_ready_for_signing;
    s.sync_distance = b.sync_distance;
    s.finalized_epoch = b.finalized_epoch;
    let starting_metrics =
        starting_vc && validator_status.as_ref().err().is_some_and(api_warming_up);
    if starting_metrics {
        s.starting_apis.push(Role::Validator);
    }
    let metrics_error = validator_status
        .as_ref()
        .err()
        .filter(|_| !starting_metrics)
        .map(|e| format!("검증자 metrics: {e:#}"));
    s.last_attested_slot = validator_status.ok().flatten();
    let errors: Vec<_> = [s.rpc_error.take(), b.rpc_error, metrics_error]
        .into_iter()
        .flatten()
        .collect();
    s.rpc_error = (!errors.is_empty()).then(|| errors.join(" · "));
}
fn beacon_ready_for_signing(sync: &Value) -> bool {
    sync["is_syncing"].as_bool() == Some(false)
        && sync["is_optimistic"].as_bool() == Some(false)
        && sync["el_offline"].as_bool() == Some(false)
        && integer(&sync["sync_distance"]) == Some(0)
}

// Startup and checkpoint sync can temporarily leave local APIs unavailable.
fn signing_reply(reply: Result<Value>) -> Result<Option<Value>> {
    match reply {
        Ok(Value::Null) => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(e)
            if e.downcast_ref::<reqwest::Error>().is_some_and(|cause| {
                cause.is_connect()
                    || cause.is_timeout()
                    || cause.is_body()
                    || (cause.is_request() && cause.status().is_none())
                    || cause
                        .status()
                        .is_some_and(|status| status.is_server_error())
            }) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(crate) async fn signing_readiness(
    c: &Client,
    network: &NetworkProfile,
) -> Result<Option<String>> {
    let el = network.clients.execution.rpc();
    let bn = network.clients.beacon.rest();
    let (chain, checkpoint, el_sync, bn_sync, genesis) = tokio::join!(
        rpc(c, el, "eth_chainId", json!([])),
        rpc_result(
            c,
            el,
            "eth_getBlockByNumber",
            json!([format!("0x{:x}", network.checkpoint_block), false])
        ),
        rpc(c, el, "eth_syncing", json!([])),
        rest(c, bn, "/eth/v1/node/syncing"),
        rest(c, bn, "/eth/v1/beacon/genesis")
    );
    let chain = signing_reply(chain)?;
    let checkpoint = signing_reply(checkpoint)?;
    // Poprysm returns 404 until it has learned the genesis validators root.
    let genesis = match genesis {
        Err(e)
            if e.downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(reqwest::StatusCode::NOT_FOUND) =>
        {
            None
        }
        other => signing_reply(other)?,
    };
    if chain
        .as_ref()
        .is_some_and(|v| hex_number(v) != Some(network.chain_id))
        || checkpoint
            .as_ref()
            .is_some_and(|v| v["hash"].as_str() != Some(network.checkpoint_hash.as_str()))
        || genesis.as_ref().is_some_and(|v| {
            v["genesis_fork_version"].as_str() != Some(network.fork_version.as_str())
        })
    {
        bail!("프로필과 실행 체인 이력 또는 비콘 포크 버전이 일치하지 않습니다");
    }
    let root = genesis
        .as_ref()
        .map(|v| validated_genesis_root(v, network))
        .transpose()?;
    let el_sync = signing_reply(el_sync)?;
    let bn_sync = signing_reply(bn_sync)?;
    if chain.is_some()
        && checkpoint.is_some()
        && el_sync.as_ref().and_then(Value::as_bool) == Some(false)
        && bn_sync.as_ref().is_some_and(beacon_ready_for_signing)
    {
        return Ok(root);
    }
    Ok(None)
}

pub async fn verify_signing_network(c: &Client, network: &NetworkProfile) -> Result<String> {
    signing_readiness(c, network)
        .await?
        .context("실행·비콘 노드 동기화와 네트워크 확인이 완료되어야 합니다")
}

fn validated_genesis_root(genesis: &Value, network: &NetworkProfile) -> Result<String> {
    let root = genesis["genesis_validators_root"]
        .as_str()
        .context("비콘 제네시스 검증자 루트가 없습니다")?;
    let value = root
        .strip_prefix("0x")
        .filter(|value| {
            value.len() == 64
                && value.bytes().all(|b| b.is_ascii_hexdigit())
                && value.bytes().any(|b| b != b'0')
        })
        .context("비콘 제네시스 검증자 루트 형식 오류")?;
    let root = format!("0x{}", value.to_ascii_lowercase());
    if network
        .genesis_validators_root
        .as_ref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(&root))
    {
        bail!("프로필과 비콘 제네시스 검증자 루트가 일치하지 않습니다");
    }
    Ok(root)
}
pub async fn check_engine(client: &Client, port: u16, jwt: &[u8]) -> Result<()> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let head = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({"iat":now}))?);
    let message = format!("{head}.{payload}");
    let mut signer = Hmac::<Sha256>::new_from_slice(jwt)?;
    signer.update(message.as_bytes());
    let token = format!(
        "{message}.{}",
        URL_SAFE_NO_PAD.encode(signer.finalize().into_bytes())
    );
    let response: Value = client
        .post(format!("http://127.0.0.1:{port}"))
        .bearer_auth(token)
        .json(&json!({"jsonrpc":"2.0","method":"engine_exchangeCapabilities","params":[[]],"id":1}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if !response["result"].is_array() {
        bail!("Engine API가 준비되지 않았습니다");
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn refused_connections_are_only_quiet_during_initial_api_startup() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let client = client().unwrap();
        for starting in [true, false] {
            let mut status = Status::default();
            execution(&client, addr, &mut status, starting).await;
            assert_eq!(status.starting_apis.contains(&Role::Execution), starting);
            assert_eq!(status.rpc_error.is_none(), starting);
            let mut status = Status::default();
            beacon(&client, addr, &mut status, starting).await;
            assert_eq!(status.starting_apis.contains(&Role::Beacon), starting);
            assert_eq!(status.rpc_error.is_none(), starting);
        }
        let refused = rpc(&client, addr, "eth_chainId", json!([])).await;
        let bad = Err(anyhow::anyhow!("invalid response"));
        let mut partial = Status::default();
        probe_error(
            &mut partial,
            Role::Execution,
            true,
            "RPC",
            [("chain", &refused), ("block", &bad)],
        );
        assert!(partial.rpc_error.unwrap().contains("invalid response"));
        assert!(partial.starting_apis.is_empty());
    }

    #[test]
    fn prometheus_slot_uses_maximum_attested_value_only() {
        let text = r#"# TYPE validator_last_attested_slot gauge
validator_last_attested_slot{pubkey="0xaa"} 10
validator_last_attested_slot{pubkey="0xbb"} 1.23e+06
validator_next_attestation_slot{pubkey="0xbb"} 9000000"#;
        assert_eq!(latest_attested_slot(text), Some(1_230_000));
        assert_eq!(latest_attested_slot("# no attestations yet"), None);
    }

    #[tokio::test]
    async fn syncing_timeout_with_healthy_peers_is_only_quiet_during_startup() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let request = client()
            .unwrap()
            .get(format!(
                "http://{}/eth/v1/node/syncing",
                listener.local_addr().unwrap()
            ))
            .timeout(Duration::from_millis(100));
        // Keep the listener open without sending a response.
        let sync = rest_data(request).await;
        assert!(sync
            .as_ref()
            .unwrap_err()
            .downcast_ref::<reqwest::Error>()
            .unwrap()
            .is_timeout());
        let peers = Ok(json!({"connected": "1"}));
        for starting in [true, false] {
            let mut status = Status::default();
            probe_error(
                &mut status,
                Role::Beacon,
                starting,
                "REST",
                [("syncing", &sync), ("peer_count", &peers)],
            );
            assert_eq!(status.starting_apis.contains(&Role::Beacon), starting);
            assert_eq!(status.rpc_error.is_none(), starting);
        }
    }

    #[tokio::test]
    async fn beacon_status_accepts_a_syncing_reply_after_two_seconds() {
        let (port, _) = delayed_endpoint(None, Duration::from_millis(2300)).await;
        let mut status = Status::default();
        beacon(
            &client().unwrap(),
            ([127, 0, 0, 1], port).into(),
            &mut status,
            true,
        )
        .await;
        assert_eq!(status.beacon_syncing, Some(false));
        assert_eq!(status.sync_distance, Some(0));
        assert!(status.rpc_error.is_none());
        assert!(status.starting_apis.is_empty());
    }

    async fn fake_endpoint(execution_sync: Option<Value>) -> u16 {
        controlled_endpoint(execution_sync).await.0
    }

    pub(crate) async fn controlled_endpoint(
        execution_sync: Option<Value>,
    ) -> (u16, tokio::sync::watch::Sender<Option<Value>>) {
        delayed_endpoint(execution_sync, Duration::ZERO).await
    }

    async fn delayed_endpoint(
        execution_sync: Option<Value>,
        syncing_delay: Duration,
    ) -> (u16, tokio::sync::watch::Sender<Option<Value>>) {
        let (control, state) = tokio::sync::watch::channel(execution_sync);
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let execution_sync = state.borrow().clone();
                let profile = NetworkProfile::default();
                tokio::spawn(async move {
                    let (read, mut write) = stream.into_split();
                    let mut reader = BufReader::new(read);
                    let mut request = String::new();
                    reader.read_line(&mut request).await.unwrap();
                    let mut len = 0;
                    loop {
                        let mut header = String::new();
                        reader.read_line(&mut header).await.unwrap();
                        if header == "\r\n" || header.is_empty() {
                            break;
                        }
                        if let Some((name, value)) = header.split_once(':') {
                            if name.eq_ignore_ascii_case("content-length") {
                                len = value.trim().parse::<usize>().unwrap();
                            }
                        }
                    }
                    let reply = if let Some(sync) = execution_sync {
                        let mut bytes = vec![0; len];
                        reader.read_exact(&mut bytes).await.unwrap();
                        let rpc: Value = serde_json::from_slice(&bytes).unwrap();
                        let result = match rpc["method"].as_str().unwrap() {
                            "eth_chainId" => json!(format!("0x{:x}", profile.chain_id)),
                            "eth_getBlockByNumber"
                                if rpc["params"][0]
                                    == format!("0x{:x}", profile.checkpoint_block) =>
                            {
                                json!({"hash":profile.checkpoint_hash})
                            }
                            "eth_getBlockByNumber" => json!({"number": "0x3", "timestamp": "0x1"}),
                            "net_peerCount" => json!("0x2"),
                            "eth_syncing" => sync,
                            _ => Value::Null,
                        };
                        json!({"jsonrpc":"2.0","id":1,"result":result})
                    } else if request.contains("/eth/v1/node/syncing") {
                        tokio::time::sleep(syncing_delay).await;
                        json!({"data":{"is_syncing":false,"is_optimistic":false,"el_offline":false,"sync_distance":"0"}})
                    } else {
                        json!({"data":{"genesis_fork_version":profile.fork_version,"genesis_validators_root":format!("0x{}","bb".repeat(32))}})
                    };
                    let body = serde_json::to_vec(&reply).unwrap();
                    let header=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                    write.write_all(header.as_bytes()).await.unwrap();
                    write.write_all(&body).await.unwrap();
                });
            }
        });
        (port, control)
    }

    #[tokio::test]
    async fn execution_reports_sync_block_heights_separately_from_the_canonical_head() {
        let client = client().unwrap();
        let mut status = Status::default();
        for (reply, syncing, current, highest) in [
            (
                json!({"currentBlock":"0xff","highestBlock":"0x1200"}),
                Some(true),
                Some(255),
                Some(4608),
            ),
            (
                json!({"currentBlock":"0x0","highestBlock":"0x0"}),
                Some(true),
                Some(0),
                Some(0),
            ),
            (json!({"highestBlock":"invalid"}), Some(true), None, None),
            (json!(false), Some(false), None, None),
            (Value::Null, None, None, None),
        ] {
            let port = fake_endpoint(Some(reply)).await;
            execution(&client, ([127, 0, 0, 1], port).into(), &mut status, false).await;
            assert_eq!(status.block_height, Some(3));
            assert_eq!(
                (
                    status.execution_syncing,
                    status.execution_sync_current_block,
                    status.execution_sync_highest_block
                ),
                (syncing, current, highest)
            );
        }
    }

    #[test]
    fn incomplete_or_optimistic_beacon_heads_cannot_release_a_validator() {
        let ready = json!({"is_syncing":false, "is_optimistic":false, "el_offline":false, "sync_distance":"0"});
        assert!(beacon_ready_for_signing(&ready));
        for (field, blocked) in [
            ("is_syncing", json!(true)),
            ("is_optimistic", json!(true)),
            ("el_offline", json!(true)),
            ("sync_distance", json!("1")),
        ] {
            let mut response = ready.clone();
            response[field] = blocked;
            assert!(!beacon_ready_for_signing(&response));
            response.as_object_mut().unwrap().remove(field);
            assert!(!beacon_ready_for_signing(&response));
        }
    }

    #[tokio::test]
    async fn signing_requires_the_selected_checkpoint_fork_and_genesis_on_profile_ports() {
        let id = format!("0x{}", "bb".repeat(32));
        let mut network = NetworkProfile {
            genesis_validators_root: Some(id.clone()),
            ..Default::default()
        };
        let (port, execution) = controlled_endpoint(Some(json!({"currentBlock":"0x1"}))).await;
        network.clients.execution.rpc_port = port;
        network.clients.beacon.rest_port = fake_endpoint(None).await;
        let http = client().unwrap();
        assert_eq!(signing_readiness(&http, &network).await.unwrap(), None);
        assert!(verify_signing_network(&http, &network).await.is_err());
        execution.send_replace(Some(json!(false)));
        assert_eq!(verify_signing_network(&http, &network).await.unwrap(), id);
        network.genesis_validators_root = Some(format!("0x{}", "cc".repeat(32)));
        assert!(verify_signing_network(&http, &network).await.is_err());
        network.genesis_validators_root = None;
        network.checkpoint_hash = format!("0x{}", "cc".repeat(32));
        assert!(verify_signing_network(&http, &network).await.is_err());
    }
}
