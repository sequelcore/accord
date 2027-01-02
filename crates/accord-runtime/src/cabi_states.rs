//! The machine states a C library keeps for its hosts. Each is the machine's
//! fields, one `i64` apiece in the order they are declared, and never
//! changes: an event gives a new one. A host holds a number for it, never
//! its address, so one released is known to be gone.
//!
//! Nothing here stops, unwinds or ends the process: memory that runs out is
//! [`FAULT`]. So compiled code can call it outside
//! [`super::accord_cabi_call`] too, from any thread.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use super::{FAULT, MACHINE, OK, STALE};

struct State {
    machine: i64,
    fields: Vec<i64>,
}

struct States {
    kept: HashMap<u64, State>,
    /// Advance cyclically through nonzero numbers, at most once each.
    next: u64,
    remaining: u64,
}

impl States {
    /// None yet. The first number is random: each library loaded in a process
    /// has its own states, and so refuses another's numbers, all but surely.
    fn new() -> States {
        States {
            kept: HashMap::new(),
            next: RandomState::new().hash_one(0_u8).max(1),
            remaining: u64::MAX,
        }
    }

    /// Fail closed on exhaustion, even when a previous handle was released.
    fn keep(&mut self, state: State) -> Option<u64> {
        let remaining = self.remaining.checked_sub(1)?;
        self.kept.try_reserve(1).ok()?;
        self.remaining = remaining;
        let id = self.next;
        self.next = id.checked_add(1).unwrap_or(1);
        self.kept.insert(id, state);
        Some(id)
    }

    /// The state `id` of `machine`, or the status that refuses it.
    fn find(&self, machine: i64, id: u64) -> Result<&State, i32> {
        match self.kept.get(&id) {
            None => Err(STALE),
            Some(state) if state.machine != machine => Err(MACHINE),
            Some(state) => Ok(state),
        }
    }

    /// Takes the state `id` of `machine` out, for the caller to free.
    fn release(&mut self, machine: i64, id: u64) -> Result<State, i32> {
        self.find(machine, id)?;
        self.kept.remove(&id).ok_or(STALE)
    }
}

/// The states hosts haven't released, of every thread, and those of calls
/// still running.
static STATES: LazyLock<Mutex<States>> = LazyLock::new(|| Mutex::new(States::new()));

fn states() -> MutexGuard<'static, States> {
    STATES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many states are kept.
pub(super) fn count() -> i64 {
    states().kept.len() as i64
}

/// `count` as a length, if `fields` can point to that many.
fn length(fields: *const i64, count: i64) -> Option<usize> {
    let count = usize::try_from(count).ok()?;
    (count == 0 || (!fields.is_null() && fields.is_aligned())).then_some(count)
}

/// Keeps a new state of `machine`, a copy of the `count` fields at `fields`,
/// and writes its number to `to`, never 0: [`OK`], or [`FAULT`], which writes
/// nothing. The compiler calls this only after the checked call succeeds.
///
/// # Safety
///
/// `fields` must be null or point to `count` readable fields, and `to` be
/// null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_cabi_state_new(
    machine: i64,
    fields: *const i64,
    count: i64,
    to: *mut u64,
) -> i32 {
    let Some(count) = length(fields, count) else {
        return FAULT;
    };
    if machine <= 0 || to.is_null() || !to.is_aligned() {
        return FAULT;
    }
    let mut copy = Vec::new();
    // A count no memory holds ends here, before anything is read.
    if copy.try_reserve_exact(count).is_err() {
        return FAULT;
    }
    if count > 0 {
        // SAFETY: the caller passes `count` readable fields, at a pointer
        // neither null nor unaligned.
        copy.extend_from_slice(unsafe { std::slice::from_raw_parts(fields, count) });
    }
    let kept = states().keep(State {
        machine,
        fields: copy,
    });
    let Some(id) = kept else {
        return FAULT;
    };
    // SAFETY: the caller passes somewhere to write, neither null nor
    // unaligned.
    unsafe { to.write(id) };
    OK
}

/// Copies the `count` fields of the state `id` of `machine` to `to`: [`OK`],
/// [`STALE`], [`MACHINE`], or [`FAULT`] when it doesn't have that many. Only
/// [`OK`] writes. No other thread can release the state halfway through.
///
/// # Safety
///
/// `to` must be null or have room for `count` fields.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_cabi_state_read(
    machine: i64,
    id: u64,
    to: *mut i64,
    count: i64,
) -> i32 {
    let states = states();
    let state = match states.find(machine, id) {
        Ok(state) => state,
        Err(status) => return status,
    };
    if length(to, count) != Some(state.fields.len()) {
        return FAULT;
    }
    if !state.fields.is_empty() {
        // SAFETY: the caller passes room for as many fields as the state has,
        // at a pointer neither null nor unaligned. No caller is ever given
        // the state's own memory, so the two don't overlap.
        unsafe { to.copy_from_nonoverlapping(state.fields.as_ptr(), state.fields.len()) };
    }
    OK
}

/// Releases the state `id` of `machine`, from any thread: [`OK`], for 0 too,
/// [`STALE`], or [`MACHINE`], which leaves the state as it was.
#[unsafe(no_mangle)]
pub extern "C" fn accord_cabi_state_release(machine: i64, id: u64) -> i32 {
    if id == 0 {
        return OK;
    }
    // The lock goes with this statement, before the state is freed.
    let released = states().release(machine, id);
    match released {
        Ok(_) => OK,
        Err(status) => status,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ptr::{null, null_mut};
    use std::sync::Barrier;

    use super::*;
    use crate::cabi::{accord_cabi_live, alone};

    const ROUND: i64 = 1;
    const DOOR: i64 = 2;
    /// What a place to write holds while nothing is written to it.
    const UNTOUCHED: i64 = -77;

    fn keep(machine: i64, fields: &[i64]) -> u64 {
        let mut id = 0;
        // SAFETY: the slice has as many fields as its length says.
        let status = unsafe {
            accord_cabi_state_new(machine, fields.as_ptr(), fields.len() as i64, &mut id)
        };
        assert_eq!(status, OK);
        assert_ne!(id, 0);
        id
    }

    fn read<const N: usize>(machine: i64, id: u64) -> (i32, [i64; N]) {
        let mut fields = [UNTOUCHED; N];
        // SAFETY: the array has room for `N` fields.
        let status = unsafe { accord_cabi_state_read(machine, id, fields.as_mut_ptr(), N as i64) };
        (status, fields)
    }

    #[test]
    fn a_state_reads_as_it_was_given_until_it_is_released_once() {
        let _alone = alone();
        let mut given = [i64::MIN, -1, i64::MAX];
        let first = keep(ROUND, &given);
        given = [0, 1, 2];
        let second = keep(ROUND, &given);
        assert_ne!(first, second);
        assert_eq!(accord_cabi_live(), 2);
        for _ in 0..2 {
            assert_eq!(read(ROUND, first), (OK, [i64::MIN, -1, i64::MAX]));
            assert_eq!(read(ROUND, second), (OK, [0, 1, 2]));
        }
        // The older one goes, and the newer one stays.
        assert_eq!(accord_cabi_state_release(ROUND, first), OK);
        assert_eq!(accord_cabi_live(), 1);
        assert_eq!(read(ROUND, first), (STALE, [UNTOUCHED; 3]));
        assert_eq!(accord_cabi_state_release(ROUND, first), STALE);
        assert_eq!(read(ROUND, second), (OK, [0, 1, 2]));
        assert_eq!(accord_cabi_state_release(ROUND, second), OK);
        assert_eq!(accord_cabi_live(), 0);
    }

    #[test]
    fn another_machine_can_neither_read_nor_release_a_state() {
        let _alone = alone();
        let id = keep(ROUND, &[5]);
        for machine in [DOOR, 0, -1, i64::MIN] {
            assert_eq!(read(machine, id), (MACHINE, [UNTOUCHED]));
            assert_eq!(accord_cabi_state_release(machine, id), MACHINE);
        }
        assert_eq!(read(ROUND, id), (OK, [5]));
        assert_eq!(accord_cabi_state_release(ROUND, id), OK);
        // Once released it is no machine's.
        assert_eq!(read(DOOR, id), (STALE, [UNTOUCHED]));
        assert_eq!(accord_cabi_state_release(DOOR, id), STALE);
        assert_eq!(accord_cabi_live(), 0);
    }

    #[test]
    fn no_state_is_released_already_and_cannot_be_read() {
        let _alone = alone();
        assert_eq!(accord_cabi_state_release(ROUND, 0), OK);
        assert_eq!(read(ROUND, 0), (STALE, [UNTOUCHED]));
        assert_eq!(accord_cabi_live(), 0);
    }

    #[test]
    fn a_bad_machine_count_or_pointer_keeps_nothing_and_writes_nothing() {
        let _alone = alone();
        let fields = [1_i64, 2];
        let at = fields.as_ptr();
        let unaligned = at.wrapping_byte_add(1);
        for (machine, fields, count) in [
            (0, at, 2),
            (-1, at, 2),
            (ROUND, null(), 1),
            (ROUND, unaligned, 1),
            (ROUND, at, -1),
            (ROUND, at, i64::MIN),
            // Too many to allocate, so they are never read.
            (ROUND, at, i64::MAX),
        ] {
            let mut id = 7;
            // SAFETY: each is refused before its fields are read.
            let status = unsafe { accord_cabi_state_new(machine, fields, count, &mut id) };
            assert_eq!((status, id), (FAULT, 7), "{count} fields of {machine}");
        }
        let mut id = 7_u64;
        for to in [null_mut(), (&raw mut id).wrapping_byte_add(1)] {
            // SAFETY: nothing is written to a null or unaligned pointer.
            let status = unsafe { accord_cabi_state_new(ROUND, at, 2, to) };
            assert_eq!((status, id), (FAULT, 7));
        }
        assert_eq!(accord_cabi_live(), 0);

        let id = keep(ROUND, &fields);
        let mut room = [UNTOUCHED; 3];
        let to = room.as_mut_ptr();
        for (to, count) in [
            (to, 1),
            (to, 3),
            (to, 0),
            (to, -2),
            (null_mut(), 2),
            (to.wrapping_byte_add(1), 2),
        ] {
            // SAFETY: there is room for three, and the others are refused.
            let status = unsafe { accord_cabi_state_read(ROUND, id, to, count) };
            assert_eq!(status, FAULT, "{count} fields");
        }
        assert_eq!(room, [UNTOUCHED; 3]);
        assert_eq!(read(ROUND, id), (OK, fields));
        assert_eq!(accord_cabi_state_release(ROUND, id), OK);
    }

    #[test]
    fn a_state_without_fields_needs_no_pointer() {
        let _alone = alone();
        let mut id = 0;
        // SAFETY: there are no fields to read.
        let status = unsafe { accord_cabi_state_new(ROUND, null(), 0, &mut id) };
        assert_eq!(status, OK);
        // SAFETY: there are no fields to write.
        let status = unsafe { accord_cabi_state_read(ROUND, id, null_mut(), 0) };
        assert_eq!(status, OK);
        assert_eq!(accord_cabi_state_release(ROUND, id), OK);
    }

    #[test]
    fn numbers_are_never_0_or_given_again_and_start_apart() {
        let state = || State {
            machine: ROUND,
            fields: Vec::new(),
        };
        let mut states = States::new();
        states.next = u64::MAX - 1;
        states.remaining = 4;
        for id in [u64::MAX - 1, u64::MAX, 1, 2] {
            assert_eq!(states.keep(state()), Some(id));
            // Releasing one doesn't make its number free.
            assert!(states.release(ROUND, id).is_ok());
        }
        assert_eq!(states.keep(state()), None);
        assert!(states.kept.is_empty());
        // A second library's states begin somewhere else.
        let (mut one, mut other) = (States::new(), States::new());
        let id = one.keep(state()).expect("memory for a state");
        assert!(other.keep(state()).is_some());
        assert_eq!(other.find(ROUND, id).err(), Some(STALE));
    }

    const THREADS: i64 = 8;

    #[test]
    fn a_state_is_released_by_one_thread_alone_and_is_whole_until_then() {
        let _alone = alone();
        for round in 0..50 {
            let id = keep(ROUND, &[round; 16]);
            let start = Barrier::new(THREADS as usize);
            let released = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..THREADS)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            match read::<16>(ROUND, id) {
                                (OK, fields) => assert_eq!(fields, [round; 16]),
                                (status, fields) => {
                                    assert_eq!((status, fields), (STALE, [UNTOUCHED; 16]));
                                }
                            }
                            accord_cabi_state_release(ROUND, id)
                        })
                    })
                    .collect();
                threads
                    .into_iter()
                    .map(|thread| thread.join().expect("the thread ends"))
                    .collect::<Vec<_>>()
            });
            let good = released.iter().filter(|&&status| status == OK).count();
            let stale = released.iter().filter(|&&status| status == STALE).count();
            assert_eq!((good, stale), (1, THREADS as usize - 1));
        }
        assert_eq!(accord_cabi_live(), 0);
    }

    #[test]
    fn threads_that_step_at_once_get_states_of_their_own() {
        let _alone = alone();
        let start = Barrier::new(THREADS as usize);
        let ids: Vec<Vec<u64>> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|thread| {
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        let mut ids = vec![keep(ROUND, &[thread, 0])];
                        for step in 1..200 {
                            let last = ids[ids.len() - 1];
                            assert_eq!(read(ROUND, last), (OK, [thread, step - 1]));
                            ids.push(keep(ROUND, &[thread, step]));
                        }
                        ids
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("the thread ends"))
                .collect()
        });
        let all: Vec<u64> = ids.into_iter().flatten().collect();
        assert_eq!(all.len(), THREADS as usize * 200);
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert_eq!(accord_cabi_live(), all.len() as i64);
        // The threads that made them are gone, and another releases them.
        for id in all {
            assert_eq!(accord_cabi_state_release(ROUND, id), OK);
        }
        assert_eq!(accord_cabi_live(), 0);
    }
}
