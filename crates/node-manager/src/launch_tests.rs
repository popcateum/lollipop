//! Validate the generated launch arguments against the pinned clients' real CLI
//! parsers, without starting nodes or accessing an existing wallet.
use crate::{launch, network::NetworkProfile, options::BeaconSyncMode};
use anyhow::{ensure, Context, Result};
use std::path::PathBuf;
use tokio::process::Command;

#[test]
fn execution_history_policy_survives_restart_and_reaches_gpop() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let mut network = NetworkProfile::load(profile.path())?;
    assert!(network.clients.execution.history_chain.is_empty());
    let previous_mainnet_cutoff =
        "9000000:0x77f8f0fb2ac16bc2b55f39c4cb4c17538e8bca85b62792f0644ca902dd490bf0";
    let custom = format!("42:0x{}", "ab".repeat(32));
    for value in [previous_mainnet_cutoff, &custom, "all", ""] {
        network.clients.execution.history_chain = value.into();
        network.clients.save(profile.path())?;
        network = NetworkProfile::load(profile.path())?;
        assert_eq!(network.clients.execution.history_chain, value);
        let mut command = Command::new("gpop");
        launch::execution(
            &mut command,
            &network,
            profile.path(),
            &profile.path().join("jwt"),
        );
        let mut args = command.as_std().get_args();
        assert_eq!(args.any(|arg| arg == "--history.chain"), !value.is_empty());
        if !value.is_empty() {
            assert_eq!(args.next(), Some(std::ffi::OsStr::new(value)));
        }
    }
    Ok(())
}

#[test]
fn archive_mode_persists_and_controls_state_retention_independently_of_block_history() -> Result<()>
{
    let profile = tempfile::tempdir()?;
    let mut network = NetworkProfile::load(profile.path())?;
    assert!(!network.clients.execution.archive_mode);
    network.clients.execution.history_chain = "all".into();
    for enabled in [true, false] {
        network.clients.execution.archive_mode = enabled;
        network.clients.save(profile.path())?;
        network = NetworkProfile::load(profile.path())?;
        let mut cmd = Command::new("gpop");
        launch::execution(
            &mut cmd,
            &network,
            profile.path(),
            &profile.path().join("jwt"),
        );
        let args = cmd.as_std().get_args().collect::<Vec<_>>();
        let flag = |name: &str| {
            args.windows(2)
                .find(|pair| pair[0] == name)
                .and_then(|pair| pair[1].to_str())
        };
        assert_eq!(flag("--gcmode"), enabled.then_some("archive"));
        assert_eq!(flag("--history.state"), enabled.then_some("0"));
        assert_eq!(flag("--history.chain"), Some("all"));
        assert_eq!(flag("--syncmode"), Some("snap"));
    }
    Ok(())
}

#[test]
fn checkpoint_url_in_beacon_arguments_follows_the_saved_profile() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let mut network = NetworkProfile::load(profile.path())?;
    assert_eq!(
        network.clients.beacon.checkpoint_sync_url,
        "https://dataseed.popcateum.org"
    );
    assert_eq!(network.clients.beacon.sync_mode, BeaconSyncMode::Checkpoint);
    for (mode, url) in [
        (BeaconSyncMode::Checkpoint, "https://dataseed.popcateum.org"),
        (BeaconSyncMode::Genesis, "http://[::1]:33500"),
        (BeaconSyncMode::Checkpoint, "http://[::1]:33500"),
    ] {
        network.clients.beacon.sync_mode = mode;
        network.clients.beacon.checkpoint_sync_url = url.into();
        network.clients.save(profile.path())?;
        network = NetworkProfile::load(profile.path())?;
        assert_eq!(network.clients.beacon.checkpoint_sync_url, url);
        let mut command = Command::new("poprysm");
        launch::beacon(
            &mut command,
            &network,
            profile.path(),
            &profile.path().join("jwt"),
        );
        let mut args = command.as_std().get_args();
        if mode == BeaconSyncMode::Genesis {
            assert!(!args.any(|arg| arg == "--checkpoint-sync-url"));
        } else {
            assert!(args.any(|arg| arg == "--checkpoint-sync-url"));
            assert_eq!(args.next(), Some(std::ffi::OsStr::new(url)));
        }
    }
    for bad in [
        "",
        "dataseed.popcateum.org",
        "https://",
        "ftp://example.org",
        "https://example.org/eth/v1",
    ] {
        network.clients.beacon.checkpoint_sync_url = bad.into();
        assert!(network.validate_clients(&network.clients).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn beacon_peer_lists_survive_reload_and_preserve_discovery_defaults() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let mut network = NetworkProfile::load(profile.path())?;
    let key = enr::k256::ecdsa::SigningKey::from_slice(&[7; 32])?;
    let record = enr::Enr::builder()
        .ip4(std::net::Ipv4Addr::LOCALHOST)
        .tcp4(33000)
        .udp4(32000)
        .build(&key)?
        .to_base64();
    let uncompressed = key.verifying_key().to_encoded_point(false);
    let enode = format!(
        "enode://{}@127.0.0.1:33001?discport=32001",
        hex::encode(&uncompressed.as_bytes()[1..])
    );
    let addr = "/ip4/127.0.0.1/tcp/33001/p2p/QmUn6ycS8Fu6L462uZvuEfDoSgYX6kqP4aSZWMa7z1tWAX";
    let values = |network: &NetworkProfile, flag: &str| {
        let mut cmd = Command::new("poprysm");
        launch::beacon(
            &mut cmd,
            network,
            profile.path(),
            &profile.path().join("jwt"),
        );
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect();
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].to_owned())
            .collect::<Vec<_>>()
    };
    assert!(values(&network, "--peer").is_empty());
    assert!(values(&network, "--bootstrap-node").is_empty());
    network.clients.beacon.peers = vec![addr.into(), enode.clone(), record.clone(), addr.into()];
    network.clients.beacon.additional_bootnodes = vec![record.clone(), enode.clone()];
    network.clients.save(profile.path())?;
    network = NetworkProfile::load(profile.path())?;
    assert_eq!(values(&network, "--peer"), [addr, &enode, &record]);
    assert_eq!(
        values(&network, "--bootstrap-node"),
        [crate::beacon_peers::MAINNET_BOOTSTRAP_TREE, &record, &enode]
    );
    network.clients.beacon.no_discovery = true;
    assert!(values(&network, "--bootstrap-node").is_empty());
    assert_eq!(values(&network, "--peer").len(), 3);
    network.clients.beacon.no_discovery = false;
    network.el_genesis = Some(profile.path().join("genesis.json"));
    network.beacon_bootnodes = vec![record.clone()];
    assert_eq!(values(&network, "--bootstrap-node"), [record, enode]);
    network.beacon_bootnodes.clear();
    assert!(network.validate_clients(&network.clients).is_err());
    Ok(())
}

#[test]
fn beacon_advanced_flags_round_trip_and_only_overrides_reach_poprysm() -> Result<()> {
    use crate::options::BEACON_ADVANCED_FLAGS;

    let profile = tempfile::tempdir()?;
    let mut network = NetworkProfile::load(profile.path())?;
    let root = profile.path();
    let beacon_args = |network: &NetworkProfile| {
        let mut cmd = Command::new("poprysm");
        launch::beacon(&mut cmd, network, root, &root.join("jwt"));
        cmd.as_std()
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let defaults = beacon_args(&network);
    assert!(network.clients.beacon.advanced.is_empty());
    for flag in BEACON_ADVANCED_FLAGS {
        assert!(!defaults
            .iter()
            .any(|arg| arg.split('=').next() == Some(&format!("--{}", flag.name))));
        let value = if flag.name == "block-batch-limit" {
            128
        } else {
            flag.default_value + 1
        };
        network
            .clients
            .beacon
            .advanced
            .insert(flag.name.into(), value);
    }
    network.validate_clients(&network.clients)?;
    network.clients.save(root)?;
    network = NetworkProfile::load(root)?;
    let args = beacon_args(&network);
    for (name, value) in &network.clients.beacon.advanced {
        assert_eq!(
            args.iter()
                .filter(|arg| **arg == format!("--{name}={value}"))
                .count(),
            1
        );
    }
    assert_eq!(args.len(), defaults.len() + BEACON_ADVANCED_FLAGS.len());

    let overrides = &mut network.clients.beacon.advanced;
    overrides.clear();
    overrides.insert("block-batch-limit".into(), 64);
    assert_eq!(beacon_args(&network), defaults);
    for (name, value) in [
        ("block-batch-limit", 0),
        ("block-batch-limit", 129),
        ("block-batch-limit-burst-factor", 1),
        ("max-concurrent-dials", -1),
        ("datadir", 1),
    ] {
        network.clients.beacon.advanced = [(name.into(), value)].into();
        assert!(
            network.validate_clients(&network.clients).is_err(),
            "--{name}={value}"
        );
    }
    Ok(())
}

#[test]
fn validator_settings_control_the_optional_flags() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let root = profile.path();
    let network = NetworkProfile::load(root)?;
    let legacy: crate::StartOptions = serde_json::from_str("{}")?;
    let enabled = crate::StartOptions {
        graffiti: "팝".into(),
        doppelganger: true,
        ..Default::default()
    };
    for options in [legacy, enabled] {
        let mut cmd = Command::new("poprysm");
        launch::validator(
            &mut cmd,
            &network,
            root,
            &root.join("wallet"),
            &root.join("password"),
            "0x1234567890123456789012345678901234567890",
            &options,
        );
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(
            args.contains(&"--enable-doppelganger"),
            options.doppelganger
        );
        let message = args
            .windows(2)
            .find(|pair| pair[0] == "--graffiti")
            .map(|pair| pair[1]);
        assert_eq!(
            message,
            (!options.graffiti.is_empty()).then_some(options.graffiti.as_str())
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires LOLLIPOP_BUNDLED_NODES with native pinned gpop and poprysm"]
async fn pinned_clients_accept_generated_arguments() -> Result<()> {
    let bins = PathBuf::from(
        std::env::var_os("LOLLIPOP_BUNDLED_NODES").context("set LOLLIPOP_BUNDLED_NODES")?,
    )
    .canonicalize()?;
    let root = tempfile::tempdir()?;
    let mut network = NetworkProfile::default();
    for flag in crate::options::BEACON_ADVANCED_FLAGS {
        network
            .clients
            .beacon
            .advanced
            .insert(flag.name.into(), flag.default_value + 1);
    }
    let jwt = root.path().join("jwt");
    let wallet = root.path().join("wallet");
    let password = root.path().join("password");
    for role in ["execution", "beacon", "validator"] {
        let name = if role == "execution" {
            "gpop"
        } else {
            "poprysm"
        };
        let binary = bins.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        lollipop_key_tools::verify_binary(name, &binary)?;
        let mut cmd = Command::new(binary);
        match role {
            "execution" => launch::execution(&mut cmd, &network, root.path(), &jwt),
            "beacon" => launch::beacon(&mut cmd, &network, root.path(), &jwt),
            _ => launch::validator(
                &mut cmd,
                &network,
                root.path(),
                &wallet,
                &password,
                "0x1234567890123456789012345678901234567890",
                &crate::StartOptions {
                    graffiti: "Lollipop".into(),
                    doppelganger: true,
                    ..Default::default()
                },
            ),
        }
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            cmd.arg("--help")
                .current_dir(root.path())
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        ensure!(
            out.status.success() && !output.contains("Incorrect Usage"),
            "{role} rejected Lollipop launch arguments: {output}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires LOLLIPOP_BUNDLED_NODES with native pinned poprysm"]
async fn pinned_beacon_opens_database_in_canonical_profile() -> Result<()> {
    use std::{fs, process::Stdio, time::Duration};

    let bins = PathBuf::from(
        std::env::var_os("LOLLIPOP_BUNDLED_NODES").context("set LOLLIPOP_BUNDLED_NODES")?,
    );
    let binary = bins
        .join(format!("poprysm{}", std::env::consts::EXE_SUFFIX))
        .canonicalize()
        .with_context(|| format!("locate bundled Poprysm in {}", bins.display()))?;
    lollipop_key_tools::verify_binary("poprysm", &binary)?;
    let profile = tempfile::tempdir().context("create temporary profile")?;
    let dir = profile.path().join("한글 profile").join("beacon");
    fs::create_dir_all(&dir).context("create beacon directory")?;
    // Mirror Manager::new, which gives the launcher a verbatim path on Windows.
    let dir = dir.canonicalize().context("resolve beacon directory")?;
    let jwt = profile.path().join("jwt.hex");
    fs::write(&jwt, "11".repeat(32))?;
    let log = profile.path().join("beacon.log");

    // Poprysm requests the checkpoint only after it has opened and migrated
    // the database. Hold the request locally so the test never joins mainnet.
    let checkpoint = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut network = NetworkProfile::default();
    network.clients.beacon.checkpoint_sync_url = format!("http://{}", checkpoint.local_addr()?);
    network.clients.beacon.no_discovery = true;
    let mut command = Command::new(binary);
    launch::beacon(&mut command, &network, &dir, &jwt);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log)?)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("launch Poprysm in {}", dir.display()))?;
    tokio::select! {
        connection = tokio::time::timeout(Duration::from_secs(30), checkpoint.accept()) => {
            // Reap the fixture process before removing its database on Windows.
            child.kill().await?;
            connection.context("timed out waiting for checkpoint request")??;
        }
        exit = child.wait() => {
            anyhow::bail!("beacon exited before requesting checkpoint ({}): {}", exit?, fs::read_to_string(&log)?);
        }
    }
    ensure!(
        fs::metadata(dir.join("beaconchaindata").join("beaconchain.db"))
            .context("locate database under the selected profile")?
            .len()
            > 0,
        "Poprysm did not initialize the database in the chosen beacon directory"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires LOLLIPOP_TEST_GPOP with the host gpop"]
async fn rehearsal_reinitializes_with_its_genesis_and_existing_wallet() -> Result<()> {
    use crate::sync_reset::{reset, SyncScope};
    use std::fs;
    let binary =
        PathBuf::from(std::env::var_os("LOLLIPOP_TEST_GPOP").context("set LOLLIPOP_TEST_GPOP")?);
    let root = tempfile::tempdir()?;
    let execution = root.path().join("execution");
    let wallet = execution.join("keystore");
    fs::create_dir_all(&wallet)?;
    fs::write(wallet.join("sentinel"), b"preserved")?;
    let genesis = root.path().join("genesis.json");
    let mut config = serde_json::json!({"chainId":1213,"terminalTotalDifficulty":100000000000000u64,"ethash":{}});
    for fork in [
        "homesteadBlock",
        "eip150Block",
        "eip155Block",
        "eip158Block",
        "byzantiumBlock",
        "constantinopleBlock",
        "petersburgBlock",
        "istanbulBlock",
        "muirGlacierBlock",
        "berlinBlock",
        "londonBlock",
        "popsongBlock",
        "popcornBlock",
    ] {
        config[fork] = 0.into();
    }
    fs::write(
        &genesis,
        serde_json::to_vec(
            &serde_json::json!({"config":config,"difficulty":"0x20000","gasLimit":"0x1c9c380","alloc":{}}),
        )?,
    )?;
    launch::init_rehearsal(&binary, &execution, &genesis).await?;
    let ready = execution.join(".lollipop-genesis");
    let digest = fs::read(&ready)?;
    reset(root.path(), SyncScope::Execution)?;
    ensure!(!ready.exists() && !execution.join("gpop/chaindata").exists());
    launch::init_rehearsal(&binary, &execution, &genesis).await?;
    ensure!(fs::read(ready)? == digest && execution.join("gpop/chaindata").is_dir());
    ensure!(fs::read(wallet.join("sentinel"))? == b"preserved");
    Ok(())
}
