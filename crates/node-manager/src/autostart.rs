//! Save an explicitly selected set of roles. Paths only, no wallet secret.
use crate::{ipc, Role, StartOptions};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::Path};
use tempfile::NamedTempFile;

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Boot {
    roles: Vec<Role>,
    validator: StartOptions,
}
impl Boot {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.roles.contains(&Role::Beacon) || self.roles.contains(&Role::Execution),
            "비콘 자동 시작에는 실행 노드가 필요합니다"
        );
        if self.roles.contains(&Role::Validator) {
            ensure!(
                self.roles.contains(&Role::Beacon),
                "검증자 자동 시작에는 비콘 노드가 필요합니다"
            );
            ensure!(
                self.validator
                    .fee_recipient
                    .as_deref()
                    .is_some_and(valid_recipient),
                "검증자 수수료 수령 주소를 확인하세요"
            );
            ensure!(
                self.validator
                    .wallet_password_file
                    .as_deref()
                    .is_some_and(Path::is_absolute),
                "지갑 암호 파일의 절대 경로를 지정하세요"
            );
        }
        Ok(())
    }
}
pub(crate) fn valid_recipient(fee: &str) -> bool {
    fee.strip_prefix("0x").is_some_and(|addr| {
        addr.len() == 40
            && addr.bytes().all(|b| b.is_ascii_hexdigit())
            && addr.bytes().any(|b| b != b'0')
    })
}
pub fn set_autostart(root: &Path, roles: &[Role], options: StartOptions) -> Result<()> {
    let plan = Boot {
        roles: roles.to_vec(),
        validator: if roles.contains(&Role::Validator) {
            options
        } else {
            StartOptions::default()
        },
    };
    plan.validate()?;
    if plan.roles.contains(&Role::Validator) {
        ensure!(
            plan.validator
                .wallet_password_file
                .as_ref()
                .unwrap()
                .is_file(),
            "지갑 암호 파일을 찾을 수 없습니다"
        );
    }
    ipc::private_dir(root)?;
    let mut temp = NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(&mut temp, &plan)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join("autostart.json"))?;
    Ok(())
}
pub(crate) fn pending(root: &Path) -> Result<HashMap<Role, StartOptions>> {
    let data = match fs::read(root.join("autostart.json")) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e.into()),
    };
    let plan: Boot = serde_json::from_slice(&data).context("자동 시작 설정을 읽을 수 없습니다")?;
    plan.validate()?;
    Ok(plan
        .roles
        .into_iter()
        .map(|role| {
            (
                role,
                if role == Role::Validator {
                    plan.validator.clone()
                } else {
                    StartOptions::default()
                },
            )
        })
        .collect())
}

pub fn get_autostart(root: &Path) -> Result<Vec<Role>> {
    let pending = pending(root)?;
    Ok(Role::ALL
        .into_iter()
        .filter(|role| pending.contains_key(role))
        .collect())
}
