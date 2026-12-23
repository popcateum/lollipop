//! Run in a Linux container with --network none. Set LOLLIPOP_BUNDLED_NODES to a
//! directory containing gpop and poprysm from the target's pinned release lock:
//! cargo test -p lollipop-node-manager --test packaged -- --ignored --nocapture
#![cfg(target_os = "linux")]

use anyhow::{ensure, Context, Result};
use lollipop_node_manager::{sync_reset::SyncScope, ManagerClient, Role, StartOptions};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{sleep, timeout};

async fn eventually<T, F, Fut>(label: &str, mut read: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut last = String::new();
    let settled = timeout(Duration::from_secs(75), async {
        loop {
            match read().await {
                Ok(value) => return value,
                Err(err) => last = format!("{err:#}"),
            }
            sleep(Duration::from_millis(500)).await;
        }
    })
    .await;
    settled.with_context(|| format!("{label}: {last}"))
}

async fn owned_pid(
    client: &ManagerClient,
    role: Role,
    executable: &Path,
    data: &Path,
) -> Result<u32> {
    let status = client.status().await?;
    let node = status
        .nodes
        .iter()
        .find(|n| n.role == role)
        .context("missing role")?;
    ensure!(
        node.running && !node.ownership_uncertain,
        "unexpected owner state: {node:?}"
    );
    let pid = node.pid.context("missing child PID")?;
    let proc = PathBuf::from(format!("/proc/{pid}"));
    ensure!(
        fs::read_link(proc.join("exe"))? == executable.canonicalize()?,
        "unexpected child executable"
    );
    let command = fs::read(proc.join("cmdline"))?;
    use std::os::unix::ffi::OsStrExt;
    let expected = data.join(role.name());
    ensure!(
        command
            .split(|b| *b == 0)
            .any(|arg| arg == expected.as_os_str().as_bytes()),
        "child uses the wrong data directory"
    );
    Ok(pid)
}

async fn check_mainnet_forks(http: &reqwest::Client, bins: &Path) -> Result<()> {
    let output = tokio::process::Command::new(bins.join("gpop"))
        .args(["--mainnet", "dumpgenesis"])
        .output()
        .await?;
    ensure!(
        output.status.success(),
        "gpop could not export mainnet genesis"
    );
    let genesis: Value = serde_json::from_slice(&output.stdout)?;
    let config = &genesis["config"];
    ensure!(
        config["builderContractsEpoch"] == 11_000,
        "wrong Popsicle epoch"
    );
    ensure!(
        config["amsterdamTime"] == 1_798_056_258,
        "wrong Amsterdam time"
    );

    let schedule: Value = http
        .get("http://127.0.0.1:33500/eth/v1/config/fork_schedule")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let forks = schedule["data"]
        .as_array()
        .context("missing beacon fork schedule")?;
    for (epoch, version) in [("11000", "0x909ca70a"), ("11010", "0x909ca70b")] {
        ensure!(
            forks
                .iter()
                .any(|fork| fork["epoch"] == epoch && fork["current_version"] == version),
            "missing beacon fork {version} at epoch {epoch}: {schedule}"
        );
    }
    Ok(())
}

async fn exercise(profile: &Path, bins: &Path, manager: &Path) -> Result<()> {
    let connect = || ManagerClient::new(profile.into(), manager.into(), bins.into());
    let first = connect();
    let busy_port = std::net::TcpListener::bind(("127.0.0.1", 9506))?;
    let conflict = first
        .start(Role::Execution, StartOptions::default())
        .await
        .unwrap_err();
    ensure!(
        format!("{conflict:#}").contains("9506"),
        "missing occupied-port diagnosis"
    );
    ensure!(
        !profile.join(".execution.owner").exists(),
        "unstarted EL reserved an owner"
    );
    drop(busy_port);
    ensure!(first.status().await?.nodes.iter().all(|n| !n.running));
    // This test runs with --network none, so start the beacon from genesis.
    let mut beacon = NetworkProfile::load(profile)?.clients.beacon;
    beacon.sync_mode = lollipop_node_manager::options::BeaconSyncMode::Genesis;
    first
        .configure(OptionsUpdate {
            beacon: Some(beacon),
            ..Default::default()
        })
        .await?;
    let saved_options = fs::read(profile.join("client-options.json"))?;
    first
        .start(Role::Execution, StartOptions::default())
        .await?;
    let el = owned_pid(&first, Role::Execution, &bins.join("gpop"), profile).await?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let height: u64 = eventually("execution RPC", || async {
        let status = first.status().await?;
        ensure!(status.chain_id == Some(1213), "wrong or missing chain ID: {:?}", status.chain_id);
        let block: Value = http.post("http://127.0.0.1:9506")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"eth_getBlockByNumber","params":["latest",false]}))
            .send().await?.error_for_status()?.json().await?;
        let encoded = block["result"]["number"].as_str().context("missing block number")?;
        let direct = u64::from_str_radix(encoded.trim_start_matches("0x"), 16)?;
        ensure!(status.block_height == Some(direct), "snapshot and execution block number differ");
        Ok(direct)
    }).await?;
    let jwt = profile.join("jwt.hex");
    let original = fs::read(&jwt)?;
    let mut incorrect = original.clone();
    incorrect[0] = if incorrect[0] == b'a' { b'b' } else { b'a' };
    fs::write(&jwt, incorrect)?;
    let mismatch = first
        .start(Role::Beacon, StartOptions::default())
        .await
        .unwrap_err();
    ensure!(
        format!("{mismatch:#}").contains("JWT"),
        "missing Engine authentication diagnosis"
    );
    ensure!(
        !profile.join(".beacon.owner").exists(),
        "unauthenticated beacon started"
    );
    fs::write(&jwt, original)?;
    eventually("Engine API and beacon launch", || {
        first.start(Role::Beacon, StartOptions::default())
    })
    .await?;
    let bn = owned_pid(&first, Role::Beacon, &bins.join("poprysm"), profile).await?;
    let version = eventually("beacon REST version", || async {
        let data: Value = http
            .get("http://127.0.0.1:33500/eth/v1/node/version")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(data["data"]["version"]
            .as_str()
            .filter(|v| !v.is_empty())
            .context("missing client version")?
            .to_owned())
    })
    .await?;
    check_mainnet_forks(&http, bins).await?;
    let el_logs = first.logs(Role::Execution, 100).await?;
    let bn_logs = first.logs(Role::Beacon, 100).await?;
    ensure!(
        !el_logs.is_empty() && !bn_logs.is_empty(),
        "missing real node output"
    );

    drop(first);
    let reopened = connect();
    let (el_start, bn_start) = tokio::join!(
        reopened.start(Role::Execution, StartOptions::default()),
        reopened.start(Role::Beacon, StartOptions::default()),
    );
    el_start?;
    bn_start?;
    ensure!(el == owned_pid(&reopened, Role::Execution, &bins.join("gpop"), profile).await?);
    ensure!(bn == owned_pid(&reopened, Role::Beacon, &bins.join("poprysm"), profile).await?);
    ensure!(
        reopened.stop(Role::Execution).await.is_err(),
        "manager stopped execution before beacon"
    );
    ensure!(reopened.reset_sync(SyncScope::Both).await.is_err());
    let chain = profile.join("execution/gpop/chaindata");
    let beacon_db = profile.join("beacon/beaconchaindata/beaconchain.db");
    ensure!(chain.is_dir() && beacon_db.is_file());
    reopened.stop(Role::Beacon).await?;
    reopened.reset_sync(SyncScope::Beacon).await?;
    ensure!(chain.is_dir() && !beacon_db.exists());
    reopened.stop(Role::Execution).await?;
    let identity = profile.join("execution/gpop/nodekey");
    let original_identity = fs::read(&identity)?;
    reopened.reset_sync(SyncScope::Both).await?;
    ensure!(!chain.exists() && original_identity == fs::read(identity)?);
    ensure!(reopened
        .status()
        .await?
        .nodes
        .iter()
        .all(|n| !n.running && n.pid.is_none()));
    for (role, previous) in [(Role::Execution, el_logs), (Role::Beacon, bn_logs)] {
        let retained = reopened.logs(role, 500).await?;
        ensure!(
            previous.iter().any(|line| retained.contains(line)),
            "lost {} logs",
            role.name()
        );
    }
    use lollipop_node_manager::{
        network::NetworkProfile, options::OptionsUpdate, query::NodeQuery,
    };
    let mut options = NetworkProfile::load(profile)?.clients;
    options.execution.http_ip = "127.0.0.2".parse()?;
    options.execution.rpc_port = 18545;
    options.execution.engine_port = 18551;
    options.execution.json_logs = true;
    options.execution.sync_mode = lollipop_node_manager::options::SyncMode::Full;
    options.execution.nat = lollipop_node_manager::options::NatMode::Upnp;
    options.execution.no_discovery = true;
    options.beacon.http_ip = "0.0.0.0".parse()?;
    options.beacon.rest_port = 15052;
    options.beacon.quic_port = 13999;
    options.beacon.subscribe_all_subnets = true;
    options.beacon.enable_upnp = true;
    let mut conflicting = options.beacon.clone();
    conflicting.rest_port = options.execution.engine_port;
    let edits = OptionsUpdate {
        execution: Some(options.execution.clone()),
        beacon: Some(options.beacon.clone()),
    };
    ensure!(reopened
        .configure(OptionsUpdate {
            beacon: Some(conflicting),
            ..edits.clone()
        })
        .await
        .is_err());
    ensure!(
        fs::read(profile.join("client-options.json"))? == saved_options,
        "partial options write"
    );
    reopened.configure(edits).await?;
    drop(reopened.shutdown_and_wait().await?);
    let reopened = connect();
    ensure!(NetworkProfile::load(profile)?.clients == options);
    ensure!(
        reopened.query(NodeQuery::ChainId).await.is_err(),
        "queried a stopped node"
    );
    // Restart with the saved options and query the real endpoints via IPC.
    reopened
        .start(Role::Execution, StartOptions::default())
        .await?;
    eventually("beacon restart", || {
        reopened.start(Role::Beacon, StartOptions::default())
    })
    .await?;
    let el = owned_pid(&reopened, Role::Execution, &bins.join("gpop"), profile).await?;
    let bn = owned_pid(&reopened, Role::Beacon, &bins.join("poprysm"), profile).await?;
    let argv = |pid| -> Result<Vec<String>> {
        let bytes = fs::read(format!("/proc/{pid}/cmdline"))?;
        Ok(bytes
            .split(|&b| b == 0)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect())
    };
    let execution_args = argv(el)?;
    ensure!(execution_args
        .windows(2)
        .any(|pair| pair == ["--syncmode", "full"]));
    ensure!(execution_args
        .windows(2)
        .any(|pair| pair == ["--nat", "upnp"]));
    ensure!(argv(bn)?.iter().any(|arg| arg == "--enable-upnp"));
    let mut illegal = options.execution;
    illegal.rpc_port += 1;
    ensure!(
        reopened
            .configure(OptionsUpdate {
                execution: Some(illegal),
                beacon: None
            })
            .await
            .is_err(),
        "updated a running node"
    );
    let chain = eventually("RPC on configured IP and port", || {
        reopened.query(NodeQuery::ChainId)
    })
    .await?;
    ensure!(chain == json!("0x4bd"), "unexpected chain ID: {chain}");
    let beacon = eventually("REST on configured port", || {
        reopened.query(NodeQuery::BeaconVersion)
    })
    .await?;
    ensure!(beacon["version"].as_str().is_some());
    for op in [
        NodeQuery::ClientVersion,
        NodeQuery::LatestBlock,
        NodeQuery::ExecutionPeers,
        NodeQuery::ExecutionSync,
        NodeQuery::Accounts,
        NodeQuery::BeaconSync,
        NodeQuery::BeaconPeers,
        NodeQuery::Genesis,
        NodeQuery::Finality,
    ] {
        ensure!(!reopened.query(op).await?.is_null());
    }
    let console = |command: &str| {
        reopened.query(NodeQuery::Console {
            command: command.to_owned(),
        })
    };
    ensure!(console("eth_chainId").await? == chain);
    ensure!(console(r#"eth_getBlockByNumber ["0x0", false]"#).await?["number"] == "0x0");
    ensure!(console(r#"eth_getBlockByNumber ["0x7fffffff", false]"#)
        .await?
        .is_null());
    ensure!(format!("{:#}", console("eth_missingMethod").await.unwrap_err()).contains("-32601"));
    ensure!(console("eth_getBlockByNumber [bad]").await.is_err());
    let balance = reopened
        .query(NodeQuery::Balance {
            address: format!("0x{}", "0".repeat(40)),
        })
        .await?;
    ensure!(balance.as_str().is_some_and(|n| n.starts_with("0x")));
    let header = reopened
        .query(NodeQuery::Header { slot: "0".into() })
        .await?;
    ensure!(header["header"]["message"]["slot"] == json!("0"));
    let idle = reopened.shutdown_and_wait().await?;
    for pid in [el, bn] {
        ensure!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "child survived complete shutdown"
        );
    }
    for role in Role::ALL {
        ensure!(
            !profile.join(format!(".{}.owner", role.name())).exists(),
            "owner survived complete shutdown"
        );
    }
    ensure!(
        lollipop_node_manager::lock_idle_profile(profile)?.is_none(),
        "idle lock not retained"
    );
    drop(idle);
    eprintln!("verified real clients: EL height {height}, beacon {version}, persisted logs, full shutdown of PIDs {el}/{bn}");
    Ok(())
}

#[tokio::test]
#[ignore = "requires real pinned binaries inside a Linux container with --network none"]
async fn packaged_clients_survive_gui_reconnect_and_stop_in_order() -> Result<()> {
    // Some Linux kernels create dormant GRE/tunnel devices even with Docker's
    // network=none. Check interface flags, not the raw directory entry count.
    ensure!(
        Path::new("/.dockerenv").is_file(),
        "use a disposable Docker container"
    );
    for entry in fs::read_dir("/sys/class/net")? {
        let entry = entry?;
        if !entry.path().is_dir() {
            continue;
        }
        let flags = fs::read_to_string(entry.path().join("flags"))?;
        let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16)?;
        ensure!(
            entry.file_name() == "lo" || flags & (libc::IFF_UP as u32) == 0,
            "run this test in a fresh --network none container"
        );
    }
    let bins = PathBuf::from(
        std::env::var_os("LOLLIPOP_BUNDLED_NODES").context("set LOLLIPOP_BUNDLED_NODES")?,
    )
    .canonicalize()?;
    for name in ["gpop", "poprysm"] {
        lollipop_key_tools::verify_binary(name, &bins.join(name))?;
    }
    let manager = std::env::var_os("LOLLIPOP_BUNDLED_MANAGER")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_lollipop-node-manager")));
    let profile = tempfile::tempdir()?;
    let cleanup = ManagerClient::new(profile.path().into(), manager.clone(), bins.clone());
    let result = exercise(profile.path(), &bins, &manager).await;
    if result.is_err() {
        for role in [Role::Execution, Role::Beacon] {
            if let Ok(lines) = cleanup.logs(role, 12).await {
                eprintln!("{}: {}", role.name(), lines.join("\n"));
            }
        }
    }
    let shut_down = cleanup.shutdown_and_wait().await.map(|_| ());
    result?;
    shut_down
}
