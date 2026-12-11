use crate::{message, AppResult, Desktop};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{collections::BTreeSet, path::PathBuf, time::Duration};
use tauri::State;

#[derive(Deserialize)]
struct Validator {
    pubkey: String,
}

#[derive(Deserialize)]
struct Record {
    status: String,
    validator: Validator,
}

#[derive(Deserialize)]
struct Response {
    execution_optimistic: bool,
    data: Vec<Record>,
}

fn add_active(active: &mut BTreeSet<String>, batch: &[String], response: Response) -> Result<()> {
    ensure!(
        !response.execution_optimistic,
        "비콘에서 실행 블록 검증을 기다리고 있습니다."
    );
    for row in response.data {
        let key = row.validator.pubkey.to_ascii_lowercase();
        ensure!(
            batch
                .iter()
                .any(|requested| requested.eq_ignore_ascii_case(&key)),
            "비콘 응답의 검증자 키가 요청과 다릅니다."
        );
        if matches!(
            row.status.as_str(),
            "active_ongoing" | "active_exiting" | "active_slashed"
        ) {
            active.insert(key);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn get_validator_participation(
    state: State<'_, Desktop>,
    profile: PathBuf,
    pubkeys: Vec<String>,
) -> AppResult<usize> {
    async {
        let settings = state.settings.lock().await.clone();
        ensure!(settings.data_dir == profile, "프로필이 변경되었습니다.");
        let endpoint = settings.network()?.clients.beacon.rest();
        let snapshot = state.client(&settings)?.status().await?;
        ensure!(
            snapshot.beacon_syncing == Some(false),
            "비콘 동기화가 완료되면 확인할 수 있습니다."
        );
        let slot = snapshot
            .head_slot
            .context("비콘 헤드 슬롯을 확인할 수 없습니다.")?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()?;
        let mut active = BTreeSet::new();
        for batch in pubkeys.chunks(256) {
            ensure!(
                batch.iter().all(|k| k
                    .strip_prefix("0x")
                    .is_some_and(|s| s.len() == 96 && s.bytes().all(|b| b.is_ascii_hexdigit()))),
                "검증자 공개키를 확인하세요."
            );
            let response: Response = http
                .post(format!(
                    "http://{endpoint}/eth/v1/beacon/states/{slot}/validators"
                ))
                .json(&serde_json::json!({"ids":batch, "statuses":["active"]}))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            add_active(&mut active, batch, response)?;
        }
        Ok(active.len())
    }
    .await
    .map_err(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_distinct_active_requested_keys() {
        let batch = ["a", "b", "c", "d"].map(String::from);
        let mut active = BTreeSet::new();
        let record = |key: &str, status: &str| Record {
            validator: Validator { pubkey: key.into() },
            status: status.into(),
        };
        let reply = |data| Response {
            execution_optimistic: false,
            data,
        };
        add_active(
            &mut active,
            &batch,
            reply(vec![
                record("A", "active_ongoing"),
                record("a", "active_ongoing"),
                record("b", "active_exiting"),
                record("c", "active_slashed"),
                record("d", "pending_queued"),
            ]),
        )
        .unwrap();
        assert_eq!(active.len(), 3);
        assert!(add_active(
            &mut active,
            &batch,
            reply(vec![record("z", "active_ongoing")])
        )
        .is_err());
        assert!(add_active(
            &mut active,
            &batch,
            Response {
                execution_optimistic: true,
                data: vec![]
            }
        )
        .is_err());
    }
}
