//! Cases spread over threads, each result kept in its case's place. The
//! library's own pool is private to it; this is its copy for the tests.

use std::sync::atomic::{AtomicUsize, Ordering};

#[path = "../../src/parallel/cases.rs"]
mod cases;

/// `work` of each item, in the items' order, on half the machine's threads,
/// since checking a case runs both solvers at once. A panic in one is raised
/// again here once every thread has stopped.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let default = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    let workers = cases::workers(default).min(items.len());
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(accord::STACK)
                    .spawn_scoped(scope, || {
                        let mut done = Vec::new();
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some(item) = items.get(index) else {
                                return done;
                            };
                            done.push((index, work(item)));
                        }
                    })
                    .ok()
            })
            .collect();
        for thread in started {
            let done = thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (index, result) in done {
                out[index] = Some(result);
            }
        }
    });
    // Whatever no thread took, as when none could start, is done here.
    out.into_iter()
        .zip(items)
        .map(|(result, item)| result.unwrap_or_else(|| work(item)))
        .collect()
}
