use std::{hint::black_box, io::Read, process::exit, time::Instant};

fn digest(input: &[u8]) -> [u8; 64] {
    let mut raw = [0; 32];
    // Both slices live through the call. SHA256 writes exactly 32 bytes.
    let result = unsafe { aws_lc_sys::SHA256(input.as_ptr(), input.len(), raw.as_mut_ptr()) };
    assert_eq!(result, raw.as_mut_ptr());
    let mut hex = [0; 64];
    const DIGITS: &[u8] = b"0123456789abcdef";
    for (out, byte) in hex.chunks_exact_mut(2).zip(raw) {
        out[0] = DIGITS[usize::from(byte >> 4)];
        out[1] = DIGITS[usize::from(byte & 15)];
    }
    hex
}

#[inline(never)]
#[unsafe(no_mangle)]
unsafe extern "C" fn shim(
    ptr: *const u8,
    len: usize,
    out: *mut [u8; 64],
    written: *mut usize,
) -> i32 {
    // The caller lends live input and two distinct writable destinations.
    let hex = digest(unsafe { std::slice::from_raw_parts(ptr, len) });
    unsafe {
        out.write(hex);
        written.write(hex.len());
    }
    black_box(0)
}

#[inline(always)]
fn checked(status: i32, bytes: &[u8; 64], n: usize) -> [u32; 64] {
    if status != 0 || n != bytes.len() {
        exit(4)
    }
    // 64 bytes encode 64 Unicode scalars iff every byte is ASCII.
    if !bytes.is_ascii() {
        exit(4)
    }
    bytes.map(u32::from)
}

fn adapter(input: &[u8]) -> [u32; 64] {
    let mut staged = [0; 64];
    let mut n = 0;
    let status = unsafe { shim(input.as_ptr(), input.len(), &mut staged, &mut n) };
    checked(status, &staged, n)
}
fn direct(input: &[u8]) -> [u32; 64] {
    digest(input).map(u32::from)
}

fn batch(input: &[u8], count: u32, call: fn(&[u8]) -> [u32; 64]) -> f64 {
    let start = Instant::now();
    for _ in 0..count {
        black_box(call(black_box(input)));
    }
    start.elapsed().as_secs_f64() * 1e9 / f64::from(count)
}

fn scalar(tag: u8, value: i64) -> (u8, u8) {
    if tag > 1 {
        exit(4)
    }
    (tag, u8::try_from(value).unwrap_or_else(|_| exit(4)))
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("short") => {
            checked(0, &[65; 64], 63);
        }
        Some("utf8") => {
            checked(0, &[255; 64], 64);
        }
        Some("post") => {
            checked(0, &[0xc3, 0xa9].repeat(32).try_into().unwrap(), 64);
        }
        Some("variant") => {
            scalar(2, 0);
        }
        Some("range") => {
            scalar(1, 256);
        }
        Some("hash") => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).unwrap();
            for c in adapter(&input) {
                print!("{}", char::from_u32(c).unwrap());
            }
        }
        Some("bench") => {
            assert_eq!(scalar(1, 255), (1, 255));
            for (len, count) in [(32, 100000), (1 << 20, 32)] {
                let input = vec![42; len];
                assert_eq!(direct(&input), adapter(&input));
                for i in 0..34 {
                    let (a, b) = if i % 2 == 0 {
                        (batch(&input, count, direct), batch(&input, count, adapter))
                    } else {
                        let b = batch(&input, count, adapter);
                        (batch(&input, count, direct), b)
                    };
                    if i >= 2 {
                        println!("{len},{a},{b}");
                    }
                }
            }
        }
        _ => exit(2),
    }
}
