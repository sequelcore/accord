use sha2::{Digest, Sha256};
use std::{fs, path::Path};

// Scratch-only catalogue. Each entry promises exactly 64 characters.
pub fn resolve(root: &Path) -> Result<String, &'static str> {
    let data = fs::read_to_string(root.join("binding.json")).map_err(|_| "missing binding")?;
    let m: serde_json::Value = serde_json::from_str(&data).map_err(|_| "invalid manifest")?;
    let name = m["provider"].as_str().ok_or("missing binding")?;
    let file = match name {
        "fixture" => "fixture.native/fixture.exe",
        "rust" => "compiler/target/debug/accord.exe",
        "aws-lc" => "bench/target/release/probe.exe",
        _ => return Err("unknown provider"),
    };
    let bytes = fs::read(root.join("..").join(file)).map_err(|_| "missing artifact")?;
    let pin = format!("{:x}", Sha256::digest(bytes));
    if m["sha256"] != pin {
        return Err("wrong artifact hash");
    }
    let clause = match m["ensures"].as_str() {
        Some("exact64") => "length(result) == 64",
        Some("atLeast63") => "length(result) >= 63",
        _ => return Err("incompatible contract"),
    };
    eprintln!("resolved {name} {pin} {clause}");
    Ok(format!(
        r#"fn sha256(bytes: Bytes) -> Text
    ensures {clause}
    open when true
{{ "{}" }}

fn digest_bound(bytes: Bytes) -> Text
    ensures length(result) >= 63
    open when true
{{ sha256(bytes: bytes) }}"#,
        "0".repeat(64)
    ))
}
