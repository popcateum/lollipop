use std::{env, fs, path::PathBuf};

fn main() {
    let target = env::var("TARGET").unwrap();
    println!("cargo:rustc-env=LOLLIPOP_TARGET={target}");
    println!("cargo:rerun-if-env-changed=LOLLIPOP_SIGNED_MANIFEST");
    let manifest = match env::var_os("LOLLIPOP_SIGNED_MANIFEST") {
        Some(path) => {
            assert!(
                target.ends_with("-apple-darwin"),
                "signed client manifest requires macOS"
            );
            PathBuf::from(path)
        }
        None => PathBuf::from("../../resources/releases.json"),
    };
    println!("cargo:rerun-if-changed={}", manifest.display());
    fs::copy(
        manifest,
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("releases.json"),
    )
    .unwrap();
}
