//! Replays the scorer's histogram operations with exact rational keys on the
//! first experiment's two layouts. This is a stand-in: Accord can't compile
//! rationals natively yet, so Rust makes the calls the scorer's `bump` and
//! `interval` would, and nothing else of the scorer is timed.
//!
//!     replay <split|tree> <inline|noinline|indirect> <workload> [check]
//!
//! where the workload is `bump <operations> <expected>`, or `hits` or
//! `misses`, then the operations, a size and a number of lookups. Prints the
//! nanoseconds taken, or with `check` compares every step with a `BTreeMap`.
//!
//!     replay place
//!
//! prints where in its page the replay's code lies. `REPLAY_PAD`, set when it
//! is built, moves that code by as many bytes.

mod layouts;

use layouts::{Calls, Header, Layout, Split, Tree, element, free_keys};
use num_rational::BigRational;
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use telemetry::{Event, event};

pub mod memory {
    use std::alloc::{GlobalAlloc, Layout};
    use std::ffi::c_void;
    unsafe extern "C" {
        #[cfg_attr(feature = "mimalloc", link_name = "mi_malloc")]
        fn malloc(size: usize) -> *mut c_void;
        #[cfg_attr(feature = "mimalloc", link_name = "mi_free")]
        fn free(pointer: *mut c_void);
    }

    pub unsafe fn alloc(bytes: usize) -> *mut u8 {
        super::telemetry::allocated(bytes);
        let new = unsafe { malloc(bytes) };
        assert!(!new.is_null());
        new.cast()
    }

    pub unsafe fn give_back(at: *mut u8, bytes: usize) {
        super::telemetry::freed(bytes);
        unsafe { free(at.cast()) }
    }

    /// The rationals and their digits come from the maps' allocator, but
    /// aren't counted as the maps' memory.
    struct Same;
    // SAFETY: nothing here asks for more than `malloc`'s alignment.
    unsafe impl GlobalAlloc for Same {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            assert!(layout.align() <= 16);
            unsafe { malloc(layout.size()).cast() }
        }
        unsafe fn dealloc(&self, at: *mut u8, _: Layout) {
            unsafe { free(at.cast()) }
        }
    }
    // The test harness asks for more alignment than `malloc` gives.
    #[cfg_attr(not(test), global_allocator)]
    #[cfg_attr(test, expect(dead_code))]
    static SAME: Same = Same;
}

/// What the maps did, counted only in builds with `count`, which aren't timed.
pub mod telemetry {
    #[derive(Clone, Copy)]
    pub enum Event {
        Compared,
        Identical,
        Visited,
        Copied,
        Retained,
        Released,
        Rotated,
        Allocated,
        Bytes,
        Freed,
    }
    pub const NAMES: &str = "compared,identical,visited,copied,retained,released,rotated,allocated,bytes,freed,peak";

    #[cfg(not(feature = "count"))]
    mod counters {
        #[inline(always)]
        pub fn event(_: super::Event, _: usize) {}
        #[inline(always)]
        pub fn allocated(_: usize) {}
        #[inline(always)]
        pub fn freed(_: usize) {}
        pub fn read() -> [usize; 11] {
            [0; 11]
        }
    }
    #[cfg(feature = "count")]
    mod counters {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        /// The bytes the maps hold now, whose highest is the last count.
        static LIVE: AtomicUsize = AtomicUsize::new(0);
        static COUNTS: [AtomicUsize; 11] = [const { AtomicUsize::new(0) }; 11];
        pub fn event(event: super::Event, n: usize) {
            COUNTS[event as usize].fetch_add(n, Relaxed);
        }
        pub fn allocated(bytes: usize) {
            event(super::Event::Allocated, 1);
            event(super::Event::Bytes, bytes);
            let live = LIVE.fetch_add(bytes, Relaxed) + bytes;
            COUNTS[10].fetch_max(live, Relaxed);
        }
        pub fn freed(bytes: usize) {
            event(super::Event::Freed, 1);
            LIVE.fetch_sub(bytes, Relaxed);
        }
        pub fn read() -> [usize; 11] {
            std::array::from_fn(|k| COUNTS[k].load(Relaxed))
        }
    }
    pub use counters::*;
}

/// A rational as Accord would hold one: a counted pointer to a fraction in
/// lowest terms that owns its numerator and denominator.
struct Fraction {
    count: i64,
    value: BigRational,
}
type Rat = *mut Fraction;

/// Rationals made and not yet freed.
static RATS: AtomicI64 = AtomicI64::new(0);

fn rat(value: BigRational) -> Rat {
    unsafe {
        RATS.fetch_add(1, Relaxed);
        Box::into_raw(Box::new(Fraction { count: 1, value }))
    }
}

#[inline(always)]
unsafe extern "C" fn order(a: *const Rat, b: *const Rat) -> i32 {
    unsafe {
        event(Event::Compared, 1);
        let (a, b) = (a.read(), b.read());
        if a == b {
            event(Event::Identical, 1);
            return 0;
        }
        (*a).value.cmp(&(*b).value) as i32
    }
}
#[inline(always)]
unsafe extern "C" fn retain(k: *const Rat) {
    unsafe { (*k.read()).count += 1 }
    event(Event::Retained, 1);
}
#[inline(always)]
unsafe extern "C" fn release(k: *const Rat) {
    unsafe {
        event(Event::Released, 1);
        let k = k.read();
        (*k).count -= 1;
        if (*k).count == 0 {
            RATS.fetch_sub(1, Relaxed);
            drop(Box::from_raw(k));
        }
    }
}

struct Inline;
impl Calls for Inline {
    type K = Rat;
    type V = i64;
    #[inline(always)]
    unsafe fn order(&self, a: *const Rat, b: *const Rat) -> i32 {
        unsafe { order(a, b) }
    }
    #[inline(always)]
    unsafe fn retain(&self, k: *const Rat) {
        unsafe { retain(k) }
    }
    #[inline(always)]
    unsafe fn release(&self, k: *const Rat) {
        unsafe { release(k) }
    }
}

#[inline(never)]
unsafe extern "C" fn order_called(a: *const Rat, b: *const Rat) -> i32 {
    unsafe { order(a, b) }
}
#[inline(never)]
unsafe extern "C" fn retain_called(k: *const Rat) {
    unsafe { retain(k) }
}
#[inline(never)]
unsafe extern "C" fn release_called(k: *const Rat) {
    unsafe { release(k) }
}
struct NoInline;
impl Calls for NoInline {
    type K = Rat;
    type V = i64;
    unsafe fn order(&self, a: *const Rat, b: *const Rat) -> i32 {
        unsafe { order_called(a, b) }
    }
    unsafe fn retain(&self, k: *const Rat) {
        unsafe { retain_called(k) }
    }
    unsafe fn release(&self, k: *const Rat) {
        unsafe { release_called(k) }
    }
}

struct Indirect {
    order: unsafe extern "C" fn(*const Rat, *const Rat) -> i32,
    retain: unsafe extern "C" fn(*const Rat),
    release: unsafe extern "C" fn(*const Rat),
}
impl Calls for Indirect {
    type K = Rat;
    type V = i64;
    unsafe fn order(&self, a: *const Rat, b: *const Rat) -> i32 {
        unsafe { (self.order)(a, b) }
    }
    unsafe fn retain(&self, k: *const Rat) {
        unsafe { (self.retain)(k) }
    }
    unsafe fn release(&self, k: *const Rat) {
        unsafe { (self.release)(k) }
    }
}

fn parse(text: &str) -> BigRational {
    let (n, d) = text.split_once('/').expect("a fraction");
    BigRational::new(n.parse().expect("a numerator"), d.parse().expect("a denominator"))
}

/// The scorer's `bump`: two lookups when the key is there, then an insert.
#[inline(never)]
unsafe fn bump<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, m: L, key: &Rat) -> L {
    unsafe {
        let n = if m.find(c, key).is_null() { 0 } else { m.find(c, key).read() };
        if m.size() >= 4294967295 || n >= 10000 {
            m.retain();
            c.release(key);
            return m;
        }
        m.insert(c, key, n + 1)
    }
}

/// The scorer's `percentile`, with its rank a count. Returns the place of
/// the key it ends at.
#[inline(never)]
unsafe fn percentile<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, m: L, xs: *mut Header, mut rank: i64) -> i64 {
    unsafe {
        for i in 0..(*xs).length {
            let x = element::<Rat>(xs, i);
            let n = if m.find(c, x).is_null() { 0 } else { m.find(c, x).read() };
            if rank < n {
                return i;
            }
            rank -= n;
        }
        -1
    }
}

struct Given {
    operations: Vec<(usize, BigRational)>,
    expected: Vec<BTreeMap<BigRational, i64>>,
}

fn read(operations: &str, expected: Option<&str>) -> Given {
    let text = std::fs::read_to_string(operations).expect("the operations");
    let split = |line: &str| {
        let (which, key) = line.split_once(' ').expect("two fields");
        (which.parse::<usize>().expect("a histogram"), key.to_string())
    };
    let operations = text.lines().map(|l| split(l)).map(|(w, k)| (w, parse(&k))).collect();
    let mut maps = vec![BTreeMap::new(); 4];
    if let Some(expected) = expected {
        for line in std::fs::read_to_string(expected).expect("the histograms").lines() {
            let (which, rest) = split(line);
            let (key, n) = rest.split_once(' ').expect("a count");
            maps[which].insert(parse(key), n.parse().expect("a count"));
        }
    }
    Given { operations, expected: maps }
}

/// Every entry of `m`, in the order it holds them.
unsafe fn entries<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, m: L) -> Vec<(BigRational, i64)> {
    unsafe {
        let xs = m.keys(c);
        let all = (0..(*xs).length)
            .map(|i| {
                let x = element::<Rat>(xs, i);
                ((*x.read()).value.clone(), m.find(c, x).read())
            })
            .collect();
        free_keys(c, xs);
        all
    }
}

unsafe fn replay<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, given: &Given, check: bool) -> u128 {
    unsafe {
        // Each operation has a key of its own, equal or not to others.
        let keys: Vec<Rat> = given.operations.iter().map(|(_, k)| rat(k.clone())).collect();
        let which: Vec<usize> = given.operations.iter().map(|(w, _)| *w).collect();
        let mut maps = [L::empty(); 4];
        let mut model = vec![BTreeMap::<BigRational, i64>::new(); 4];
        let mut old: Vec<(L, BTreeMap<BigRational, i64>)> = Vec::new();
        let counts = telemetry::read();
        let start = std::time::Instant::now();
        for (at, key) in keys.iter().enumerate() {
            let w = which[at];
            // Now and then an older version stays, and is read at the end. What
            // it must hold comes from the model, before the insertion that
            // could change it.
            let was = (check && at % 997 == 0).then(|| model[w].clone());
            let next = bump::<C, L>(c, maps[w], key);
            if check {
                *model[w].entry(given.operations[at].1.clone()).or_insert(0) += 1;
                assert_eq!(next.size(), model[w].len() as i64);
                if let Some(was) = was {
                    maps[w].retain();
                    old.push((maps[w], was));
                    next.check(c);
                    let want: Vec<_> = model[w].iter().map(|(k, n)| (k.clone(), *n)).collect();
                    assert_eq!(entries(c, next), want, "operation {at}");
                }
            }
            maps[w].release(c);
            maps[w] = next;
        }
        let mut places = [0; 8];
        for (w, m) in maps.iter().enumerate() {
            let xs = m.keys(c);
            for (at, rank) in [9999 / 80, 9999 * 79 / 80].into_iter().enumerate() {
                places[2 * w + at] = percentile(c, *m, xs, rank);
            }
            free_keys(c, xs);
        }
        let taken = start.elapsed().as_nanos();
        let after = telemetry::read();
        if cfg!(feature = "count") {
            let row: Vec<_> = (0..11).map(|k| if k == 10 { after[k] } else { after[k] - counts[k] }.to_string()).collect();
            println!("{}\n{}", telemetry::NAMES, row.join(","));
        }
        // Outside the time: the contents, the places and the owners.
        for (w, m) in maps.iter().enumerate() {
            let want: Vec<_> = given.expected[w].iter().map(|(k, n)| (k.clone(), *n)).collect();
            assert_eq!(entries(c, *m), want, "histogram {w}");
            for (at, rank) in [9999 / 80, 9999 * 79 / 80].into_iter().enumerate() {
                let mut left = rank;
                let want = given.expected[w].values().position(|n| left < *n || { left -= n; false });
                assert_eq!(places[2 * w + at], want.map_or(-1, |p| p as i64), "percentile");
            }
        }
        for (m, was) in old {
            assert_eq!(entries(c, m), was.into_iter().collect::<Vec<_>>(), "an older version changed");
            m.release(c);
        }
        for m in maps {
            m.release(c);
        }
        assert_eq!(RATS.load(Relaxed), 0, "rationals alive at the end");
        taken
    }
}

unsafe fn lookups<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, given: &Given, hits: bool, size: usize, n: usize) -> u128 {
    unsafe {
        // The first distinct keys of one speed histogram, in the order drawn:
        // `size` for the map and as many others that it doesn't hold.
        let mut seen = BTreeMap::new();
        let mut distinct = Vec::new();
        for (w, k) in &given.operations {
            if *w == 0 && seen.insert(k.clone(), ()).is_none() {
                distinct.push(k.clone());
            }
        }
        assert!(distinct.len() >= 2 * size, "too few distinct keys");
        let mut m = L::empty();
        for (i, k) in distinct[..size].iter().enumerate() {
            let key = rat(k.clone());
            let next = m.insert(c, &key, i as i64 + 1);
            m.release(c);
            m = next;
        }
        let asked = if hits { &distinct[..size] } else { &distinct[size..2 * size] };
        let asked: Vec<Rat> = asked.iter().map(|k| rat(k.clone())).collect();
        let mut sum = 0;
        let start = std::time::Instant::now();
        for i in 0..n {
            let found = black_box(m).find(c, &asked[i % size]);
            sum += if found.is_null() { -1 } else { found.read() };
        }
        let taken = start.elapsed().as_nanos();
        let want: i64 = (0..n).map(|i| if hits { (i % size) as i64 + 1 } else { -1 }).sum();
        assert_eq!(sum, want);
        for k in &asked {
            c.release(k);
        }
        m.release(c);
        assert_eq!(RATS.load(Relaxed), 0, "rationals alive at the end");
        taken
    }
}

unsafe fn run<C: Calls<K = Rat, V = i64>, L: Layout<C>>(c: &C, args: &[String]) -> u128 {
    let check = args.last().is_some_and(|a| a == "check");
    unsafe {
        match args[0].as_str() {
            "bump" => replay::<C, L>(c, &read(&args[1], Some(&args[2])), check),
            what => lookups::<C, L>(
                c,
                &read(&args[1], None),
                what == "hits",
                args[2].parse().expect("a size"),
                args[3].parse().expect("a number"),
            ),
        }
    }
}

const PAD: usize = match option_env!("REPLAY_PAD") {
    Some(bytes) => match usize::from_str_radix(bytes, 10) {
        Ok(bytes) => bytes,
        Err(_) => panic!("REPLAY_PAD is a number of bytes"),
    },
    None => 0,
};
#[cfg(windows)]
std::arch::global_asm!(".section .text,\"xr\"", ".skip {}, 0xCC", ".text", const PAD);
// `R` keeps it, though nothing refers to it.
#[cfg(not(windows))]
std::arch::global_asm!(".section .text.replay_pad,\"axR\",@progbits", ".skip {}, 0xCC", ".text", const PAD);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "place" {
        println!("{}", order_called as *const () as usize % 4096);
        return;
    }
    let rest = &args[2..];
    // LLVM can't know what these hold.
    let through = black_box(Indirect { order: order_called, retain: retain_called, release: release_called });
    let taken = unsafe {
        match (args[0].as_str(), args[1].as_str()) {
            ("split", "inline") => run::<_, Split<Rat, i64>>(&Inline, rest),
            ("split", "noinline") => run::<_, Split<Rat, i64>>(&NoInline, rest),
            ("split", "indirect") => run::<_, Split<Rat, i64>>(&through, rest),
            ("tree", "inline") => run::<_, Tree<Rat, i64>>(&Inline, rest),
            ("tree", "noinline") => run::<_, Tree<Rat, i64>>(&NoInline, rest),
            ("tree", "indirect") => run::<_, Tree<Rat, i64>>(&through, rest),
            other => panic!("no such configuration: {other:?}"),
        }
    };
    println!("{taken}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Split arrays whose insert also writes a key's new value into the map it
    /// was given, which an older version still reads.
    #[derive(Clone, Copy)]
    struct Corrupting(Split<Rat, i64>);

    impl<C: Calls<K = Rat, V = i64>> Layout<C> for Corrupting {
        fn empty() -> Self {
            Corrupting(<Split<Rat, i64> as Layout<C>>::empty())
        }
        unsafe fn size(self) -> i64 {
            unsafe { <Split<Rat, i64> as Layout<C>>::size(self.0) }
        }
        unsafe fn find(self, c: &C, key: *const Rat) -> *const i64 {
            unsafe { self.0.find(c, key) }
        }
        unsafe fn insert(self, c: &C, key: *const Rat, value: i64) -> Self {
            unsafe {
                let held = self.0.find(c, key).cast_mut();
                if !held.is_null() {
                    held.write(value);
                }
                Corrupting(self.0.insert(c, key, value))
            }
        }
        unsafe fn keys(self, c: &C) -> *mut Header {
            unsafe { self.0.keys(c) }
        }
        unsafe fn retain(self) {
            unsafe { <Split<Rat, i64> as Layout<C>>::retain(self.0) }
        }
        unsafe fn release(self, c: &C) {
            unsafe { self.0.release(c) }
        }
        unsafe fn check(self, c: &C) {
            unsafe { self.0.check(c) }
        }
    }

    /// Enough operations on five keys that a second version is kept.
    fn given() -> Given {
        let operations: Vec<_> = (0..1200).map(|k| (0, parse(&format!("{}/7", k % 5)))).collect();
        let mut expected = vec![BTreeMap::new(); 4];
        for (which, key) in &operations {
            *expected[*which].entry(key.clone()).or_insert(0) += 1;
        }
        Given { operations, expected }
    }

    // One test, because the count of rationals alive is the process's.
    #[test]
    fn older_versions_are_compared_with_what_they_held_before() {
        unsafe {
            replay::<_, Split<Rat, i64>>(&Inline, &given(), true);
            replay::<_, Tree<Rat, i64>>(&Inline, &given(), true);
            let corrupted = std::panic::catch_unwind(|| replay::<_, Corrupting>(&Inline, &given(), true));
            let said = corrupted.expect_err("a changed version passed");
            let said = said.downcast_ref::<String>().expect("words");
            assert!(said.contains("an older version changed"), "{said}");
        }
    }
}
