//! Includes the web interface if `scripts/build-web.sh` has built it.

use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=web");
    let root = env::var("CARGO_MANIFEST_DIR").expect("set by cargo");
    let (js, wasm) = (format!("{root}/web/slm-web.js"), format!("{root}/web/slm-web_bg.wasm.gz"));
    let code = if Path::new(&js).is_file() && Path::new(&wasm).is_file() {
        format!("Some((include_bytes!({js:?}), include_bytes!({wasm:?})))")
    } else {
        "None".to_owned()
    };
    let out = env::var("OUT_DIR").expect("set by cargo");
    fs::write(Path::new(&out).join("web.rs"), code).expect("the output folder is writable");
}
