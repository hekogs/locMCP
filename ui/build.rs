#[path = "src/bundle.rs"]
mod bundle;
use std::{env, fs, path::PathBuf};
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=locmcp.rc");
        println!("cargo:rerun-if-changed=../Image/locMCP.ico");
        embed_resource::compile_for_everything("locmcp.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed locMCP.ico");
    }
    let source = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../vendor/tunnel-client")
        .join(bundle::VERSION);
    println!("cargo:rerun-if-changed={}", source.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = out.ancestors().nth(3).expect("Cargo profile directory");
    let dest = target.join("tunnel-client").join(bundle::VERSION);
    fs::create_dir_all(&dest).expect("create tunnel bundle");
    for (name, digest) in bundle::FILES {
        let input = source.join(name);
        let output = dest.join(name);
        bundle::verify_file(&input, digest)
            .unwrap_or_else(|e| panic!("Invalid vendor file {name}: {e}"));
        fs::copy(&input, &output).expect("stage tunnel distribution file");
        bundle::verify_file(&output, digest).expect("verify staged file");
        println!("cargo:rerun-if-changed={}", input.display());
        println!("cargo:rerun-if-changed={}", output.display());
    }
}
