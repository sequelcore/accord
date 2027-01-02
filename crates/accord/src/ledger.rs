//! The evidence ledger caches solver evidence and pure example passes.
//! Examples depend on the interpreter and replay graph alone.
//!
//! A proof entry's key binds the obligation's polarity and script to the
//! exact tools that decided it: Z3's and cvc5's versions and the hash of the
//! running program, so a rebuilt compiler or another solver re-checks
//! each obligation. Only proved, refuted and weak-callee outcomes are stored; an
//! undecided obligation is evidence of nothing and is decided again on every
//! run. Each entry is a
//! file of its own, written whole and then renamed into place, so an entry
//! that can't be read is a miss: it is decided again, never trusted.
//!
//! Outcomes are stored as the normalized function's, so a rename still finds
//! them and they read back in the new names.

mod collect;
mod examples;
mod manifest;
mod publish;
pub(crate) use manifest::{Manifest, ManifestProof};
use publish::publish;
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::hash_map::RandomState;
#[cfg(not(target_arch = "wasm32"))]
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::identity::hex_encode;
use crate::obligation::Polarity;
use crate::{Inputs, Outcome, Refutation};

#[derive(Clone, Debug)]
pub(crate) struct Ledger {
    dir: PathBuf,
    /// The running executable, independent of the solver builds.
    compiler: String,
    /// The tools that decide obligations, as part of every proof key.
    tools: String,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) binaries: Binaries,
    /// Per-user local secret stored outside repositories, used to authenticate
    /// each entry so hand-edited, swapped, or untrusted entries are rejected.
    secret: [u8; 32],
    /// The first line of `z3 --version` read when the ledger opened.
    #[cfg(not(target_arch = "wasm32"))]
    z3_version: String,
    state: Arc<State>,
    managed: bool,
}

#[derive(Debug, Default)]
struct State {
    entries: RwLock<HashMap<String, Outcome>>,
    changed: Mutex<std::collections::HashSet<PathBuf>>,
    concurrent_hit: AtomicBool,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Ok(shards) = self.changed.get_mut() {
            for dir in shards.iter() {
                let _ = collect::trim(dir, collect::LIMIT);
            }
        }
    }
}

fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for part in parts {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    hex_encode(&h.finalize())
}

fn first_line(program: &Path) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim().to_string();
    (output.status.success() && !line.is_empty()).then_some(line)
}

// A solver can change without changing its path, size or modification time.
fn binary_hash(path: &Path) -> Option<[u8; 32]> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some(hash.finalize().into())
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Binaries([[u8; 32]; 2]);

#[cfg(not(target_arch = "wasm32"))]
impl Binaries {
    pub(crate) fn read(z3: &Path, cvc5: &Path) -> Option<Self> {
        std::thread::scope(|scope| {
            let z3 = std::thread::Builder::new()
                .spawn_scoped(scope, || binary_hash(z3))
                .ok()?;
            let cvc5 = binary_hash(cvc5)?;
            Some(Self([z3.join().ok()??, cvc5]))
        })
    }
}

/// Identify the running compiler once. After an update, its old path can
/// point to a different build that did not produce this process's proofs.
pub(crate) fn program_hash() -> Option<&'static str> {
    static HASH: OnceLock<Option<String>> = OnceLock::new();
    HASH.get_or_init(|| Some(hex_encode(&binary_hash(&std::env::current_exe().ok()?)?)))
        .as_deref()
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
    Some(
        base.filter(|p| p.is_absolute())?
            .join("accord")
            .join("ledger.key"),
    )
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
    load_or_create_secret(&secret_path()?)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_or_create_secret(path: &Path) -> Option<[u8; 32]> {
    let read = || {
        crate::local::check(path, false).ok()?;
        let metadata = path.metadata().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o077 != 0 {
                return None;
            }
        }
        if metadata.len() != 32 {
            return None;
        }
        std::fs::read(path).ok()?.try_into().ok()
    };
    let parent = path.parent()?;
    crate::local::directory(parent).ok()?;
    if path.try_exists().ok()? {
        return read();
    }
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
    let mut file = opts.open(&tmp).ok()?;
    let written = (|| {
        use std::io::Write;
        file.write_all(&candidate)?;
        file.sync_all()
    })();
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let published = publish(&tmp, path);
    if published.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    match published {
        Ok(()) => Some(candidate),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => read(),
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

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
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
        if std::env::var_os("ACCORD_LEDGER").is_some_and(|v| v == "0") {
            return None;
        }
        let secret = local_secret()?;
        // Probe versions and hash all three executables independently.
        let (program_hash, z3_hash, cvc5_hash, z3_version, cvc5_version) =
            std::thread::scope(|scope| {
                let z3_version = std::thread::Builder::new()
                    .spawn_scoped(scope, || first_line(z3))
                    .ok()?;
                let cvc5_version = std::thread::Builder::new()
                    .spawn_scoped(scope, || first_line(cvc5))
                    .ok()?;
                let z3_hash = std::thread::Builder::new()
                    .spawn_scoped(scope, || binary_hash(z3))
                    .ok()?;
                let cvc5_hash = std::thread::Builder::new()
                    .spawn_scoped(scope, || binary_hash(cvc5))
                    .ok()?;
                let program_hash = program_hash()?;
                let z3_hash = z3_hash.join().ok()?;
                let cvc5_hash = cvc5_hash.join().ok()?;
                let z3_version = z3_version.join().ok()?;
                let cvc5_version = cvc5_version.join().ok()?;
                Some((
                    program_hash,
                    z3_hash?,
                    cvc5_hash?,
                    z3_version?,
                    cvc5_version?,
                ))
            })?;
        let tools = digest(&[
            "accord-ledger-v2",
            env!("CARGO_PKG_VERSION"),
            program_hash,
            "z3",
            &z3_version,
            &hex_encode(&z3_hash),
            "cvc5",
            &cvc5_version,
            &hex_encode(&cvc5_hash),
        ]);
        Some(Ledger {
            dir: dir.join("evidence"),
            compiler: program_hash.to_string(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: Binaries([z3_hash, cvc5_hash]),
            tools,
            secret,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version,
            managed: false,
            state: Arc::default(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn z3_version(&self) -> &str {
        &self.z3_version
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn shared(z3: &Path, cvc5: &Path) -> Option<Self> {
        let dir = match std::env::var_os("ACCORD_LEDGER_DIR") {
            Some(path) => PathBuf::from(path),
            None => {
                #[cfg(windows)]
                let path = crate::local::home()?.join("cache");
                #[cfg(unix)]
                let path = std::env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join("accord"))
                    .or_else(crate::local::home)?;
                path
            }
        };
        if !dir.is_absolute() {
            return None;
        }
        crate::local::directory(&dir).ok()?;
        let mut ledger = Self::open(&dir, z3, cvc5)?;
        ledger.managed = true;
        Some(ledger)
    }

    pub fn for_check(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            compiler: self.compiler.clone(),
            tools: self.tools.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: self.binaries,
            secret: self.secret,
            managed: self.managed,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: self.z3_version.clone(),
            state: Arc::default(),
        }
    }

    fn path(&self, key: &str) -> PathBuf {
        Self::entry_path(&self.dir, key)
    }

    fn entry_path(root: &Path, key: &str) -> PathBuf {
        root.join(&key[..2]).join(format!("{key}.json"))
    }

    fn read(root: &Path, key: &str) -> Option<Vec<u8>> {
        let path = Self::entry_path(root, key);
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::local::check(root, true).ok()?;
            crate::local::check(path.parent()?, true).ok()?;
            crate::local::check(&path, false).ok()?;
        }
        if path.metadata().ok()?.len() > collect::LIMIT {
            return None;
        }
        std::fs::read(path).ok()
    }

    fn key(&self, polarity: Polarity, script: &str) -> String {
        // The same unsatisfiable query proves a universal claim and
        // refutes an existential one. We store that verdict, not the reply.
        digest(&[&self.tools, &format!("{polarity:?}"), script])
    }

    pub(crate) fn saw_concurrent_hit(&self) -> bool {
        self.state.concurrent_hit.load(Ordering::Relaxed)
    }

    /// Keep a miss claimed through publication. Only the caller's usual
    /// authenticated lookup can turn a miss into a hit, never the lock.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lookup_or_claim(
        &self,
        polarity: Polarity,
        script: &str,
        lookup: impl Fn() -> Option<Outcome>,
        checkpoint: impl FnMut(),
    ) -> (Option<Outcome>, Option<std::fs::File>) {
        if let Some(outcome) = lookup() {
            return (Some(outcome), None);
        }
        let claim = self.claim(polarity, script, checkpoint);
        if claim.is_some()
            && let Some(outcome) = lookup()
        {
            self.state.concurrent_hit.store(true, Ordering::Relaxed);
            return (Some(outcome), None);
        }
        (None, claim)
    }

    /// Give a concurrent check a chance to publish before we start the
    /// same work. One lock per shard bounds the file count. A slow query
    /// or a collision can only defer a new decision briefly.
    #[cfg(not(target_arch = "wasm32"))]
    fn claim(
        &self,
        polarity: Polarity,
        script: &str,
        mut checkpoint: impl FnMut(),
    ) -> Option<std::fs::File> {
        use std::time::{Duration, Instant};
        if !self.managed {
            return None;
        }
        let key = self.key(polarity, script);
        let shard = self.dir.join(&key[..2]);
        crate::local::directory(&self.dir).ok()?;
        crate::local::directory(&shard).ok()?;
        let path = shard.join("pending.lock");
        let mut options = std::fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .ok()?;
        crate::local::check(&path, false).ok()?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Some(file),
                Err(std::fs::TryLockError::WouldBlock)
                    if start.elapsed() < Duration::from_millis(128) =>
                {
                    checkpoint();
                    std::thread::sleep(Duration::from_millis(4));
                }
                Err(_) => return None,
            }
        }
    }

    /// The stored outcome of `script`, if there is one and it can be read.
    pub fn get(&self, polarity: Polarity, script: &str) -> Option<Outcome> {
        let key = self.key(polarity, script);
        let entries = &self.state.entries;
        if let Some(outcome) = entries.read().ok()?.get(&key) {
            return Some(outcome.clone());
        }
        let bytes = Self::read(&self.dir, &key)?;
        let outcome = verify_entry(
            &self.secret,
            &key,
            polarity,
            &serde_json::from_slice(&bytes).ok()?,
        )?;
        entries.write().ok()?.insert(key, outcome.clone());
        Some(outcome)
    }

    /// Stores `outcome` for `script` if it's evidence. A failure to write is
    /// ignored: the obligation is simply decided again next time.
    pub fn put(&self, polarity: Polarity, script: &str, outcome: &Outcome) {
        let Some(value) = to_json(outcome) else {
            return;
        };
        let key = self.key(polarity, script);
        let signed = sign_entry(&self.secret, &key, &value).to_string();
        let path = self.path(&key);
        if self.write(&self.dir, &path, &signed, |bytes| {
            serde_json::from_slice(bytes)
                .ok()
                .and_then(|value| verify_entry(&self.secret, &key, polarity, &value))
                .is_some()
        }) && let Some(saved) = from_json(&value, polarity)
            && let Ok(mut entries) = self.state.entries.write()
        {
            entries.insert(key, saved);
        }
    }

    fn write(
        &self,
        root: &Path,
        path: &Path,
        signed: &str,
        valid: impl FnOnce(&[u8]) -> bool,
    ) -> bool {
        if signed.len() as u64 > collect::LIMIT {
            return false;
        }
        let Some(shard) = path.parent() else {
            return false;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if crate::local::directory(root).is_err() || crate::local::directory(shard).is_err() {
            return false;
        }
        // Unique to this write: obligations are decided on several threads,
        // and two may store the same script at once.
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_extension(format!("{}.{write}.tmp", std::process::id()));
        use std::io::Write;
        let written = {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let Ok(mut file) = options.open(&temporary) else {
                return false;
            };
            file.write_all(signed.as_bytes())
        };
        if written.is_err() || Self::install(root, &temporary, path, valid).is_err() {
            let _ = std::fs::remove_file(&temporary);
            return false;
        }
        if self.managed
            && let Ok(mut changed) = self.state.changed.lock()
        {
            changed.insert(shard.to_owned());
        }
        true
    }

    fn install(
        root: &Path,
        tmp: &Path,
        path: &Path,
        valid: impl FnOnce(&[u8]) -> bool,
    ) -> std::io::Result<()> {
        match publish(tmp, path) {
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
        // Serialize repairs only. Re-read under the lock so a late writer
        // never removes another process's successful repair.
        if !path.symlink_metadata()?.is_file() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("repair.lock"))?;
        lock.try_lock()?;
        if path.metadata()?.len() > collect::LIMIT {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let bytes = std::fs::read(path)?;
        if valid(&bytes) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        std::fs::remove_file(path)?;
        publish(tmp, path)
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
            compiler: "test".to_owned(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: super::Binaries([[0; 32]; 2]),
            tools: "test".to_owned(),
            secret: [0x5au8; 32],
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            managed: false,
            state: Default::default(),
        }
    }

    #[test]
    fn equal_metadata_cannot_reuse_a_replaced_tools_digest() {
        use std::fs;
        let path = std::env::temp_dir().join(format!("accord-digest-{}", std::process::id()));
        fs::write(&path, b"first").unwrap();
        let stamp = path.metadata().unwrap().modified().unwrap();
        let first = super::binary_hash(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(path.metadata().unwrap().modified().unwrap(), stamp);
        let other = super::binary_hash(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_ne!(first, other);
    }

    #[test]
    fn only_evidence_published_after_a_miss_signals_competing_checks() {
        let mut writer = ledger("competing");
        writer.managed = true;
        let reader = writer.for_check();
        let proof = Outcome::Proved { witness: None };
        let mut first = Some(writer.claim(Universal, "query", || {}).unwrap());
        let (found, claim) = reader.lookup_or_claim(
            Universal,
            "query",
            || reader.get(Universal, "query"),
            || {
                writer.put(Universal, "query", &proof);
                drop(first.take());
            },
        );
        assert_eq!(found, Some(proof.clone()));
        assert!(claim.is_none());
        assert!(reader.clone().saw_concurrent_hit());
        assert!(!writer.saw_concurrent_hit());

        let warm = reader.for_check();
        let (found, claim) = warm.lookup_or_claim(
            Universal,
            "query",
            || warm.get(Universal, "query"),
            || panic!("warm hits need no claim"),
        );
        assert_eq!(found, Some(proof));
        assert!(claim.is_none());
        assert!(!warm.saw_concurrent_hit());
        let (found, claim) = warm.lookup_or_claim(Universal, "other", || None, || {});
        assert!(found.is_none());
        assert!(claim.is_some());
        assert!(!warm.saw_concurrent_hit());
        drop(claim);
        drop(writer);
        std::fs::remove_dir_all(reader.dir).unwrap();
    }

    #[test]
    fn concurrent_miss_waits_for_publication_and_checks_the_evidence() {
        let mut writer = ledger("pending");
        assert!(writer.claim(Universal, "query", || {}).is_none());
        writer.managed = true;
        let reader = writer.for_check();
        let mut first = Some(writer.claim(Universal, "query", || {}).unwrap());
        assert_eq!(reader.get(Universal, "query"), None);
        let proof = Outcome::Proved { witness: None };
        let second = reader.claim(Universal, "query", || {
            writer.put(Universal, "query", &proof);
            drop(first.take());
        });
        assert!(first.is_none());
        assert!(second.is_some());
        assert_eq!(reader.get(Universal, "query"), Some(proof));
        let mut wrong_key = reader.for_check();
        wrong_key.secret = [0; 32];
        assert_eq!(wrong_key.get(Universal, "query"), None);
        drop(second);
        drop(writer);
        std::fs::remove_dir_all(reader.dir).unwrap();
    }

    #[test]
    fn busy_shard_does_not_require_the_writer_to_finish() {
        let mut writer = ledger("busy");
        writer.managed = true;
        let held = writer.claim(Universal, "query", || {}).unwrap();
        let reader = writer.for_check();
        assert!(reader.claim(Universal, "query", || {}).is_none());
        assert_eq!(reader.get(Universal, "query"), None);
        drop(held);
        assert!(reader.claim(Universal, "query", || {}).is_some());
        std::fs::remove_dir_all(reader.dir).unwrap();
    }

    #[test]
    fn concurrent_first_use_shares_one_complete_secret() {
        let dir = ledger("key-race").dir;
        let path = dir.join("ledger.key");
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        super::load_or_create_secret(&path).unwrap()
                    })
                })
                .collect();
            for reader in readers {
                assert_eq!(
                    reader.join().unwrap().as_slice(),
                    std::fs::read(&path).unwrap()
                );
            }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(super::load_or_create_secret(&path), None);
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_writer_cannot_replace_published_evidence() {
        let first = ledger("publish");
        let second = first.for_check();
        assert_eq!(second.get(Universal, "query"), None);
        let proved = Outcome::Proved { witness: None };
        first.put(Universal, "query", &proved);
        let other = Outcome::WeakCallee {
            inputs: vec![("x".into(), "1".into())],
            calls: vec![],
        };
        second.put(Universal, "query", &other);
        let saved = first.for_check().get(Universal, "query");
        std::fs::remove_dir_all(&first.dir).unwrap();
        assert_eq!(saved, Some(proved));
    }

    #[test]
    fn a_check_caches_only_the_stored_evidence() {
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
        let path = cold.path(&cold.key(Universal, "query"));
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
        std::fs::remove_dir_all(cold.dir).unwrap();
    }

    #[test]
    fn failed_writes_never_populate_the_index() {
        let ledger = ledger("unwritable");
        let evidence = Outcome::Proved { witness: None };
        std::fs::write(&ledger.dir, "file instead of directory").unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), None);
        std::fs::remove_file(&ledger.dir).unwrap();
        let path = ledger.path(&ledger.key(Universal, "query"));
        crate::local::directory(&path).unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), None);
        std::fs::remove_dir(&path).unwrap();
        ledger.put(Universal, "query", &evidence);
        assert_eq!(ledger.get(Universal, "query"), Some(evidence));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir_all(ledger.dir).unwrap();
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
            compiler: "other-hash".to_owned(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: first.binaries,
            tools: "accord 9.9.9 other-hash".to_owned(),
            secret: first.secret,
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            managed: false,
            state: Default::default(),
        };
        assert_eq!(other_compiler.get(Universal, "query"), None);

        // Different local secret (e.g. a ledger shipped in an untrusted repo).
        let other_machine = Ledger {
            dir: first.dir.clone(),
            compiler: first.compiler.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            binaries: first.binaries,
            tools: first.tools.clone(),
            secret: [0xa5u8; 32],
            #[cfg(not(target_arch = "wasm32"))]
            z3_version: String::new(),
            managed: false,
            state: Default::default(),
        };
        assert_eq!(other_machine.get(Universal, "query"), None);
        let _ = std::fs::remove_dir_all(&first.dir);
    }
}
