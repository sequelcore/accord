//! A test case can own two independent solver processes. Bound the number
//! of cases as well as each process's solver pool. Without a requested
//! limit, keep the suite's usual worker count.

pub(crate) fn workers(default: usize) -> usize {
    let jobs = std::env::var("ACCORD_JOBS")
        .ok()
        .and_then(|s| s.parse().ok());
    limit(default, jobs)
}

pub(super) fn limit(default: usize, jobs: Option<usize>) -> usize {
    jobs.map_or(default, |n| default.min((n / 2).max(1)))
}
