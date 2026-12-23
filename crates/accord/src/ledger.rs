//! The evidence ledger: a local cache of what the solvers established, so an
//! obligation that hasn't changed isn't decided again.
//!
//! An entry's key binds the obligation's polarity and script to the
//! exact tools that decided it: Z3's and cvc5's versions and the hash of the
//! running program, so a rebuilt compiler or another solver re-checks
//! everything. Only proved, refuted and weak-callee outcomes are stored; an
//! undecided obligation is evidence of nothing and is decided again on every
//! run. Each entry is a
//! file of its own, written whole and then renamed into place, so an entry
//! that can't be read is a miss: it is decided again, never trusted.
//!
//! Outcomes are stored as the normalized function's, so a rename still finds
//! them and they read back in the new names.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::hash_map::RandomState;
#[cfg(not(target_arch = "wasm32"))]
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::SystemTime;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::identity::{hash, hash_bytes};
use crate::obligation::Polarity;
use crate::{Inputs, Outcome, Refutation};

#[derive(Clone, Debug)]
pub(crate) struct Ledger {
    dir: PathBuf,
    /// The tools that decide obligations, as part of every key.
    tools: String,
    /// Per-user local secret stored outside repositories, used to authenticate
    /// each entry so hand-edited, swapped, or untrusted entries are rejected.
    secret: [u8; 32],
    /// The first line of `z3 --version` read when the ledger opened.
    #[cfg(not(target_arch = "wasm32"))]
    z3_version: String,
    state: Arc<OnceLock<State>>,
}

#[derive(Debug)]
struct State {
    dir_ready: Mutex<bool>,
    /// A listed file starts with no parsed outcome. Missing keys need no I/O.
    entries: RwLock<HashMap<String, Option<Outcome>>>,
}

fn first_line(program: &Path) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim().to_string();
    (output.status.success() && !line.is_empty()).then_some(line)
}

type BinaryStamp = (PathBuf, u64, SystemTime);

/// Hashes a binary on disk, caching by `(path, len, modified)` within this
/// process so repeated ledger opens in the same run don't re-read large solver
/// binaries while any replacement on disk still invalidates the hash.
fn binary_hash(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (path.to_path_buf(), meta.len(), meta.modified().ok()?);
    static CACHE: OnceLock<Mutex<HashMap<BinaryStamp, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(cached) = cache.lock().ok()?.get(&stamp) {
        return Some(cached.clone());
    }
    let digest = hash_bytes(&std::fs::read(path).ok()?);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(stamp, digest.clone());
    }
    Some(digest)
}

#[cfg(target_arch = "wasm32")]
fn local_secret() -> Option<[u8; 32]> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn secret_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".cache")));
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")));
    Some(base?.join("accord").join("ledger.key"))
}

#[cfg(not(target_arch = "wasm32"))]
fn generate_secret() -> [u8; 32] {
    #[cfg(unix)]
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let mut buf = [0u8; 32];
        if file.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let mut hasher = Sha256::new();
    for i in 0u64..8 {
        hasher.update(RandomState::new().hash_one(i).to_le_bytes());
    }
    hasher.update(std::process::id().to_le_bytes());
    hasher.finalize().into()
}

#[cfg(not(target_arch = "wasm32"))]
fn local_secret() -> Option<[u8; 32]> {
    let path = secret_path()?;
    if let Ok(bytes) = std::fs::read(&path) {
        return bytes.try_into().ok();
    }
    let parent = path.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    let candidate = generate_secret();
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
    let attempt = ATTEMPTS.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!("ledger.{}.{attempt}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts.open(&tmp).and_then(|mut file| {
        use std::io::Write;
        file.write_all(&candidate)?;
        file.sync_all()
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    // `hard_link` publishes the complete 32-byte file atomically without
    // overwriting an existing key if another process raced us.
    let published = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    match published {
        Ok(()) => Some(candidate),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            std::fs::read(&path).ok()?.try_into().ok()
        }
        Err(_) => None,
    }
}

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn sign_entry(secret: &[u8; 32], key: &str, payload: &Value) -> Value {
    let body = format!("{key}\n{payload}");
    let mac = hex_encode(&hmac_sha256(secret, body.as_bytes()));
    json!({ "mac": mac, "outcome": payload })
}

fn verify_entry(
    secret: &[u8; 32],
    key: &str,
    polarity: Polarity,
    value: &Value,
) -> Option<Outcome> {
    let mac = hex_decode_32(value.get("mac")?.as_str()?)?;
    let payload = value.get("outcome")?;
    let body = format!("{key}\n{payload}");
    let expected = hmac_sha256(secret, body.as_bytes());
    if !ct_eq(&mac, &expected) {
        return None;
    }
    from_json(payload, polarity)
}

impl Ledger {
    /// A ledger in `dir`, or `None` when the tools or local key can't be
    /// identified: then nothing is reused.
    pub fn open(dir: &Path, z3: &Path, cvc5: &Path) -> Option<Ledger> {
        let secret = local_secret()?;
        let program_hash = binary_hash(&std::env::current_exe().ok()?)?;
        let z3_hash = binary_hash(z3)?;
        let cvc5_hash = binary_hash(cvc5)?;
        let z3_version = first_line(z3)?;
        let tools = format!(
            "accord {} {}\nz3 {} {}\ncvc5 {} {}\n",
            env!("CARGO_PKG_VERSION"),
            program_hash,
            z3_version,
            z3_hash,
            first_line(cvc5)?,
            cvc5_hash,
        );
        Some(Ledger {
            dir: dir.join("evidence"),
            tools,
            secret,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version,
            state: Arc::default(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn z3_version(&self) -> &str {
        &self.z3_version
    }

    pub fn for_check(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            tools: self.tools.clone(),
            secret: self.secret,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: self.z3_version.clone(),
            state: Arc::default(),
        }
    }

    fn state(&self) -> &State {
        self.state.get_or_init(|| {
            let mut entries = HashMap::new();
            if let Ok(files) = std::fs::read_dir(&self.dir) {
                for file in files.flatten() {
                    if let Some(key) = file
                        .file_name()
                        .to_str()
                        .and_then(|n| n.strip_suffix(".json"))
                    {
                        entries.insert(key.to_owned(), None);
                    }
                }
            }
            State {
                dir_ready: Mutex::new(false),
                entries: RwLock::new(entries),
            }
        })
    }

    fn key(&self, polarity: Polarity, script: &str) -> String {
        // The same unsatisfiable query proves a universal claim and
        // refutes an existential one. We store that verdict, not the reply.
        hash(&format!("{}{polarity:?}\n{script}", self.tools))
    }

    /// The stored outcome of `script`, if there is one and it can be read.
    pub fn get(&self, polarity: Polarity, script: &str) -> Option<Outcome> {
        let key = self.key(polarity, script);
        let entries = &self.state().entries;
        if let Some(outcome) = entries.read().ok()?.get(&key)? {
            return Some(outcome.clone());
        }
        let path = self.dir.join(format!("{key}.json"));
        let outcome = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .and_then(|value| verify_entry(&self.secret, &key, polarity, &value));
        let mut entries = entries.write().ok()?;
        // A concurrent put may already have replaced a corrupt file.
        let slot = entries.get_mut(&key)?;
        if slot.is_some() {
            return slot.clone();
        }
        if outcome.is_some() {
            *slot = outcome.clone();
        } else {
            entries.remove(&key);
        }
        outcome
    }

    /// Stores `outcome` for `script` if it's evidence. A failure to write is
    /// ignored: the obligation is simply decided again next time.
    pub fn put(&self, polarity: Polarity, script: &str, outcome: &Outcome) {
        let Some(value) = to_json(outcome) else {
            return;
        };
        let state = self.state();
        {
            let Ok(mut ready) = state.dir_ready.lock() else {
                return;
            };
            if !*ready {
                if std::fs::create_dir_all(&self.dir).is_err() {
                    return;
                }
                *ready = true;
            }
        }
        let key = self.key(polarity, script);
        let signed = sign_entry(&self.secret, &key, &value);
        let path = self.dir.join(format!("{key}.json"));
        // Unique to this write: obligations are decided on several threads,
        // and two may store the same script at once.
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_extension(format!("{}.{write}.tmp", std::process::id()));
        // Publish in rename order even when two writers target the same key.
        if std::fs::write(&temporary, signed.to_string()).is_ok()
            && let Ok(mut entries) = state.entries.write()
            && std::fs::rename(&temporary, &path).is_ok()
        {
            entries.insert(key, from_json(&value, polarity));
        } else {
            let _ = std::fs::remove_file(&temporary);
        }
    }
}

fn inputs_to_json(inputs: &Inputs) -> Value {
    inputs.iter().map(|(n, v)| json!([n, v])).collect()
}

fn inputs_from_json(value: &Value) -> Option<Inputs> {
    value
        .as_array()?
        .iter()
        .map(|pair| {
            let name = pair.get(0)?.as_str()?.to_string();
            let value = pair.get(1)?.as_str()?.to_string();
            Some((name, value))
        })
        .collect()
}

fn to_json(outcome: &Outcome) -> Option<Value> {
    Some(match outcome {
        Outcome::Proved { witness: None } => json!({ "proved": null }),
        Outcome::Proved {
            witness: Some(inputs),
        } => json!({ "proved": inputs_to_json(inputs) }),
        Outcome::Refuted {
            evidence: Refutation::Counterexample(inputs),
        } => json!({ "refuted": inputs_to_json(inputs) }),
        Outcome::Refuted {
            evidence: Refutation::NoSuchInput,
        } => json!({ "refuted": null }),
        Outcome::WeakCallee { inputs, .. } => json!({ "weak_callee": inputs_to_json(inputs) }),
        Outcome::Undecided { .. }
        | Outcome::Unsupported { .. }
        | Outcome::NotInductive { .. }
        | Outcome::Blocked
        | Outcome::Refuted {
            evidence: Refutation::Trace(_),
        } => return None,
    })
}

fn from_json(value: &Value, polarity: Polarity) -> Option<Outcome> {
    let outcome = if let Some(witness) = value.get("proved") {
        Outcome::Proved {
            witness: if witness.is_null() {
                None
            } else {
                Some(inputs_from_json(witness)?)
            },
        }
    } else if let Some(inputs) = value.get("weak_callee") {
        Outcome::WeakCallee {
            inputs: inputs_from_json(inputs)?,
            calls: Vec::new(),
        }
    } else {
        let refuted = value.get("refuted")?;
        Outcome::Refuted {
            evidence: if refuted.is_null() {
                Refutation::NoSuchInput
            } else {
                Refutation::Counterexample(inputs_from_json(refuted)?)
            },
        }
    };
    let valid = matches!(
        (polarity, &outcome),
        (
            Polarity::Universal,
            Outcome::Proved { witness: None }
                | Outcome::Refuted {
                    evidence: Refutation::Counterexample(_),
                }
                | Outcome::WeakCallee { .. },
        ) | (
            Polarity::Existential,
            Outcome::Proved { witness: Some(_) }
                | Outcome::Refuted {
                    evidence: Refutation::NoSuchInput,
                },
        )
    );
    valid.then_some(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Ledger, from_json, to_json};
    use crate::obligation::Polarity::{Existential, Universal};
    use crate::{Outcome, Refutation};

    fn ledger(name: &str) -> Ledger {
        Ledger {
            dir: std::env::temp_dir().join(format!("accord-{name}-{}", std::process::id())),
            tools: "test".to_owned(),
            secret: [0x5au8; 32],
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            state: Default::default(),
        }
    }

    #[test]
    fn a_check_indexes_files_once_and_caches_only_the_stored_evidence() {
        let cold = ledger("cache");
        assert_eq!(cold.get(Universal, "query"), None);
        assert!(!cold.dir.exists());
        let inputs = vec![("x".to_string(), "7".to_string())];
        cold.put(
            Universal,
            "query",
            &Outcome::WeakCallee {
                inputs: inputs.clone(),
                calls: vec![("call".into(), "1".into())],
            },
        );
        let expected = Some(Outcome::WeakCallee {
            inputs,
            calls: vec![],
        });
        assert_eq!(cold.clone().get(Universal, "query"), expected);
        let warm = cold.for_check();
        assert_eq!(warm.get(Universal, "query"), expected);
        let path = cold
            .dir
            .join(format!("{}.json", cold.key(Universal, "query")));
        std::fs::write(&path, "corrupt").unwrap();
        assert_eq!(warm.clone().get(Universal, "query"), expected);
        let next = warm.for_check();
        assert_eq!(next.get(Universal, "query"), None);
        next.put(Universal, "query", &Outcome::Proved { witness: None });
        assert_eq!(
            next.get(Universal, "query"),
            Some(Outcome::Proved { witness: None })
        );
        std::fs::remove_file(path).unwrap();
        assert_eq!(next.for_check().get(Universal, "query"), None);
        std::fs::remove_dir(cold.dir).unwrap();
    }

    #[test]
    fn failed_writes_never_populate_the_index() {
        let ledger = ledger("unwritable");
        let evidence = Outcome::Proved { witness: None };
        std::fs::write(&ledger.dir, "file instead of directory").unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), None);
        std::fs::remove_file(&ledger.dir).unwrap();
        let path = ledger
            .dir
            .join(format!("{}.json", ledger.key(Universal, "query")));
        std::fs::create_dir_all(&path).unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), None);
        std::fs::remove_dir(&path).unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), Some(evidence));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(ledger.dir).unwrap();
    }

    #[test]
    fn evidence_round_trips_and_nothing_else_is_stored() {
        let inputs = vec![("p0".to_string(), "-3".to_string())];
        for (polarity, outcome) in [
            (Universal, Outcome::Proved { witness: None }),
            (
                Existential,
                Outcome::Proved {
                    witness: Some(inputs.clone()),
                },
            ),
            (
                Universal,
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(inputs.clone()),
                },
            ),
            (
                Existential,
                Outcome::Refuted {
                    evidence: Refutation::NoSuchInput,
                },
            ),
            (
                Universal,
                Outcome::WeakCallee {
                    inputs,
                    calls: Vec::new(),
                },
            ),
        ] {
            let stored = to_json(&outcome).expect("evidence is stored");
            assert_eq!(from_json(&stored, polarity), Some(outcome));
            let other = match polarity {
                Universal => Existential,
                Existential => Universal,
            };
            assert_eq!(
                from_json(&stored, other),
                None,
                "outcome must not decode under the opposite polarity"
            );
        }
        let undecided = Outcome::Undecided {
            reason: "timeout".to_string(),
        };
        assert_eq!(to_json(&undecided), None);
        assert_eq!(
            from_json(&serde_json::json!({ "other": 1 }), Universal),
            None
        );
        assert_eq!(
            from_json(&serde_json::json!({ "refuted": [["p0"]] }), Universal),
            None
        );
    }

    #[test]
    fn different_compiler_tools_or_secret_never_reuse_entries() {
        let first = ledger("tools-and-secret");
        let _ = std::fs::remove_dir_all(&first.dir);
        let proved = Outcome::Proved { witness: None };
        first.put(Universal, "query", &proved);
        assert_eq!(first.for_check().get(Universal, "query"), Some(proved));

        // Different compiler version / binary hash in `tools`.
        let other_compiler = Ledger {
            dir: first.dir.clone(),
            tools: "accord 9.9.9 other-hash".to_owned(),
            secret: first.secret,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            state: Default::default(),
        };
        assert_eq!(other_compiler.get(Universal, "query"), None);

        // Different local secret (e.g. a ledger shipped in an untrusted repo).
        let other_machine = Ledger {
            dir: first.dir.clone(),
            tools: first.tools.clone(),
            secret: [0xa5u8; 32],
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            state: Default::default(),
        };
        assert_eq!(other_machine.get(Universal, "query"), None);
        let _ = std::fs::remove_dir_all(&first.dir);
    }
}
