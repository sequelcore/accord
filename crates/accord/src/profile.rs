//! Opt-in wall-clock timings for compiler phases.

use std::time::Instant;

pub(crate) fn timed<T>(phase: &str, work: impl FnOnce() -> T) -> T {
    let start =
        (std::env::var_os("ACCORD_PROFILE").as_deref() == Some("1".as_ref())).then(Instant::now);
    let result = work();
    if let Some(start) = start {
        eprintln!(
            "accord profile {phase}={:.3}ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    result
}
