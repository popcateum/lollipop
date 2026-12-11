use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{fs::File, io, path::Path};

pub(crate) fn file_hash(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(hex::encode(digest.finalize()))
}

pub fn verify_binary(name: &str, path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "Expected an absolute bundled executable path"
    );
    let releases: serde_json::Value =
        serde_json::from_str(include_str!("../../../resources/releases.json"))?;
    let target = match env!("LOLLIPOP_TARGET") {
        "x86_64-pc-windows-gnu" => "x86_64-pc-windows-msvc",
        other => other,
    };
    let expected = releases["targets"][target][name]["binarySha256"]
        .as_str()
        .context("No pinned release for this platform and executable")?;
    ensure!(
        file_hash(path)? == expected,
        "{name} failed SHA-256 verification"
    );
    Ok(())
}
