//! Authenticated pre-SMT evidence for a full normalized function unit.

use serde_json::{Value, json};

use super::{Ledger, ct_eq, digest, hex_decode_32, hex_encode, hmac_sha256, inputs_from_json};
use crate::{Inputs, ObligationKind, identity::Unit};

const DOMAIN: &str = "unit-manifest-v3";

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

impl Ledger {
    pub(crate) fn manifest_key(&self, unit: &Unit) -> String {
        // Ordinary bodies can change the declarations in a caller's script
        // without changing its proof identity. Use the emitter's normalized
        // order and names, including specs reached through other callees.
        let declarations = if unit.callee_declarations {
            crate::obligation::definitions(&unit.program)
        } else {
            String::new()
        };
        digest(&[DOMAIN, &self.tools, &unit.manifest, &declarations])
    }

    pub(crate) fn get_manifest(&self, key: &str, bodies: &str) -> Option<Manifest> {
        let root = self.dir.with_file_name("manifests");
        let read = |key: &str| decode(&self.secret, key, &Self::read(&root, key)?);
        read(key).or_else(|| {
            if bodies.is_empty() {
                return None;
            }
            read(&digest(&[key, bodies]))
        })
    }

    pub(crate) fn put_manifest(&self, key: &str, bodies: &str, manifest: &Manifest) {
        // A witness establishes reachability by executing the program.
        // Only model-free proofs can use the contract key alone.
        let replay_key;
        let key = if !bodies.is_empty() && manifest.proofs.iter().any(|p| p.witness.is_some()) {
            replay_key = digest(&[key, bodies]);
            &replay_key
        } else {
            key
        };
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
        let path = Self::entry_path(&root, key);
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
    fn the_manifest_binds_structure_even_when_site_text_and_lines_match() {
        use crate::{check, identity, syntax};
        use syntax::{Body, Expr};
        let ledger = super::Ledger {
            dir: Default::default(),
            compiler: "test".into(),
            tools: "test".into(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: crate::ledger::Binaries([[0; 32]; 2]),
            secret: [0; 32],
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: "test".into(),
            state: Default::default(),
            managed: false,
        };
        for source in [
            "fn f(a: u8, b: u8) -> Bool { let unused = a + 1\n true }",
            "enum Tag { A(value: u8) }\nfn f(a: u8, b: u8) -> Bool { match Tag.A(value: a + 1) { | A(_) => true } }",
        ] {
            let mut program = syntax::parse(source).unwrap();
            check::check(&mut program, &[]).unwrap();
            let keys = |program: &syntax::Program| {
                let units = identity::units(program);
                let unit = &units[0];
                (unit.hash.clone(), ledger.manifest_key(unit))
            };
            let before = keys(&program);
            // Keep the original diagnostic payload, changing just the operand.
            fn replace(x: &mut Expr) {
                if let Expr::Arith(_, _, right, site) = x {
                    **right = Expr::Name("b".into(), site.line);
                } else {
                    for child in x.children_mut() {
                        replace(child);
                    }
                }
            }
            let Body::Expr(body) = &mut program.functions[0].body else {
                panic!()
            };
            replace(body);
            let after = keys(&program);
            assert_ne!(before.0, after.0);
            assert_ne!(before.1, after.1);
        }
    }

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

#[test]
#[ignore = "local release measurement, requires pinned solvers"]
fn scorer_manifest_cost() {
    use std::path::Path;

    let sources = crate::load(Path::new("../../conformance/programs/e2-scorer")).unwrap();
    let (program, _) = crate::package::program_of(&sources).unwrap();
    let ledger = Ledger::open(
        &std::env::temp_dir(),
        Path::new(&std::env::var_os("ACCORD_Z3").unwrap()),
        Path::new(&std::env::var_os("ACCORD_CVC5").unwrap()),
    )
    .unwrap();
    for _ in 0..11 {
        let start = std::time::Instant::now();
        let units = crate::identity::units(&program);
        let normalized = start.elapsed();
        let keys = std::time::Instant::now();
        for unit in &units {
            std::hint::black_box(ledger.manifest_key(unit));
        }
        eprintln!(
            "{} units, identity {normalized:?}, manifest keys {:?}",
            units.len(),
            keys.elapsed()
        );
    }
}
