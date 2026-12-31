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

fn checked(bytes: &[u8], post: bool) -> [u32; 64] {
    let Ok(text) = std::str::from_utf8(bytes) else {
        exit(4)
    };
    if !post {
        exit(4)
    }
    if let Ok(ascii) = <&[u8; 64]>::try_from(bytes)
        && text.is_ascii()
    {
        return ascii.map(u32::from);
    }
    let mut chars = text.chars();
    let out = std::array::from_fn(|_| chars.next().unwrap_or_else(|| exit(4)) as u32);
    if chars.next().is_some() {
        exit(4)
    }
    out
}

extern "C" fn receive(ptr: *const u8, len: usize, out: *mut [u32; 64]) {
    // The in-process shim lends a live slice and unique destination for this call.
    unsafe { *out = checked(std::slice::from_raw_parts(ptr, len), true) }
}

#[inline(never)]
extern "C" fn shim(
    ptr: *const u8,
    len: usize,
    out: *mut [u32; 64],
    callback: extern "C" fn(*const u8, usize, *mut [u32; 64]),
) {
    // The caller keeps input alive until the callback returns.
    let hex = digest(unsafe { std::slice::from_raw_parts(ptr, len) });
    callback(hex.as_ptr(), hex.len(), out);
}

fn adapter(input: &[u8]) -> [u32; 64] {
    let mut out = [0; 64];
    shim(input.as_ptr(), input.len(), &mut out, receive);
    out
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
            checked(&[65; 63], true);
        }
        Some("utf8") => {
            checked(&[255; 64], true);
        }
        Some("post") => {
            checked(&[65; 64], false);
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
