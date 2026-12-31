//! A Rust process that calls `checkout.accord` through its generated binding,
//! `checkout.rs`, beside this file.
//!
//! checkout_host vectors | guards | memory

mod checkout;

use std::io::Write;
use std::mem::MaybeUninit;
use std::ptr::{null, null_mut};

use checkout::ffi::{self, checkout_line_in_t, checkout_payment_in_t, checkout_text_in_t};
use checkout::{Basket, Line, MaybeText, Outcome, Payment, Size};
use checkout::{STATUS_ENCODING, STATUS_FOREIGN, STATUS_LENGTH, STATUS_OK, STATUS_POINTER};
use checkout::{STATUS_CHARACTER, STATUS_RANGE, STATUS_REQUIRES, STATUS_VARIANT};

fn line(sku: &str, units: i32, size: Size, fragile: bool) -> Line {
    Line {
        sku: sku.to_string(),
        units,
        size,
        fragile,
    }
}

fn lines() -> Vec<Line> {
    vec![
        line("té ☕", 3, Size::Medium, true),
        line("", i32::MIN, Size::Small, false),
        line("\0\u{2FFFF}😀", i32::MAX, Size::Large, true),
    ]
}

fn card(digits: i32, holder: &str) -> Payment {
    Payment::Card {
        digits,
        holder: holder.to_string(),
    }
}

fn split(parts: u8, first: i64, gift: bool) -> Payment {
    Payment::Split { parts, first, gift }
}

fn payments() -> Vec<Payment> {
    vec![
        card(i32::MAX, "Zoë 😀"),
        Payment::Cash,
        card(i32::MIN, ""),
        split(255, i64::MIN, true),
        split(0, i64::MAX, false),
    ]
}

fn strings(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|t| t.to_string()).collect()
}

fn basket() -> Basket {
    Basket {
        lines: lines(),
        r#type: card(7, "é"),
        tags: strings(&["", "ñandú", "x"]),
    }
}

/// What the driver writes for a value: a cell each, and one after a list.
trait Cells {
    fn cells(&self) -> String;
}

macro_rules! cell {
    ($($ty:ty),*) => {$(
        impl Cells for $ty {
            fn cells(&self) -> String {
                format!("{self}|")
            }
        }
    )*};
}
cell!(u8, i32, i64, String);

impl Cells for bool {
    fn cells(&self) -> String {
        u8::from(*self).cells()
    }
}

impl Cells for Size {
    fn cells(&self) -> String {
        (*self as i32).cells()
    }
}

impl<T: Cells> Cells for Vec<T> {
    fn cells(&self) -> String {
        self.iter().map(Cells::cells).collect::<String>() + ";|"
    }
}

impl Cells for Line {
    fn cells(&self) -> String {
        let Line {
            sku,
            units,
            size,
            fragile,
        } = self;
        sku.cells() + &units.cells() + &size.cells() + &fragile.cells()
    }
}

impl Cells for Payment {
    fn cells(&self) -> String {
        match self {
            Payment::Cash => "0|".to_string(),
            Payment::Card { digits, holder } => format!("1|{digits}|{holder}|"),
            Payment::Split { parts, first, gift } => {
                format!("2|{parts}|{first}|{}", gift.cells())
            }
        }
    }
}

impl Cells for Outcome {
    fn cells(&self) -> String {
        match self {
            Outcome::Accepted { total, note } => format!("0|{total}|{note}|"),
            Outcome::Refused { reason, by } => format!("1|{reason}|{}", by.cells()),
            Outcome::Waiting => "2|".to_string(),
        }
    }
}

impl Cells for Basket {
    fn cells(&self) -> String {
        self.lines.cells() + &self.r#type.cells() + &self.tags.cells()
    }
}

impl Cells for MaybeText {
    fn cells(&self) -> String {
        match self {
            MaybeText::Nothing => "0|".to_string(),
            MaybeText::Just { value } => format!("1|{value}|"),
        }
    }
}

fn cells<T: Cells>(given: Result<T, i32>) -> String {
    given.expect("a good call").cells()
}

fn vectors() {
    let mut out = String::new();
    for (payment, amount) in [
        (Payment::Cash, 0),
        (card(4242, "Zoë 😀"), i64::MAX),
        (card(-1, "界"), 5),
        (split(255, 40, true), 100),
        (split(2, 100, false), 100),
        (split(0, i64::MIN, true), 100),
    ] {
        out += &cells(checkout::settle(&payment, amount));
        out.push('\n');
    }
    let empty = Basket {
        lines: vec![],
        r#type: Payment::Cash,
        tags: vec![],
    };
    out += &(cells(checkout::pack(&basket(), 3)) + "\n");
    out += &(cells(checkout::pack(&empty, 1)) + "\n");
    out += &cells(checkout::names(&lines()));
    out += &cells(checkout::sizes(&lines()));
    out += &cells(checkout::line_at(&lines(), 2));
    out += &cells(checkout::traced(&payments()));
    out += &cells(checkout::raised(&[0, i64::MIN, i64::MAX - 7], 7));
    out += &cells(checkout::capped(&[0, i32::MAX, 7, i32::MIN], 7));
    out += &cells(checkout::negative(&[i32::MIN, 0, i32::MAX, -1]));
    out += &cells(checkout::agreed(&[true, false, true]));
    let rows = [strings(&["a", ""]), vec![], strings(&["界"])];
    out += &(cells(checkout::filled(&rows)) + "\n");
    out += &(cells(checkout::first(&[])) + "\n");
    out += &(cells(checkout::first(&strings(&["primero 😀", "b"]))) + "\n");
    std::io::stdout().write_all(out.as_bytes()).expect("written");
}

/// The library still gives a right answer, and holds nothing.
fn works() {
    let skus: Vec<String> = lines().into_iter().map(|l| l.sku).collect();
    assert_eq!(checkout::names(&lines()), Ok(skus));
    assert_eq!(checkout::live(), 0);
}

/// A raw call, with a result of ones, which a refusal must zero.
fn refused<T>(status: i32, call: impl FnOnce(*mut T) -> i32) {
    let mut out = MaybeUninit::<T>::uninit();
    // SAFETY: `out` has room for its own bytes, all written before any is
    // read.
    let bytes = unsafe {
        out.as_mut_ptr().write_bytes(0xFF, 1);
        let got = call(out.as_mut_ptr());
        assert_eq!(got, status);
        std::slice::from_raw_parts(out.as_ptr().cast::<u8>(), size_of::<T>())
    };
    assert!(bytes.iter().all(|&b| b == 0), "status {status}");
    works();
}

fn text(bytes: &[u8]) -> checkout_text_in_t {
    checkout_text_in_t {
        data: bytes.as_ptr(),
        length: bytes.len(),
    }
}

fn raw_line(sku: checkout_text_in_t, units: i64, size: i64, fragile: i64) -> checkout_line_in_t {
    checkout_line_in_t {
        sku,
        units,
        size,
        fragile,
    }
}

fn guards() {
    // SAFETY: numbers and pointers can all be zero.
    let none: checkout_payment_in_t = unsafe { std::mem::zeroed() };
    let nothing = checkout_text_in_t {
        data: null(),
        length: 0,
    };
    let mut count = 0;
    let tagged = |tag| checkout_payment_in_t { tag, ..none };
    let carded = |digits, holder| {
        let mut given = tagged(1);
        given.card.digits = digits;
        given.card.holder = holder;
        given
    };
    let halved = |parts, gift| {
        let mut given = tagged(2);
        given.split.parts = parts;
        given.split.gift = gift;
        given
    };
    for (payment, status) in [
        (tagged(3), STATUS_VARIANT),
        (tagged(-1), STATUS_VARIANT),
        (tagged(1 << 32), STATUS_VARIANT),
        (tagged(i64::MIN), STATUS_VARIANT),
        (carded(1 << 31, text(b"a")), STATUS_RANGE),
        (carded(1, nothing), STATUS_POINTER),
        (carded(1, text(b"\xff")), STATUS_ENCODING),
        (carded(1, text("\u{30000}".as_bytes())), STATUS_CHARACTER),
        (halved(256, 0), STATUS_RANGE),
        (halved(1, 2), STATUS_RANGE),
    ] {
        // SAFETY: each pointer is to what it says, or refused before a read.
        refused(status, |out| unsafe { ffi::checkout_settle(&payment, 5, out) });
        count += 1;
    }
    // SAFETY: as above.
    refused(STATUS_POINTER, |out| unsafe {
        ffi::checkout_settle(null(), 5, out)
    });
    let fine = raw_line(text(b"ok"), 1, 0, 0);
    for (second, status) in [
        (raw_line(nothing, 1, 0, 0), STATUS_POINTER),
        (raw_line(text(b"\xc0\xaf"), 1, 0, 0), STATUS_ENCODING),
        (raw_line(text(b"ok"), 1 << 31, 0, 0), STATUS_RANGE),
        (raw_line(text(b"ok"), 1, 3, 0), STATUS_VARIANT),
        (raw_line(text(b"ok"), 1, 0, 2), STATUS_RANGE),
    ] {
        let row = [fine, second];
        // SAFETY: the row holds two lines.
        refused(status, |out| unsafe {
            ffi::checkout_names(row.as_ptr(), 2, out)
        });
        count += 1;
    }
    let row = [fine];
    let beside = row.as_ptr().cast::<u8>().wrapping_add(1).cast();
    for (at, length, status) in [
        (null(), 0, STATUS_POINTER),
        (beside, 1, STATUS_POINTER),
        (row.as_ptr(), 1 << 32, STATUS_LENGTH),
        (row.as_ptr(), usize::MAX, STATUS_LENGTH),
    ] {
        // SAFETY: the library refuses each before it reads a line.
        refused(status, |out| unsafe {
            ffi::checkout_names(at, length, out)
        });
        count += 1;
    }
    // Through the binding, only a `requires` and a text can be wrong.
    assert_eq!(checkout::settle(&Payment::Cash, -1), Err(STATUS_REQUIRES));
    assert_eq!(checkout::line_at(&lines(), 3), Err(STATUS_REQUIRES));
    assert_eq!(checkout::raised(&[i64::MAX], 1), Err(STATUS_REQUIRES));
    let beyond = card(1, "\u{30000}");
    assert_eq!(checkout::settle(&beyond, 1), Err(STATUS_CHARACTER));
    works();
    // A list's buffer is freed once, and takes what is inside with it.
    // SAFETY: the library gave each buffer, or refuses to free it.
    unsafe {
        assert_eq!(
            ffi::checkout_names(row.as_ptr(), 1, null_mut()),
            STATUS_POINTER
        );
        let mut out = std::mem::zeroed::<ffi::checkout_list_text_t>();
        assert_eq!(ffi::checkout_names(row.as_ptr(), 1, &mut out), STATUS_OK);
        assert_eq!(ffi::checkout_live(), 1);
        let inside = (*out.data).data.cast();
        assert_eq!(ffi::checkout_free(inside), STATUS_FOREIGN);
        assert_eq!(ffi::checkout_free(out.data.cast()), STATUS_OK);
        assert_eq!(ffi::checkout_free(out.data.cast()), STATUS_FOREIGN);
    }
    works();
    println!("refused {}", count + 6);
}

fn memory() {
    let run = || {
        for n in 0..500_usize {
            let payment = &payments()[n % 5];
            let mut given = basket();
            given.r#type = payment.clone();
            assert_eq!(checkout::pack(&given, 1).map(|b| b.lines.len()), Ok(2));
            assert_eq!(checkout::pack(&given, 0), Err(STATUS_REQUIRES));
            assert!(checkout::settle(payment, n as i64).is_ok());
            assert_eq!(checkout::traced(&payments()).map(|p| p.len()), Ok(4));
            let rows = [strings(&["a", "b"]), vec![], strings(&["c"])];
            assert_eq!(checkout::filled(&rows).map(|r| r.len()), Ok(2));
            let beyond = strings(&["a", "\u{30000}"]);
            assert_eq!(checkout::first(&beyond), Err(STATUS_CHARACTER));
        }
    };
    run();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(run);
        }
    });
    let live = checkout::live();
    let row = [raw_line(text(b"ok"), 1, 0, 0)];
    // SAFETY: the row holds a line, and the buffer is freed once.
    unsafe {
        let mut out = std::mem::zeroed::<ffi::checkout_list_text_t>();
        assert_eq!(ffi::checkout_names(row.as_ptr(), 1, &mut out), STATUS_OK);
        let control = checkout::live();
        let held = out.data as usize;
        let freed = std::thread::spawn(move || ffi::checkout_free(held as *mut _));
        assert_eq!(freed.join().expect("it ends"), STATUS_OK);
        let after = checkout::live();
        println!("calls 15000 live {live} control {control} after {after}");
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("vectors") => vectors(),
        Some("guards") => guards(),
        Some("memory") => memory(),
        other => panic!("no mode {other:?}"),
    }
}
