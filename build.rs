use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let source = manifest.join("assets/stdlib.zip");
    let target = out.join("stdlib.zip");
    let bytes = if source.is_file() {
        fs::read(&source).expect("read assets/stdlib.zip")
    } else {
        // Valid empty ZIP (end-of-central-directory record only).
        let mut empty = [0u8; 22];
        empty[..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        empty.to_vec()
    };
    fs::write(&target, bytes).expect("write OUT_DIR/stdlib.zip");
    println!("cargo:rerun-if-changed=assets/stdlib.zip");
    println!("cargo:rerun-if-changed=assets");
}
