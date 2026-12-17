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
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde_json::{Value, json};

use crate::identity::{hash, hash_bytes};
use crate::obligation::Polarity;
use crate::{Inputs, Outcome, Refutation};

#[derive(Clone, Debug)]
pub(crate) struct Ledger {
    dir: PathBuf,
    /// The tools that decide obligations, as part of every key.
    tools: String,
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

impl Ledger {
    /// A ledger in `dir`, or `None` when the tools can't be identified: then
    /// nothing is reused.
    pub fn open(dir: &Path, z3: &Path, cvc5: &Path) -> Option<Ledger> {
        let program = std::fs::read(std::env::current_exe().ok()?).ok()?;
        let z3_version = first_line(z3)?;
        let tools = format!(
            "accord {} {}\n{}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            hash_bytes(&program),
            z3_version,
            first_line(cvc5)?
        );
        Some(Ledger {
            dir: dir.join("evidence"),
            tools,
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
            .and_then(|value| from_json(&value));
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
        let path = self.dir.join(format!("{key}.json"));
        // Unique to this write: obligations are decided on several threads,
        // and two may store the same script at once.
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_extension(format!("{}.{write}.tmp", std::process::id()));
        // Publish in rename order even when two writers target the same key.
        if std::fs::write(&temporary, value.to_string()).is_ok()
            && let Ok(mut entries) = state.entries.write()
            && std::fs::rename(&temporary, &path).is_ok()
        {
            entries.insert(key, from_json(&value));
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

fn from_json(value: &Value) -> Option<Outcome> {
    if let Some(witness) = value.get("proved") {
        return Some(Outcome::Proved {
            witness: if witness.is_null() {
                None
            } else {
                Some(inputs_from_json(witness)?)
            },
        });
    }
    if let Some(inputs) = value.get("weak_callee") {
        return Some(Outcome::WeakCallee {
            inputs: inputs_from_json(inputs)?,
            calls: Vec::new(),
        });
    }
    let refuted = value.get("refuted")?;
    Some(Outcome::Refuted {
        evidence: if refuted.is_null() {
            Refutation::NoSuchInput
        } else {
            Refutation::Counterexample(inputs_from_json(refuted)?)
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{Ledger, from_json, to_json};
    use crate::obligation::Polarity::Universal;
    use crate::{Outcome, Refutation};

    fn ledger(name: &str) -> Ledger {
        Ledger {
            dir: std::env::temp_dir().join(format!("accord-{name}-{}", std::process::id())),
            tools: "test".to_owned(),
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
        for outcome in [
            Outcome::Proved { witness: None },
            Outcome::Proved {
                witness: Some(inputs.clone()),
            },
            Outcome::Refuted {
                evidence: Refutation::Counterexample(inputs.clone()),
            },
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput,
            },
            Outcome::WeakCallee {
                inputs,
                calls: Vec::new(),
            },
        ] {
            let stored = to_json(&outcome).expect("evidence is stored");
            assert_eq!(from_json(&stored), Some(outcome));
        }
        let undecided = Outcome::Undecided {
            reason: "timeout".to_string(),
        };
        assert_eq!(to_json(&undecided), None);
        assert_eq!(from_json(&serde_json::json!({ "other": 1 })), None);
        assert_eq!(from_json(&serde_json::json!({ "refuted": [["p0"]] })), None);
    }
}
