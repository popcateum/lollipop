use anyhow::{ensure, Result};
use enr::{k256, Enr};
use multiaddr::{Multiaddr, Protocol};
use reqwest::Url;

// Poprysm replaces its built-in discovery list when given any --bootstrap-node.
pub(crate) const MAINNET_BOOTSTRAP_TREE: &str =
    "enrtree://AMVCH6ISHC33MN3PWJGWHBOXO27RCSARNN42MBEME2EC7I62TNATK@beacon.popdisco.popcateum.org";

fn valid_enode(address: &str, bootstrap: bool) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    let mut public_key = [4; 65]; // SEC1 uncompressed point prefix followed by X and Y.
    if !url.has_host()
        || url.password().is_some()
        || !url.path().is_empty()
        || url.fragment().is_some()
        || hex::decode_to_slice(url.username(), &mut public_key[1..]).is_err()
        || k256::PublicKey::from_sec1_bytes(&public_key).is_err()
    {
        return false;
    }
    let Some(tcp) = url.port() else { return false };
    let udp = match url.query() {
        None => tcp,
        Some(query) => match query
            .strip_prefix("discport=")
            .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<u16>().ok())
        {
            Some(port) => port,
            None => return false,
        },
    };
    if bootstrap {
        udp != 0
    } else {
        tcp != 0
    }
}

fn valid_address(address: &str, bootstrap: bool) -> bool {
    if address.len() > 4096
        || address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',')
    {
        return false;
    }
    if address.starts_with("enr:") {
        return address
            .parse::<Enr<k256::ecdsa::SigningKey>>()
            .is_ok_and(|record| record.to_base64() == address);
    }
    if address.starts_with("enode://") {
        return valid_enode(address, bootstrap);
    }
    if !bootstrap && address.starts_with('/') {
        return address.parse::<Multiaddr>().is_ok_and(|mut addr| {
            matches!(addr.pop(), Some(Protocol::P2p(_)))
                && addr.iter().any(|p| {
                    matches!(
                        p,
                        Protocol::Tcp(1..)
                            | Protocol::Udp(1..)
                            | Protocol::Dnsaddr(_)
                            | Protocol::P2pCircuit
                    )
                })
        });
    }
    false
}

pub(crate) fn validate(peers: &[String], bootnodes: &[String], isolated: bool) -> Result<()> {
    ensure!(
        !isolated || (peers.is_empty() && bootnodes.is_empty()),
        "격리 리허설에서는 고정 피어와 추가 부트노드를 지정할 수 없습니다."
    );
    for (addresses, bootstrap, label, formats) in [
        (
            peers,
            false,
            "고정 피어",
            "ENR, enode 또는 /p2p/피어ID로 끝나는 multiaddr",
        ),
        (bootnodes, true, "추가 부트노드", "ENR 또는 enode"),
    ] {
        for (index, address) in addresses.iter().enumerate() {
            ensure!(valid_address(address, bootstrap),
                "{label} 목록의 {}번째 주소를 확인하세요. {formats} 주소를 한 줄에 하나씩 입력하세요.", index + 1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_or_misplaced_addresses() {
        let id = "QmUn6ycS8Fu6L462uZvuEfDoSgYX6kqP4aSZWMa7z1tWAX";
        let addr = format!("/ip6/::1/udp/33000/quic-v1/p2p/{id}");
        assert!(valid_address(&addr, false));
        assert!(!valid_address(&addr, true));
        for bad in [
            "enr:broken",
            "enode://abc@127.0.0.1:1",
            "peers.yaml",
            "--peer",
            "/ip4/127.0.0.1/tcp/33000",
            "/ip4/127.0.0.1/tcp/33000/p2p/invalid",
            &format!("/p2p/{id}"),
            &format!("{addr},{addr}"),
        ] {
            assert!(!valid_address(bad, false), "{bad}");
            assert!(!valid_address(bad, true), "{bad}");
        }
    }
}
