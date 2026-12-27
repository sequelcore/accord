//! A file lock owns one active query across all native pools.
use std::fs::{File, OpenOptions, TryLockError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::CancelToken;

/// A check-local scheduling hint. The leases below still enforce the budget.
#[derive(Debug)]
pub(super) struct Pressure {
    start: Instant,
    until_ms: AtomicU64,
    saturated_until_ms: AtomicU64,
}

impl Default for Pressure {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            until_ms: AtomicU64::new(0),
            saturated_until_ms: AtomicU64::new(0),
        }
    }
}

impl Pressure {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn record(&self, now: u64, saturated: bool) {
        // Concurrent scans may finish out of order. Only extend the window.
        let until = now.saturating_add(128);
        self.until_ms.fetch_max(until, Ordering::Relaxed);
        if saturated {
            self.saturated_until_ms.fetch_max(until, Ordering::Relaxed);
        }
    }

    fn width(&self, available: usize, now: u64) -> usize {
        if now < self.saturated_until_ms.load(Ordering::Relaxed) {
            available.min(1)
        } else if now < self.until_ms.load(Ordering::Relaxed) {
            available.min(2)
        } else {
            available
        }
    }

    pub(super) fn workers(&self, available: usize) -> usize {
        self.width(available, self.now())
    }
}

#[derive(Debug)]
struct Budget {
    directory: PathBuf,
    slots: Vec<Mutex<Option<Slot>>>,
    next: AtomicUsize,
    #[cfg(test)]
    opens: AtomicUsize,
}

#[derive(Debug)]
struct Slot {
    file: File,
    // Trying to lock the same handle twice is platform dependent. The
    // mutex covers only checkout and return, never the solver query.
    held: bool,
}

pub(super) struct Lease<'a>(&'a Mutex<Option<Slot>>);

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap();
        if let Some(slot) = state.as_mut() {
            if slot.file.unlock().is_ok() {
                slot.held = false;
            } else {
                // Close the only handle rather than reuse an uncertain lock.
                *state = None;
            }
        }
    }
}

impl Budget {
    fn open(directory: &std::path::Path, index: usize) -> std::io::Result<Slot> {
        let path = directory.join(format!("slot-{index:02}.lock"));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        crate::local::check(&path, false)?;
        // Check locking support before any proof depends on which slot
        // the scan encounters first. A busy slot is healthy.
        match file.try_lock() {
            Ok(()) => file.unlock()?,
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e),
        }
        Ok(Slot { file, held: false })
    }

    fn new(directory: PathBuf, count: usize) -> std::io::Result<Self> {
        crate::local::directory(&directory)?;
        let slots = (0..count)
            .map(|i| Self::open(&directory, i).map(|slot| Mutex::new(Some(slot))))
            .collect::<std::io::Result<_>>()?;
        Ok(Self {
            directory,
            slots,
            next: AtomicUsize::new(0),
            #[cfg(test)]
            opens: AtomicUsize::new(count),
        })
    }

    fn reserve(&self, pressure: &Pressure) -> std::io::Result<Option<Lease<'_>>> {
        let count = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % count;
        let mut conflict = false;
        for offset in 0..count {
            let index = (start + offset) % count;
            let entry = &self.slots[index];
            let mut state = entry.lock().unwrap();
            let slot = match state.as_mut() {
                Some(slot) if slot.held => continue,
                Some(slot) => slot,
                None => {
                    #[cfg(test)]
                    self.opens.fetch_add(1, Ordering::Relaxed);
                    state.insert(Self::open(&self.directory, index)?)
                }
            };
            match slot.file.try_lock() {
                Ok(()) => {
                    slot.held = true;
                    if conflict {
                        pressure.record(pressure.now(), false);
                    }
                    return Ok(Some(Lease(entry)));
                }
                Err(TryLockError::WouldBlock) => conflict = true,
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
        if conflict {
            pressure.record(pressure.now(), true);
        }
        Ok(None)
    }
}

fn budget() -> Result<&'static Budget, String> {
    static BUDGET: OnceLock<Budget> = OnceLock::new();
    if let Some(budget) = BUDGET.get() {
        return Ok(budget);
    }
    // A later editor request can retry after the user fixes the directory.
    let dir = crate::local::home().ok_or("no local directory for solver slots")?;
    let budget = Budget::new(dir.join("slots"), crate::parallel::threads())
        .map_err(|e| format!("solver slots: {e}"))?;
    Ok(BUDGET.get_or_init(|| budget))
}

pub(super) fn initialize() -> Result<(), String> {
    budget().map(|_| ())
}

pub(super) fn acquire(
    cancel: Option<&CancelToken>,
    pressure: &Pressure,
) -> Result<Lease<'static>, String> {
    let budget = budget()?;
    let mut delay = 1;
    loop {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err("the check was cancelled".into());
        }
        if let Some(lease) = budget
            .reserve(pressure)
            .map_err(|e| format!("solver slot: {e}"))?
        {
            return Ok(lease);
        }
        std::thread::sleep(Duration::from_millis(delay));
        delay = (delay * 2).min(32);
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, Pressure};
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn only_recent_conflicts_reduce_batch_width() {
        let pressure = Pressure::default();
        assert_eq!(pressure.width(12, 0), 12);
        pressure.record(10, false);
        assert_eq!(pressure.width(12, 10), 2);
        assert_eq!(pressure.width(1, 137), 1);
        assert_eq!(pressure.width(12, 137), 2);
        assert_eq!(pressure.width(12, 138), 12);
        pressure.record(180, false);
        pressure.record(170, true);
        assert_eq!(pressure.width(12, 297), 1);
        assert_eq!(pressure.width(12, 298), 2);
        assert_eq!(pressure.width(12, 307), 2);
        assert_eq!(pressure.width(12, 308), 12);
    }

    #[test]
    fn a_conflict_counts_even_when_the_next_slot_is_free() {
        let dir = std::env::temp_dir().join(format!("accord-pressure-{}", std::process::id()));
        let first = Budget::new(dir.clone(), 1).unwrap();
        let second = Budget::new(dir.clone(), 2).unwrap();
        let local = Pressure::default();
        let peer = Pressure::default();
        let held = first.reserve(&local).unwrap().unwrap();
        assert!(first.reserve(&local).unwrap().is_none());
        assert_eq!(local.width(12, 0), 12);
        let other = second.reserve(&peer).unwrap().unwrap();
        assert_eq!(peer.width(12, 0), 2);
        assert!(second.reserve(&peer).unwrap().is_none());
        assert_eq!(peer.width(12, 0), 1);
        drop((held, other));
        drop((first, second));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reuse_keeps_a_slot_exclusive_across_workers_and_budgets() {
        use std::sync::atomic::Ordering;

        let dir = std::env::temp_dir().join(format!("accord-reuse-{}", std::process::id()));
        let first = Budget::new(dir.clone(), 1).unwrap();
        let other = Budget::new(dir.clone(), 1).unwrap();
        for _ in 0..8 {
            let held = first.reserve(&Pressure::default()).unwrap().unwrap();
            std::thread::scope(|s| {
                s.spawn(|| {
                    assert!(first.reserve(&Pressure::default()).unwrap().is_none());
                    assert!(other.reserve(&Pressure::default()).unwrap().is_none());
                    drop(held);
                });
            });
            let _held = other.reserve(&Pressure::default()).unwrap().unwrap();
            assert!(first.reserve(&Pressure::default()).unwrap().is_none());
        }
        let opens = (
            first.opens.load(Ordering::Relaxed),
            other.opens.load(Ordering::Relaxed),
        );
        drop((first, other));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(opens, (1, 1));
    }

    #[test]
    fn kernel_releases_a_killed_holders_slot() {
        const CHILD: &str = "ACCORD_TEST_HOLD_SLOT";
        if let Some(dir) = std::env::var_os(CHILD) {
            let budget = Budget::new(dir.into(), 2).unwrap();
            let _held = budget.reserve(&Pressure::default()).unwrap().unwrap();
            std::fs::write(budget.directory.join("ready"), []).unwrap();
            std::thread::sleep(Duration::from_secs(20));
            return;
        }
        let dir = std::env::temp_dir().join(format!("accord-slots-{}", std::process::id()));
        let budget = Budget::new(dir.clone(), 2).unwrap();
        let _held = budget.reserve(&Pressure::default()).unwrap().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "solver::slots::tests::kernel_releases_a_killed_holders_slot",
            ])
            .env(CHILD, &dir)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.join("ready").exists() {
            assert!(Instant::now() < deadline && child.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        let pressure = Pressure::default();
        assert!(budget.reserve(&pressure).unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(pressure.width(12, 0), 1);
        assert!(budget.reserve(&Pressure::default()).unwrap().is_some());
        drop(_held);
        drop(budget);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
