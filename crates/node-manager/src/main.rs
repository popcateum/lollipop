use anyhow::{bail, Context, Result};
use lollipop_node_manager::{ManagerClient, Role, StartOptions};
use std::path::PathBuf;
#[cfg(windows)]
mod windows_service_entry;

fn parse_role(s: &str) -> Result<Role> {
    match s {
        "execution" => Ok(Role::Execution),
        "beacon" => Ok(Role::Beacon),
        "validator" => Ok(Role::Validator),
        _ => bail!("지원하지 않는 역할: {s}"),
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next().unwrap_or_default();
    let mut root = None;
    let mut bins = None;
    let mut role = None;
    let mut roles = None;
    let mut options = StartOptions::default();
    let mut confirmed = false;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--data-dir") => {
                root = Some(PathBuf::from(
                    args.next().context("--data-dir 값이 필요합니다")?,
                ))
            }
            Some("--bin-dir") => {
                bins = Some(PathBuf::from(
                    args.next().context("--bin-dir 값이 필요합니다")?,
                ))
            }
            Some("--role") => {
                role = Some(parse_role(
                    args.next()
                        .context("--role 값이 필요합니다")?
                        .to_str()
                        .context("--role 형식 오류")?,
                )?)
            }
            Some("--roles") => {
                let value = args.next().context("--roles 값이 필요합니다")?;
                let value = value.to_str().context("--roles 형식 오류")?;
                roles = Some(if value == "none" {
                    vec![]
                } else {
                    value
                        .split(',')
                        .map(parse_role)
                        .collect::<Result<Vec<_>>>()?
                });
            }
            Some("--fee-recipient") => {
                options.fee_recipient = Some(
                    args.next()
                        .context("--fee-recipient 값이 필요합니다")?
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("주소 형식 오류"))?,
                )
            }
            Some("--wallet-password-file") => {
                options.wallet_password_file = Some(PathBuf::from(
                    args.next()
                        .context("--wallet-password-file 값이 필요합니다")?,
                ))
            }
            Some("--confirm-stopped") => confirmed = true,
            _ => bail!("알 수 없는 인자: {}", flag.to_string_lossy()),
        }
    }
    if command == "--version" {
        println!("lollipop-node-manager {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if command == "--help" || command.is_empty() {
        println!("lollipop-node-manager serve --data-dir PATH --bin-dir PATH\n\
            lollipop-node-manager shutdown --data-dir PATH\n\
            lollipop-node-manager autostart --data-dir PATH --roles none|execution[,beacon[,validator]] [--fee-recipient ADDRESS --wallet-password-file PATH]\n\
            lollipop-node-manager recover --data-dir PATH --role execution|beacon|validator --confirm-stopped");
        return Ok(());
    }
    let root = root.context("--data-dir가 필요합니다")?;
    match command.to_str() {
        Some("serve") => {
            lollipop_node_manager::serve(root, bins.context("--bin-dir가 필요합니다")?).await
        }
        #[cfg(windows)]
        Some("service") => {
            windows_service_entry::dispatch(root, bins.context("--bin-dir가 필요합니다")?)
        }
        Some("shutdown") => {
            ManagerClient::new(root, std::env::current_exe()?, PathBuf::new())
                .shutdown()
                .await
        }
        Some("autostart") => lollipop_node_manager::set_autostart(
            &root,
            &roles.context("--roles 값이 필요합니다")?,
            options,
        ),
        Some("recover") => lollipop_node_manager::recover(
            &root,
            role.context("--role 값이 필요합니다")?,
            confirmed,
        ),
        _ => bail!("지원하지 않는 명령: {}", command.to_string_lossy()),
    }
}
