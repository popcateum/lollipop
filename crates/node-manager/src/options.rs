//! Launch settings are local to a profile. Network identity and signing data
//! remain in the immutable network manifest.
use crate::network::Ports;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncMode {
    #[default]
    Snap,
    Full,
}
impl SyncMode {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Snap => "snap",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NatMode {
    #[default]
    Any,
    Upnp,
    Pmp,
    None,
}
impl NatMode {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Upnp => "upnp",
            Self::Pmp => "pmp",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionOptions {
    #[serde(default)]
    pub sync_mode: SyncMode,
    #[serde(default)]
    pub archive_mode: bool,
    #[serde(default)]
    pub history_chain: String,
    pub nat: NatMode,
    pub http_ip: IpAddr,
    pub rpc_port: u16,
    pub engine_port: u16,
    pub p2p_port: u16,
    pub discovery_port: u16,
    pub max_peers: u16,
    pub no_discovery: bool,
    pub json_logs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BeaconSyncMode {
    Genesis,
    Checkpoint,
}

impl BeaconSyncMode {
    fn for_url(url: &str) -> Self {
        if url.is_empty() {
            Self::Genesis
        } else {
            Self::Checkpoint
        }
    }
}

/// Numeric options exposed by the bundled Poprysm beacon command.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BeaconFlag {
    pub name: &'static str,
    label: &'static str,
    pub default_value: i32,
    min: i32,
    max: i32,
}

impl BeaconFlag {
    const fn new(
        name: &'static str,
        label: &'static str,
        default_value: i32,
        min: i32,
        max: i32,
    ) -> Self {
        Self {
            name,
            label,
            default_value,
            min,
            max,
        }
    }
}

pub const BEACON_ADVANCED_FLAGS: &[BeaconFlag] = &[
    BeaconFlag::new("block-batch-limit", "블록 배치 한도", 64, 1, 128),
    // Poprysm's initial sync fetcher reserves one batch from the burst capacity.
    BeaconFlag::new(
        "block-batch-limit-burst-factor",
        "블록 버스트 배수",
        2,
        2,
        i32::MAX,
    ),
    BeaconFlag::new("blob-batch-limit", "블롭 배치 한도", 384, 1, i32::MAX),
    BeaconFlag::new(
        "blob-batch-limit-burst-factor",
        "블롭 버스트 배수",
        3,
        1,
        i32::MAX,
    ),
    BeaconFlag::new(
        "data-column-batch-limit",
        "데이터 컬럼 배치 한도",
        4096,
        1,
        i32::MAX,
    ),
    BeaconFlag::new(
        "data-column-batch-limit-burst-factor",
        "데이터 컬럼 버스트 배수",
        4,
        1,
        i32::MAX,
    ),
    BeaconFlag::new(
        "min-sync-peers",
        "동기화 시작에 필요한 피어 수",
        1,
        0,
        i32::MAX,
    ),
    BeaconFlag::new(
        "max-concurrent-dials",
        "동시 피어 연결 시도 수 (0은 자동)",
        0,
        0,
        i32::MAX,
    ),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeaconOptions {
    pub sync_mode: BeaconSyncMode,
    pub checkpoint_sync_url: String,
    #[serde(default)]
    pub enable_upnp: bool,
    pub http_ip: IpAddr,
    pub rest_port: u16,
    pub grpc_port: u16,
    pub metrics_port: u16,
    pub tcp_port: u16,
    pub udp_port: u16,
    pub quic_port: u16,
    pub max_peers: u16,
    pub no_discovery: bool,
    pub subscribe_all_subnets: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub advanced: BTreeMap<String, i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_bootnodes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientOptions {
    pub execution: ExecutionOptions,
    pub beacon: BeaconOptions,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionsUpdate {
    pub execution: Option<ExecutionOptions>,
    pub beacon: Option<BeaconOptions>,
}

impl ClientOptions {
    pub(crate) fn defaults(
        p: &Ports,
        isolated_el: bool,
        isolated_bn: bool,
        checkpoint_sync_url: &str,
    ) -> Self {
        let http_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        Self {
            execution: ExecutionOptions {
                sync_mode: SyncMode::Snap,
                archive_mode: false,
                history_chain: String::new(),
                nat: if isolated_el {
                    NatMode::None
                } else {
                    NatMode::Any
                },
                http_ip,
                rpc_port: p.execution_rpc,
                engine_port: p.engine,
                p2p_port: p.execution_p2p,
                discovery_port: p.execution_p2p,
                max_peers: if isolated_el { 0 } else { 50 },
                no_discovery: isolated_el,
                json_logs: false,
            },
            beacon: BeaconOptions {
                sync_mode: BeaconSyncMode::for_url(checkpoint_sync_url),
                checkpoint_sync_url: checkpoint_sync_url.into(),
                enable_upnp: false,
                http_ip,
                rest_port: p.beacon_rest,
                grpc_port: p.beacon_grpc,
                metrics_port: p.beacon_metrics,
                tcp_port: p.beacon_tcp,
                udp_port: p.beacon_udp,
                quic_port: p.beacon_tcp,
                max_peers: 100,
                no_discovery: isolated_bn,
                subscribe_all_subnets: false,
                advanced: BTreeMap::new(),
                peers: Vec::new(),
                additional_bootnodes: Vec::new(),
            },
        }
    }
    pub(crate) fn load(root: &Path, defaults: Self) -> Result<Self> {
        let file = match fs::File::open(root.join("client-options.json")) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(defaults),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            file.metadata()?.len() <= 64 * 1024,
            "실행 옵션 파일 크기 초과"
        );
        let mut value: serde_json::Value =
            serde_json::from_reader(file).context("실행 옵션 파일 읽기 실패")?;
        // Missing settings inherit the network's defaults. Preserve explicit user choices.
        if let Some(execution) = value.get_mut("execution").and_then(|v| v.as_object_mut()) {
            execution
                .entry("nat")
                .or_insert_with(|| defaults.execution.nat.flag().into());
        }
        if let Some(beacon) = value.get_mut("beacon").and_then(|v| v.as_object_mut()) {
            let url = beacon
                .entry("checkpointSyncUrl")
                .or_insert_with(|| defaults.beacon.checkpoint_sync_url.into());
            let mode = BeaconSyncMode::for_url(url.as_str().unwrap_or_default());
            beacon
                .entry("syncMode")
                .or_insert(serde_json::to_value(mode)?);
        }
        serde_json::from_value(value).context("저장된 클라이언트 실행 옵션을 확인하세요")
    }
    pub(crate) fn save(&self, root: &Path) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.flush()?;
        ensure!(
            file.as_file().metadata()?.len() <= 64 * 1024,
            "실행 옵션이 64 KiB를 초과했습니다. 피어 주소 수를 줄이세요."
        );
        file.as_file().sync_all()?;
        file.persist(root.join("client-options.json"))?;
        Ok(())
    }
    pub(crate) fn validate(
        &self,
        validator_metrics: u16,
        isolated_el: bool,
        isolated_bn: bool,
    ) -> Result<()> {
        let e = &self.execution;
        let b = &self.beacon;
        validate_history_chain(&e.history_chain)?;
        crate::beacon_peers::validate(&b.peers, &b.additional_bootnodes, isolated_bn)?;
        for (name, value) in &b.advanced {
            let flag = BEACON_ADVANCED_FLAGS
                .iter()
                .find(|flag| flag.name == name)
                .with_context(|| format!("지원하지 않는 비콘 고급 옵션입니다 (--{name})."))?;
            ensure!(
                (flag.min..=flag.max).contains(value),
                "--{name} 값은 {}~{} 사이의 정수여야 합니다.",
                flag.min,
                flag.max
            );
        }
        if b.sync_mode == BeaconSyncMode::Checkpoint {
            let address = &b.checkpoint_sync_url;
            let authority = address
                .split_once("://")
                .map(|(_, host)| host.trim_end_matches('/'))
                .unwrap_or_default();
            ensure!(
                !authority.is_empty() && !authority.contains(['/', '\\', '?', '#'])
                    && !address.contains(char::is_whitespace)
                    && reqwest::Url::parse(address).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host()),
                "체크포인트에는 http:// 또는 https://로 시작하는 비콘 API의 기본 주소를 입력하세요."
            );
        }
        ensure!(
            !isolated_el || e.nat == NatMode::None,
            "격리 리허설에서는 실행 노드의 NAT 포트 매핑을 꺼야 합니다."
        );
        ensure!(
            !isolated_bn || !b.enable_upnp,
            "격리 리허설에서는 비콘 노드의 UPnP를 꺼야 합니다."
        );
        for ports in [
            &[
                e.rpc_port,
                e.engine_port,
                e.p2p_port,
                b.rest_port,
                b.grpc_port,
                b.metrics_port,
                b.tcp_port,
                validator_metrics,
            ][..],
            &[e.discovery_port, b.udp_port, b.quic_port][..],
        ] {
            ensure!(!ports.contains(&0) && ports.iter().collect::<HashSet<_>>().len()==ports.len(), "같은 프로토콜의 포트가 중복되었습니다. 1~65535 사이의 서로 다른 포트를 입력하세요.");
        }
        ensure!(
            !isolated_el || (e.no_discovery && e.max_peers == 0),
            "격리 리허설에서는 실행 노드의 피어 탐색을 끄고 최대 피어를 0으로 설정하세요."
        );
        ensure!(
            !isolated_bn || b.no_discovery,
            "격리 리허설에서는 비콘 피어 탐색을 꺼야 합니다."
        );
        Ok(())
    }
}

fn validate_history_chain(value: &str) -> Result<()> {
    if matches!(value, "" | "all" | "postmerge" | "postprague" | "postosaka") {
        return Ok(());
    }
    let (number, hash) = value.split_once(':').context(
        "체인 이력 보관 기준에는 블록 번호:블록 해시 또는 gpop이 지원하는 정책 이름을 입력하세요.",
    )?;
    ensure!(
        number.bytes().all(|b| b.is_ascii_digit()) && number.parse::<u64>().is_ok_and(|n| n > 0),
        "체인 이력 보관 기준의 블록 번호는 1 이상의 64비트 십진 정수여야 합니다."
    );
    let encoded = hash.strip_prefix("0x").or_else(|| hash.strip_prefix("0X"));
    let mut bytes = [0u8; 32];
    ensure!(
        encoded.is_some_and(|digits| hex::decode_to_slice(digits, &mut bytes).is_ok())
            && bytes != [0; 32],
        "블록 해시는 0x로 시작하는 64자리 16진수여야 하며, 모두 0인 해시는 사용할 수 없습니다."
    );
    Ok(())
}

fn local_endpoint(ip: IpAddr, port: u16) -> SocketAddr {
    let host = match ip {
        IpAddr::V4(v) if v.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(v) if v.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        v => v,
    };
    SocketAddr::new(host, port)
}
impl ExecutionOptions {
    pub fn rpc(&self) -> SocketAddr {
        local_endpoint(self.http_ip, self.rpc_port)
    }
}
impl BeaconOptions {
    pub fn rest(&self) -> SocketAddr {
        local_endpoint(self.http_ip, self.rest_port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_history_cutoffs_are_rejected() {
        let hash = format!("0x{}", "12".repeat(32));
        for invalid in [
            "9000000".into(),
            "custom".into(),
            "1:0xab".into(),
            format!("0:{hash}"),
            format!("18446744073709551616:{hash}"),
            format!("+1:{hash}"),
            format!("10:0x{}", "00".repeat(32)),
            format!("10:0x{}", "gg".repeat(32)),
        ] {
            assert!(validate_history_chain(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn old_options_inherit_profile_defaults() {
        for defaults in [
            crate::network::NetworkProfile::default().clients,
            ClientOptions::defaults(&Ports::default(), true, true, ""),
        ] {
            let mut old = serde_json::to_value(&defaults).unwrap();
            let exec = old["execution"].as_object_mut().unwrap();
            exec.remove("nat");
            exec.remove("historyChain");
            exec.remove("syncMode");
            exec.remove("archiveMode");
            let beacon = old["beacon"].as_object_mut().unwrap();
            beacon.remove("syncMode");
            beacon.remove("enableUpnp");
            beacon.remove("checkpointSyncUrl");
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join("client-options.json"), old.to_string()).unwrap();
            assert_eq!(
                ClientOptions::load(root.path(), defaults.clone()).unwrap(),
                defaults
            );
        }
    }
}
