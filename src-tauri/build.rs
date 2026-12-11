fn main() {
    println!(
        "cargo:rustc-env=LOLLIPOP_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
    tauri_build::build()
}
