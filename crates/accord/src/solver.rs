//! Runs Z3 and cvc5 and combines their answers.

#[cfg(target_arch = "wasm32")]
mod browser;

#[cfg(not(target_arch = "wasm32"))]
mod pool;
use std::collections::HashMap;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

mod combine;
mod reply;

use combine::settle;
use reply::{Answer, parse_answer};

use crate::interpret::{Enumeration, Replay};
use crate::ledger::Ledger;
use crate::obligation::{Polarity, ground_specs, limit_lengths};
use crate::{Inputs, Outcome, Refutation, Standing, parallel};

/// The exact query used both for ledger lookup and for the solvers.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct Script(String);

/// Mutants often share obligations. Retain only a bounded window of
/// rewrites, keyed by the complete input, independently of solver answers.
#[derive(Debug, Default)]
struct Rewrites {
    scripts: HashMap<String, Arc<Script>>,
    bytes: usize,
}

/// Z3's resource limit per query (its `rlimit`), in its resource units:
/// about 3 times the most any query of the conformance suite settles in, and
/// about 7 s of Z3's work on the calibration machine.
const Z3_UNITS: u64 = 15_000_000;
/// cvc5's resource limit per query (its `--rlimit-per`), in its resource
/// units: about 3.6 times the most any query of the conformance suite
/// settles in, and about 3 s of cvc5's work on the calibration machine at
/// its median rate.
const CVC5_UNITS: u64 = 1_000_000;
/// The time limit per query, which stops a solver that stalls without
/// spending resources. The resource limits end a query first.
const TIME_LIMIT: Duration = Duration::from_secs(30);

#[cfg(not(target_arch = "wasm32"))]
type Answers = (Answer, Answer, bool);
#[cfg(target_arch = "wasm32")]
type Answers = (Answer, Answer);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Binaries([(u64, std::time::SystemTime); 2]);

#[cfg(not(target_arch = "wasm32"))]
impl Binaries {
    fn read(z3: &std::path::Path, cvc5: &std::path::Path) -> Option<Self> {
        let stamp = |path: &std::path::Path| {
            let file = std::fs::metadata(path).ok()?;
            Some((file.len(), file.modified().ok()?))
        };
        Some(Self([stamp(z3)?, stamp(cvc5)?]))
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct QueryKey {
    #[cfg(not(target_arch = "wasm32"))]
    binaries: Option<Binaries>,
    script: String,
    params: Vec<String>,
    z3: PathBuf,
    cvc5: PathBuf,
    timeout: Duration,
    z3_units: u64,
    cvc5_units: u64,
}

#[derive(Debug, Default)]
struct QueryCache {
    queries: Mutex<HashMap<Arc<QueryKey>, Arc<Flight>>>,
}

#[derive(Debug, Default)]
struct Flight {
    ready: Condvar,
    answers: OnceLock<Option<Answers>>,
}

/// Waiters keep their own reference to the reply, even if the next
/// caller must retry. A panic leaves no reply and lets a waiter lead.
struct Leader<'a> {
    cache: &'a QueryCache,
    key: Arc<QueryKey>,
    flight: Arc<Flight>,
    answers: Option<Answers>,
}

impl Drop for Leader<'_> {
    fn drop(&mut self) {
        let mut queries = self.cache.queries.lock().unwrap_or_else(|e| e.into_inner());
        // Drop only the completing entry at capacity. Outstanding
        // queries must remain visible to concurrent callers.
        if queries.len() > QueryCache::LIMIT
            || !matches!(
                self.answers,
                Some((
                    Answer::Unsat | Answer::Sat(_),
                    Answer::Unsat | Answer::Sat(_),
                    ..
                ))
            )
        {
            queries.remove(&self.key);
        }
        let _ = self.flight.answers.set(self.answers.take());
        self.flight.ready.notify_all();
    }
}

impl QueryCache {
    const LIMIT: usize = 16_384;

    fn answers(&self, key: QueryKey, solve: impl FnOnce() -> Answers) -> Answers {
        let mut queries = self.queries.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(flight) = queries.get(&key).cloned() {
            queries = flight
                .ready
                .wait_while(queries, |_| flight.answers.get().is_none())
                .unwrap_or_else(|e| e.into_inner());
            if let Some(Some(answers)) = flight.answers.get() {
                drop(queries);
                return answers.clone();
            }
        }
        let key = Arc::new(key);
        let flight = Arc::new(Flight::default());
        queries.insert(key.clone(), flight.clone());
        drop(queries);
        let mut leader = Leader {
            cache: self,
            key,
            flight,
            answers: None,
        };
        let answers = solve();
        leader.answers = Some(answers.clone());
        answers
    }
}

/// The two solvers every obligation goes to.
///
/// Each query ends at a resource limit, a count of the solver's own work that
/// is the same on every run of the same solver build on the same platform,
/// so an outcome doesn't depend on how busy the machine is, as a time limit's
/// does. The limits are calibrated in
/// `docs/design/measurements/2026-11-29-resource-limits`.
#[derive(Clone, Debug)]
pub struct Solvers {
    #[cfg(test)]
    one_shot: bool,
    #[cfg(not(target_arch = "wasm32"))]
    binaries: Option<Binaries>,
    cache: Arc<QueryCache>,
    rewrites: Arc<Mutex<Rewrites>>,
    #[cfg(not(target_arch = "wasm32"))]
    pool: Arc<pool::Pool>,
    pub(crate) z3: PathBuf,
    cvc5: PathBuf,
    timeout: Duration,
    z3_units: u64,
    cvc5_units: u64,
    ledger: Option<Ledger>,
    mutate: bool,
    /// Called once per check, just before judging the first mutant.
    pub(crate) on_strength: Option<fn(Standing)>,
    cross_check: bool,
}

impl Solvers {
    fn new(z3: PathBuf, cvc5: PathBuf) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            binaries: Binaries::read(&z3, &cvc5),
            #[cfg(test)]
            one_shot: false,
            cache: Arc::default(),
            rewrites: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            pool: Arc::default(),
            z3,
            cvc5,
            timeout: TIME_LIMIT,
            z3_units: Z3_UNITS,
            cvc5_units: CVC5_UNITS,
            ledger: None,
            mutate: false,
            on_strength: None,
            cross_check: false,
        }
    }

    /// Finds Z3 and cvc5 from `ACCORD_Z3` and `ACCORD_CVC5`, or as `z3` and
    /// `cvc5` on the `PATH`.
    pub fn from_env() -> Result<Solvers, String> {
        Ok(Self::new(
            locate("ACCORD_Z3", "z3")?,
            locate("ACCORD_CVC5", "cvc5")?,
        ))
    }

    /// The same solvers with a different time limit per query.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Solvers {
        self.timeout = timeout;
        self
    }

    /// The same solvers with different resource limits per query, in each
    /// solver's own units: Z3's `rlimit` and cvc5's `--rlimit-per`.
    #[must_use]
    pub fn with_resource_limits(mut self, z3_units: u64, cvc5_units: u64) -> Solvers {
        self.z3_units = z3_units;
        self.cvc5_units = cvc5_units;
        self
    }

    /// The same solvers, reusing and storing evidence in a ledger in `dir`.
    /// If the solvers' versions can't be read, nothing is reused.
    #[must_use]
    pub fn with_ledger(mut self, dir: &std::path::Path) -> Solvers {
        self.ledger = Ledger::open(dir, &self.z3, &self.cvc5);
        self
    }

    /// A new check must see evidence edited or removed since the last one.
    pub(crate) fn for_check(&self) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let binaries = Binaries::read(&self.z3, &self.cvc5);
            if binaries.is_none() || binaries != self.binaries {
                // Neither an idle process nor the ledger's version keys
                // can be trusted after a replacement.
                return Self {
                    binaries,
                    pool: Arc::default(),
                    cache: Arc::default(),
                    rewrites: Arc::default(),
                    ledger: None,
                    ..self.clone()
                };
            }
        }
        Self {
            ledger: self.ledger.as_ref().map(Ledger::for_check),
            rewrites: Arc::default(),
            ..self.clone()
        }
    }

    fn script(&self, raw: &str) -> Arc<Script> {
        if !raw.contains("str.len") && !raw.contains(".unfold ") {
            return Arc::new(Script(raw.to_owned()));
        }
        if let Some(script) = self.rewrites.lock().unwrap().scripts.get(raw) {
            return script.clone();
        }
        // Parse outside the lock so unrelated workers can make progress.
        let script = Arc::new(Script(limit_lengths(&ground_specs(raw))));
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let bytes = raw.len() + script.0.len();
        if bytes <= MAX_BYTES {
            let mut cache = self.rewrites.lock().unwrap();
            if cache.bytes + bytes > MAX_BYTES {
                cache.scripts.clear();
                cache.bytes = 0;
            }
            if cache
                .scripts
                .insert(raw.to_owned(), script.clone())
                .is_none()
            {
                cache.bytes += bytes;
            }
        }
        script
    }

    /// The same solvers, also judging each function's contract against
    /// mutants of its body.
    #[must_use]
    pub fn with_mutation(mut self) -> Solvers {
        self.mutate = true;
        self
    }

    pub(crate) fn mutates(&self) -> bool {
        self.mutate
    }

    /// The same solvers, with each machine also run from its inits against
    /// every claim about a state they proved: a run that breaks one makes it
    /// undecided.
    #[must_use]
    pub fn with_cross_check(mut self) -> Solvers {
        self.cross_check = true;
        self
    }

    pub(crate) fn cross_checks(&self) -> bool {
        self.cross_check
    }

    /// Both solvers' answers, combined, and whether they came from the
    /// ledger. A counterexample or witness counts
    /// only if `replay` reproduces every model the solvers gave.
    pub(crate) fn decide(
        &self,
        script: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<(), String>,
    ) -> (Outcome, bool) {
        self.decide_calls(script, "", params, polarity, |model| {
            replay(model).map(|()| Replay::Runs)
        })
    }

    /// As [`Solvers::decide`], for a script about code that calls other
    /// functions, whose bodies `callees` identifies. The script holds only
    /// their contracts, so an outcome that rests on `unsat` is stored by the
    /// script alone; one that rests on a replayed model also depends on the
    /// bodies, and is stored with them.
    pub(crate) fn decide_calls(
        &self,
        script: &str,
        callees: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<Replay, String>,
    ) -> (Outcome, bool) {
        self.decide_enumerating(
            &self.script(script),
            callees,
            params,
            polarity,
            replay,
            None,
        )
    }

    /// Obligations with the same ledger key must see earlier writes in
    /// order. Group by the broadest possible key and let the usual lookup
    /// handle callee bodies, unstorable outcomes and failed writes.
    pub(crate) fn decide_batch<'a, T: Sync, R: Send>(
        &self,
        items: &'a [T],
        query: impl Fn(&'a T) -> (Polarity, &'a str) + Sync,
        decide: impl Fn(&T, &Script) -> R + Sync,
    ) -> Vec<R> {
        if self.ledger.is_none() {
            return parallel::with_solver_pairs(items, |item| {
                decide(item, &self.script(query(item).1))
            });
        }
        let mut groups = std::collections::HashMap::new();
        for (index, item) in items.iter().enumerate() {
            let (polarity, script) = query(item);
            groups
                .entry((polarity, self.script(script)))
                .or_insert_with(Vec::new)
                .push(index);
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable_by_key(|(_, indices)| indices[0]);
        let results = parallel::with_solver_pairs(&groups, |((_, script), indices)| {
            indices
                .iter()
                .map(|&i| (i, decide(&items[i], script)))
                .collect::<Vec<_>>()
        });
        let mut ordered: Vec<_> = results.into_iter().flatten().collect();
        ordered.sort_unstable_by_key(|(i, _)| *i);
        ordered.into_iter().map(|(_, result)| result).collect()
    }

    /// As [`Solvers::decide_calls`], and where neither solver answered
    /// `unsat` and no model settled it, with the small inputs `enumerate`
    /// tries: one that it replays settles the obligation as a model would.
    /// Finding none never proves it; the outcome says how many it tried.
    pub(crate) fn decide_enumerating(
        &self,
        script: &Script,
        callees: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<Replay, String>,
        enumerate: Option<&dyn Fn() -> Enumeration>,
    ) -> (Outcome, bool) {
        // Every script states the axioms of the spec functions it calls and
        // the trusted limit on the texts it measures, whichever part of the
        // compiler wrote it.
        let script = &script.0;
        let with_bodies = format!("{script}; callees {callees}\n");
        let keys: Vec<&str> = if callees.is_empty() {
            vec![script]
        } else {
            vec![script, &with_bodies]
        };
        for key in &keys {
            if let Some(outcome) = self.ledger.as_ref().and_then(|l| l.get(polarity, key)) {
                return (outcome, true);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let (z3, cvc5) = self.cached_answers(script, params);
        #[cfg(target_arch = "wasm32")]
        let mut outcome = settle(&z3, &cvc5, polarity, replay);
        #[cfg(not(target_arch = "wasm32"))]
        let (z3, mut cvc5, reused) = self.cached_answers(script, params);
        #[cfg(not(target_arch = "wasm32"))]
        let mut outcome = if reused {
            settle_reused(&z3, &mut cvc5, polarity, replay, || {
                self.pool.fresh_cvc5(self, script, params)
            })
        } else {
            settle(&z3, &cvc5, polarity, replay)
        };
        let mut enumerated = false;
        let unsat = [&z3, &cvc5].iter().any(|a| matches!(a, Answer::Unsat));
        if let (Outcome::Undecided { reason }, false) = (&outcome, unsat)
            && let Some(enumerate) = enumerate
        {
            enumerated = true;
            outcome = enumerate().outcome(reason, polarity);
        }
        if let Some(ledger) = &self.ledger {
            let rests_on_a_model = enumerated
                || matches!(
                    outcome,
                    Outcome::Proved { witness: Some(_) }
                        | Outcome::Refuted {
                            evidence: Refutation::Counterexample(_)
                        }
                        | Outcome::WeakCallee { .. }
                );
            let key = if rests_on_a_model {
                keys[keys.len() - 1]
            } else {
                script
            };
            ledger.put(polarity, key, &outcome);
        }
        (outcome, false)
    }

    /// An identity over arbitrary spec values, without runtime length limits
    /// or unfolding axioms. A model of the abstract calls is never evidence
    /// against a concrete contract.
    pub(crate) fn proves_identity(&self, script: &str) -> bool {
        let answers = self.cached_answers(script, &[]);
        #[cfg(not(target_arch = "wasm32"))]
        if answers.2 && matches!(answers.0, Answer::Unsat) && needs_fresh_answer(&answers.1) {
            return matches!(self.pool.fresh_cvc5(self, script, &[]), Answer::Unsat);
        }
        matches!(answers, (Answer::Unsat, Answer::Unsat, ..))
    }

    fn query_key(&self, script: &str, params: &[String]) -> QueryKey {
        QueryKey {
            #[cfg(not(target_arch = "wasm32"))]
            binaries: self.binaries,
            script: script.to_owned(),
            params: params.to_vec(),
            z3: self.z3.clone(),
            cvc5: self.cvc5.clone(),
            timeout: self.timeout,
            z3_units: self.z3_units,
            cvc5_units: self.cvc5_units,
        }
    }

    fn cached_answers(&self, script: &str, params: &[String]) -> Answers {
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if self.one_shot {
            return self.pool.answers(self, script, params);
        }
        self.cache.answers(self.query_key(script, params), || {
            #[cfg(target_arch = "wasm32")]
            return browser::answers(self, script, params);
            #[cfg(not(target_arch = "wasm32"))]
            self.pool.answers(self, script, params)
        })
    }

    // Transport tests must exercise the workers even on repeated queries.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn answers(&self, script: &str, params: &[String]) -> (Answer, Answer) {
        let (z3, cvc5, _) = self.pool.answers(self, script, params);
        (z3, cvc5)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn needs_fresh_answer(answer: &Answer) -> bool {
    match answer {
        Answer::Guess(..) => true,
        Answer::Unknown(reason) => reason != reply::NO_ANSWER,
        _ => false,
    }
}

/// After reset cvc5 can choose a different model, even swapping
/// two strings in a witness (observed on 1.4.2). Use a fresh process when
/// the model can reach a receipt. Keep its whole answer for enumeration too.
#[cfg(not(target_arch = "wasm32"))]
fn settle_reused(
    z3: &Answer,
    cvc5: &mut Answer,
    polarity: Polarity,
    replay: impl Fn(&Inputs) -> Result<Replay, String>,
    fresh: impl FnOnce() -> Answer,
) -> Outcome {
    // Only a complete solver reply can be marked reused. Never retry
    // a disagreement or let a reset-dependent guess reach replay.
    if needs_fresh_answer(cvc5) {
        *cvc5 = fresh();
        return settle(z3, cvc5, polarity, replay);
    }
    if matches!(z3, Answer::Unsat) || !matches!(cvc5, Answer::Sat(_)) {
        return settle(z3, cvc5, polarity, replay);
    }
    // settle visits Z3 first. Save its replay so we never run it twice.
    let mut first = match z3 {
        Answer::Sat(model) | Answer::Guess(_, model) => Some(replay(model)),
        _ => None,
    };
    if !matches!(first, Some(Ok(Replay::Runs))) {
        *cvc5 = fresh();
    }
    settle(z3, cvc5, polarity, |model| {
        first.take().unwrap_or_else(|| replay(model))
    })
}

pub(crate) fn locate(variable: &str, program: &str) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(variable) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("{variable} names no file: {}", path.display()))
        };
    }
    let names = if cfg!(windows) {
        vec![format!("{program}.exe"), program.to_string()]
    } else {
        vec![program.to_string()]
    };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| format!("`{program}` not found: put it on the PATH or set {variable}"))
}

/// The most stack a solver may take, in KiB. Prior to cvc5 1.5.0, cvc5
/// raised its own limit and then, on a quantifier over a sequence, recursed
/// without bound (cvc5/cvc5#13161), growing its stack until it was killed.
/// Keeping the hard limit capped bounds any runaway recursion to a quick
/// crash, which is undecided like any crash
/// (docs/design/measurements/2026-11-13-semver-contract).
#[cfg(unix)]
const STACK_KIB: u32 = 256 * 1024;

/// The command that runs `program` with `args`: on Linux and macOS through
/// `/bin/sh`, which lowers its stack limit to the cap and then becomes it,
/// so the solver keeps its process and its arguments are passed as they
/// are. A hard limit already below the cap, as macOS's is, stays: raising
/// it would fail, and the solver runs either way.
#[cfg(not(target_arch = "wasm32"))]
fn command(program: &PathBuf, args: &[&str]) -> Command {
    #[cfg(unix)]
    {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                "h=$(ulimit -Hs); if [ \"$h\" = unlimited ] || [ \"$h\" -gt {STACK_KIB} ]; then ulimit -s {STACK_KIB}; fi; exec \"$0\" \"$@\""
            ))
            .arg(program)
            .args(args);
        command
    }
    #[cfg(not(unix))]
    {
        let mut command = Command::new(program);
        command.args(args);
        command
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
use pool::run;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::pool::Kind::{Cvc5, Z3};
    use super::{Answer, Replay, Solvers, settle_reused};
    use crate::Outcome;
    use crate::obligation::Polarity::{Existential, Universal};
    #[cfg(unix)]
    use std::path::PathBuf;
    use std::time::Duration;

    const UNSAT: &str = "(set-logic ALL)\n(assert false)\n(check-sat)\n";

    #[test]
    fn repeated_raw_scripts_share_only_their_exact_rewrite() {
        use std::sync::Arc;
        let solvers = Solvers::from_env().unwrap();
        let raw = "(assert (> (str.len a) 0))\n(check-sat)\n";
        let first = solvers.script(raw);
        assert_eq!(first.0, super::limit_lengths(raw));
        assert!(Arc::ptr_eq(&first, &solvers.clone().script(raw)));
        assert_ne!(first, solvers.script(&format!("; comment\n{raw}")));
        assert!(!Arc::ptr_eq(&first, &solvers.for_check().script(raw)));
    }

    #[test]
    fn concurrent_callers_share_answers_but_settle_each_claim() {
        let solvers = Solvers::from_env().unwrap();
        let clone = solvers.clone();
        let start = std::sync::Barrier::new(2);
        let check = |s: &Solvers, polarity| {
            start.wait();
            s.decide(UNSAT, &[], polarity, |_| panic!("no model"))
        };
        std::thread::scope(|scope| {
            let universal = scope.spawn(|| check(&solvers, Universal));
            let existential = check(&clone, Existential);
            assert_eq!(
                universal.join().unwrap(),
                (Outcome::Proved { witness: None }, false)
            );
            assert_eq!(
                existential,
                (
                    Outcome::Refuted {
                        evidence: crate::Refutation::NoSuchInput
                    },
                    false
                )
            );
        });
        for kind in [Z3, Cvc5] {
            assert_eq!(solvers.pool.workers(kind).len(), 1);
        }
        let sat = "(set-logic ALL)\n(check-sat)\n";
        assert!(matches!(
            solvers.decide(sat, &[], Universal, |_| Ok(())),
            (Outcome::Refuted { .. }, false)
        ));
        assert!(matches!(
            clone.decide(sat, &[], Universal, |_| Err("failed".into())),
            (Outcome::Undecided { .. }, false)
        ));
    }

    #[test]
    fn waiters_receive_transient_answers_or_retry_after_a_panic() {
        use std::sync::{Arc, mpsc};
        use std::time::Instant;

        let solvers = Solvers::from_env().unwrap();
        let key = || solvers.query_key(UNSAT, &[]);
        let cache = &solvers.cache;
        let failure = (Answer::Unknown("crash".into()), Answer::Unsat, true);
        for panic in [false, true] {
            let (started, wait) = mpsc::channel();
            std::thread::scope(|scope| {
                let leader = scope.spawn(|| {
                    cache.answers(key(), || {
                        started.send(()).unwrap();
                        let start = Instant::now();
                        // Map, leader, and one waiter, which has released the mutex.
                        while Arc::strong_count(&cache.queries.lock().unwrap()[&key()]) < 3 {
                            assert!(start.elapsed() < Duration::from_secs(5));
                            std::thread::yield_now();
                        }
                        assert!(!panic, "simulated solver panic");
                        failure.clone()
                    })
                });
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let reply = cache.answers(key(), || {
                    assert!(panic, "duplicate solver invocation");
                    (Answer::Unsat, Answer::Unsat, false)
                });
                if panic {
                    assert!(leader.join().is_err());
                    assert_eq!(reply, (Answer::Unsat, Answer::Unsat, false));
                } else {
                    assert_eq!(leader.join().unwrap(), failure);
                    assert_eq!(reply, failure);
                    assert!(cache.queries.lock().unwrap().is_empty());
                }
            });
        }
    }

    #[test]
    fn only_definitive_answers_survive_until_the_next_call() {
        let solvers = Solvers::from_env().unwrap();
        let query = |answer| {
            solvers
                .cache
                .answers(solvers.query_key(UNSAT, &[]), || answer)
        };
        for answer in [
            Answer::Unknown("crash".into()),
            Answer::Guess("timeout".into(), vec![]),
        ] {
            for pair in [
                (answer.clone(), Answer::Unsat, false),
                (Answer::Unsat, answer, true),
            ] {
                assert_eq!(query(pair.clone()), pair);
            }
        }
        let definitive = (Answer::Sat(vec![]), Answer::Unsat, true);
        assert_eq!(query(definitive.clone()), definitive);
        assert_eq!(query((Answer::Unsat, Answer::Unsat, false)), definitive);
    }

    #[test]
    fn cache_keys_include_the_complete_query_and_both_solver_budgets() {
        let solvers = Solvers::from_env().unwrap();
        let mut keys = vec![
            solvers.query_key(UNSAT, &[]),
            solvers.query_key("different", &[]),
            solvers.query_key(UNSAT, &["x".into()]),
        ];
        let mut changed = solvers.clone();
        changed.z3 = "other-z3".into();
        keys.push(changed.query_key(UNSAT, &[]));
        let mut changed = solvers.clone();
        changed.cvc5 = "other-cvc5".into();
        keys.push(changed.query_key(UNSAT, &[]));
        for changed in [
            solvers
                .clone()
                .with_timeout(solvers.timeout + Duration::from_nanos(1)),
            solvers.clone().with_resource_limits(1, solvers.cvc5_units),
            solvers.clone().with_resource_limits(solvers.z3_units, 1),
        ] {
            keys.push(changed.query_key(UNSAT, &[]));
        }
        for (i, key) in keys.into_iter().enumerate() {
            let answer = (
                Answer::Sat(vec![("x".into(), i.to_string())]),
                Answer::Unsat,
                false,
            );
            assert_eq!(solvers.cache.answers(key, || answer.clone()), answer);
        }
    }

    #[test]
    fn reset_isolates_declarations_and_assertions_across_clones() {
        let solvers = Solvers::from_env().unwrap();
        let first =
            "(set-logic ALL)\n(declare-const x Bool)\n(assert (distinct x x))\n(check-sat)\n";
        assert_eq!(
            solvers.pool.answers(&solvers, first, &[]),
            (Answer::Unsat, Answer::Unsat, false)
        );
        let workers = || [solvers.pool.workers(Z3), solvers.pool.workers(Cvc5)];
        let before = workers();
        assert!(before.iter().all(|ids| ids.len() == 1));
        let second = "(set-option :produce-models true)\n(set-logic ALL)\n(declare-const x Int)\n(assert (= x 7))\n(check-sat)\n(get-value (x))\n";
        let sat = Answer::Sat(vec![("x".into(), "7".into())]);
        let clone = solvers.clone();
        assert_eq!(
            clone.pool.answers(&clone, second, &["x".into()]),
            (sat.clone(), sat, true)
        );
        assert_eq!(workers(), before);
    }

    #[test]
    fn unfolding_uses_a_fresh_cvc5_without_displacing_idle_workers() {
        let solvers = Solvers::from_env().unwrap();
        let script = "(set-logic ALL)\n(define-fun f.unfold ((x Int)) Int x)\n(assert (distinct (f.unfold 0) 0))\n(check-sat)\n";
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let workers = || [solvers.pool.workers(Z3), solvers.pool.workers(Cvc5)];
        let before = workers();
        assert_eq!(
            solvers.pool.answers(&solvers, script, &[]),
            (Answer::Unsat, Answer::Unsat, false)
        );
        assert_eq!(workers(), before);
    }

    #[test]
    fn open_case_searches_share_their_own_cvc5_worker() {
        let solvers = Solvers::from_env().unwrap();
        let open = "(set-logic ALL)\n(define-fun contract ((result Int)) Bool false)\n(assert (contract 0))\n(check-sat)\n";
        for (script, reused) in [(UNSAT, false), (open, false), (open, true), (UNSAT, true)] {
            assert_eq!(
                solvers.pool.answers(&solvers, script, &[]),
                (Answer::Unsat, Answer::Unsat, reused)
            );
        }
        assert_eq!(solvers.pool.workers(Z3).len(), 1);
        assert_eq!(solvers.pool.workers(Cvc5).len(), 2);
    }

    #[test]
    fn cvc5_workers_retire_after_a_bounded_number_of_queries() {
        let solvers = Solvers::from_env().unwrap();
        for i in 0..=super::pool::CVC5_QUERIES {
            let (z3, cvc5, reused) = solvers.pool.answers(&solvers, UNSAT, &[]);
            assert_eq!((z3, cvc5), (Answer::Unsat, Answer::Unsat));
            assert_eq!(reused, i != 0 && i != super::pool::CVC5_QUERIES);
        }
    }

    #[test]
    fn resource_exhaustion_leaves_a_fresh_budget_after_reset() {
        let solvers = Solvers::from_env().unwrap().with_resource_limits(50, 50);
        let hard = "(set-logic ALL)\n(declare-const x Int)\n(assert (= (* x x) 1234567890))\n(check-sat)\n(get-info :reason-unknown)\n";
        let limit = Answer::Unknown("the solver reached its resource limit".into());
        let exhausted = (limit.clone(), limit);
        assert_eq!(solvers.answers(hard, &[]), exhausted);
        let z3 = solvers.pool.workers(Z3);
        let cvc5 = solvers.pool.workers(Cvc5);
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_eq!(solvers.answers(hard, &[]), exhausted);
        assert_eq!(solvers.pool.workers(Z3), z3);
        assert_eq!(solvers.pool.workers(Cvc5), cvc5);
    }

    #[test]
    fn a_partial_proof_before_eof_is_discarded_with_the_process() {
        let solvers = Solvers::from_env().unwrap();
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let (z3, cvc5) = solvers.answers(&format!("{UNSAT}(exit)\n"), &[]);
        assert!(matches!(z3, Answer::Unknown(_)));
        assert!(matches!(cvc5, Answer::Unknown(_)));
        assert!(solvers.pool.workers(Z3).is_empty());
        assert!(solvers.pool.workers(Cvc5).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
    }

    #[test]
    fn watchdog_discards_a_reused_solver_that_stops_answering() {
        let solvers = Solvers::from_env()
            .unwrap()
            .with_timeout(Duration::from_millis(100));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let before = solvers.pool.workers(Z3);
        // The open string swallows the framing echo. Z3 waits for more
        // input even though it has already printed an apparent proof.
        let (z3, _) = solvers.answers(&format!("{UNSAT}(echo \"unfinished"), &[]);
        assert_eq!(
            z3,
            Answer::Unknown(format!("{} ran out of time", solvers.z3.display()))
        );
        assert!(solvers.pool.workers(Z3).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_ne!(solvers.pool.workers(Z3), before);
    }

    #[test]
    fn a_changed_program_or_limit_cannot_borrow_an_incompatible_worker() {
        let solvers = Solvers::from_env().unwrap();
        let check = |s: &Solvers| assert_eq!(s.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        check(&solvers);
        check(&solvers.clone().with_timeout(Duration::from_secs(10)));
        check(&solvers.clone().with_resource_limits(5000, 5000));
        for kind in [Z3, Cvc5] {
            assert_eq!(solvers.pool.workers(kind).len(), 3);
        }
        let mut changed = solvers.clone();
        changed.z3 = "no-such-solver-z3".into();
        let (z3, cvc5) = changed.answers(UNSAT, &[]);
        assert!(matches!(z3, Answer::Unknown(_)));
        assert_eq!(cvc5, Answer::Unsat);
        let mut changed = solvers.clone();
        changed.cvc5 = "no-such-solver-cvc5".into();
        let (z3, cvc5) = changed.answers(UNSAT, &[]);
        assert_eq!(z3, Answer::Unsat);
        assert!(matches!(cvc5, Answer::Unknown(_)));
        check(&solvers);
        assert_eq!(solvers.pool.workers(Z3).len(), 3);
        assert_eq!(solvers.pool.workers(Cvc5).len(), 3);
    }

    #[test]
    fn pooled_and_one_shot_receipts_match_with_mutation() {
        for case in [
            "proof-outcome",
            "decide-fault",
            "overflow-fault",
            "list-in-fault",
            "text-accented-fault",
            "decide-otherwise-fault",
        ] {
            let path = format!(
                "{}/../../conformance/cases/{case}.accord",
                env!("CARGO_MANIFEST_DIR")
            );
            let source = std::fs::read_to_string(path).unwrap();
            let receipt = |solvers: Solvers| {
                let report = crate::verify(&source, &solvers.with_mutation()).unwrap();
                crate::receipt::json(&report, case)
            };
            let mut baseline = Solvers::from_env().unwrap();
            baseline.one_shot = true;
            let expected = receipt(baseline);
            let serial = Solvers::from_env().unwrap();
            serial.pool.set_slots(1);
            assert_eq!(receipt(serial), expected, "{case}, one slot");
            assert_eq!(
                receipt(Solvers::from_env().unwrap()),
                expected,
                "{case}, default slots"
            );
        }
    }

    #[test]
    fn completed_entries_are_bounded_without_evicting_active_queries() {
        let solvers = Solvers::from_env().unwrap();
        let cache = &solvers.cache;
        let key = || solvers.query_key(UNSAT, &[]);
        let definitive = || (Answer::Unsat, Answer::Unsat, false);
        cache.answers(key(), || {
            for i in 0..=super::QueryCache::LIMIT {
                cache.answers(solvers.query_key(&i.to_string(), &[]), definitive);
            }
            assert!(cache.queries.lock().unwrap().contains_key(&key()));
            definitive()
        });
        assert_eq!(
            cache.queries.lock().unwrap().len(),
            super::QueryCache::LIMIT
        );
    }

    #[test]
    fn replacing_either_binary_invalidates_cached_replies_and_workers() {
        use std::sync::Arc;
        let path = std::env::temp_dir().join(format!("accord-binary-{}", std::process::id()));
        for z3 in [true, false] {
            std::fs::write(&path, b"first").unwrap();
            let real = Solvers::from_env().unwrap();
            let original = if z3 {
                Solvers::new(path.clone(), real.cvc5)
            } else {
                Solvers::new(real.z3, path.clone())
            };
            let key = original.query_key(UNSAT, &[]);
            std::fs::write(&path, b"replacement").unwrap();
            let next = original.for_check();
            assert_ne!(key, next.query_key(UNSAT, &[]));
            assert!(!Arc::ptr_eq(&original.pool, &next.pool));
            std::fs::remove_file(&path).unwrap();
            let missing = next.for_check();
            assert!(!Arc::ptr_eq(&next.cache, &missing.cache));
        }
    }

    #[test]
    fn watchdog_discards_a_wedged_cvc5_worker() {
        let solvers = Solvers::from_env()
            .unwrap()
            .with_timeout(Duration::from_millis(100));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let before = solvers.pool.workers(Cvc5);
        // An unterminated quoted symbol consumes the closing echo.
        let (_, reply) = solvers.answers(&format!("{UNSAT}(echo |"), &[]);
        assert_eq!(
            reply,
            Answer::Unknown(format!("{} ran out of time", solvers.cvc5.display()))
        );
        assert!(solvers.pool.workers(Cvc5).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_ne!(solvers.pool.workers(Cvc5), before);
    }

    #[test]
    fn solver_reported_timeouts_leave_both_workers_reusable() {
        use std::fmt::Write;
        let solvers = Solvers::from_env()
            .unwrap()
            .with_timeout(Duration::from_millis(50));
        // Sixteen distinct integers in fifteen places.
        let mut script = String::from("(set-logic ALL)\n");
        for n in 0..16 {
            writeln!(
                script,
                "(declare-const x{n} Int)\n(assert (and (>= x{n} 1) (<= x{n} 15)))"
            )
            .unwrap();
        }
        let names = (0..16)
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            script,
            "(assert (distinct {names}))\n(check-sat)\n(get-info :reason-unknown)"
        )
        .unwrap();
        let timeout = Answer::Unknown(super::reply::TIMEOUT.into());
        assert_eq!(solvers.answers(&script, &[]), (timeout.clone(), timeout));
        let workers = || [solvers.pool.workers(Z3), solvers.pool.workers(Cvc5)];
        let before = workers();
        assert!(before.iter().all(|ids| ids.len() == 1));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_eq!(workers(), before);
    }

    #[test]
    fn z3_reset_reproduces_fresh_models_and_resource_counts() {
        use std::io::Write;
        use std::process::Stdio;
        let solvers = Solvers::from_env().unwrap();
        for (declarations, expected, units) in [
            (
                "(declare-const x Int) (assert (> x 7))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "(declare-const x String) (assert (= (str.len x) 3))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "(declare-const x (Seq Int)) (assert (seq.contains x (seq.unit 7)))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "(declare-datatype E ((a) (b))) (declare-datatype R ((mk (tag E) (n Int)))) (declare-const x R) (assert (> (n x) 0))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "(declare-const x Int) (assert (= (* x x) 1234567890))",
                "unknown",
                50,
            ),
        ] {
            let query = format!(
                "(set-option :produce-models true)\n(set-logic ALL)\n{declarations}\n(check-sat)\n"
            );
            let model = if expected == "sat" {
                "(get-value (x))"
            } else {
                "(get-info :reason-unknown)"
            };
            let script = format!("{query}{model}\n(echo \"stats\")\n(get-info :all-statistics)\n");
            let mut child = super::command(
                &solvers.z3,
                &["-in", "-smt2", "-t:30000", &format!("rlimit={units}")],
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
            writeln!(child.stdin.take().unwrap(), "{script}(reset)\n(set-option :timeout 30000)\n(set-option :rlimit {units})\n(echo \"next\")\n{script}").unwrap();
            let output = child.wait_with_output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(output.status.success(), "{text}");
            let (fresh, reset) = text.split_once("next").unwrap();
            let result = |reply: &str| {
                let (answer, stats) = reply.trim().split_once("stats").unwrap();
                let count: u64 = stats
                    .split_once(":rlimit-count")
                    .unwrap()
                    .1
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .trim_end_matches(')')
                    .parse()
                    .unwrap();
                assert_eq!(answer.lines().next(), Some(expected));
                if expected == "sat" {
                    assert!(answer.contains("((x "), "{answer}");
                } else {
                    assert_eq!(
                        super::parse_answer(answer, &[]),
                        Answer::Unknown(super::reply::RESOURCE_LIMIT.into())
                    );
                }
                (answer.to_owned(), count)
            };
            assert_eq!(result(fresh), result(reset), "{declarations}");
        }
    }

    #[test]
    fn a_reused_incomplete_answer_is_retried_even_against_unsat() {
        let mut answer = super::parse_answer("unknown\n(:reason-unknown incomplete)\n", &[]);
        let outcome = settle_reused(
            &Answer::Unsat,
            &mut answer,
            Universal,
            |_| panic!("no model"),
            || Answer::Unsat,
        );
        assert_eq!(outcome, Outcome::Proved { witness: None });
    }

    #[test]
    fn sentinel_text_in_the_output_does_not_end_the_reply() {
        let solvers = Solvers::from_env().unwrap();
        let nonce = solvers.pool.nonce();
        let script = format!(
            "(set-option :produce-models true)\n(set-logic ALL)\n(declare-const x Int)\n(assert (= x 7))\n(check-sat)\n(echo \"__ACCORD_SENTINEL_0__\")\n(echo \"__ACCORD_SENTINEL_{nonce:016x}_0__\")\n(get-value (x))\n"
        );
        let sat = Answer::Sat(vec![("x".into(), "7".into())]);
        assert_eq!(solvers.answers(&script, &["x".into()]), (sat.clone(), sat));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
    }

    #[test]
    fn a_reused_limit_is_checked_again_with_the_same_fresh_budget() {
        for mut answer in [
            super::parse_answer("unknown", &[]),
            super::parse_answer("sat", &["missing".into()]),
            Answer::Guess("the solver ran out of time".into(), vec![]),
            Answer::Unknown("the solver ran out of time".into()),
            Answer::Unknown(super::reply::RESOURCE_LIMIT.into()),
            Answer::Guess(super::reply::RESOURCE_LIMIT.into(), vec![]),
        ] {
            let outcome = settle_reused(
                &Answer::Unsat,
                &mut answer,
                Universal,
                |_| panic!("no replay against unsat"),
                || Answer::Unsat,
            );
            assert_eq!(outcome, Outcome::Proved { witness: None });
        }
    }

    #[test]
    fn a_fresh_timeout_or_disagreement_stays_undecided() {
        for fresh in [
            Answer::Unknown("the solver ran out of time".into()),
            Answer::Sat(vec![]),
        ] {
            let mut answer = Answer::Guess("the solver ran out of time".into(), vec![]);
            let outcome = settle_reused(
                &Answer::Unsat,
                &mut answer,
                Universal,
                |_| panic!("no replay against unsat"),
                || fresh.clone(),
            );
            assert_eq!(answer, fresh);
            assert!(matches!(outcome, Outcome::Undecided { .. }));
        }
    }

    #[test]
    fn a_reused_model_cannot_decide_a_mutation_by_replaying_first() {
        let stale = vec![("x".into(), "1".into())];
        for replay in [Replay::Runs, Replay::Assumed] {
            let mut answer = Answer::Sat(stale.clone());
            let outcome = settle_reused(
                &Answer::Unknown("unknown".into()),
                &mut answer,
                Universal,
                |model| {
                    if model == &stale {
                        Ok(replay)
                    } else {
                        Err("failed".into())
                    }
                },
                || Answer::Sat(vec![]),
            );
            assert!(matches!(outcome, Outcome::Undecided { .. }));
        }
    }

    #[test]
    fn only_a_fresh_cvc5_model_can_reach_visible_replay() {
        let first = vec![("x".into(), "1".into())];
        let stale = vec![("x".into(), "2".into())];
        let fresh = vec![("x".into(), "3".into())];
        for mut answer in [
            Answer::Sat(stale.clone()),
            Answer::Guess("unknown".into(), stale),
        ] {
            for result in [Ok(Replay::Assumed), Err("failed".into())] {
                let calls = std::cell::Cell::new(0);
                let mut cvc5 = answer.clone();
                let outcome = settle_reused(
                    &Answer::Sat(first.clone()),
                    &mut cvc5,
                    Existential,
                    |model| {
                        let i = calls.replace(calls.get() + 1);
                        if i == 0 {
                            assert_eq!(model, &first);
                            result.clone()
                        } else {
                            assert_eq!(model, &fresh);
                            Ok(Replay::Runs)
                        }
                    },
                    || Answer::Sat(fresh.clone()),
                );
                assert_eq!(calls.get(), 2);
                assert_eq!(
                    outcome,
                    Outcome::Proved {
                        witness: Some(fresh.clone())
                    }
                );
            }
            if matches!(answer, Answer::Sat(_)) {
                for z3 in [
                    Answer::Unsat,
                    Answer::Guess("unknown".into(), first.clone()),
                ] {
                    settle_reused(
                        &z3,
                        &mut answer,
                        Universal,
                        |_| Ok(Replay::Runs),
                        || panic!("Z3 already settled it"),
                    );
                }
            }
            let outcome = settle_reused(
                &Answer::Unknown("unknown".into()),
                &mut answer,
                Universal,
                |_| panic!("no model"),
                || Answer::Unsat,
            );
            assert_eq!(answer, Answer::Unsat);
            assert!(matches!(outcome, Outcome::Undecided { .. }));
        }
    }

    /// A stand-in for a solver that ignores its own time limit. It runs only
    /// when `a_solver_that_never_answers_is_killed` starts it.
    #[test]
    #[ignore = "started as a child process by a_solver_that_never_answers_is_killed"]
    fn never_answers() {
        std::thread::sleep(Duration::from_secs(30));
    }

    /// A stand-in for a solver that crashes before it answers.
    #[test]
    #[ignore = "started as a child process by a_solver_that_crashes_is_undecided"]
    fn crashes() {
        std::process::abort();
    }

    #[test]
    fn a_solver_that_crashes_is_undecided() {
        let this = std::env::current_exe().expect("the test binary's path");
        let args = ["--ignored", "--exact", "solver::tests::crashes"];
        let answer = super::run(&this, &args, "(check-sat)\n", Duration::from_secs(10), &[]);
        assert_eq!(
            answer,
            Answer::Unknown("the solver gave no answer".to_string())
        );
    }

    /// The hard limit on the stack of `program` run with `args`, as
    /// `ulimit -Hs` reports it in KiB.
    #[cfg(unix)]
    fn hard_stack(command: &mut std::process::Command) -> String {
        let output = command.output().expect("sh runs");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn the_solvers_stack_is_capped_and_never_raised() {
        let sh = PathBuf::from("/bin/sh");
        let args = ["-c", "ulimit -Hs"];
        let before = hard_stack(std::process::Command::new(&sh).args(args));
        let capped = hard_stack(&mut super::command(&sh, &args));
        let cap = super::STACK_KIB;
        let expected = match before.parse::<u32>() {
            Ok(limit) if limit <= cap => before.clone(),
            _ => cap.to_string(),
        };
        assert_eq!(capped, expected, "the limit was {before}");
    }

    /// Prior to cvc5 1.5.0, cvc5 with `--mbqi` recursed without bound on a
    /// quantifier over a sequence (cvc5/cvc5#13161), overflowing its stack.
    /// cvc5 1.5.0 answers `unknown (incomplete)` cleanly instead, and the
    /// obligation stays undecided rather than proved.
    const RUNAWAY: &str = "(set-logic ALL)
(declare-fun f ((Seq Int)) Int)
(assert (forall ((s (Seq Int))) (= (f s) (seq.len s))))
(declare-const a (Seq Int))
(assert (> (f a) 2))
(check-sat)
";

    #[test]
    fn a_solver_that_exhausts_its_stack_is_stopped_and_undecided() {
        let limit = Duration::from_secs(30);
        let solvers = Solvers::from_env()
            .expect("Z3 and cvc5 are available (see conformance/README.md)")
            .with_timeout(limit);
        let start = std::time::Instant::now();
        let (outcome, _) =
            solvers.decide(RUNAWAY, &[], Universal, |_| Err("not replayed".to_string()));
        let elapsed = start.elapsed();
        assert!(matches!(outcome, Outcome::Undecided { .. }), "{outcome:?}");
        // Uncapped on 1.4.2, cvc5 ran until the 30-second limit; 1.5.0 stops
        // cleanly with `unknown (incomplete)` well within half the limit.
        assert!(elapsed < limit / 2, "{elapsed:?}");
        let before = solvers.pool.workers(Cvc5);
        assert_eq!(before.len(), 1);
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_eq!(solvers.pool.workers(Cvc5), before);
    }

    #[test]
    fn a_solver_that_never_answers_is_killed() {
        let this = std::env::current_exe().expect("the test binary's path");
        let args = ["--ignored", "--exact", "solver::tests::never_answers"];
        let timeout = Duration::from_millis(100);
        let start = std::time::Instant::now();
        // More than a pipeful, so writing also stalls until the child dies.
        let answer = super::run(&this, &args, &" ".repeat(1 << 20), timeout, &[]);
        let elapsed = start.elapsed();
        assert_eq!(
            answer,
            Answer::Unknown(format!("{} ran out of time", this.display()))
        );
        // The backstop waits five seconds past the limit, then kills it.
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }

    #[test]
    fn both_solvers_drain_output_while_a_large_script_is_still_being_written() {
        let solvers = Solvers::from_env().unwrap();
        let mut script = format!("{UNSAT}(echo \"{}\")\n", "x".repeat(40 * 1024));
        script.extend(std::iter::repeat_n(' ', 93_334 - script.len()));
        for query in [UNSAT, &script, UNSAT] {
            assert_eq!(solvers.answers(query, &[]), (Answer::Unsat, Answer::Unsat));
        }
    }

    #[test]
    fn a_reply_larger_than_the_pipe_is_read_to_completion() {
        let solvers = Solvers::from_env().unwrap();
        let script = format!(
            "(assert false)\n(check-sat)\n(echo \"{}\")\n{}",
            "x".repeat(1 << 20),
            // The solver must drain another pipeful after printing its reply.
            " ".repeat(1 << 20)
        );
        assert_eq!(
            super::run(
                &solvers.z3,
                &["-in", "-smt2"],
                &script,
                Duration::from_secs(2),
                &[]
            ),
            Answer::Unsat
        );
    }

    #[test]
    fn a_missing_solver_never_decides() {
        let solvers = Solvers::new("no-such-solver-z3".into(), "no-such-solver-cvc5".into())
            .with_timeout(Duration::from_secs(1));
        let script = "(set-logic QF_UF)\n(assert false)\n(check-sat)\n";
        for polarity in [Universal, Existential] {
            assert!(matches!(
                solvers.decide(script, &[], polarity, |_| Ok(())).0,
                Outcome::Undecided { .. }
            ));
        }
    }
}
