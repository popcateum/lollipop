//! Construct known client arguments. Network artifacts and peer strings are validated by the profile loader.
use crate::beacon_peers::MAINNET_BOOTSTRAP_TREE;
use crate::network::NetworkProfile;
use crate::options::{BeaconSyncMode, BEACON_ADVANCED_FLAGS};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, process::Stdio, time::Duration};
use tempfile::NamedTempFile;
use tokio::process::Command;

pub fn execution(cmd: &mut Command, network: &NetworkProfile, dir: &Path, jwt: &Path) {
    let p = &network.clients.execution;
    cmd.arg("--ipcdisable")
        .arg("--datadir")
        .arg(dir)
        .arg("--networkid")
        .arg(network.chain_id.to_string())
        .args(["--http", "--http.addr"])
        .arg(p.http_ip.to_string())
        .arg("--http.port")
        .arg(p.rpc_port.to_string())
        .args([
            "--http.api",
            "eth,net,web3",
            "--authrpc.addr",
            "127.0.0.1",
            "--authrpc.port",
        ])
        .arg(p.engine_port.to_string())
        .arg("--authrpc.jwtsecret")
        .arg(jwt)
        .arg("--port")
        .arg(p.p2p_port.to_string())
        .arg("--discovery.port")
        .arg(p.discovery_port.to_string())
        .args(["--syncmode", p.sync_mode.flag(), "--nat", p.nat.flag()])
        .arg("--maxpeers")
        .arg(p.max_peers.to_string());
    if p.archive_mode {
        cmd.args(["--gcmode", "archive", "--history.state", "0"]);
    }
    if !p.history_chain.is_empty() {
        cmd.arg("--history.chain").arg(&p.history_chain);
    }
    if p.no_discovery {
        cmd.arg("--nodiscover");
    }
    if p.json_logs {
        cmd.args(["--log.format", "json"]);
    }
    if !network.is_mainnet() {
        cmd.arg("--discovery.dns=")
            .arg("--bootnodes")
            .arg(network.execution_bootnodes.join(","));
    }
}

pub fn beacon(cmd: &mut Command, network: &NetworkProfile, dir: &Path, jwt: &Path) {
    let p = &network.clients.beacon;
    #[cfg(windows)]
    let dir = {
        // Poprysm v7.3.3 appends "/beaconchain.db" using Go's path.Join.
        // A slash is invalid in a verbatim Windows path. Resolve the relative
        // DB path in the existing beacon directory, including on UNC volumes.
        cmd.current_dir(dir);
        Path::new(".")
    };
    cmd.args(["beacon", "--accept-terms-of-use", "--datadir"])
        .arg(dir)
        .arg("--disable-log-colors")
        .arg("--execution-endpoint")
        .arg(format!(
            "http://127.0.0.1:{}",
            network.clients.execution.engine_port
        ))
        .arg("--jwt-secret")
        .arg(jwt)
        .args(["--rpc-host", "127.0.0.1", "--rpc-port"])
        .arg(p.grpc_port.to_string())
        .arg("--http-host")
        .arg(p.http_ip.to_string())
        .arg("--http-port")
        .arg(p.rest_port.to_string())
        .args(["--monitoring-host", "127.0.0.1", "--monitoring-port"])
        .arg(p.metrics_port.to_string())
        .arg("--p2p-tcp-port")
        .arg(p.tcp_port.to_string())
        .arg("--p2p-quic-port")
        .arg(p.quic_port.to_string())
        .arg("--p2p-udp-port")
        .arg(p.udp_port.to_string())
        .arg("--p2p-max-peers")
        .arg(p.max_peers.to_string());
    if p.sync_mode == BeaconSyncMode::Checkpoint {
        cmd.arg("--checkpoint-sync-url").arg(&p.checkpoint_sync_url);
    }
    if p.no_discovery {
        cmd.arg("--no-discovery");
    }
    if p.subscribe_all_subnets {
        cmd.arg("--subscribe-all-subnets");
    }
    if p.enable_upnp {
        cmd.arg("--enable-upnp");
    }
    for flag in BEACON_ADVANCED_FLAGS {
        if let Some(&value) = p.advanced.get(flag.name) {
            if value != flag.default_value {
                cmd.arg(format!("--{}={value}", flag.name));
            }
        }
    }
    if let Some(config) = &network.beacon_config {
        cmd.arg("--chain-config-file")
            .arg(config)
            .arg("--deposit-contract")
            .arg(&network.deposit_address)
            .arg("--contract-deployment-block")
            .arg(network.deposit_block.to_string());
        if let Some(genesis) = &network.beacon_genesis {
            cmd.arg("--genesis-state").arg(genesis);
        }
        if network.beacon_bootnodes.is_empty() {
            cmd.args(["--p2p-local-ip", "127.0.0.1"]);
        }
    }
    let mut bootnodes = network
        .beacon_bootnodes
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !p.no_discovery && !p.additional_bootnodes.is_empty() {
        if network.is_mainnet() {
            bootnodes.push(MAINNET_BOOTSTRAP_TREE);
        }
        bootnodes.extend(p.additional_bootnodes.iter().map(String::as_str));
    }
    peer_args(cmd, "--bootstrap-node", bootnodes);
    peer_args(cmd, "--peer", p.peers.iter().map(String::as_str));
}

fn peer_args<'a>(cmd: &mut Command, flag: &str, addresses: impl IntoIterator<Item = &'a str>) {
    let mut seen = std::collections::HashSet::new();
    for address in addresses {
        if seen.insert(address) {
            cmd.arg(flag).arg(address);
        }
    }
}

pub fn validator(
    cmd: &mut Command,
    network: &NetworkProfile,
    dir: &Path,
    wallet: &Path,
    password: &Path,
    fee: &str,
    options: &crate::StartOptions,
) {
    let p = &network.clients.beacon;
    cmd.args(["validator", "--accept-terms-of-use", "--datadir"])
        .arg(dir)
        .arg("--wallet-dir")
        .arg(wallet)
        .arg("--wallet-password-file")
        .arg(password)
        .arg("--suggested-fee-recipient")
        .arg(fee)
        .arg("--beacon-rpc-provider")
        .arg(format!("127.0.0.1:{}", p.grpc_port))
        .arg("--beacon-rest-api-provider")
        .arg(format!("http://{}", p.rest()))
        .args(["--monitoring-host", "127.0.0.1", "--monitoring-port"])
        .arg(network.validator_metrics.to_string());
    if !options.graffiti.is_empty() {
        cmd.arg("--graffiti").arg(&options.graffiti);
    }
    if options.doppelganger {
        cmd.arg("--enable-doppelganger");
    }
    if let Some(config) = &network.beacon_config {
        cmd.arg("--chain-config-file").arg(config);
    }
}

pub async fn init_rehearsal(binary: &Path, dir: &Path, genesis: &Path) -> Result<()> {
    let expected = hex::encode(Sha256::digest(fs::read(genesis)?));
    let ready = dir.join(".lollipop-genesis");
    let pending = dir.join(".lollipop-genesis-pending");
    if ready.try_exists()? {
        ensure!(
            fs::read_to_string(&ready)? == expected,
            "이 실행 데이터는 다른 제네시스로 초기화되었습니다"
        );
        // A disappeared database must not silently fall back to the client's default genesis.
        ensure!(
            dir.join("gpop/chaindata").is_dir(),
            "초기화된 실행 데이터베이스를 찾을 수 없습니다"
        );
        return Ok(());
    }
    if pending.try_exists()? {
        ensure!(
            fs::read_to_string(&pending)? == expected,
            "이전 초기화의 제네시스가 다릅니다"
        );
    } else {
        // An execution wallet can be created offline before the first rehearsal start.
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            ensure!(
                entry.file_name() == "keystore" && entry.file_type()?.is_dir(),
                "기존 실행 데이터를 리허설 체인으로 초기화할 수 없습니다"
            );
        }
        let mut file = NamedTempFile::new_in(dir)?;
        file.write_all(expected.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&pending)?;
    }
    // Direct output to a file so an invalid large genesis cannot flood memory.
    let init_log = std::fs::File::create(dir.join("genesis-init.log"))?;
    let mut command = Command::new(binary);
    command
        .arg("--datadir")
        .arg(dir)
        .arg("init")
        .arg(genesis)
        .stdin(Stdio::null())
        .stdout(init_log.try_clone()?)
        .stderr(init_log)
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let result = tokio::time::timeout(Duration::from_secs(60), command.status())
        .await
        .context("실행 제네시스 초기화 시간 초과")??;
    ensure!(
        result.success(),
        "gpop init 실패({result}). 실행 데이터의 genesis-init.log를 확인하세요"
    );
    fs::rename(pending, ready)?;
    Ok(())
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
