//! Native solver sessions. Each process has its own worker so both solvers
//! work concurrently and no caller waits on another caller's pipes.

use super::contain::{Keeper, MEMORY, Process};
use super::{Answer, CancelToken, Solvers, command, parse_answer, reply};
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

// cvc5 retains memory across resets. Bound what a process of either solver
// can carry from query to query even when a long-lived Solvers handles many
// files.
pub(super) const QUERIES: usize = 150;

// Keep at most two pairs between bursts. A smaller cache would displace
// the normal pair each time a query runs under the advice budget.
const MAX_IDLE: usize = 4;

/// Z3's options beyond its resource limit: one thread and fixed seeds, so
/// that the limit cuts the same work on every run. A reset keeps them.
pub(super) const Z3_OPTIONS: [&str; 5] = [
    "-in",
    "-smt2",
    "parallel.enable=false",
    "smt.random_seed=0",
    "sat.random_seed=0",
];

// Only reuse Z3 workers whose reset equivalence against fresh processes has
// been established. Any other build falls back to a fresh process per query.
pub(super) const VERIFIED_Z3_VERSION: &str = "5.4.1";

pub(super) fn is_verified_z3_version(line: &str) -> bool {
    line.strip_prefix("Z3 version ")
        .and_then(|rest| rest.split_whitespace().next())
        == Some(VERIFIED_Z3_VERSION)
}

/// Z3's exit code when it is refused memory, which it says on stderr alone.
/// cvc5 says so in its reply.
const Z3_OUT_OF_MEMORY: i32 = 101;

#[derive(Debug, Default)]
pub(super) struct Pool {
    nonce: RandomState,
    slots: Arc<Slots>,
    idle: Arc<Mutex<Vec<Worker>>>,
    z3_reusable: Mutex<HashMap<PathBuf, bool>>,
    keeper: Arc<Keeper>,
    watchdog: OnceLock<Result<Watchdog, String>>,
}

/// Reserve capacity before checkout. The worker releases its own slot
/// without waiting for the caller to dispatch or collect the other solver.
#[derive(Debug)]
struct Slots {
    capacity: Mutex<Capacity>,
    ready: Condvar,
}

#[derive(Debug)]
struct Capacity {
    limit: usize,
    active: [usize; 2],
    polling: bool,
}

// A short query often returns a reusable worker sooner than starting
// another process. A sustained queue can still use the entire budget.
const REUSE_WINDOW: Duration = Duration::from_millis(32);

impl Capacity {
    fn wait(&self, kind: Kind, waited: Duration, reusable: impl Fn() -> bool) -> Option<Duration> {
        if self.polling || self.active.iter().sum::<usize>() >= self.limit {
            return Some(REUSE_WINDOW);
        }
        // Every caller submits Z3 first. Avoid filling both places with
        // Z3 launches before the first caller can dispatch cvc5.
        let delay = REUSE_WINDOW * self.active[kind as usize] as u32;
        delay
            .checked_sub(waited)
            .filter(|d| !d.is_zero() && !reusable())
    }
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            capacity: Mutex::new(Capacity {
                limit: crate::parallel::threads(),
                active: [0; 2],
                polling: false,
            }),
            ready: Condvar::new(),
        }
    }
}

impl Slots {
    fn acquire(
        self: &Arc<Self>,
        kind: Kind,
        cancel: Option<&CancelToken>,
        pressure: &super::slots::Pressure,
        reusable: impl Fn() -> bool,
    ) -> Result<Permit, String> {
        let start = Instant::now();
        let mut capacity = self.capacity.lock().unwrap();
        while let Some(wait) = capacity.wait(kind, start.elapsed(), &reusable) {
            refuse_cancelled(cancel)?;
            capacity = self
                .ready
                .wait_timeout(capacity, wait.min(REUSE_WINDOW))
                .unwrap()
                .0;
        }
        capacity.polling = true;
        capacity.active[kind as usize] += 1;
        drop(capacity);
        let mut permit = Permit {
            slots: self.clone(),
            kind,
            lease: None,
        };
        // Only one waiter per pool needs to scan the shared files.
        permit.lease = Some(super::slots::acquire(cancel, pressure)?);
        self.capacity.lock().unwrap().polling = false;
        self.ready.notify_all();
        Ok(permit)
    }
}

struct Permit {
    slots: Arc<Slots>,
    kind: Kind,
    lease: Option<super::slots::Lease<'static>>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let polling = self.lease.take().is_none();
        let mut capacity = self.slots.capacity.lock().unwrap();
        if polling {
            capacity.polling = false;
        }
        capacity.active[self.kind as usize] -= 1;
        self.slots.ready.notify_all();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Disconnect and join the workers (reaping their processes) before
        // shutting down the thread that guards their pipes.
        self.end_idle();
        self.watchdog.take();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Z3,
    Cvc5,
}

#[derive(Debug, PartialEq)]
struct Key {
    kind: Kind,
    open_case: bool,
    program: PathBuf,
    units: u64,
}

impl Key {
    fn new(solvers: &Solvers, kind: Kind, script: &str) -> Self {
        let (program, units) = match kind {
            Kind::Z3 => (&solvers.z3, solvers.z3_units),
            Kind::Cvc5 => (&solvers.cvc5, solvers.cvc5_units),
        };
        Self {
            kind,
            // Open-case searches can exhaust cvc5's entire budget even
            // without unfolding. Start the first one without a reset,
            // then reuse that worker for subsequent open cases.
            open_case: kind == Kind::Cvc5 && script.contains("(define-fun contract "),
            program: program.clone(),
            units,
        }
    }

    /// Only the resource limit ends a query in the solver. A time limit there
    /// would leave a proof undecided on a busy machine; the watchdog alone
    /// watches the time.
    fn command(&self) -> std::process::Command {
        let Self {
            kind,
            program,
            units,
            ..
        } = self;
        match kind {
            Kind::Z3 => {
                let limit = format!("rlimit={units}");
                let mut args = Z3_OPTIONS.to_vec();
                args.push(&limit);
                command(program, &args)
            }
            // Model-based quantifier instantiation finds inputs for claims
            // with quantifiers. Keep cvc5's non-incremental preprocessing.
            Kind::Cvc5 => command(
                program,
                &[
                    "--lang",
                    "smt2",
                    "--mbqi",
                    &format!("--rlimit-per={units}"),
                    "-",
                ],
            ),
        }
    }

    fn options(&self) -> String {
        let Self { kind, units, .. } = self;
        match kind {
            Kind::Z3 => format!("(set-option :rlimit {units})\n"),
            Kind::Cvc5 => {
                format!("(set-option :mbqi true)\n(set-option :rlimit-per {units})\n")
            }
        }
    }
}

/// What a process said to a query.
struct Reply {
    answer: Answer,
    /// Whether it can take another query. An interruption or an error can
    /// leave either solver in a state that makes its next answer wrong or
    /// crashes it (Z3Prover/z3#12188 and #12131, cvc5/cvc5#13345 and #13328).
    /// Nothing shows that a reset always clears such a state, so only a
    /// finished `sat` or `unsat` is clean.
    clean: bool,
}

impl Reply {
    /// No answer from a process that ended or must end.
    fn unknown(reason: &str) -> Self {
        Self {
            answer: Answer::Unknown(reason.to_string()),
            clean: false,
        }
    }
}

struct Query {
    permit: Permit,
    worker: Worker,
    recycle: Option<Arc<Mutex<Vec<Worker>>>>,
    script: Arc<str>,
    params: Arc<[String]>,
    timeout: Duration,
    cancel: Option<CancelToken>,
    reply: mpsc::Sender<Result<(Answer, usize), String>>,
}

#[derive(Debug)]
struct Worker {
    key: Key,
    requests: Option<mpsc::Sender<Query>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.requests.take();
        // Retiring workers drop their own handle after reaping the child.
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

impl Pool {
    pub(super) fn set_slots(&self, slots: usize) {
        self.slots.capacity.lock().unwrap().limit = slots;
    }

    /// Ends the processes that wait for a query. A later query starts others.
    pub(super) fn end_idle(&self) {
        let idle = std::mem::take(&mut *self.idle.lock().unwrap());
        // Without the lock, which a worker finishing its query takes.
        drop(idle);
    }

    pub(super) fn nonce(&self) -> u64 {
        self.nonce.hash_one(())
    }

    #[cfg(test)]
    pub(super) fn workers(&self, kind: Kind) -> Vec<ThreadId> {
        self.idle
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.key.kind == kind)
            .map(|w| w.thread.as_ref().unwrap().thread().id())
            .collect()
    }

    /// The processes answering a query now.
    #[cfg(test)]
    pub(super) fn active(&self) -> Vec<u32> {
        let Some(Ok(watchdog)) = self.watchdog.get() else {
            return Vec::new();
        };
        let active = watchdog.schedule.active.lock().unwrap();
        let running = active.iter().flat_map(HashMap::values);
        running.map(|query| query.process.id()).collect()
    }

    fn can_reuse_z3(&self, solvers: &Solvers) -> bool {
        if let Some(ledger) = solvers.ledger.as_ref() {
            return is_verified_z3_version(ledger.z3_version());
        }
        if let Some(&ok) = self.z3_reusable.lock().unwrap().get(&solvers.z3) {
            return ok;
        }
        let ok = std::process::Command::new(&solvers.z3)
            .arg("--version")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|text| {
                text.lines()
                    .next()
                    .map(str::trim)
                    .map(is_verified_z3_version)
            })
            .unwrap_or(false);
        *self
            .z3_reusable
            .lock()
            .unwrap()
            .entry(solvers.z3.clone())
            .or_insert(ok)
    }

    /// Sends `script` to one solver, on an idle worker where `reuse` allows
    /// it.
    fn start(
        &self,
        solvers: &Solvers,
        kind: Kind,
        reuse: bool,
        script: &Arc<str>,
        params: &Arc<[String]>,
    ) -> Result<Pending, String> {
        #[cfg(test)]
        let reuse = reuse && !solvers.one_shot;
        let key = Key::new(solvers, kind, script);
        let permit =
            self.slots
                .acquire(kind, solvers.cancel.as_ref(), &solvers.pressure, || {
                    reuse && self.idle.lock().unwrap().iter().any(|w| w.key == key)
                })?;
        refuse_cancelled(solvers.cancel.as_ref())?;
        let worker = if reuse {
            let mut idle = self.idle.lock().unwrap();
            idle.iter()
                .position(|w| w.key == key)
                .map(|i| idle.remove(i))
        } else {
            None
        };
        let worker = match worker {
            Some(worker) => worker,
            None => {
                let command = key.command();
                self.spawn(key, command, MEMORY)?
            }
        };
        worker.start(
            permit,
            reuse.then(|| self.idle.clone()),
            script.clone(),
            params.clone(),
            solvers,
        )
    }

    /// Z3's answer alone, or an unwinding once the check is cancelled.
    pub(super) fn z3(&self, solvers: &Solvers, script: &str) -> Answer {
        let reuse = self.can_reuse_z3(solvers);
        let pending = self.start(solvers, Kind::Z3, reuse, &script.into(), &Arc::from([]));
        let answer = finish(pending).0;
        solvers.checkpoint();
        answer
    }

    /// Both solvers' answers, and whether cvc5's came from a reused process.
    /// Every process the query used is reaped or idle again when this
    /// returns or, once the check is cancelled, unwinds.
    pub(super) fn answers(
        &self,
        solvers: &Solvers,
        script: &str,
        params: &[String],
    ) -> (Answer, Answer, bool) {
        let script = Arc::<str>::from(script);
        let params = Arc::<[String]>::from(params);
        let start = |kind, reuse| self.start(solvers, kind, reuse, &script, &params);
        let reuse_z3 = self.can_reuse_z3(solvers);
        let z3 = start(Kind::Z3, reuse_z3);
        // After reset, cvc5 can spend a full budget on unfolding axioms
        // only to repeat the same expensive query in a fresh process.
        let reuse_cvc5 = !script.contains(".unfold ");
        let cvc5 = start(Kind::Cvc5, reuse_cvc5);
        let (z3, _) = finish(z3);
        let (cvc5, reused) = finish(cvc5);
        // A cancelled query's answers can be a killed process's silence.
        solvers.checkpoint();
        (z3, cvc5, reused)
    }

    pub(super) fn fresh_cvc5(&self, solvers: &Solvers, script: &str, params: &[String]) -> Answer {
        let pending = self
            .slots
            .acquire(
                Kind::Cvc5,
                solvers.cancel.as_ref(),
                &solvers.pressure,
                || false,
            )
            .and_then(|permit| {
                refuse_cancelled(solvers.cancel.as_ref())?;
                let key = Key::new(solvers, Kind::Cvc5, script);
                let command = key.command();
                self.spawn(key, command, MEMORY)?.start(
                    permit,
                    None,
                    script.into(),
                    params.into(),
                    solvers,
                )
            });
        let answer = finish(pending).0;
        solvers.checkpoint();
        answer
    }

    fn spawn(
        &self,
        key: Key,
        command: std::process::Command,
        memory: usize,
    ) -> Result<Worker, String> {
        let schedule = self
            .watchdog
            .get_or_init(Watchdog::new)
            .as_ref()
            .map_err(Clone::clone)?
            .schedule
            .clone();
        let failed = |error| format!("{} didn't start: {error}", key.program.display());
        let (process, mut input, output) = self.keeper.spawn(command, memory).map_err(failed)?;
        let mut output = BufReader::new(output);
        let mut process = Some(process);
        let options = key.options();
        let nonce = self.nonce();
        let program = key.program.clone();
        let (requests, queries) = mpsc::channel::<Query>();
        let thread = thread::Builder::new()
            .spawn(move || {
                for (id, query) in queries.into_iter().enumerate() {
                    let deadline = Instant::now() + query.timeout;
                    let cancel = query.cancel.as_ref();
                    let result = schedule.guard(&mut process, deadline, cancel, || {
                        exchange(
                            &mut input,
                            &mut output,
                            &options,
                            id,
                            nonce,
                            &query,
                            &program,
                        )
                    });
                    // It ended before its reply did, or no longer listens.
                    let result = result.or_else(|reason| {
                        let end = process.take().map(Process::end).ok_or(reason.clone())?;
                        let refused =
                            query.worker.key.kind == Kind::Z3 && end.code == Some(Z3_OUT_OF_MEMORY);
                        if refused || end.exceeded_memory {
                            return Ok(Reply::unknown(reply::MEMORY));
                        }
                        Err(reason)
                    });
                    // Publish the idle worker before a waiting caller can
                    // take this slot, even if the first caller is still
                    // blocked starting its other solver.
                    let clean = result.as_ref().is_ok_and(|reply| reply.clean);
                    let reusable = clean && id + 1 < QUERIES;
                    if let Some(idle) = query.recycle.filter(|_| reusable) {
                        let retired = {
                            let mut idle = idle.lock().unwrap();
                            let retired = (idle.len() == MAX_IDLE).then(|| idle.remove(0));
                            idle.push(query.worker);
                            retired
                        };
                        // Joining a worker while holding the pool lock would
                        // block checkout and other workers returning replies.
                        drop(retired);
                    } else {
                        drop(process.take());
                        drop(query.worker);
                    }
                    drop(query.permit);
                    let _ = query.reply.send(result.map(|reply| (reply.answer, id)));
                }
            })
            .map_err(failed)?;
        Ok(Worker {
            key,
            requests: Some(requests),
            thread: Some(thread),
        })
    }
}

/// Refuses to start a query of a cancelled check. The reason is never seen:
/// the caller unwinds at its next [`Solvers::checkpoint`].
fn refuse_cancelled(cancel: Option<&CancelToken>) -> Result<(), String> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err("the check was cancelled".to_string());
    }
    Ok(())
}

fn finish(pending: Result<Pending, String>) -> (Answer, bool) {
    let reply = match pending {
        Ok(pending) => pending,
        Err(reason) => return (Answer::Unknown(reason), false),
    };
    match reply.recv() {
        Ok(Ok((answer, id))) => (answer, id > 0),
        Ok(Err(reason)) => (Answer::Unknown(reason), false),
        Err(_) => (parse_answer("", &[]), false),
    }
}

type Pending = mpsc::Receiver<Result<(Answer, usize), String>>;

impl Worker {
    fn start(
        self,
        permit: Permit,
        recycle: Option<Arc<Mutex<Vec<Worker>>>>,
        script: Arc<str>,
        params: Arc<[String]>,
        solvers: &Solvers,
    ) -> Result<Pending, String> {
        let (reply, receive) = mpsc::channel();
        self.requests
            .as_ref()
            .unwrap()
            .clone()
            .send(Query {
                permit,
                worker: self,
                recycle,
                script,
                params,
                timeout: solvers.timeout,
                cancel: solvers.cancel.clone(),
                reply,
            })
            .map_err(|e| {
                format!(
                    "{} didn't take the script",
                    e.0.worker.key.program.display()
                )
            })?;
        Ok(receive)
    }
}

fn exchange(
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    options: &str,
    id: usize,
    nonce: u64,
    query: &Query,
    program: &std::path::Path,
) -> Result<Reply, String> {
    let mut marker = format!("__ACCORD_SENTINEL_{nonce:016x}_{id}__");
    // Even an explicit echo of the candidate marker is part of the reply.
    while query.script.contains(&marker) {
        marker.push('_');
    }
    let quoted = format!("\"{marker}\"");
    let write_error = |_| format!("{} didn't take the script", program.display());
    let mut write = || {
        // The command line supplies the first query's options.
        if id > 0 {
            input.write_all(b"(reset)\n")?;
            input.write_all(options.as_bytes())?;
        }
        input.write_all(query.script.as_bytes())?;
        input.write_all(format!("\n(echo {quoted})\n").as_bytes())?;
        input.flush()
    };
    let mut read = || {
        let mut text = String::new();
        loop {
            let start = text.len();
            let read = output.read_line(&mut text).map_err(|error| {
                format!("{}'s reply couldn't be read: {error}", program.display())
            })?;
            if read == 0 || !text.ends_with('\n') {
                // Even an apparent proof is incomplete without its closing echo.
                return if reply::out_of_memory(&text) {
                    Ok(Reply::unknown(reply::MEMORY))
                } else {
                    Err(reply::NO_ANSWER.to_string())
                };
            }
            let line = text[start..].trim_end_matches(['\r', '\n']);
            if line == marker || line == quoted {
                let answer = parse_answer(&text[..start], &query.params);
                let clean = reply::is_clean(&text[..start], &answer);
                return Ok(Reply { answer, clean });
            }
        }
    };
    // On large inputs even an early error can fill stdout while the
    // script still fills stdin. The watchdog covers both directions.
    if query.script.len() > 32 * 1024 {
        thread::scope(|scope| {
            let writer = thread::Builder::new()
                .spawn_scoped(scope, write)
                .map_err(write_error)?;
            let result = read();
            writer
                .join()
                .expect("solver writer panicked")
                .map_err(write_error)?;
            result
        })
    } else {
        write().map_err(write_error)?;
        read()
    }
}

#[derive(Debug)]
struct Watchdog {
    schedule: Arc<Schedule>,
    thread: Option<JoinHandle<()>>,
}

/// The queries being answered, each by its worker's thread, with their
/// deadlines, processes and the token that cancels them. Whoever takes a
/// process out kills and reaps it.
#[derive(Debug, Default)]
pub(super) struct Schedule {
    active: Mutex<Option<HashMap<ThreadId, Active>>>,
    changed: Condvar,
}

#[derive(Debug)]
struct Active {
    deadline: Instant,
    process: Process,
    cancel: Option<CancelToken>,
}

impl Watchdog {
    fn new() -> Result<Self, String> {
        let schedule = Arc::new(Schedule {
            active: Mutex::new(Some(HashMap::new())),
            ..Default::default()
        });
        let watcher = schedule.clone();
        let thread = thread::Builder::new()
            .spawn(move || watcher.watch())
            .map_err(|error| format!("solver watchdog didn't start: {error}"))?;
        Ok(Self {
            schedule,
            thread: Some(thread),
        })
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.schedule.active.lock().unwrap().take();
        self.schedule.changed.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Schedule {
    /// Kills and reaps the process of every running query whose check is
    /// cancelled. Queries of other checks, which may share these processes,
    /// go on: killing one would leave its obligation undecided.
    pub(super) fn cancel_active(&self) {
        let mut active = self.active.lock().unwrap();
        let cancelled: Vec<Active> = active
            .iter_mut()
            .flat_map(|entries| {
                entries.extract_if(|_, query| {
                    query.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
                })
            })
            .map(|(_, query)| query)
            .collect();
        drop(active);
        drop(cancelled);
    }

    fn guard(
        self: &Arc<Self>,
        process: &mut Option<Process>,
        deadline: Instant,
        cancel: Option<&CancelToken>,
        exchange: impl FnOnce() -> Result<Reply, String>,
    ) -> Result<Reply, String> {
        let id = thread::current().id();
        // Before the lock: a cancellation that doesn't find this schedule yet
        // has already set the flag read under the lock.
        if let Some(cancel) = cancel {
            cancel.watch(self);
        }
        let mut active = self.active.lock().unwrap();
        refuse_cancelled(cancel)?;
        active.as_mut().unwrap().insert(
            id,
            Active {
                deadline,
                process: process.take().unwrap(),
                cancel: cancel.cloned(),
            },
        );
        drop(active);
        self.changed.notify_one();
        let result = exchange();
        // A timed-out process was removed and killed by the watchdog, and a
        // cancelled one by whoever cancelled it.
        let entry = self.active.lock().unwrap().as_mut().unwrap().remove(&id);
        if let Some(query) = entry {
            *process = Some(query.process);
            if Instant::now() < deadline {
                return result;
            }
        }
        Ok(Reply::unknown(reply::TIMEOUT))
    }

    fn watch(&self) {
        let mut active = self.active.lock().unwrap();
        while let Some(entries) = active.as_mut() {
            let Some(deadline) = entries.values().map(|query| query.deadline).min() else {
                active = self.changed.wait(active).unwrap();
                continue;
            };
            let now = Instant::now();
            if deadline <= now {
                let expired: Vec<_> = entries
                    .extract_if(|_, query| query.deadline <= now)
                    .collect();
                drop(active);
                drop(expired);
                active = self.active.lock().unwrap();
            } else {
                active = self.changed.wait_timeout(active, deadline - now).unwrap().0;
            }
        }
    }
}

#[cfg(test)]
pub(super) fn run(
    program: &PathBuf,
    args: &[&str],
    script: &str,
    timeout: Duration,
    params: &[String],
    memory: usize,
) -> Answer {
    let pool = Pool::default();
    let key = Key {
        kind: Kind::Z3,
        open_case: false,
        program: program.clone(),
        units: super::Z3_UNITS,
    };
    let solvers = Solvers::new(program.clone(), program.clone()).with_timeout(timeout);
    let permit = pool
        .slots
        .acquire(Kind::Z3, None, &solvers.pressure, || false)
        .unwrap();
    let pending = pool
        .spawn(key, command(program, args), memory)
        .and_then(|w| w.start(permit, None, script.into(), params.into(), &solvers));
    finish(pending).0
}

#[cfg(test)]
#[test]
fn a_burst_starts_one_pair_then_uses_spare_capacity_if_still_waiting() {
    let mut capacity = Capacity {
        limit: 6,
        active: [1, 0],
        polling: false,
    };
    assert_eq!(capacity.wait(Kind::Cvc5, Duration::ZERO, || false), None);
    // With one Z3 query active another Z3 should give it a chance to
    // finish, leaving the next slot available for its cvc5 counterpart.
    assert_eq!(
        capacity.wait(Kind::Z3, Duration::ZERO, || false),
        Some(REUSE_WINDOW)
    );
    assert_eq!(capacity.wait(Kind::Z3, Duration::ZERO, || true), None);
    assert_eq!(capacity.wait(Kind::Z3, REUSE_WINDOW, || false), None);
    capacity.active = [2, 2];
    assert_eq!(
        capacity.wait(Kind::Z3, REUSE_WINDOW, || false),
        Some(REUSE_WINDOW)
    );
    assert_eq!(capacity.wait(Kind::Z3, REUSE_WINDOW * 2, || false), None);
    capacity.active = [3, 3];
    assert!(
        capacity
            .wait(Kind::Cvc5, REUSE_WINDOW * 4, || true)
            .is_some()
    );
}

#[cfg(test)]
#[test]
fn cancelled_slot_polling_returns_capacity_and_allows_the_next_waiter() {
    let slots = Arc::new(Slots::default());
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(
        slots
            .acquire(
                Kind::Z3,
                Some(&cancel),
                &super::slots::Pressure::default(),
                || false
            )
            .is_err()
    );
    let mut state = slots.capacity.lock().unwrap();
    assert_eq!(state.active, [0; 2]);
    assert_eq!(state.wait(Kind::Z3, Duration::ZERO, || false), None);
    state.polling = true;
    assert!(state.wait(Kind::Z3, REUSE_WINDOW * 4, || true).is_some());
}

#[cfg(test)]
#[test]
fn idle_workers_stay_bounded_across_resource_limits() {
    let solvers = Solvers::from_env().unwrap();
    for n in 1..=6 {
        let pair = solvers
            .clone()
            .with_resource_limits(100_000 * n, 100_000 * n);
        let _ = pair
            .pool
            .answers(&pair, "(set-logic ALL)\n(assert false)\n(check-sat)\n", &[]);
        assert!(pair.pool.idle.lock().unwrap().len() <= MAX_IDLE);
    }
    assert_eq!(solvers.pool.idle.lock().unwrap().len(), MAX_IDLE);
}

#[cfg(test)]
#[test]
fn concurrent_pairs_make_progress_even_with_one_slot() {
    use std::sync::Barrier;

    let solvers = Solvers::from_env().unwrap();
    solvers.pool.set_slots(1);
    let start = Arc::new(Barrier::new(4));
    let (send, receive) = mpsc::channel();
    let mut callers = Vec::new();
    for _ in 0..4 {
        let (solvers, start, send) = (solvers.clone(), start.clone(), send.clone());
        callers.push(thread::spawn(move || {
            start.wait();
            let script = "(set-logic ALL)\n(assert false)\n(check-sat)\n";
            send.send(solvers.answers(script, &[])).unwrap();
        }));
    }
    drop(send);
    for _ in &callers {
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(15)).unwrap(),
            (Answer::Unsat, Answer::Unsat)
        );
    }
    for caller in callers {
        caller.join().unwrap();
    }
    assert_eq!(solvers.pool.slots.capacity.lock().unwrap().active, [0; 2]);
    for kind in [Kind::Z3, Kind::Cvc5] {
        assert_eq!(solvers.pool.workers(kind).len(), 1);
    }
}
