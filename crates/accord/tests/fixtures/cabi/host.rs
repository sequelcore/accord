//! A Rust process that links the library as any C library, declared by hand
//! from its header.
//!
//! host vectors <file> | guards | memory | latency

use std::io::Write;
use std::panic::{catch_unwind, resume_unwind};
use std::ptr::{null, null_mut};
use std::sync::Barrier;
use std::time::Instant;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Quote {
    refund: i64,
    fee: i64,
    days: i32,
    failures: u8,
    waived: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Text {
    data: *mut u8,
    length: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ruling {
    verdict: i32,
    reason: Text,
    limit: i64,
}

#[link(name = "refund")]
unsafe extern "C" {
    fn refund_quote(amount: i64, days: i64, failures: i64, out: *mut Quote) -> i32;
    fn refund_spend(balance: i64, cost: i64, reserve: i64, out: *mut i64) -> i32;
    fn refund_classify(
        plan: i64,
        note: *const u8,
        note_length: usize,
        amount: i64,
        risk: i64,
        repeat: i64,
        out: *mut Ruling,
    ) -> i32;
    fn refund_plan_for(limit: i64, out: *mut i32) -> i32;
    fn refund_free(data: *mut u8) -> i32;
    fn refund_live() -> i64;
}

const OK: i32 = 0;
const POINTER: i32 = 1;
const RANGE: i32 = 2;
const VARIANT: i32 = 3;
const ENCODING: i32 = 4;
const CHARACTER: i32 = 5;
const REQUIRES: i32 = 6;
const STOPPED: i32 = 7;
const FOREIGN: i32 = 9;

const NOTE: &str = "The café page charged me 2 ×";
const NO_TEXT: Text = Text {
    data: null_mut(),
    length: 0,
};
/// What a result holds before a call, so that a refusal has to zero it.
const NO_QUOTE: Quote = Quote {
    refund: -1,
    fee: -1,
    days: -1,
    failures: 9,
    waived: 9,
};
const NO_RULING: Ruling = Ruling {
    verdict: -1,
    reason: Text {
        data: std::ptr::dangling_mut(),
        length: 9,
    },
    limit: -1,
};

fn quote(amount: i64, days: i64, failures: i64) -> (i32, Quote) {
    let mut out = NO_QUOTE;
    // SAFETY: `out` is writable.
    let status = unsafe { refund_quote(amount, days, failures, &mut out) };
    (status, out)
}

fn spend(balance: i64, cost: i64, reserve: i64) -> (i32, i64) {
    let mut out = -1;
    // SAFETY: `out` is writable.
    let status = unsafe { refund_spend(balance, cost, reserve, &mut out) };
    (status, out)
}

fn ruling(plan: i64, note: &[u8], amount: i64, risk: i64, repeat: i64) -> (i32, Ruling) {
    let mut out = NO_RULING;
    // SAFETY: the note is as long as it says, and `out` is writable.
    let status = unsafe {
        let (at, length) = (note.as_ptr(), note.len());
        refund_classify(plan, at, length, amount, risk, repeat, &mut out)
    };
    (status, out)
}

/// The text a result holds, copied, and the library's own freed.
fn take(text: Text) -> String {
    // SAFETY: the library gave the buffer, which is freed once.
    unsafe {
        let copied = std::slice::from_raw_parts(text.data, text.length).to_vec();
        assert_eq!(refund_free(text.data), OK);
        String::from_utf8(copied).expect("UTF-8")
    }
}

fn vectors(path: &str) {
    let mut out = String::new();
    for row in std::fs::read_to_string(path).expect("vectors").lines() {
        let cells: Vec<&str> = row.split('\t').collect();
        let n = |at: usize| cells[at].parse::<i64>().expect("an integer");
        let (status, shown) = match cells[0] {
            "quote" => {
                let (status, q) = quote(n(1), n(2), n(3));
                let shown = format!(
                    "{}|{}|{}|{}|{}",
                    q.refund, q.fee, q.days, q.failures, q.waived
                );
                (status, shown)
            }
            "spend" => {
                let (status, left) = spend(n(1), n(2), n(3));
                (status, left.to_string())
            }
            "classify" => {
                let hex = cells[2].as_bytes();
                let note: Vec<u8> = hex
                    .chunks(2)
                    .map(|pair| {
                        let pair = std::str::from_utf8(pair).expect("hex");
                        u8::from_str_radix(pair, 16).expect("hex")
                    })
                    .collect();
                let (status, r) = ruling(n(1), &note, n(3), n(4), n(5));
                assert_eq!(status, OK, "{row}");
                let shown = format!("{}|{}|{}", r.verdict, take(r.reason), r.limit);
                (status, shown)
            }
            "plan_for" => {
                let mut plan = -1;
                // SAFETY: `plan` is writable.
                let status = unsafe { refund_plan_for(n(1), &mut plan) };
                (status, plan.to_string())
            }
            other => panic!("no export {other}"),
        };
        assert_eq!(status, OK, "{row}");
        out.push_str(&format!("{}|{shown}\n", cells[0]));
    }
    std::io::stdout().write_all(out.as_bytes()).expect("written");
}

/// The library still gives a right answer after a refusal.
fn works() {
    let right = Quote {
        refund: 900000,
        fee: 100000,
        days: 7,
        failures: 0,
        waived: 0,
    };
    assert_eq!(quote(100, 7, 0), (OK, right));
    let (status, r) = ruling(1, "legal ✓".as_bytes(), 5, 0, 0);
    assert_eq!((status, r.verdict, r.limit), (OK, 1, 50000));
    assert_eq!(take(r.reason), "review: legal ✓");
    // SAFETY: it takes nothing.
    assert_eq!(unsafe { refund_live() }, 0);
}

fn guards() {
    let zero = Quote {
        refund: 0,
        fee: 0,
        days: 0,
        failures: 0,
        waived: 0,
    };
    let empty = Ruling {
        verdict: 0,
        reason: NO_TEXT,
        limit: 0,
    };
    let mut count = 0;
    for (amount, days, failures, status) in [
        (-1, 0, 0, REQUIRES),
        (900000000000001, 0, 0, REQUIRES),
        (i64::MAX, 0, 0, REQUIRES),
        (i64::MIN, 0, 0, REQUIRES),
        (1, -1, 0, REQUIRES),
        (1, 0, 256, RANGE),
        (1, 0, -1, RANGE),
        (1, 0, i64::MAX, RANGE),
        (1, 1 << 31, 0, RANGE),
        (1, -(1 << 31) - 1, 0, RANGE),
        (1, 1 << 32, 0, RANGE),
    ] {
        assert_eq!(quote(amount, days, failures), (status, zero));
        works();
        count += 1;
    }
    for (balance, cost, reserve, status) in [
        (0, -1, 0, REQUIRES),
        (5, 6, 0, REQUIRES),
        // The clause itself can't be computed in 64 bits.
        (i64::MIN, 1, 0, STOPPED),
    ] {
        assert_eq!(spend(balance, cost, reserve), (status, 0));
        works();
        count += 1;
    }
    let long = [b'a'; 281];
    let notes: [(&[u8], i32); 8] = [
        (b"\x80", ENCODING),
        (b"\xc0\xaf", ENCODING),
        (b"\xe2\x82", ENCODING),
        (b"\xed\xa0\x80", ENCODING),
        (b"\xf4\x90\x80\x80", ENCODING),
        (b"ok\xff", ENCODING),
        ("\u{30000}".as_bytes(), CHARACTER),
        (&long, REQUIRES),
    ];
    for (note, status) in notes {
        assert_eq!(ruling(0, note, 0, 0, 0), (status, empty));
        works();
        count += 1;
    }
    for (plan, amount, risk, repeat, status) in [
        (3, 0, 0, 0, VARIANT),
        (-1, 0, 0, 0, VARIANT),
        (1 << 32, 0, 0, 0, VARIANT),
        (0, -1, 0, 0, REQUIRES),
        (0, 0, 256, 0, RANGE),
        (0, 0, 0, 2, RANGE),
    ] {
        assert_eq!(ruling(plan, b"note", amount, risk, repeat), (status, empty));
        works();
        count += 1;
    }
    for (note, length, status) in [
        (null(), 0, POINTER),
        (null(), 4, POINTER),
        (b"note".as_ptr(), usize::MAX, CHARACTER),
    ] {
        let mut out = NO_RULING;
        // SAFETY: the library refuses each before it reads the note.
        let got = unsafe { refund_classify(0, note, length, 0, 0, 0, &mut out) };
        assert_eq!((got, out), (status, empty));
        works();
        count += 1;
    }
    let mut room = [0_u64; 8];
    // SAFETY: the library refuses both before it writes, and frees neither
    // buffer it doesn't hold.
    unsafe {
        assert_eq!(refund_quote(1, 0, 0, null_mut()), POINTER);
        let unaligned = room.as_mut_ptr().cast::<u8>().add(5).cast();
        assert_eq!(refund_quote(1, 0, 0, unaligned), POINTER);
        assert_eq!(room, [0; 8]);
        assert_eq!(refund_free(room.as_mut_ptr().cast()), FOREIGN);
        let (status, r) = ruling(0, b"note", 0, 200, 0);
        assert_eq!(status, OK);
        assert_eq!(refund_free(r.reason.data), OK);
        assert_eq!(refund_free(r.reason.data), FOREIGN);
    }
    works();
    println!("refused {}", count + 4);
}

fn memory() {
    let run = || {
        for n in 0..2000_i64 {
            let (status, r) = ruling(n % 3, NOTE.as_bytes(), n, n % 256, n % 2);
            assert_eq!(status, OK);
            take(r.reason);
            assert_eq!(quote(n, n, n % 256).0, OK);
            assert_eq!(ruling(n % 3, NOTE.as_bytes(), -1, 0, 0).0, REQUIRES);
            assert_eq!(ruling(n % 3, b"\xff", 0, 0, 0).0, ENCODING);
            assert_eq!(spend(i64::MIN, 1, 0).0, STOPPED);
        }
    };
    run();
    // Each thread runs its own calls, and one may free another's text.
    // The count holds every thread's texts but only its own thread's values,
    // so each reads it before it ends, once no thread is still making calls.
    // One that fails still arrives, or the others would wait for ever.
    const WORKERS: usize = 4;
    let done = Barrier::new(WORKERS);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                let ran = catch_unwind(run);
                done.wait();
                // SAFETY: it takes nothing.
                let live = unsafe { refund_live() };
                ran.unwrap_or_else(|failed| resume_unwind(failed));
                assert_eq!(live, 0, "a worker leaves something held");
            });
        }
    });
    // SAFETY: it takes nothing.
    let live = unsafe { refund_live() };
    let (_, r) = ruling(0, b"", 0, 0, 0);
    let held = r.reason.data as usize;
    // SAFETY: the buffer is freed once.
    unsafe {
        let control = refund_live();
        let freed = std::thread::spawn(move || refund_free(held as *mut u8));
        assert_eq!(freed.join().expect("it ends"), OK);
        let after = refund_live();
        println!("calls 50000 live {live} control {control} after {after}");
    }
}

fn latency() {
    let works: [(&str, fn()); 3] = [
        ("quote", || {
            let (status, q) = quote(std::hint::black_box(125000), 9, 1);
            assert!(status == OK && q.fee == 125000000);
        }),
        ("classify", || {
            let note = std::hint::black_box(NOTE).as_bytes();
            let (status, r) = ruling(1, note, 60000, 12, 0);
            assert!(status == OK && r.limit == 50000);
            // SAFETY: the library gave the buffer, freed once.
            assert_eq!(unsafe { refund_free(r.reason.data) }, OK);
        }),
        ("free(null)", || {
            // SAFETY: null is allowed.
            assert_eq!(unsafe { refund_free(null_mut()) }, OK);
        }),
    ];
    const CALLS: u32 = 10_000;
    let mut means = [const { Vec::new() }; 3];
    for turn in 0..24 {
        for at in 0..works.len() {
            let at = (turn + at) % works.len();
            let start = Instant::now();
            for _ in 0..CALLS {
                works[at].1();
            }
            let spent = start.elapsed();
            if turn >= 4 {
                means[at].push(spent.as_nanos() as f64 / f64::from(CALLS));
            }
        }
    }
    for ((name, _), ran) in works.iter().zip(&mut means) {
        ran.sort_by(f64::total_cmp);
        let median = (ran[9] + ran[10]) / 2.0;
        println!(
            "{name}\t{median:.1}\t{:.1}\t{:.1}\t{:.1}",
            ran[18], ran[0], ran[19]
        );
    }
    // SAFETY: it takes nothing.
    assert_eq!(unsafe { refund_live() }, 0);
}

fn main() {
    assert_eq!(NOTE.chars().count(), 28);
    let args: Vec<String> = std::env::args().collect();
    match args[1].as_str() {
        "vectors" => vectors(&args[2]),
        "guards" => guards(),
        "memory" => memory(),
        "latency" => latency(),
        other => panic!("no mode {other}"),
    }
}
