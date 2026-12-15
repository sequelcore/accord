//! Runs Z3 and cvc5 and combines their answers.

#[cfg(target_arch = "wasm32")]
mod browser;

#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

mod combine;
mod reply;

use combine::settle;
use reply::{Answer, parse_answer};

use crate::interpret::{Enumeration, Replay};
use crate::ledger::Ledger;
use crate::obligation::{Polarity, ground_specs, limit_lengths};
use crate::{Inputs, Outcome, Refutation, Standing};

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

/// The two solvers every obligation goes to.
///
/// Each query ends at a resource limit, a count of the solver's own work that
/// is the same on every run of the same solver build on the same platform,
/// so an outcome doesn't depend on how busy the machine is, as a time limit's
/// does. The limits are calibrated in
/// `docs/design/measurements/2026-11-29-resource-limits`.
#[derive(Clone, Debug)]
pub struct Solvers {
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
        self.decide_enumerating(script, callees, params, polarity, replay, None)
    }

    /// As [`Solvers::decide_calls`], and where neither solver answered
    /// `unsat` and no model settled it, with the small inputs `enumerate`
    /// tries: one that it replays settles the obligation as a model would.
    /// Finding none never proves it; the outcome says how many it tried.
    pub(crate) fn decide_enumerating(
        &self,
        script: &str,
        callees: &str,
        params: &[String],
        polarity: Polarity,
        replay: impl Fn(&Inputs) -> Result<Replay, String>,
        enumerate: Option<&dyn Fn() -> Enumeration>,
    ) -> (Outcome, bool) {
        // Every script states the axioms of the spec functions it calls and
        // the trusted limit on the texts it measures, whichever part of the
        // compiler wrote it.
        let script = &limit_lengths(&ground_specs(script));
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
        let (z3, cvc5) = self.answers(script, params);
        let mut outcome = settle(&z3, &cvc5, polarity, replay);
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
        matches!(self.answers(script, &[]), (Answer::Unsat, Answer::Unsat))
    }

    #[cfg(target_arch = "wasm32")]
    fn answers(&self, script: &str, params: &[String]) -> (Answer, Answer) {
        browser::answers(self, script, params)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn answers(&self, script: &str, params: &[String]) -> (Answer, Answer) {
        let ms = self.timeout.as_millis().max(1);
        let limit = format!("-t:{ms}");
        let per = format!("--tlimit-per={ms}");
        let z3_units = format!("rlimit={}", self.z3_units);
        let cvc5_units = format!("--rlimit-per={}", self.cvc5_units);
        // Both solvers run at once: a query waits for the slower one, not
        // for both one after the other.
        std::thread::scope(|scope| {
            let z3 = scope.spawn(|| {
                run(
                    &self.z3,
                    &["-in", "-smt2", &limit, &z3_units],
                    script,
                    self.timeout,
                    params,
                )
            });
            // Without model-based quantifier instantiation, cvc5 finds no
            // input for a claim with a quantifier (docs/design/measurements).
            let cvc5 = run(
                &self.cvc5,
                &["--lang", "smt2", "--mbqi", &per, &cvc5_units, "-"],
                script,
                self.timeout,
                params,
            );
            let z3 = z3
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            (z3, cvc5)
        })
    }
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

/// The most stack a solver may take, in KiB. cvc5 1.4.2 raises its own
/// limit and then, on a quantifier over a sequence, recurses without bound
/// (cvc5/cvc5#13161), growing its stack until it is killed. With the hard
/// limit capped it crashes within seconds instead, which is undecided like
/// any crash (docs/design/measurements/2026-11-13-semver-contract).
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

#[cfg(not(target_arch = "wasm32"))]
fn run(
    program: &PathBuf,
    args: &[&str],
    script: &str,
    timeout: Duration,
    params: &[String],
) -> Answer {
    let spawned = command(program, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return Answer::Unknown(format!("{} didn't start: {error}", program.display()));
        }
    };
    // The solver's own limit should end it first; this is the backstop. It
    // runs while the script is written and the reply read, each on a thread
    // of its own: a solver can stop reading its input, or fill the pipe with
    // its reply before it exits.
    let deadline = Instant::now() + timeout + Duration::from_secs(5);
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    std::thread::scope(|scope| {
        // The input closes when the writer ends: the script is complete.
        let write = scope.spawn(move || stdin.write_all(script.as_bytes()));
        let read = scope.spawn(move || std::io::read_to_string(stdout));
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => {
                    // Killing it closes its ends of both pipes, which ends
                    // both threads before the scope returns.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Answer::Unknown(format!("{} ran out of time", program.display()));
                }
            }
        }
        let written = write
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        if written.is_err() {
            return Answer::Unknown(format!("{} didn't take the script", program.display()));
        }
        let reply = read
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        match reply {
            Ok(output) => parse_answer(&output, params),
            Err(error) => Answer::Unknown(format!(
                "{}'s reply couldn't be read: {error}",
                program.display()
            )),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Answer, Solvers};
    use crate::Outcome;
    use crate::obligation::Polarity::{Existential, Universal};
    #[cfg(unix)]
    use std::path::PathBuf;
    use std::time::Duration;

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

    /// cvc5 1.4.2 with `--mbqi` recurses without bound on a quantifier over
    /// a sequence (cvc5/cvc5#13161): on Windows its stack overflows, and on
    /// Linux, uncapped, it raises its own limit and grows its stack until it
    /// is killed, about 0.7 GB a second.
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
        // Uncapped, cvc5 would run until the 30-second limit.
        assert!(elapsed < limit / 2, "{elapsed:?}");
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
    fn a_reply_larger_than_the_pipe_is_read_to_completion() {
        let solvers = Solvers::from_env().unwrap();
        let script = format!(
            "(assert false)\n(check-sat)\n(echo \"{}\")\n",
            "x".repeat(1 << 20)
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
