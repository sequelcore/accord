//! Work spread over threads, each result kept in its item's place.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
mod cases;

#[cfg(test)]
pub(crate) fn case_workers() -> usize {
    cases::workers(threads())
}

/// The machine's threads.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Each worker can submit a pair. The native pool budgets active queries
/// individually, so a slow solver need not reserve its partner's slot.
#[cfg(test)]
pub(crate) fn with_solver_pairs<'a, T: Sync, R: Send>(
    items: &'a [T],
    work: impl Fn(&'a T) -> R + Sync,
) -> Vec<R> {
    in_parallel(items, case_workers(), work)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn in_parallel<'a, T, R>(items: &'a [T], _: usize, work: impl Fn(&'a T) -> R) -> Vec<R> {
    items.iter().map(work).collect()
}

/// `work` of each item, in the items' order, on up to `workers` threads.
/// A panic in one is raised again here once every thread has stopped.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn in_parallel<'a, T: Sync, R: Send>(
    items: &'a [T],
    workers: usize,
    work: impl Fn(&'a T) -> R + Sync,
) -> Vec<R> {
    // A batch of programs can itself check batches of obligations. Reuse
    // its workers instead of multiplying threads and solver processes.
    thread_local! {
        static WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if WORKER.get() {
        return items.iter().map(work).collect();
    }
    let workers = workers.min(items.len());
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(crate::STACK)
                    .spawn_scoped(scope, || {
                        WORKER.set(true);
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

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn case_workers_share_the_requested_solver_budget() {
    use cases::limit;
    assert_eq!(limit(6, None), 6);
    assert_eq!(limit(6, Some(1)), 1);
    assert_eq!(limit(6, Some(2)), 1);
    assert_eq!(limit(6, Some(5)), 2);
    assert_eq!(limit(6, Some(32)), 6);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn nested_batches_stay_on_the_outer_worker() {
    use std::thread::current;

    let results = in_parallel(&[1, 2], 2, |x| {
        let outer = current().id();
        with_solver_pairs(&[3, 4], |y| {
            assert_eq!(current().id(), outer);
            x * y
        })
    });
    assert_eq!(results, [[3, 4], [6, 8]]);
}
