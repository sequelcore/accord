//! Work spread over threads, each result kept in its item's place.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};

/// The machine's threads.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Keep input order and budget two native threads per solver pair.
pub(crate) fn with_solver_pairs<T: Sync, R: Send>(
    items: &[T],
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    in_parallel(items, (threads() / 2).max(1), work)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn in_parallel<T, R>(items: &[T], _: usize, work: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(work).collect()
}

/// `work` of each item, in the items' order, on up to `workers` threads.
/// A panic in one is raised again here once every thread has stopped.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let workers = workers.min(items.len());
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(crate::STACK)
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
