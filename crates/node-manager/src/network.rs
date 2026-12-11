//! A network definition belongs to a data directory for its entire lifetime.
use crate::options::ClientOptions;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ports {
    pub execution_rpc: u16,
    pub engine: u16,
    pub beacon_rest: u16,
    pub beacon_grpc: u16,
    pub execution_p2p: u16,
    pub beacon_tcp: u16,
    pub beacon_udp: u16,
    pub beacon_metrics: u16,
    pub validator_metrics: u16,
}
impl Default for Ports {
    fn default() -> Self {
        Self {
            execution_rpc: 9506,
            engine: 9551,
            beacon_rest: 33500,
            beacon_grpc: 34000,
            execution_p2p: 60606,
            beacon_tcp: 33000,
            beacon_udp: 32000,
            beacon_metrics: 35050,
            validator_metrics: 35051,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct NetworkProfile {
    pub name: String,
    pub chain_id: u64,
    pub checkpoint_block: u64,
    pub checkpoint_hash: String,
    pub fork_version: String,
    pub exit_fork_version: String,
    pub genesis_validators_root: Option<String>,
    pub deposit_address: String,
    pub deposit_block: u64,
    pub clients: ClientOptions,
    pub validator_metrics: u16,
    pub el_genesis: Option<PathBuf>,
    pub beacon_config: Option<PathBuf>,
    pub beacon_genesis: Option<PathBuf>,
    pub execution_bootnodes: Vec<String>,
    pub beacon_bootnodes: Vec<String>,
}
impl Default for NetworkProfile {
    fn default() -> Self {
        Self {
            name: "Popcateum Mainnet".into(),
            chain_id: 1213,
            checkpoint_block: 8_905_000,
            checkpoint_hash: "0x6daf425e50f48a5baafa733fea0742784f58e8147d72668eed8331f38e66863e"
                .into(),
            fork_version: "0x909ca700".into(),
            exit_fork_version: "0x909ca702".into(),
            genesis_validators_root: None,
            deposit_address: "0x909ca70000000000000000000000000000000001".into(),
            deposit_block: 8_905_000,
            clients: ClientOptions::defaults(
                &Ports::default(),
                false,
                false,
                "https://dataseed.popcateum.org",
            ),
            validator_metrics: Ports::default().validator_metrics,
            el_genesis: None,
            beacon_config: None,
            beacon_genesis: None,
            execution_bootnodes: vec![],
            beacon_bootnodes: vec![],
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asset {
    file: String,
    sha256: String,
}
impl Asset {
    fn path(&self, base: &Path) -> Result<PathBuf> {
        let p = Path::new(&self.file);
        ensure!(
            matches!(
                p.components().collect::<Vec<_>>().as_slice(),
                [std::path::Component::Normal(_)]
            ) && !self.file.contains(['/', '\\', ':'])
                && self.file != "network.json",
            "네트워크 파일에는 단일 파일명이 필요합니다."
        );
        let path = base.join(p);
        ensure!(
            fs::symlink_metadata(&path)?.file_type().is_file(),
            "일반 파일을 지정하세요."
        );
        let mut h = Sha256::new();
        io::copy(&mut fs::File::open(&path)?, &mut h)?;
        ensure!(
            hex::encode(h.finalize()).eq_ignore_ascii_case(&self.sha256),
            "{} SHA-256 불일치",
            self.file
        );
        Ok(path)
    }
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rehearsal {
    name: String,
    chain_id: u64,
    checkpoint_block: u64,
    checkpoint_hash: String,
    fork_version: String,
    exit_fork_version: String,
    genesis_validators_root: Option<String>,
    deposit_address: String,
    deposit_block: u64,
    ports: Ports,
    el_genesis: Asset,
    beacon_config: Asset,
    beacon_genesis: Option<Asset>,
    #[serde(default)]
    execution_bootnodes: Vec<String>,
    #[serde(default)]
    beacon_bootnodes: Vec<String>,
}
fn fixed_hex(s: &str, bytes: usize) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|x| x.len() == bytes * 2 && x.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn matches_hex(value: Option<&serde_yaml::Value>, expected: &str) -> bool {
    value.is_some_and(|v| {
        v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(expected))
            || (v.as_u64().is_some() && v.as_u64() == u64::from_str_radix(&expected[2..], 16).ok())
    })
}
impl Rehearsal {
    fn load(file: &Path) -> Result<Self> {
        ensure!(
            file.metadata()?.len() <= 1024 * 1024,
            "네트워크 프로필이 너무 큽니다."
        );
        serde_json::from_slice(&fs::read(file)?).context("리허설 network.json 형식 오류")
    }
    fn resolve(&self, dir: &Path) -> Result<NetworkProfile> {
        ensure!(
            !self.name.trim().is_empty()
                && self.name.len() <= 100
                && !self.name.chars().any(char::is_control)
                && self.name != "Popcateum Mainnet",
            "별도의 리허설 네트워크 이름을 지정하세요."
        );
        ensure!(
            self.chain_id > 0
                && fixed_hex(&self.fork_version, 4)
                && fixed_hex(&self.exit_fork_version, 4)
                && fixed_hex(&self.deposit_address, 20)
                && fixed_hex(&self.checkpoint_hash, 32)
                && self
                    .genesis_validators_root
                    .as_ref()
                    .is_none_or(|v| fixed_hex(v, 32)),
            "체인 ID, 포크, 루트, 계약 주소를 확인하세요."
        );
        ensure!(
            !self.fork_version.eq_ignore_ascii_case("0x909ca700"),
            "리허설에는 메인넷과 구분되는 예치 포크 버전이 필요합니다."
        );
        let p = &self.ports;
        let tcp = [
            p.execution_rpc,
            p.engine,
            p.beacon_rest,
            p.beacon_grpc,
            p.execution_p2p,
            p.beacon_tcp,
            p.beacon_metrics,
            p.validator_metrics,
        ];
        ensure!(
            tcp.iter().all(|n| *n > 0)
                && tcp.iter().collect::<HashSet<_>>().len() == tcp.len()
                && p.beacon_udp > 0
                && p.beacon_udp != p.execution_p2p
                && p.beacon_udp != p.beacon_tcp,
            "로컬 포트가 중복되거나 0입니다."
        );
        for (peers, prefix) in [
            (&self.execution_bootnodes, "enode://"),
            (&self.beacon_bootnodes, "enr:"),
        ] {
            ensure!(
                peers.iter().all(|v| v.starts_with(prefix)
                    && v.len() < 4096
                    && !v
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace() || c == ',')),
                "부트노드 주소를 확인하세요."
            );
        }
        let el = self.el_genesis.path(dir)?;
        let beacon = self.beacon_config.path(dir)?;
        let genesis: serde_json::Value = serde_json::from_reader(fs::File::open(&el)?)?;
        let id = &genesis["config"]["chainId"];
        let id = id.as_u64().or_else(|| {
            id.as_str().and_then(|s| {
                s.strip_prefix("0x")
                    .and_then(|h| u64::from_str_radix(h, 16).ok())
                    .or_else(|| s.parse().ok())
            })
        });
        ensure!(
            id == Some(self.chain_id),
            "실행 genesis의 chainId가 프로필과 다릅니다."
        );
        let consensus: serde_yaml::Value = serde_yaml::from_reader(fs::File::open(&beacon)?)?;
        ensure!(
            matches_hex(consensus.get("GENESIS_FORK_VERSION"), &self.fork_version),
            "비콘 설정의 genesis fork version이 다릅니다."
        );
        if let Some(addr) = consensus.get("DEPOSIT_CONTRACT_ADDRESS") {
            ensure!(
                matches_hex(Some(addr), &self.deposit_address),
                "비콘 설정의 예치 계약 주소가 다릅니다."
            );
        }
        Ok(NetworkProfile {
            name: self.name.clone(),
            chain_id: self.chain_id,
            checkpoint_block: self.checkpoint_block,
            checkpoint_hash: self.checkpoint_hash.to_ascii_lowercase(),
            fork_version: self.fork_version.to_ascii_lowercase(),
            exit_fork_version: self.exit_fork_version.to_ascii_lowercase(),
            genesis_validators_root: self
                .genesis_validators_root
                .as_ref()
                .map(|s| s.to_ascii_lowercase()),
            deposit_address: self.deposit_address.to_ascii_lowercase(),
            deposit_block: self.deposit_block,
            clients: ClientOptions::defaults(
                &self.ports,
                self.execution_bootnodes.is_empty(),
                self.beacon_bootnodes.is_empty(),
                "",
            ),
            validator_metrics: self.ports.validator_metrics,
            el_genesis: Some(el),
            beacon_config: Some(beacon),
            beacon_genesis: self
                .beacon_genesis
                .as_ref()
                .map(|asset| asset.path(dir))
                .transpose()?,
            execution_bootnodes: self.execution_bootnodes.clone(),
            beacon_bootnodes: self.beacon_bootnodes.clone(),
        })
    }
}

impl NetworkProfile {
    pub fn is_mainnet(&self) -> bool {
        self.el_genesis.is_none()
    }
    pub fn load(root: &Path) -> Result<Self> {
        let mut network = Self::load_definition(root)?;
        network.clients = ClientOptions::load(root, network.clients)?;
        network.validate_clients(&network.clients)?;
        Ok(network)
    }
    pub fn validate_clients(&self, clients: &ClientOptions) -> Result<()> {
        clients.validate(
            self.validator_metrics,
            !self.is_mainnet() && self.execution_bootnodes.is_empty(),
            !self.is_mainnet() && self.beacon_bootnodes.is_empty(),
        )
    }
    fn load_definition(root: &Path) -> Result<Self> {
        let dir = root.join("network");
        if !dir.try_exists()? {
            ensure!(
                !root.join(".lollipop-rehearsal").try_exists()?,
                "리허설 프로필이 누락되었습니다."
            );
            return Ok(Self::default());
        }
        Rehearsal::load(&dir.join("network.json"))?.resolve(&dir)
    }
    pub fn deposit_json(&self) -> Result<String> {
        Ok(serde_json::to_string(
            &serde_json::json!({"network_name": if self.is_mainnet() {"popcateum"} else {"rehearsal"},
            "genesis_fork_version":self.fork_version,"exit_fork_version":self.exit_fork_version,"multiplier":1,
            "min_activation_amount":32,"min_deposit_amount":1}),
        )?)
    }

    /// Copy operator-provided public artifacts into a *fresh* isolated directory. Publishing
    /// the checksum manifest and its files together avoids mixing networks after interruption.
    pub fn install_rehearsal(root: &Path, manifest: &Path) -> Result<()> {
        ensure!(
            root.is_absolute() && manifest.is_absolute(),
            "절대 경로를 사용하세요."
        );
        fs::create_dir_all(root)?;
        for file in fs::read_dir(root)? {
            let name = file?.file_name();
            if name != ".manager.lock"
                && name != ".lollipop-rehearsal"
                && name != ".lollipop-profile"
                && name != ".DS_Store"
                && name != "desktop.ini"
                && name != "Thumbs.db"
            {
                bail!("새 리허설용 빈 폴더를 선택하세요.");
            }
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".manager.lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock).context("프로필이 사용 중입니다.")?;
        let package = Rehearsal::load(manifest)?;
        let stage = tempfile::tempdir_in(root)?;
        let src = manifest.parent().context("프로필 파일 경로 오류")?;
        for asset in [&package.el_genesis, &package.beacon_config]
            .into_iter()
            .chain(package.beacon_genesis.iter())
        {
            let from = asset.path(src)?;
            fs::copy(from, stage.path().join(&asset.file))?;
        }
        package.resolve(stage.path())?;
        fs::write(
            stage.path().join("network.json"),
            serde_json::to_vec_pretty(&package)?,
        )?;
        fs::write(root.join(".lollipop-rehearsal"), b"1\n")?;
        fs::rename(stage.path(), root.join("network"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_rehearsal_cannot_fall_back_to_mainnet() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(NetworkProfile::load(tmp.path()).unwrap().is_mainnet());
        fs::write(tmp.path().join(".lollipop-rehearsal"), b"1").unwrap();
        assert!(NetworkProfile::load(tmp.path()).is_err());
    }
}
