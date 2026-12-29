//! Authenticated pre-SMT evidence for a full normalized function unit.

use std::fmt::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Ledger, collect, ct_eq, digest, hex_decode_32, hex_encode, hmac_sha256, inputs_from_json,
};
use crate::{Inputs, ObligationKind, identity::Unit};

const DOMAIN: &str = "unit-manifest-v1";

pub(crate) struct Manifest {
    pub proofs: Vec<ManifestProof>,
    pub determined: bool,
}

pub(crate) struct ManifestProof {
    pub kind: ObligationKind,
    pub clause: String,
    pub line: usize,
    pub script_hash: String,
    pub witness: Option<Inputs>,
}

struct HashWriter {
    hasher: Sha256,
    buf: [u8; 8192],
    len: usize,
}

impl HashWriter {
    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            buf: [0; 8192],
            len: 0,
        }
    }

    fn flush(&mut self) {
        if self.len > 0 {
            self.hasher.update(&self.buf[..self.len]);
            self.len = 0;
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        self.flush();
        self.hasher.finalize().into()
    }
}

impl Write for HashWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let bytes = text.as_bytes();
        if bytes.len() >= self.buf.len() {
            self.flush();
            self.hasher.update(bytes);
            return Ok(());
        }
        if self.len + bytes.len() > self.buf.len() {
            self.flush();
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

impl Ledger {
    pub(crate) fn manifest_key(&self, unit: &Unit) -> Option<String> {
        let mut writer = HashWriter::new();
        // Definition identity deliberately omits some evaluated expressions.
        // The executable hash already binds this derived Debug format.
        write!(writer, "{:?}", unit.program).ok()?;
        let program = hex_encode(&writer.finalize());
        Some(digest(&[
            DOMAIN,
            &self.tools,
            if unit.repeated_effect {
                "true"
            } else {
                "false"
            },
            &program,
        ]))
    }

    fn manifest_path(root: &Path, key: &str) -> PathBuf {
        root.join(&key[..2]).join(format!("{key}.json"))
    }

    pub(crate) fn get_manifest(&self, key: &str) -> Option<Manifest> {
        let root = self.dir.with_file_name("manifests");
        let path = Self::manifest_path(&root, key);
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::local::check(&root, true).ok()?;
            crate::local::check(path.parent()?, true).ok()?;
            crate::local::check(&path, false).ok()?;
        }
        if path.metadata().ok()?.len() > collect::LIMIT {
            return None;
        }
        decode(&self.secret, key, &std::fs::read(path).ok()?)
    }

    pub(crate) fn put_manifest(&self, key: &str, manifest: &Manifest) {
        let payload = json!({
            "obligations": manifest.proofs.iter().map(|proof| json!({
                "kind": proof.kind.name(),
                "clause": proof.clause,
                "line": proof.line,
                "script_hash": proof.script_hash,
                "witness": proof.witness,
            })).collect::<Vec<_>>(),
            "openness": manifest.determined.then_some("determined"),
        });
        let mac = hex_encode(&authenticate(&self.secret, key, &payload));
        let signed = json!({ "mac": mac, "manifest": payload }).to_string();
        let root = self.dir.with_file_name("manifests");
        let path = Self::manifest_path(&root, key);
        self.write(&root, &path, &signed, |bytes| {
            decode(&self.secret, key, bytes).is_some()
        });
    }
}

fn authenticate(secret: &[u8; 32], key: &str, value: &Value) -> [u8; 32] {
    hmac_sha256(secret, format!("{DOMAIN}\n{key}\n{value}").as_bytes())
}

fn decode(secret: &[u8; 32], key: &str, bytes: &[u8]) -> Option<Manifest> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    // Require the exact encoding we write, including unique field names.
    if envelope.as_object()?.len() != 2 || envelope.to_string().as_bytes() != bytes {
        return None;
    }
    let payload = envelope.get("manifest")?;
    let mac = hex_decode_32(envelope.get("mac")?.as_str()?)?;
    if !ct_eq(&mac, &authenticate(secret, key, payload)) || payload.as_object()?.len() != 2 {
        return None;
    }
    let determined = match payload.get("openness")? {
        Value::Null => false,
        Value::String(value) if value == "determined" => true,
        _ => return None,
    };
    let proofs = payload
        .get("obligations")?
        .as_array()?
        .iter()
        .map(proof)
        .collect::<Option<_>>()?;
    Some(Manifest { proofs, determined })
}

fn proof(value: &Value) -> Option<ManifestProof> {
    if value.as_object()?.len() != 5 {
        return None;
    }
    use ObligationKind as Kind;
    let kind = match value.get("kind")?.as_str()? {
        "postcondition" => Kind::Postcondition,
        "coverage" => Kind::Coverage,
        "row_reachability" => Kind::RowReachability,
        "overflow" => Kind::Overflow,
        "precondition" => Kind::Precondition,
        "bounds" => Kind::Bounds,
        "termination" => Kind::Termination,
        "stack_depth" => Kind::StackDepth,
        "invariant" => Kind::Invariant,
        "allowed" => Kind::Allowed,
        _ => return None,
    };
    let script_hash = value.get("script_hash")?.as_str()?;
    hex_decode_32(script_hash)?;
    let witness = match value.get("witness")? {
        Value::Null => None,
        inputs => {
            if !inputs
                .as_array()?
                .iter()
                .all(|pair| pair.as_array().is_some_and(|p| p.len() == 2))
            {
                return None;
            }
            Some(inputs_from_json(inputs)?)
        }
    };
    Some(ManifestProof {
        kind,
        clause: value.get("clause")?.as_str()?.to_owned(),
        line: value.get("line")?.as_u64()?.try_into().ok()?,
        script_hash: script_hash.to_owned(),
        witness,
    })
}

#[cfg(test)]
mod tests {
    use super::{authenticate, decode, hex_encode, json};

    #[test]
    fn authentication_does_not_admit_unknown_payload_shapes() {
        let secret = [0; 32];
        let key = "key";
        for (payload, valid) in [
            (json!({"obligations": [], "openness": "determined"}), true),
            (json!({"obligations": [], "openness": "blocked"}), false),
            (
                json!({"obligations": [], "openness": null, "standing": "verified"}),
                false,
            ),
            (
                json!({"obligations": [{"kind": "coverage"}], "openness": null}),
                false,
            ),
        ] {
            let mac = hex_encode(&authenticate(&secret, key, &payload));
            let signed = json!({"mac": mac, "manifest": payload}).to_string();
            assert_eq!(decode(&secret, key, signed.as_bytes()).is_some(), valid);
        }
    }
}
