//! Runs Z3 and cvc5 and combines their answers.

#[cfg(target_arch = "wasm32")]
mod browser;

#[cfg(not(target_arch = "wasm32"))]
mod contain;
#[cfg(not(target_arch = "wasm32"))]
mod pool;
#[cfg(not(target_arch = "wasm32"))]
mod slots;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::process::Command;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

mod combine;
mod reply;

use combine::settle;
use reply::{Answer, parse_answer};

use crate::interpret::{Enumeration, Replay};
#[cfg(not(target_arch = "wasm32"))]
use crate::ledger::Binaries;
use crate::ledger::Ledger;
use crate::obligation::{Polarity, ground_specs, limit_lengths};
use crate::{Inputs, Outcome, Refutation, Standing, parallel};

/// Cancels a check from another thread: every clone is the same token, given
/// to [`crate::verify_program_cancellable`].
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    /// Where the token's queries run, for cancelling to kill them.
    #[cfg(not(target_arch = "wasm32"))]
    running: Arc<Mutex<Vec<Weak<pool::Schedule>>>>,
}

impl CancelToken {
    /// A token that isn't cancelled.
    pub fn new() -> CancelToken {
        CancelToken::default()
    }

    /// Cancels the checks this token was given to, for good. Their solver
    /// processes that are answering a query are killed and reaped when this
    /// returns; the checks themselves end soon after.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let running: Vec<_> = self
                .running
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter_map(Weak::upgrade)
                .collect();
            for schedule in running {
                schedule.cancel_active();
            }
        }
    }

    /// Whether it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Unwinds a cancelled check to [`cancellable`], which alone catches it.
    /// Nothing between them can take a query cut short for an answer.
    pub(crate) fn checkpoint(&self) {
        if self.is_cancelled() {
            std::panic::resume_unwind(Box::new(Unwinding));
        }
    }

    /// Has `cancel` kill the token's queries that `schedule` runs.
    #[cfg(not(target_arch = "wasm32"))]
    fn watch(&self, schedule: &Arc<pool::Schedule>) {
        let schedule = Arc::downgrade(schedule);
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if !running.iter().any(|known| known.ptr_eq(&schedule)) {
            running.push(schedule);
        }
    }
}

/// A check ended because its [`CancelToken`] was cancelled. It established
/// nothing, and stored nothing it hadn't settled before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the check was cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// What a cancelled check unwinds with.
struct Unwinding;

thread_local! {
    /// The token of the check this thread runs, for work that isn't given
    /// the solvers.
    static CURRENT: std::cell::RefCell<Option<CancelToken>> =
        const { std::cell::RefCell::new(None) };
}

/// Unwinds if the check this thread runs is cancelled. Only the thread that
/// called [`cancellable`] knows its check, not those it starts.
pub(crate) fn checkpoint() {
    let token = CURRENT.with_borrow(Clone::clone);
    if let Some(token) = token {
        token.checkpoint();
    }
}

/// `check` with solvers that `cancel` cancels, or that it was cancelled.
pub(crate) fn cancellable<T>(
    solvers: &Solvers,
    cancel: &CancelToken,
    check: impl FnOnce(&Solvers) -> T,
) -> Result<T, Cancelled> {
    /// Puts back the token of the check around this one, however this ends.
    struct Restore(Option<CancelToken>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0.take());
        }
    }
    let _restore = Restore(CURRENT.replace(Some(cancel.clone())));
    let mut solvers = solvers.clone();
    solvers.cancel = Some(cancel.clone());
    // Every lock the unwinding passes is either released first or read
    // through its poison, so the solvers' shared state stays sound.
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cancel.checkpoint();
        let done = check(&solvers);
        cancel.checkpoint();
        done
    }));
    ended.map_err(|panic| {
        if !panic.is::<Unwinding>() {
            std::panic::resume_unwind(panic);
        }
        Cancelled
    })
}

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
/// Each solver's resource limit for a question whose answer only advises,
/// a fiftieth of the usual one, since such an answer is worth no long wait.
/// The contracts tried in `docs/design/measurements/2026-12-25-contract-traps`
/// keep their warnings at a tenth of it.
const ADVICE_Z3_UNITS: u64 = 300_000;
const ADVICE_CVC5_UNITS: u64 = 20_000;
/// The time limit per query, after which the watchdog kills a solver that
/// hangs. The solvers aren't told of it. It must outlast every proof on a
/// busy machine: with every processor taken, the slowest in the conformance
/// suite took 58 s. A longer limit only prolongs the few queries that never
/// settle and spend their units too slowly to reach the resource limit.
#[cfg(not(target_arch = "wasm32"))]
const TIME_LIMIT: Duration = Duration::from_secs(120);
/// The time limit per query, which the browser's solvers keep themselves.
#[cfg(target_arch = "wasm32")]
const TIME_LIMIT: Duration = Duration::from_secs(30);

#[cfg(not(target_arch = "wasm32"))]
type Answers = (Answer, Answer, bool);
#[cfg(target_arch = "wasm32")]
type Answers = (Answer, Answer);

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

#[derive(Debug)]
struct QueryCache {
    limit: usize,
    max_bytes: usize,
    state: Mutex<CacheState>,
}

#[derive(Debug, Default)]
struct CacheState {
    queries: HashMap<Arc<QueryKey>, Arc<Flight>>,
    completed: VecDeque<(Arc<QueryKey>, usize)>,
    completed_bytes: usize,
}

impl Default for QueryCache {
    fn default() -> Self {
        Self::with_limits(Self::LIMIT, Self::MAX_BYTES)
    }
}

#[derive(Debug, Default)]
struct Flight {
    ready: Condvar,
    answers: OnceLock<Option<Answers>>,
}

fn answer_bytes(answer: &Answer) -> usize {
    match answer {
        Answer::Unsat => 0,
        Answer::Unknown(reason) => reason.len(),
        Answer::Sat(values) => values.iter().map(|(k, v)| k.len() + v.len()).sum(),
        Answer::Guess(reason, values) => {
            reason.len() + values.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>()
        }
    }
}

fn entry_bytes(key: &QueryKey, answers: &Answers) -> usize {
    key.script.len()
        + key.params.iter().map(String::len).sum::<usize>()
        + answer_bytes(&answers.0)
        + answer_bytes(&answers.1)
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
        let mut state = self.cache.state.lock().unwrap_or_else(|e| e.into_inner());
        let definitive = self.answers.as_ref().filter(|answers| {
            matches!(
                answers,
                (
                    Answer::Unsat | Answer::Sat(_),
                    Answer::Unsat | Answer::Sat(_),
                    ..
                )
            )
        });
        // Evict only the oldest completed entries so active in-flight queries
        // remain visible to concurrent callers.
        if let Some(answers) = definitive {
            let size = entry_bytes(&self.key, answers);
            if self.cache.limit == 0 || size > self.cache.max_bytes {
                state.queries.remove(&self.key);
            } else {
                state.completed.push_back((self.key.clone(), size));
                state.completed_bytes += size;
                while state.completed.len() > self.cache.limit
                    || state.completed_bytes > self.cache.max_bytes
                {
                    let Some((oldest, oldest_bytes)) = state.completed.pop_front() else {
                        break;
                    };
                    state.completed_bytes -= oldest_bytes;
                    state.queries.remove(&oldest);
                }
            }
        } else {
            state.queries.remove(&self.key);
        }
        let _ = self.flight.answers.set(self.answers.take());
        self.flight.ready.notify_all();
    }
}

impl QueryCache {
    const LIMIT: usize = 16_384;
    const MAX_BYTES: usize = 64 * 1024 * 1024;

    fn with_limits(limit: usize, max_bytes: usize) -> Self {
        Self {
            limit,
            max_bytes,
            state: Mutex::default(),
        }
    }

    fn answers(
        &self,
        key: QueryKey,
        cancel: Option<&CancelToken>,
        solve: impl FnOnce() -> Answers,
    ) -> Answers {
        // How often a waiter looks whether its own check was cancelled: the
        // query it waits for can be another check's, which goes on.
        const LOOK: Duration = Duration::from_millis(20);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(flight) = state.queries.get(&key).cloned() {
            let unanswered = |_: &mut CacheState| flight.answers.get().is_none();
            state = match cancel {
                None => flight
                    .ready
                    .wait_while(state, unanswered)
                    .unwrap_or_else(|e| e.into_inner()),
                Some(cancel) => {
                    // Unwinding with the lock would poison it.
                    drop(state);
                    cancel.checkpoint();
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    flight
                        .ready
                        .wait_timeout_while(state, LOOK, unanswered)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
            if let Some(Some(answers)) = flight.answers.get() {
                drop(state);
                return answers.clone();
            }
        }
        let key = Arc::new(key);
        let flight = Arc::new(Flight::default());
        state.queries.insert(key.clone(), flight.clone());
        drop(state);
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
    // All clones sharing a pool and query cache share the identity at
    // first use. A subsequent check compares the actual files anew.
    binaries: Arc<OnceLock<Option<Binaries>>>,
    cache: Arc<QueryCache>,
    rewrites: Arc<Mutex<Rewrites>>,
    #[cfg(not(target_arch = "wasm32"))]
    pool: Arc<pool::Pool>,
    #[cfg(not(target_arch = "wasm32"))]
    pressure: Arc<slots::Pressure>,
    #[cfg(not(target_arch = "wasm32"))]
    jobs: usize,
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
    /// Cancels the check these solvers are for.
    cancel: Option<CancelToken>,
}

impl Solvers {
    fn new(z3: PathBuf, cvc5: PathBuf) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            binaries: Arc::default(),
            #[cfg(test)]
            one_shot: false,
            cache: Arc::default(),
            rewrites: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            pool: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            pressure: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            jobs: parallel::threads(),
            z3,
            cvc5,
            timeout: TIME_LIMIT,
            z3_units: Z3_UNITS,
            cvc5_units: CVC5_UNITS,
            ledger: None,
            mutate: false,
            on_strength: None,
            cross_check: false,
            cancel: None,
        }
    }

    /// Finds Z3 and cvc5 from `ACCORD_Z3` and `ACCORD_CVC5`, or as `z3` and
    /// `cvc5` on the `PATH`.
    pub fn from_env() -> Result<Solvers, String> {
        #[cfg(not(target_arch = "wasm32"))]
        return Self::from_env_with_jobs(None);
        #[cfg(target_arch = "wasm32")]
        Ok(Self::new(
            locate("ACCORD_Z3", "z3")?,
            locate("ACCORD_CVC5", "cvc5")?,
        ))
    }

    /// Limit active queries in this pool. An explicit limit takes precedence
    /// over ACCORD_JOBS. Neither can raise the user's shared ceiling.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_env_with_jobs(jobs: Option<std::num::NonZeroUsize>) -> Result<Self, String> {
        let limit = parallel::threads();
        let jobs = match (jobs, std::env::var_os("ACCORD_JOBS")) {
            (Some(n), _) => n.get(),
            (None, None) => limit,
            (None, Some(raw)) => raw
                .to_str()
                .and_then(|s| s.parse::<std::num::NonZeroUsize>().ok())
                .ok_or("ACCORD_JOBS must be a positive integer")?
                .get(),
        };
        let mut solvers = Self::new(locate("ACCORD_Z3", "z3")?, locate("ACCORD_CVC5", "cvc5")?);
        slots::initialize()?;
        solvers.jobs = jobs.min(limit);
        solvers.pool.set_slots(solvers.jobs);
        Ok(solvers)
    }

    /// Unwinds if the check these solvers are for is cancelled.
    fn checkpoint(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.checkpoint();
        }
    }

    /// The same solvers with a different time limit per query, after which
    /// its process is killed and the obligation is undecided.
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

    /// Reuse authenticated evidence across native invocations by this user.
    /// If the local cache is unavailable, check without disk reuse.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_shared_ledger(mut self) -> Self {
        self.ledger = crate::profile::timed("ledger_open", || Ledger::shared(&self.z3, &self.cvc5));
        self
    }

    /// Ends the solver processes that wait for a query, before a program runs
    /// for as long as it likes and would otherwise hold them and their
    /// handles.
    pub(crate) fn end_idle(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.pool.end_idle();
    }

    /// A new check must see evidence edited or removed since the last one.
    pub(crate) fn for_check(&self) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let binaries = Binaries::read(&self.z3, &self.cvc5);
            let original = *self.binaries.get_or_init(|| binaries);
            if binaries.is_none()
                || binaries != original
                || self
                    .ledger
                    .as_ref()
                    .is_some_and(|ledger| Some(ledger.binaries) != binaries)
            {
                // Neither an idle process nor the ledger's version keys
                // can be trusted after a replacement.
                let pool = Arc::new(pool::Pool::default());
                pool.set_slots(self.jobs);
                return Self {
                    binaries: Arc::new(OnceLock::from(binaries)),
                    pool,
                    pressure: Arc::default(),
                    cache: Arc::default(),
                    rewrites: Arc::default(),
                    ledger: None,
                    ..self.clone()
                };
            }
        }
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            pressure: Arc::default(),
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

    pub(crate) fn manifest_ledger(&self) -> Option<&Ledger> {
        if self.cross_check || std::env::var_os("ACCORD_MANIFEST").is_some_and(|v| v == "0") {
            return None;
        }
        self.ledger.as_ref()
    }

    pub(crate) fn example_ledger(&self) -> Option<&Ledger> {
        if self.cross_check || std::env::var_os("ACCORD_EXAMPLE_CACHE").is_some_and(|v| v == "0") {
            return None;
        }
        self.ledger.as_ref()
    }

    /// Sample once per outer batch. Never preempt a running solver.
    pub(crate) fn batch_workers(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        return self.pressure.workers(parallel::threads());
        #[cfg(target_arch = "wasm32")]
        return 1;
    }

    /// After a concurrent publication, other checks may be starting the
    /// same mutants. Limit the race to launch new solver processes.
    pub(crate) fn mutation_workers(&self) -> usize {
        if self.ledger.as_ref().is_some_and(Ledger::saw_concurrent_hit) {
            // Keep two lookups moving when another check is publishing.
            parallel::threads().min(2)
        } else {
            self.batch_workers()
        }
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
            return parallel::in_parallel(items, self.batch_workers(), |item| {
                decide(item, &self.script(query(item).1))
            });
        }
        let mut groups = std::collections::HashMap::new();
        let queries: Vec<_> = items.iter().map(query).collect();
        let scripts = parallel::in_parallel(&queries, self.batch_workers(), |&(polarity, raw)| {
            (polarity, self.script(raw))
        });
        for (index, key) in scripts.into_iter().enumerate() {
            groups.entry(key).or_insert_with(Vec::new).push(index);
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable_by_key(|(_, indices)| indices[0]);
        let results =
            parallel::in_parallel(&groups, self.batch_workers(), |((_, script), indices)| {
                indices
                    .iter()
                    .map(|&i| (i, decide(&items[i], script)))
                    .collect::<Vec<_>>()
            });
        let mut ordered: Vec<_> = results.into_iter().flatten().collect();
        ordered.sort_unstable_by_key(|(i, _)| *i);
        ordered.into_iter().map(|(_, result)| result).collect()
    }

    /// As [`Solvers::decide_calls`], for a mutant query. Model-dependent
    /// outcomes (`Refuted` with counterexample, `WeakCallee`, `Proved` with
    /// witness) are stored under a separate mutation ledger key so mutant
    /// replay rules cannot supply an ordinary receipt, while `unsat` proofs
    /// remain shared under the script alone.
    pub(crate) fn decide_mutant(
        &self,
        script: &str,
        callees: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<Replay, String>,
    ) -> (Outcome, bool) {
        let (outcome, reused, _) = self.decide_with_scope(
            &self.script(script),
            callees,
            params,
            polarity,
            replay,
            None,
            true,
        );
        (outcome, reused)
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
        let (outcome, reused, _) =
            self.decide_with_scope(script, callees, params, polarity, replay, enumerate, false);
        (outcome, reused)
    }

    /// An abstract model is never an executable input. Permit a separate
    /// concrete search only when neither solver returned unsat.
    pub(crate) fn parametric(
        &self,
        script: &Script,
        params: &[String],
        polarity: Polarity,
    ) -> (Outcome, bool, bool) {
        self.decide_with_scope(
            script,
            "",
            params,
            polarity,
            |_| Err("an abstract model is not a concrete witness".into()),
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn decide_with_scope(
        &self,
        script: &Script,
        callees: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<Replay, String>,
        enumerate: Option<&dyn Fn() -> Enumeration>,
        mutant: bool,
    ) -> (Outcome, bool, bool) {
        self.checkpoint();
        // Every script states the axioms of the spec functions it calls and
        // the trusted limit on the texts it measures, whichever part of the
        // compiler wrote it.
        let script = &script.0;
        let with_bodies = if mutant {
            format!("{script}; callees {callees}; mutation\n")
        } else {
            format!("{script}; callees {callees}\n")
        };
        let keys: Vec<&str> = if mutant || !callees.is_empty() {
            vec![script, &with_bodies]
        } else {
            vec![script]
        };
        let rests_on_model = |outcome: &Outcome| {
            matches!(
                outcome,
                Outcome::Proved { witness: Some(_) }
                    | Outcome::Refuted {
                        evidence: Refutation::Counterexample(_)
                    }
                    | Outcome::WeakCallee { .. }
            )
        };
        let lookup = || {
            let ledger = self.ledger.as_ref()?;
            keys.iter().enumerate().find_map(|(index, key)| {
                let outcome = ledger.get(polarity, key)?;
                // Mutant queries only share model-free `unsat` outcomes from
                // the ordinary script key, never model-dependent outcomes.
                (!(mutant && index == 0 && rests_on_model(&outcome))).then_some(outcome)
            })
        };
        #[cfg(not(target_arch = "wasm32"))]
        let (cached, _claim) = self.ledger.as_ref().map_or((None, None), |ledger| {
            ledger.lookup_or_claim(polarity, script, lookup, || self.checkpoint())
        });
        #[cfg(target_arch = "wasm32")]
        let cached = lookup();
        if let Some(outcome) = cached {
            return (outcome, true, false);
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
            self.checkpoint();
            outcome = enumerate().outcome(reason, polarity);
        }
        // Whatever was cut short is never stored.
        self.checkpoint();
        if let Some(ledger) = &self.ledger {
            let key = if enumerated || rests_on_model(&outcome) {
                keys[keys.len() - 1]
            } else {
                script
            };
            ledger.put(polarity, key, &outcome);
        }
        (outcome, false, !unsat)
    }

    /// Whether both solvers find, within the limits for advice, that no input
    /// meets the existential `script`. Z3 is asked first and alone, as most
    /// such questions have an input or stay undecided, and cvc5's answer then
    /// changes nothing.
    pub(crate) fn find_no_input(&self, script: &str) -> bool {
        let script = self.script(script);
        let none = |outcome: &Outcome| {
            matches!(
                outcome,
                Outcome::Refuted {
                    evidence: Refutation::NoSuchInput
                }
            )
        };
        let known = self.ledger.as_ref();
        if let Some(outcome) = known.and_then(|l| l.get(Polarity::Existential, &script.0)) {
            return none(&outcome);
        }
        let brief = self
            .clone()
            .with_resource_limits(ADVICE_Z3_UNITS, ADVICE_CVC5_UNITS);
        #[cfg(not(target_arch = "wasm32"))]
        if !matches!(brief.pool.z3(&brief, &script.0), Answer::Unsat) {
            return false;
        }
        let unread = |_: &Inputs| Err("a model doesn't bear on this question".into());
        let (outcome, _) =
            brief.decide_enumerating(&script, "", &[], Polarity::Existential, unread, None);
        none(&outcome)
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

    /// Translation validation accepts only two definitive answers to this
    /// exact query. No replay, retry or inference from a partial answer.
    pub(crate) fn validates_translation(&self, script: &str) -> Result<bool, String> {
        let (z3, cvc5, ..) = self.cached_answers(script, &[]);
        Self::translation_agreement(&z3, &cvc5)
    }

    fn translation_agreement(z3: &Answer, cvc5: &Answer) -> Result<bool, String> {
        fn status(answer: &Answer) -> &str {
            match answer {
                Answer::Sat(_) => "sat",
                Answer::Unsat => "unsat",
                Answer::Unknown(reason) | Answer::Guess(reason, _) => reason,
            }
        }
        match (z3, cvc5) {
            (Answer::Unsat, Answer::Unsat) => Ok(true),
            (Answer::Sat(_), Answer::Sat(_)) => Ok(false),
            _ => Err(format!("Z3 {}, cvc5 {}", status(z3), status(cvc5))),
        }
    }

    fn query_key(&self, script: &str, params: &[String]) -> QueryKey {
        QueryKey {
            #[cfg(not(target_arch = "wasm32"))]
            binaries: *self
                .binaries
                .get_or_init(|| Binaries::read(&self.z3, &self.cvc5)),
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
        self.checkpoint();
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if self.one_shot {
            return self.pool.answers(self, script, params);
        }
        let key = self.query_key(script, params);
        self.cache.answers(key, self.cancel.as_ref(), || {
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
        // A process that ran out of time already took all that a query may.
        Answer::Unknown(reason) => ![reply::NO_ANSWER, reply::TIMEOUT].contains(&reason.as_str()),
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
/// `/bin/sh`, which enters the solver's cgroup if it has one, lowers its
/// stack limit to the cap and then becomes it, so the solver keeps its
/// process and its arguments are passed as they are. A hard limit already below the cap, as macOS's is, stays: raising
/// it would fail, and the solver runs either way.
#[cfg(not(target_arch = "wasm32"))]
fn command(program: &PathBuf, args: &[&str]) -> Command {
    #[cfg(unix)]
    {
        use contain::CGROUP;
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                "if [ -n \"${CGROUP}\" ]; then {{ echo $$ > \"${CGROUP}/cgroup.procs\"; }} 2>/dev/null; fi; h=$(ulimit -Hs); if [ \"$h\" = unlimited ] || [ \"$h\" -gt {STACK_KIB} ]; then ulimit -s {STACK_KIB}; fi; exec \"$0\" \"$@\""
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
    use super::contain::MEMORY;
    use super::pool::Kind::{Cvc5, Z3};
    use super::{Answer, Replay, Solvers, settle_reused};
    use crate::Outcome;
    use crate::obligation::Polarity::{Existential, Universal};
    #[cfg(unix)]
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn validate_translation_needs_two_proofs() {
        let answers = [
            Answer::Unsat,
            Answer::Sat(vec![]),
            Answer::Unknown(super::reply::TIMEOUT.into()),
            Answer::Unknown("incomplete".into()),
            Answer::Guess("resource limit".into(), vec![]),
        ];
        for (i, z3) in answers.iter().enumerate() {
            for (j, cvc5) in answers.iter().enumerate() {
                let expected = match (i, j) {
                    (0, 0) => Some(true),
                    (1, 1) => Some(false),
                    _ => None,
                };
                assert_eq!(Solvers::translation_agreement(z3, cvc5).ok(), expected);
            }
        }
    }

    #[test]
    fn scheduling_state_follows_the_check_not_the_pool() {
        use std::sync::Arc;
        let solvers = Solvers::from_env().unwrap();
        let a = solvers.for_check();
        let b = solvers.for_check();
        assert!(Arc::ptr_eq(&a.pool, &b.pool));
        assert!(Arc::ptr_eq(&a.pressure, &a.clone().pressure));
        assert!(!Arc::ptr_eq(&a.pressure, &b.pressure));
        let mut changed = a.clone();
        changed.binaries = Arc::new(std::sync::OnceLock::from(None));
        assert!(!Arc::ptr_eq(
            &changed.pressure,
            &changed.for_check().pressure
        ));
    }

    /// Exercise the actual generated comparisons. A two-field product is
    /// the induction step for lexicographic order. The sum also tests the
    /// variant tag and ordering within one tag.
    #[test]
    fn primitive_and_structural_order_laws() {
        let solvers = Solvers::from_env().unwrap();
        for (decl, binders, ty) in [
            ("", "", "Bool"),
            ("", "", "u8"),
            ("", "", "i32"),
            ("", "", "i64"),
            ("", "", "Text"),
            (
                "record Pair<A, B> { first: A, second: B }",
                "<A: Ord, B: Ord>",
                "Pair<A, B>",
            ),
            (
                "enum Sum<A, B> { Zero, One(a: A), Two(a: A, b: B) }",
                "<A: Ord, B: Ord>",
                "Sum<A, B>",
            ),
        ] {
            let clauses: String = crate::obligation::ORDER_LAWS
                .iter()
                .map(|(_, statement)| format!("ensures {statement}\n"))
                .collect();
            let source = format!(
                "{decl}\nfn law{binders}(x: {ty}, y: {ty}, z: {ty}) -> Bool
                {clauses}{{ true }}"
            );
            let mut p = crate::syntax::parse(&source).unwrap();
            crate::check::check(&mut p, &[]).unwrap();
            let units = crate::identity::units(&p);
            let laws = crate::obligation::unit_obligations(&units[0].program);
            assert_eq!(laws.len(), 3);
            for ((name, _), law) in crate::obligation::ORDER_LAWS.iter().zip(&laws) {
                // The receipt lists these as trusted for an `Ord` parameter.
                let z3_only = crate::obligation::Z3_ONLY_ORDER_LAWS
                    .iter()
                    .any(|(t, n)| t.name() == ty && n == name);
                let (z3, cvc5) = solvers.answers(&law.script, &law.params);
                assert_eq!(z3, Answer::Unsat, "{ty}: {}", law.clause);
                match cvc5 {
                    Answer::Unsat => {}
                    Answer::Unknown(ref reason) | Answer::Guess(ref reason, _)
                        if z3_only
                            && (reason.contains("unknown")
                                || reason == super::reply::RESOURCE_LIMIT
                                || reason == super::reply::TIMEOUT) =>
                    {
                        eprintln!("Z3 alone proved {ty} {}. cvc5: {reason}", law.clause);
                    }
                    other => panic!("{ty}: {}: cvc5 {other:?}", law.clause),
                }
            }
        }
    }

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
                    cache.answers(key(), None, || {
                        started.send(()).unwrap();
                        let start = Instant::now();
                        // Map, leader, and one waiter, which has released the mutex.
                        while Arc::strong_count(&cache.state.lock().unwrap().queries[&key()]) < 3 {
                            assert!(start.elapsed() < Duration::from_secs(5));
                            std::thread::yield_now();
                        }
                        assert!(!panic, "simulated solver panic");
                        failure.clone()
                    })
                });
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let reply = cache.answers(key(), None, || {
                    assert!(panic, "duplicate solver invocation");
                    (Answer::Unsat, Answer::Unsat, false)
                });
                if panic {
                    assert!(leader.join().is_err());
                    assert_eq!(reply, (Answer::Unsat, Answer::Unsat, false));
                } else {
                    assert_eq!(leader.join().unwrap(), failure);
                    assert_eq!(reply, failure);
                    assert!(cache.state.lock().unwrap().queries.is_empty());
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
                .answers(solvers.query_key(UNSAT, &[]), None, || answer)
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
            assert_eq!(solvers.cache.answers(key, None, || answer.clone()), answer);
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
    fn workers_retire_after_a_bounded_number_of_queries() {
        let solvers = Solvers::from_env().unwrap();
        for i in 0..=super::pool::QUERIES {
            let (z3, cvc5, reused) = solvers.pool.answers(&solvers, UNSAT, &[]);
            assert_eq!((z3, cvc5), (Answer::Unsat, Answer::Unsat));
            assert_eq!(reused, i != 0 && i != super::pool::QUERIES);
            // The last query a process may take leaves none idle.
            let idle = usize::from(i + 1 != super::pool::QUERIES);
            assert_eq!(solvers.pool.workers(Z3).len(), idle, "{i}");
            assert_eq!(solvers.pool.workers(Cvc5).len(), idle, "{i}");
        }
    }

    /// Both solvers' idle workers after `UNSAT`, which each must have reused
    /// if it had one.
    fn settled_workers(solvers: &Solvers) -> [Vec<std::thread::ThreadId>; 2] {
        let workers = || [solvers.pool.workers(Z3), solvers.pool.workers(Cvc5)];
        let before = workers();
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let after = workers();
        assert!(after.iter().all(|ids| ids.len() == 1), "{after:?}");
        for (before, after) in before.iter().zip(&after) {
            assert!(before.is_empty() || before == after);
        }
        after
    }

    /// Asserts that neither worker of `before` was used again: both are gone
    /// once their query is answered, and the next query gets new ones.
    fn assert_retired(solvers: &Solvers, before: &[Vec<std::thread::ThreadId>; 2]) {
        assert!(solvers.pool.workers(Z3).is_empty());
        assert!(solvers.pool.workers(Cvc5).is_empty());
        for (before, after) in before.iter().zip(&settled_workers(solvers)) {
            assert_ne!(before, after);
        }
    }

    #[test]
    fn a_reached_resource_limit_retires_both_workers() {
        let solvers = Solvers::from_env().unwrap().with_resource_limits(50, 50);
        // Z3 gives the reason `canceled`, cvc5 `resourceout`.
        let hard = "(set-logic ALL)\n(declare-const x Int)\n(assert (= (* x x) 1234567890))\n(check-sat)\n(get-info :reason-unknown)\n";
        let limit = Answer::Unknown(super::reply::RESOURCE_LIMIT.into());
        let before = settled_workers(&solvers);
        assert_eq!(solvers.answers(hard, &[]), (limit.clone(), limit));
        assert_retired(&solvers, &before);
    }

    #[test]
    fn an_error_retires_the_worker_even_after_a_proof() {
        let solvers = Solvers::from_env().unwrap();
        for script in [
            format!("{UNSAT}(assert undeclared)\n"),
            format!("(set-logic ALL)\n(assert undeclared)\n{UNSAT}"),
        ] {
            let before = settled_workers(&solvers);
            solvers.answers(&script, &[]);
            assert_retired(&solvers, &before);
        }
    }

    /// Every obligation asks for values and for why the answer is unknown,
    /// which a proof answers with errors. Were those to retire the worker, no
    /// proof would ever reuse one.
    #[test]
    fn asking_a_proof_for_its_model_keeps_both_workers() {
        let solvers = Solvers::from_env().unwrap();
        let before = settled_workers(&solvers);
        for assertion in ["false", "(= x 7)"] {
            let script = format!(
                "(set-option :produce-models true)\n(set-logic ALL)\n(declare-const x Int)\n(assert {assertion})\n(check-sat)\n(get-value (x))\n(get-info :reason-unknown)\n"
            );
            let answer = match assertion {
                "false" => Answer::Unsat,
                _ => Answer::Sat(vec![("x".into(), "7".into())]),
            };
            let expected = (answer.clone(), answer);
            assert_eq!(solvers.answers(&script, &["x".into()]), expected);
            assert_eq!(settled_workers(&solvers), before);
        }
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
            .with_timeout(Duration::from_secs(5));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let before = solvers.pool.workers(Z3);
        // The open string swallows the framing echo. Z3 waits for more
        // input even though it has already printed an apparent proof.
        let (z3, _) = solvers.answers(&format!("{UNSAT}(echo \"unfinished"), &[]);
        assert_eq!(z3, Answer::Unknown(super::reply::TIMEOUT.into()));
        assert!(solvers.pool.workers(Z3).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_ne!(solvers.pool.workers(Z3), before);
    }

    #[test]
    fn only_the_same_program_and_resource_limit_share_a_worker() {
        let solvers = Solvers::from_env().unwrap();
        let check = |s: &Solvers| assert_eq!(s.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        check(&solvers);
        // The watchdog keeps the time, so a process serves any time limit.
        check(&solvers.clone().with_timeout(Duration::from_secs(10)));
        for kind in [Z3, Cvc5] {
            assert_eq!(solvers.pool.workers(kind).len(), 1);
        }
        check(&solvers.clone().with_resource_limits(5000, 5000));
        for kind in [Z3, Cvc5] {
            assert_eq!(solvers.pool.workers(kind).len(), 2);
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
        assert_eq!(solvers.pool.workers(Z3).len(), 2);
        assert_eq!(solvers.pool.workers(Cvc5).len(), 2);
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
        let cache = super::QueryCache::with_limits(4, super::QueryCache::MAX_BYTES);
        let active = || solvers.query_key(UNSAT, &[]);
        let definitive = || (Answer::Unsat, Answer::Unsat, false);
        cache.answers(active(), None, || {
            for i in 0..8 {
                cache.answers(solvers.query_key(&i.to_string(), &[]), None, definitive);
            }
            let state = cache.state.lock().unwrap();
            assert!(state.queries.contains_key(&active()));
            assert_eq!(state.completed.len(), 4);
            // Active + 4 most recent completed entries.
            assert_eq!(state.queries.len(), 5);
            assert!(!state.queries.contains_key(&solvers.query_key("0", &[])));
            assert!(state.queries.contains_key(&solvers.query_key("7", &[])));
            drop(state);
            definitive()
        });
        let state = cache.state.lock().unwrap();
        assert_eq!(state.completed.len(), 4);
        assert_eq!(state.queries.len(), 4);
        assert!(state.queries.contains_key(&active()));
        assert!(!state.queries.contains_key(&solvers.query_key("4", &[])));
        assert!(state.queries.contains_key(&solvers.query_key("7", &[])));
    }

    #[test]
    fn query_cache_evicts_oldest_entries_by_count_and_bytes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let solvers = Solvers::from_env().unwrap();
        let key_a = || solvers.query_key(&"a".repeat(40), &[]);
        let key_b = || solvers.query_key(&"b".repeat(40), &[]);
        let key_c = || solvers.query_key(&"c".repeat(40), &[]);
        // Room for two 40-byte entries, not three.
        let cache = super::QueryCache::with_limits(10, 90);
        let calls = AtomicUsize::new(0);
        let solve = || {
            calls.fetch_add(1, Ordering::Relaxed);
            (Answer::Unsat, Answer::Unsat, false)
        };
        cache.answers(key_a(), None, solve);
        cache.answers(key_b(), None, solve);
        cache.answers(key_c(), None, solve);
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        // `b` and `c` stay cached; oldest `a` was evicted by the byte limit.
        cache.answers(key_b(), None, solve);
        cache.answers(key_c(), None, solve);
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        cache.answers(key_a(), None, solve);
        assert_eq!(calls.load(Ordering::Relaxed), 4);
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
            .with_timeout(Duration::from_secs(5));
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let before = solvers.pool.workers(Cvc5);
        // An unterminated quoted symbol consumes the closing echo.
        let (_, reply) = solvers.answers(&format!("{UNSAT}(echo |"), &[]);
        assert_eq!(reply, Answer::Unknown(super::reply::TIMEOUT.into()));
        assert!(solvers.pool.workers(Cvc5).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_ne!(solvers.pool.workers(Cvc5), before);
    }

    #[test]
    fn a_time_limit_that_ends_a_search_retires_both_workers() {
        use std::fmt::Write;
        let solvers = Solvers::from_env()
            .unwrap()
            .with_resource_limits(u64::from(u32::MAX), u64::from(u32::MAX));
        let before = settled_workers(&solvers);
        let hurried = solvers.clone().with_timeout(Duration::from_millis(200));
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
        assert_eq!(hurried.answers(&script, &[]), (timeout.clone(), timeout));
        assert_retired(&solvers, &before);
    }

    #[test]
    fn equal_metadata_cannot_keep_solver_replies_or_workers_alive() {
        use std::{fs, sync::Arc};

        let path = std::env::temp_dir().join(format!("accord-replaced-{}", std::process::id()));
        fs::write(&path, b"first").unwrap();
        let stamp = path.metadata().unwrap().modified().unwrap();
        let original = Solvers::new(path.clone(), path.clone());
        let key = original.query_key(UNSAT, &[]);
        fs::write(&path, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(path.metadata().unwrap().modified().unwrap(), stamp);

        let next = original.for_check();
        fs::remove_file(&path).unwrap();
        assert_ne!(key, next.query_key(UNSAT, &[]));
        assert!(!Arc::ptr_eq(&original.pool, &next.pool));
        assert!(!Arc::ptr_eq(&original.cache, &next.cache));
    }

    #[test]
    fn z3_reset_reproduces_fresh_models_and_resource_counts() {
        use std::io::Write;
        use std::process::Stdio;
        let solvers = Solvers::from_env().unwrap();
        // Distinct intervening query `B` mixing datatypes, strings, sequences,
        // an uninterpreted function and a quantifier.
        let other = "(set-option :produce-models true)\n(set-logic ALL)\n\
            (declare-datatype Tag ((T0) (T1)))\n\
            (declare-fun g (String) Int)\n\
            (declare-const u String)\n\
            (declare-const s (Seq Tag))\n\
            (assert (= (str.len u) 5))\n\
            (assert (> (g u) 10))\n\
            (assert (= (seq.len s) 2))\n\
            (assert (forall ((i Int)) (=> (and (<= 0 i) (< i (seq.len s))) (= (seq.nth s i) T1))))\n\
            (check-sat)\n(get-value (u s))\n";
        let run_session = |input: &str, units: u64| {
            let limit = format!("rlimit={units}");
            let mut args = super::pool::Z3_OPTIONS.to_vec();
            args.push(&limit);
            let mut child = super::command(&solvers.z3, &args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
            let output = child.wait_with_output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(output.status.success(), "{text}");
            text
        };
        let parse_reply = |reply: &str, kind: &str| {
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
            let parsed = super::parse_answer(answer, &["x".into()]);
            match kind {
                "sat" => assert!(matches!(parsed, Answer::Sat(_)), "{answer}"),
                "rlimit" => assert_eq!(
                    super::parse_answer(answer, &[]),
                    Answer::Unknown(super::reply::RESOURCE_LIMIT.into()),
                    "{answer}"
                ),
                "guess" => assert!(matches!(parsed, Answer::Guess(_, _)), "{answer}"),
                _ => unreachable!(),
            }
            (answer.to_owned(), count)
        };
        for (preamble, declarations, kind, units) in [
            (
                "",
                "(declare-const x Int) (assert (> x 7))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-const x String) (assert (= (str.len x) 3))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-const x (Seq Int)) (assert (seq.contains x (seq.unit 7)))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-datatype E ((a) (b))) (declare-datatype R ((mk (tag E) (n Int)))) (declare-const x R) (assert (> (n x) 0))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-const x (Seq Int)) (assert (> (seq.len x) 0)) (assert (forall ((i Int)) (=> (and (<= 0 i) (< i (seq.len x))) (= (seq.nth x i) 7))))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-fun f (Int) Int) (declare-const x Int) (assert (= (f x) (+ x 1))) (assert (> x 0))",
                "sat",
                super::Z3_UNITS,
            ),
            (
                "(set-option :smt.mbqi.max_iterations 1)\n",
                "(push)\n(declare-fun f (Int) Int) (assert (forall ((i Int)) (= (f (+ i 1)) (+ (f i) 1)))) (declare-const x Int) (assert (> x 3))",
                "guess",
                super::Z3_UNITS,
            ),
            (
                "",
                "(declare-const x Int) (assert (= (* x x) 1234567890))",
                "rlimit",
                50,
            ),
        ] {
            let tail = match kind {
                "sat" => "(get-value (x))",
                "guess" => "(get-value (x))\n(get-info :reason-unknown)",
                _ => "(get-info :reason-unknown)",
            };
            let script = format!(
                "(set-option :produce-models true)\n{preamble}(set-logic ALL)\n{declarations}\n(check-sat)\n{tail}\n(echo \"stats\")\n(get-info :all-statistics)\n"
            );
            let reset_for_b = format!("(reset)\n(set-option :rlimit {})\n", super::Z3_UNITS);
            let reset_for_a = format!("(reset)\n(set-option :rlimit {units})\n");
            // Run fresh A in its own process, and A -> reset -> B -> reset -> A in one process.
            let fresh_text = run_session(&script, units);
            let sequence = format!(
                "{script}{reset_for_b}(echo \"after_a1\")\n{other}{reset_for_a}(echo \"after_b\")\n{script}"
            );
            let seq_text = run_session(&sequence, units);
            let (a1, rest) = seq_text.split_once("after_a1").unwrap();
            let (_, a2) = rest.split_once("after_b").unwrap();
            let expected = parse_reply(&fresh_text, kind);
            assert_eq!(parse_reply(a1, kind), expected, "A1: {declarations}");
            assert_eq!(parse_reply(a2, kind), expected, "A->B->A: {declarations}");
        }
    }

    #[test]
    fn z3_version_guard_disables_reuse_for_unverified_versions() {
        assert!(super::pool::is_verified_z3_version(
            "Z3 version 5.4.1 - 64 bit - build hashcode 145c0c51"
        ));
        assert!(super::pool::is_verified_z3_version("Z3 version 5.4.1"));
        assert!(!super::pool::is_verified_z3_version(
            "Z3 version 5.4.10 - 64 bit"
        ));
        assert!(!super::pool::is_verified_z3_version(
            "Z3 version 5.5.0 - 64 bit"
        ));
        assert!(!super::pool::is_verified_z3_version(""));

        let real = Solvers::from_env().unwrap();
        // The pinned 5.4.1 binary reuses its Z3 worker.
        assert_eq!(real.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        let pinned_workers = real.pool.workers(Z3);
        assert_eq!(pinned_workers.len(), 1);
        assert_eq!(real.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert_eq!(real.pool.workers(Z3), pinned_workers);

        // A wrapper reporting a different Z3 version still answers, but never
        // keeps or reuses a persistent Z3 worker.
        let dir = std::env::temp_dir().join(format!("accord-z3-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        #[cfg(windows)]
        let wrapper = {
            let path = dir.join("fake-z3.cmd");
            std::fs::write(
                &path,
                format!(
                    "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo Z3 version 5.5.0 - 64 bit\r\n  exit /b 0\r\n)\r\n\"{}\" %*\r\n",
                    real.z3.display()
                ),
            )
            .unwrap();
            path
        };
        #[cfg(not(windows))]
        let wrapper = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("fake-z3.sh");
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"Z3 version 5.5.0 - 64 bit\"\n  exit 0\nfi\nexec \"{}\" \"$@\"\n",
                    real.z3.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let guarded = Solvers::new(wrapper, real.cvc5);
        assert_eq!(guarded.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert!(guarded.pool.workers(Z3).is_empty());
        assert_eq!(guarded.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
        assert!(guarded.pool.workers(Z3).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mutant_counterexample_cannot_supply_an_ordinary_receipt() {
        let dir = std::env::temp_dir().join(format!("accord-mutant-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
        let sat = "(set-logic ALL)\n(check-sat)\n";
        let (mutant, reused) =
            solvers.decide_mutant(sat, "bodies", &[], Universal, |_| Ok(Replay::Assumed));
        assert!(!reused);
        assert!(matches!(mutant, Outcome::WeakCallee { .. }));
        let warm = solvers.for_check();
        assert_eq!(
            warm.decide_mutant(sat, "bodies", &[], Universal, |_| panic!("ledger miss")),
            (mutant, true)
        );
        assert!(matches!(
            warm.decide_calls(sat, "bodies", &[], Universal, |_| Ok(Replay::Runs)),
            (Outcome::Refuted { .. }, false)
        ));
        std::fs::remove_dir_all(dir).unwrap();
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
            Answer::Unknown(super::reply::MEMORY.into()),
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
    fn a_reused_process_that_ran_out_of_time_or_crashed_is_not_asked_again() {
        for reason in [super::reply::TIMEOUT, super::reply::NO_ANSWER] {
            let outcome = settle_reused(
                &Answer::Unsat,
                &mut Answer::Unknown(reason.into()),
                Universal,
                |_| panic!("no model"),
                || panic!("asked again after: {reason}"),
            );
            let reason = format!("cvc5: {reason}");
            assert_eq!(outcome, Outcome::Undecided { reason });
        }
    }

    #[test]
    fn ending_idle_workers_leaves_the_pool_usable() {
        let solvers = Solvers::from_env().unwrap();
        let before = settled_workers(&solvers);
        solvers.end_idle();
        assert_retired(&solvers, &before);
    }

    #[test]
    fn a_fresh_timeout_or_disagreement_stays_undecided() {
        for fresh in [
            Answer::Unknown("the solver ran out of time".into()),
            Answer::Sat(vec![]),
        ] {
            let mut answer = Answer::Guess(super::reply::RESOURCE_LIMIT.into(), vec![]);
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
        let limit = Duration::from_secs(10);
        let answer = super::run(&this, &args, "(check-sat)\n", limit, &[], MEMORY);
        assert_eq!(
            answer,
            Answer::Unknown("the solver gave no answer".to_string())
        );
    }

    /// Products of 64-bit numbers, which take a solver far more memory than
    /// the tests below allow.
    fn hungry() -> String {
        use std::fmt::Write;
        let mut script = String::from("(set-logic ALL)\n");
        for n in 0..2000 {
            writeln!(script, "(declare-const x{n} (_ BitVec 64))").unwrap();
        }
        for n in 0..1998 {
            let (next, sum, other) = (n + 1, n + 2, n * 7 % 2000);
            writeln!(
                script,
                "(assert (= (bvmul x{n} x{next}) (bvadd x{sum} x{other})))"
            )
            .unwrap();
        }
        script + "(check-sat)\n"
    }

    #[test]
    fn a_solver_that_ends_itself_out_of_memory_is_undecided() {
        let solvers = Solvers::from_env().unwrap();
        let args = ["-in", "-smt2", "memory_max_size=60"];
        let limit = Duration::from_secs(60);
        assert_eq!(
            super::run(&solvers.z3, &args, &hungry(), limit, &[], MEMORY),
            Answer::Unknown(super::reply::MEMORY.into())
        );
    }

    /// On Linux only where a cgroup is delegated to the tests.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_solver_that_takes_more_than_its_memory_is_undecided() {
        #[cfg(target_os = "linux")]
        if !super::contain::limits_memory() {
            eprintln!("skipped: no cgroup is delegated to this process");
            return;
        }
        let solvers = Solvers::from_env().unwrap();
        for (solver, args) in [
            (&solvers.z3, &["-in", "-smt2"][..]),
            (&solvers.cvc5, &["--lang", "smt2", "-"]),
        ] {
            let limit = Duration::from_secs(60);
            assert_eq!(
                super::run(solver, args, &hungry(), limit, &[], 100 << 20),
                Answer::Unknown(super::reply::MEMORY.into()),
                "{}",
                solver.display()
            );
        }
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

    /// Regression for cvc5/cvc5#13161: prior to cvc5 1.5.0, cvc5 with
    /// `--mbqi` recursed without bound on a quantifier over a sequence.
    /// cvc5 1.5.0 answers `unknown (incomplete)` cleanly without crashing;
    /// `the_solvers_stack_is_capped_and_never_raised` and
    /// `a_solver_that_crashes_is_undecided` cover the Unix `STACK_KIB` cap
    /// and crash paths directly.
    const SEQUENCE_QUANTIFIER: &str = "(set-logic ALL)
(declare-fun f ((Seq Int)) Int)
(assert (forall ((s (Seq Int))) (= (f s) (seq.len s))))
(declare-const a (Seq Int))
(assert (> (f a) 2))
(check-sat)
";

    #[test]
    fn a_sequence_quantifier_stays_undecided_and_retires_cvc5() {
        let limit = Duration::from_secs(30);
        let solvers = Solvers::from_env()
            .expect("Z3 and cvc5 are available (see conformance/README.md)")
            .with_timeout(limit);
        let start = std::time::Instant::now();
        let (outcome, _) = solvers.decide(SEQUENCE_QUANTIFIER, &[], Universal, |_| {
            Err("not replayed".to_string())
        });
        let elapsed = start.elapsed();
        assert!(matches!(outcome, Outcome::Undecided { .. }), "{outcome:?}");
        assert!(elapsed < limit / 2, "{elapsed:?}");
        // Any `unknown` retires it, even one no limit caused.
        assert!(solvers.pool.workers(Cvc5).is_empty());
        assert_eq!(solvers.answers(UNSAT, &[]), (Answer::Unsat, Answer::Unsat));
    }

    #[test]
    fn a_solver_that_never_answers_is_killed() {
        let this = std::env::current_exe().expect("the test binary's path");
        let args = ["--ignored", "--exact", "solver::tests::never_answers"];
        let timeout = Duration::from_millis(100);
        let start = std::time::Instant::now();
        // More than a pipeful, so writing also stalls until the child dies.
        let answer = super::run(&this, &args, &" ".repeat(1 << 20), timeout, &[], MEMORY);
        let elapsed = start.elapsed();
        assert_eq!(answer, Answer::Unknown(super::reply::TIMEOUT.into()));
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
                Duration::from_secs(10),
                &[],
                MEMORY,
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod cancellation {
    use super::{Answer, CancelToken, Cancelled, Solvers, cancellable};
    use crate::{Sources, explore, identity, obligation, syntax, verify_program_cancellable};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// How long anything here may take to end once it is cancelled. A solver
    /// left alone would hang until the watchdog's limit.
    const SOON: Duration = Duration::from_secs(5);

    /// A solver that gives its version and then never answers a query. It
    /// starts no process of its own, so killing it leaves none.
    fn hanging(dir: &Path) -> PathBuf {
        #[cfg(windows)]
        let (name, text) = (
            "hangs.cmd",
            "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo Z3 version 5.4.1\r\n  exit /b 0\r\n)\r\n:again\r\nset /p line=\r\ngoto again\r\n",
        );
        #[cfg(not(windows))]
        let (name, text) = (
            "hangs.sh",
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"Z3 version 5.4.1\"\n  exit 0\nfi\nwhile read -r line; do :; done\n",
        );
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    pub(super) fn runs(process: u32) -> bool {
        #[cfg(windows)]
        {
            let filter = format!("PID eq {process}");
            let listed = std::process::Command::new("tasklist")
                .args(["/NH", "/FO", "CSV", "/FI", &filter])
                .output()
                .unwrap();
            String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{process}\""))
        }
        // A zombie still takes a signal.
        #[cfg(not(windows))]
        std::process::Command::new("kill")
            .args(["-0", &process.to_string()])
            .output()
            .unwrap()
            .status
            .success()
    }

    pub(super) fn until(what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::yield_now();
        }
    }

    #[test]
    fn cancelling_kills_hanging_solvers_and_leaves_no_evidence() {
        let dir = std::env::temp_dir().join(format!("accord-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let hangs = hanging(&dir);
        let solvers = Solvers::new(hangs.clone(), hangs).with_ledger(&dir);
        assert!(solvers.ledger.is_some());
        let sources = Sources::files(vec![(
            "a.accord".to_string(),
            "fn f(n: i64) -> i64 ensures result == n { n }\nfn g(b: Bool) -> Bool ensures result == b { b }".to_string(),
        )]);
        let cancel = CancelToken::new();
        std::thread::scope(|scope| {
            let check =
                scope.spawn(|| verify_program_cancellable(&sources, None, &solvers, &cancel));
            until("the solvers start", || solvers.pool.active().len() >= 2);
            let processes = solvers.pool.active();
            assert!(processes.iter().all(|p| runs(*p)));
            let start = Instant::now();
            cancel.cancel();
            // Killed and reaped already, before the check itself ends.
            assert!(solvers.pool.active().is_empty());
            assert_eq!(check.join().unwrap(), Err(Cancelled));
            assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
            assert_eq!(processes.iter().find(|p| runs(**p)), None);
        });
        assert!(!dir.join("evidence").exists());
        assert!(solvers.cache.state.lock().unwrap().queries.is_empty());
        // The token stays cancelled: nothing starts again.
        let again = verify_program_cancellable(&sources, None, &solvers, &cancel);
        assert_eq!(again, Err(Cancelled));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_query_is_never_unknown_because_it_was_cancelled() {
        let dir = std::env::temp_dir().join(format!("accord-unknown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let hangs = hanging(&dir);
        let solvers = Solvers::new(hangs.clone(), hangs);
        type Ask = fn(&Solvers) -> Answer;
        let asks: [Ask; 2] = [
            |s| s.cached_answers("(check-sat)\n", &[]).0,
            |s| s.pool.fresh_cvc5(s, "(check-sat)\n", &[]),
        ];
        for ask in asks {
            let cancel = CancelToken::new();
            std::thread::scope(|scope| {
                let query = scope.spawn(|| cancellable(&solvers, &cancel, ask));
                until("a solver starts", || !solvers.pool.active().is_empty());
                cancel.cancel();
                assert_eq!(query.join().unwrap(), Err(Cancelled));
            });
            assert!(solvers.pool.active().is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelling_one_check_leaves_anothers_queries_running() {
        let dir = std::env::temp_dir().join(format!("accord-others-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let hangs = hanging(&dir);
        let solvers = Solvers::new(hangs.clone(), hangs);
        let ask = |s: &Solvers| s.pool.fresh_cvc5(s, "(check-sat)\n", &[]);
        let (first, second) = (CancelToken::new(), CancelToken::new());
        std::thread::scope(|scope| {
            let kept = scope.spawn(|| cancellable(&solvers, &first, ask));
            until("the first starts", || solvers.pool.active().len() == 1);
            let running = solvers.pool.active();
            let ended = scope.spawn(|| cancellable(&solvers, &second, ask));
            until("the second starts", || solvers.pool.active().len() == 2);
            second.cancel();
            assert_eq!(ended.join().unwrap(), Err(Cancelled));
            assert_eq!(solvers.pool.active(), running);
            assert!(!kept.is_finished());
            first.cancel();
            assert_eq!(kept.join().unwrap(), Err(Cancelled));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Solvers that no test here may start.
    fn none() -> Solvers {
        Solvers::new("no-such-solver-z3".into(), "no-such-solver-cvc5".into())
    }

    #[test]
    fn a_waiter_outlives_a_cancelled_leader_and_leaves_one_that_goes_on() {
        let solvers = none();
        let key = || solvers.query_key("(check-sat)\n", &[]);
        let unsat = (Answer::Unsat, Answer::Unsat, false);
        for leader_cancelled in [true, false] {
            let cancel = CancelToken::new();
            let (led, leads) = mpsc::channel();
            let (go, wait) = mpsc::channel::<()>();
            std::thread::scope(|scope| {
                let cancelled = cancel.clone();
                let (cache, unsat) = (&solvers.cache, &unsat);
                let lead = move |token: Option<&CancelToken>| {
                    cache.answers(key(), token, || {
                        led.send(()).unwrap();
                        wait.recv().unwrap();
                        if let Some(token) = token {
                            token.checkpoint();
                        }
                        unsat.clone()
                    })
                };
                let follow = move |token: Option<&CancelToken>| {
                    cache.answers(key(), token, || {
                        assert!(leader_cancelled, "the leader is still answering");
                        unsat.clone()
                    })
                };
                let solvers = &solvers;
                let leader = scope.spawn(move || {
                    if leader_cancelled {
                        cancellable(solvers, &cancelled, |s| lead(s.cancel.as_ref()))
                    } else {
                        Ok(lead(None))
                    }
                });
                leads.recv().unwrap();
                let cancelled = cancel.clone();
                let waiter = scope.spawn(move || {
                    if leader_cancelled {
                        Ok(follow(None))
                    } else {
                        cancellable(solvers, &cancelled, |s| follow(s.cancel.as_ref()))
                    }
                });
                // The map, the leader and the waiter hold the query.
                until("the waiter waits", || {
                    let state = cache.state.lock().unwrap();
                    std::sync::Arc::strong_count(&state.queries[&key()]) == 3
                });
                cancel.cancel();
                if leader_cancelled {
                    go.send(()).unwrap();
                    assert_eq!(leader.join().unwrap(), Err(Cancelled));
                    assert_eq!(waiter.join().unwrap().as_ref(), Ok(unsat));
                } else {
                    // It ends though the leader hasn't.
                    assert_eq!(waiter.join().unwrap(), Err(Cancelled));
                    go.send(()).unwrap();
                    assert_eq!(leader.join().unwrap().as_ref(), Ok(unsat));
                }
            });
            assert!(!solvers.cache.state.is_poisoned());
            solvers.cache.state.lock().unwrap().queries.clear();
        }
    }

    #[test]
    fn exploring_ends_once_its_check_is_cancelled() {
        let mut program = syntax::parse(
            "machine Counter {
    state {
        n: i64,
    }

    init start() {
        next { n: 0 }
    }

    event add()
        requires n < 1000000
    {
        next { n: n + 1 }
    }

    invariant low: n < 1000000
}
",
        )
        .unwrap();
        crate::check::check(&mut program, &[]).unwrap();
        let units = identity::members(&program, &program.machines[0]);
        let obligations: Vec<_> = units
            .iter()
            .map(|unit| obligation::unit_obligations(&unit.program))
            .collect();
        let members: Vec<_> = units
            .iter()
            .zip(&obligations)
            .map(|(unit, obligations)| explore::Member { unit, obligations })
            .collect();
        // Never answered, so it looks at every state it may.
        let questions = explore::Questions {
            allowed: vec![usize::MAX],
            failures: Vec::new(),
        };
        let cancel = CancelToken::new();
        let ended = cancellable(&none(), &cancel, |_| {
            cancel.cancel();
            explore::explore(&members, &questions);
            panic!("it explored every state")
        });
        assert_eq!(ended, Err::<(), _>(Cancelled));
        // Outside a check there is nothing to cancel.
        super::checkpoint();
    }

    #[test]
    fn a_panic_that_is_no_cancellation_goes_on() {
        let panicked = std::panic::catch_unwind(|| {
            cancellable(&none(), &CancelToken::new(), |_| -> () {
                std::panic::resume_unwind(Box::new("a bug"))
            })
        });
        assert_eq!(panicked.unwrap_err().downcast_ref::<&str>(), Some(&"a bug"));
    }
}
