//! Translate console lookups to requests for the managed execution RPC.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::LazyLock};

pub(super) fn parse_command(command: &str) -> Result<(&str, Value)> {
    ensure!(
        command.len() <= 128 * 1024,
        "RPC 명령은 128 KiB까지 입력할 수 있습니다."
    );
    let command = command.trim();
    let (method, args) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    if method.split('(').next().unwrap_or(method).contains('.') {
        return parse_console_lookup(command.trim_end_matches(';').trim_end());
    }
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

#[derive(Deserialize)]
struct Catalog {
    properties: BTreeMap<String, String>,
    methods: BTreeMap<String, String>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../resources/console-rpc.json"))
        .expect("valid bundled console RPC catalog")
});

const LOOKUP_USAGE: &str = "지원하는 콘솔 명령을 선택하세요. 예: eth.getBlock(100)";
const BLOCK_USAGE: &str = "블록 번호, 태그 또는 해시를 입력하세요. 예: eth.getBlock(100, true)";

fn parse_console_lookup(command: &str) -> Result<(&'static str, Value)> {
    let (name, arguments) = match command.split_once('(') {
        Some((name, tail)) => (
            name.trim_end(),
            Some(tail.strip_suffix(')').context(LOOKUP_USAGE)?),
        ),
        None => (command, None),
    };
    let table = if arguments.is_some() {
        &CATALOG.methods
    } else {
        &CATALOG.properties
    };
    let (name, method) = table
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .context(LOOKUP_USAGE)?;
    let (name, method) = (name.as_str(), method.as_str());
    let Some(arguments) = arguments else {
        return Ok((method, json!([])));
    };
    let options = jsonc_parser::ParseOptions {
        allow_comments: false,
        allow_missing_commas: false,
        allow_non_finite_numbers: false,
        ..Default::default()
    };
    let mut args: Vec<Value> =
        jsonc_parser::parse_to_serde_value(&format!("[{arguments}]"), &options)
            .context("괄호 안에 쉼표로 구분한 인자를 입력하세요.")?;

    // gpop's web3 aliases choose the RPC endpoint by block hash or height.
    let method = match name {
        "eth.getBlock"
        | "eth.getBlockTransactionCount"
        | "eth.getBlockUncleCount"
        | "eth.getUncle"
        | "eth.getTransactionFromBlock" => {
            let block = args.first_mut().context(BLOCK_USAGE)?;
            let hash = block.as_str().is_some_and(|s| {
                s.len() == 66
                    && s.starts_with("0x")
                    && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
            });
            if !hash {
                *block = block_number(block)?;
            }
            match (name, hash) {
                ("eth.getBlock", true) => "eth_getBlockByHash",
                ("eth.getBlockTransactionCount", true) => "eth_getBlockTransactionCountByHash",
                ("eth.getBlockUncleCount", true) => "eth_getUncleCountByBlockHash",
                ("eth.getUncle", true) => "eth_getUncleByBlockHashAndIndex",
                ("eth.getTransactionFromBlock", true) => "eth_getTransactionByBlockHashAndIndex",
                _ => method,
            }
        }
        _ => method,
    };
    match method {
        "eth_getBlockByNumber" | "eth_getBlockByHash" => {
            if args.len() == 1 {
                args.push(Value::Bool(false));
            }
            ensure!(args.len() == 2 && args[1].is_boolean(), BLOCK_USAGE);
        }
        "eth_getBalance" | "eth_getCode" | "eth_getTransactionCount" | "eth_call"
            if args.len() == 1 =>
        {
            args.push(json!("latest"))
        }
        "eth_getStorageAt" | "eth_getProof" if args.len() == 2 => args.push(json!("latest")),
        _ => {}
    }
    // Only convert positions that take quantities or block identifiers. Addresses,
    // byte strings, hashes and the raw underscore RPC syntax retain their types.
    let positions: &[usize] = match method {
        "eth_getBlockByNumber"
        | "eth_getHeaderByNumber"
        | "eth_getBlockTransactionCountByNumber"
        | "eth_getUncleCountByBlockNumber"
        | "eth_getBlockReceipts" => &[0],
        "eth_getTransactionByBlockNumberAndIndex"
        | "eth_getRawTransactionByBlockNumberAndIndex"
        | "eth_getUncleByBlockNumberAndIndex"
        | "eth_feeHistory" => &[0, 1],
        "eth_getTransactionByBlockHashAndIndex"
        | "eth_getRawTransactionByBlockHashAndIndex"
        | "eth_getUncleByBlockHashAndIndex"
        | "eth_getBalance"
        | "eth_getCode"
        | "eth_getTransactionCount"
        | "eth_call"
        | "eth_estimateGas"
        | "eth_createAccessList" => &[1],
        "eth_getStorageAt" => &[1, 2],
        "eth_getProof" => &[2],
        _ => &[],
    };
    for &i in positions {
        if let Some(value) = args.get_mut(i).filter(|v| v.is_number()) {
            *value = block_number(value)?;
        }
    }
    Ok((method, Value::Array(args)))
}

fn block_number(block: &Value) -> Result<Value> {
    let number = match block.as_str() {
        Some("earliest" | "latest" | "pending" | "safe" | "finalized") => return Ok(block.clone()),
        Some(id) => match id.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16).context(BLOCK_USAGE)?,
            None => id.parse::<u64>().context(BLOCK_USAGE)?,
        },
        None => block.as_u64().context(BLOCK_USAGE)?,
    };
    Ok(json!(format!("0x{number:x}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_block_lookups() {
        for command in [
            "eth.getBlock(100)",
            "eth.getBlock(0x64)",
            "eth.getBlock('0x64');",
        ] {
            assert_eq!(
                parse_command(command).unwrap(),
                ("eth_getBlockByNumber", json!(["0x64", false]))
            );
        }
        assert_eq!(
            parse_command("eth.getBlock( \"latest\", true )").unwrap(),
            ("eth_getBlockByNumber", json!(["latest", true]))
        );
        let hash = format!("0x{}", "ab".repeat(32));
        assert_eq!(
            parse_command(&format!("eth.getBlock('{hash}')")).unwrap(),
            ("eth_getBlockByHash", json!([hash, false]))
        );
        assert_eq!(
            parse_command("eth.blockNumber").unwrap(),
            ("eth_blockNumber", json!([]))
        );
        assert_eq!(
            parse_command("eth_getBlockByNumber [\"0x64\", false]").unwrap(),
            ("eth_getBlockByNumber", json!(["0x64", false]))
        );
    }

    #[test]
    fn dotted_properties_and_calls_preserve_rpc_types() {
        for (input, method, params) in [
            ("eth.blocknumber", "eth_blockNumber", json!([])),
            ("eth.chainId()", "eth_chainId", json!([])),
            (
                "eth.getBalance('0x123')",
                "eth_getBalance",
                json!(["0x123", "latest"]),
            ),
            (
                "eth.getBalance('0x123', 100)",
                "eth_getBalance",
                json!(["0x123", "0x64"]),
            ),
            (
                "eth.getStorageAt('0x123', 1)",
                "eth_getStorageAt",
                json!(["0x123", "0x1", "latest"]),
            ),
            (
                "eth.getTransaction('0xabc')",
                "eth_getTransactionByHash",
                json!(["0xabc"]),
            ),
            (
                "eth.call({to:'0x123', data:'0x1234'})",
                "eth_call",
                json!([{"to":"0x123","data":"0x1234"}, "latest"]),
            ),
            ("web3.version.node", "web3_clientVersion", json!([])),
            (
                "eth_call [{\"data\":\"0xab.cd\"}, \"latest\"]",
                "eth_call",
                json!([{"data":"0xab.cd"}, "latest"]),
            ),
        ] {
            assert_eq!(parse_command(input).unwrap(), (method, params), "{input}");
        }
    }

    #[test]
    fn rejects_invalid_console_arguments() {
        for command in [
            "eth.getBlock()",
            "eth.getBlock(-1)",
            "eth.getBlock(1, 'true')",
            "eth.getBlock(1, false, true)",
            "eth.getBlock(1); eth.accounts",
            "eth.getBalance('x' 100)",
            "eth.getBalance(eth.accounts[0])",
            "eth.blockNumber = 1",
            "eth.getBlock(100).transactions",
        ] {
            assert!(parse_command(command).is_err(), "{command}");
        }
    }
}
