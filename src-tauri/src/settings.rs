use anyhow::{bail, Context, Result};
use lollipop_node_manager::network::NetworkProfile;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub data_dir: PathBuf,
    #[serde(default)]
    pub network_id: Option<String>,
    #[serde(default)]
    pub fee_recipient: Option<String>,
    #[serde(default)]
    pub wallet_password_file: Option<PathBuf>,
    #[serde(default)]
    pub graffiti: String,
    #[serde(default)]
    pub doppelganger: bool,
    #[serde(default)]
    pub group_start_validator: bool,
}

impl Settings {
    pub fn load(config_file: &Path, local_data: &Path) -> Result<Self> {
        match fs::read(config_file) {
            Ok(data) => {
                let mut prefs: Self =
                    serde_json::from_slice(&data).context("저장된 설정을 읽을 수 없습니다")?;
                // Migrate an older settings file only while its original profile is present.
                if prefs.network_id.is_none() && prefs.pin_profile().is_ok() {
                    prefs.save(config_file)?;
                }
                Ok(prefs)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut prefs = Self {
                    data_dir: local_data.join("profiles").join("mainnet"),
                    network_id: None,
                    fee_recipient: None,
                    wallet_password_file: None,
                    graffiti: String::new(),
                    doppelganger: false,
                    group_start_validator: false,
                };
                prepare_profile(&prefs.data_dir)?;
                prefs.pin_profile()?;
                prefs.save(config_file)?;
                Ok(prefs)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn identity(&self) -> Result<String> {
        let rehearsal = self.data_dir.join(".lollipop-rehearsal");
        let manifest = self.data_dir.join("network/network.json");
        if rehearsal.try_exists()? || manifest.try_exists()? {
            anyhow::ensure!(
                rehearsal.is_file() && manifest.is_file(),
                "리허설 네트워크 파일을 복원하세요."
            );
            anyhow::ensure!(
                manifest.metadata()?.len() <= 1024 * 1024,
                "네트워크 프로필이 너무 큽니다."
            );
            Ok(format!("sha256:{:x}", Sha256::digest(fs::read(manifest)?)))
        } else {
            anyhow::ensure!(
                self.data_dir.join(".lollipop-profile").is_file(),
                "프로필을 찾을 수 없습니다. 데이터 장치를 연결하고 원래 폴더를 복원하세요."
            );
            Ok("mainnet".into())
        }
    }

    pub fn pin_profile(&mut self) -> Result<()> {
        self.network_id = Some(self.identity()?);
        Ok(())
    }

    pub fn check_identity(&self) -> Result<()> {
        let actual = self.identity()?;
        anyhow::ensure!(
            self.network_id.as_ref() == Some(&actual),
            "저장한 네트워크와 폴더의 네트워크가 다릅니다. 원래 프로필을 복원하세요."
        );
        Ok(())
    }

    pub fn network(&self) -> Result<NetworkProfile> {
        self.check_identity()?;
        NetworkProfile::load(&self.data_dir)
    }

    pub fn validated(mut self) -> Result<Self> {
        if !self.data_dir.is_absolute() || self.data_dir.parent().is_none() {
            bail!("프로필 전용 절대 경로를 선택하세요.");
        }
        self.fee_recipient = self.fee_recipient.filter(|v| !v.trim().is_empty());
        anyhow::ensure!(
            self.graffiti.len() <= 32 && !self.graffiti.chars().any(char::is_control),
            "블록 메시지는 UTF-8 기준 32바이트까지 입력하세요."
        );
        if let Some(address) = &self.fee_recipient {
            let Some(hex) = address.strip_prefix("0x") else {
                bail!("수수료 수령 주소에 0x 접두사가 필요합니다.");
            };
            if hex.len() != 40
                || !hex.bytes().all(|b| b.is_ascii_hexdigit())
                || hex.bytes().all(|b| b == b'0')
            {
                bail!("수수료 수령 주소는 20바이트의 16진수 주소여야 합니다.");
            }
        }
        self.wallet_password_file = self
            .wallet_password_file
            .filter(|v| !v.as_os_str().is_empty());
        if let Some(path) = &self.wallet_password_file {
            if !path.is_absolute() {
                bail!("지갑 암호 파일의 절대 경로를 선택하세요.");
            }
        }
        Ok(self)
    }

    pub fn checked_validator_options(&self) -> Result<lollipop_node_manager::StartOptions> {
        anyhow::ensure!(
            self.data_dir
                .join("wallet")
                .join(lollipop_key_tools::ACCOUNTS_FILE)
                .is_file(),
            "검증자 지갑에 키를 먼저 가져오세요."
        );
        anyhow::ensure!(
            self.fee_recipient.is_some(),
            "검증자 실행 설정에서 수수료 수령 주소를 저장하세요."
        );
        anyhow::ensure!(
            self.wallet_password_file
                .as_ref()
                .is_some_and(|f| f.is_file()),
            "검증자 실행 설정에서 지갑 암호 파일을 확인하세요."
        );
        Ok(self.validator_options())
    }

    pub fn validator_options(&self) -> lollipop_node_manager::StartOptions {
        lollipop_node_manager::StartOptions {
            fee_recipient: self.fee_recipient.clone(),
            wallet_password_file: self.wallet_password_file.clone(),
            graffiti: self.graffiti.clone(),
            doppelganger: self.doppelganger,
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("잘못된 설정 경로")?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

pub fn prepare_profile(path: &Path) -> Result<()> {
    // The supervisor restricts the permissions on its profile. Never hand it an
    // arbitrary pre-existing directory such as the user's home or Downloads.
    fs::create_dir_all(path)?;
    let marker = path.join(".lollipop-profile");
    if marker.is_file() || path.join(".lollipop-rehearsal").is_file() {
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let name = entry?.file_name();
        if !matches!(
            name.to_str(),
            Some(".lollipop-profile" | ".DS_Store" | "desktop.ini" | "Thumbs.db")
        ) {
            // Another simultaneous first request may already have initialized the profile.
            if marker.is_file() {
                return Ok(());
            }
            bail!("전용 프로필로 사용할 빈 폴더를 선택하세요. 기존 파일은 보존됩니다.");
        }
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_existing_data_and_roundtrips_settings() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let s = Settings::load(&config, dir.path())
            .unwrap()
            .validated()
            .unwrap();
        fs::write(dir.path().join("existing"), "untouched").unwrap();
        assert!(prepare_profile(dir.path()).is_err());
        prepare_profile(&s.data_dir).unwrap();
        prepare_profile(&s.data_dir).unwrap();
        s.save(&config).unwrap();
        assert_eq!(Settings::load(&config, dir.path()).unwrap(), s);
    }

    #[test]
    fn existing_profiles_opt_in_to_group_validator_start() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let defaults = Settings::load(&config, dir.path()).unwrap();
        let mut legacy = serde_json::to_value(defaults).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("groupStartValidator");
        fs::write(&config, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let mut prefs = Settings::load(&config, dir.path()).unwrap();
        assert!(!prefs.group_start_validator);
        prefs.group_start_validator = true;
        prefs.save(&config).unwrap();
        assert!(
            Settings::load(&config, dir.path())
                .unwrap()
                .group_start_validator
        );
        assert!(prefs.checked_validator_options().is_err());
    }

    #[test]
    fn missing_or_replaced_rehearsal_directory_cannot_select_mainnet() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("settings.json");
        let mut prefs = Settings::load(&config, dir.path()).unwrap();
        fs::create_dir(prefs.data_dir.join("network")).unwrap();
        fs::write(prefs.data_dir.join("network/network.json"), b"fixture").unwrap();
        fs::write(prefs.data_dir.join(".lollipop-rehearsal"), b"1").unwrap();
        prefs.pin_profile().unwrap();
        prefs.save(&config).unwrap();
        fs::rename(&prefs.data_dir, dir.path().join("unmounted")).unwrap();
        let restored = Settings::load(&config, dir.path()).unwrap();
        assert!(restored.network().is_err());
        assert!(!prefs.data_dir.exists());
        prepare_profile(&prefs.data_dir).unwrap();
        assert!(restored.check_identity().is_err());
    }
}
