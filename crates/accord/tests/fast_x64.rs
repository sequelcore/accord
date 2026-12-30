#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
use std::{fs, process::Command};

#[test]
fn fast_x64_cli() {
    let dir = std::env::temp_dir().join(format!(
        "accord-e5-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("main.accord");
    fs::write(&source, include_str!("fixtures/fast_x64.accord")).unwrap();
    let cli = || Command::new(env!("CARGO_BIN_EXE_accord"));
    let build = || {
        cli()
            .env("ACCORD_BACKEND", "fast_x64")
            .env(
                "ACCORD_DEV_DLL",
                if cfg!(accord_shared_runtime) {
                    "1"
                } else {
                    "0"
                },
            )
            .env("ACCORD_CLANG", dir.join("missing.exe"))
            .arg("build")
            .arg(&source)
            .args(["--target", "native", "--out"])
            .arg(&dir)
            .output()
            .unwrap()
    };
    let output = build();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected = cli()
        .arg("run")
        .arg(&source)
        .args(["--", "first", "second"])
        .output()
        .unwrap();
    assert_eq!(expected.status.code(), Some(21), "{expected:?}");
    assert_eq!(expected.stdout, "hello 🌎!".as_bytes());
    let actual = Command::new(dir.join("main.exe"))
        .args(["first", "second"])
        .output()
        .unwrap();
    assert_eq!(actual, expected);
    let bytes = fs::read(dir.join("main.obj")).unwrap();
    assert_eq!(&bytes[..4], &[0x64, 0x86, 5, 0]);
    check_frames(&bytes, 4);
    // Force UWOP_ALLOC_LARGE and a retain of a literal passed twice.
    let source_text = include_str!("fixtures/fast_x64.accord")
        .replace("print(t: \"!\")", "print(t: greeting)")
        .replace("x * 3", "x * 3 + 1 - 1 + 1 - 1 + 1 - 1");
    fs::write(&source, source_text).unwrap();
    let large = build();
    assert!(large.status.success(), "{large:?}");
    assert!(check_frames(&fs::read(dir.join("main.obj")).unwrap(), 4));
    let run = Command::new(dir.join("main.exe")).output().unwrap();
    assert_eq!(run.status.code(), Some(21), "{run:?}");
    assert_eq!(run.stdout, "hello 🌎hello 🌎".as_bytes());
    fs::write(
        &source,
        "fn size(xs: List<Text>) -> i64 { length(xs) } fn main(args: List<Text>) -> i32 { if size(xs: [\"x\"]) == 0 { 0 } else { 1 } }",
    )
    .unwrap();
    let refusal = build();
    assert!(
        !refusal.status.success()
            && String::from_utf8_lossy(&refusal.stderr).contains("fast_x64: unsupported operation"),
        "{refusal:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

// Decode the actual COFF contributions, comparing each unwind allocation
// with the instruction it describes, including the C entry shim.
fn check_frames(bytes: &[u8], count: usize) -> bool {
    let read = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap()) as usize;
    let section = |i: usize| {
        let h = &bytes[20 + 40 * i..];
        let offset = read(&h[20..]);
        &bytes[offset..offset + read(&h[16..])]
    };
    let (code, frames, info) = (section(0), section(2), section(3));
    assert_eq!(frames.len(), 12 * count);
    let mut next = 0;
    let mut large = false;
    for (i, row) in frames.chunks_exact(12).enumerate() {
        assert_eq!(read(row), next);
        let start = next;
        next = read(&row[4..]);
        let instructions = &code[start..next];
        let u = &info[read(&row[8..])..];
        if i + 1 == count {
            assert_eq!(&u[..8], &[1, 4, 1, 0, 4, 0x42, 0, 0]);
            assert_eq!(&instructions[..4], &[0x48, 0x83, 0xec, 40]);
            continue;
        }
        assert_eq!(&instructions[..4], &[0x55, 0x48, 0x89, 0xe5]);
        let mut cursor = 4;
        let mut probes = 0;
        while instructions[cursor..].starts_with(&[0x85, 0x85]) {
            probes += 1;
            assert_eq!(read(&instructions[cursor + 2..]) as i32, -4096 * probes);
            cursor += 6;
        }
        assert_eq!(&instructions[cursor..cursor + 3], &[0x48, 0x81, 0xec]);
        let end = (cursor + 7) as u8;
        assert_eq!([u[0], u[1], u[3], u[4]], [1, end, 0, end]);
        let size = match (u[2], u[5] & 15) {
            (2, 2) => 8 * (usize::from(u[5] >> 4) + 1),
            (3, 1) => {
                large = true;
                8 * usize::from(u16::from_le_bytes([u[6], u[7]]))
            }
            _ => panic!("invalid unwind allocation"),
        };
        assert_eq!(size, read(&instructions[cursor + 3..]));
        assert_eq!(size / 4096, probes as usize);
        let push = 2 + usize::from(u[2]) * 2;
        assert_eq!(&u[push..push + 2], &[1, 0x50]);
    }
    assert_eq!(next, code.len());
    large
}

#[cfg(accord_shared_runtime)]
#[test]
fn fast_x64_multi() {
    let dir = std::env::temp_dir().join(format!("accord-e8-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("main.accord");
    fs::write(&source, include_str!("fixtures/fast_x64_multi.accord")).unwrap();
    let cli = || Command::new(env!("CARGO_BIN_EXE_accord"));
    let expected = cli().arg("run").arg(&source).output().unwrap();
    assert_eq!(expected.status.code(), Some(21), "{expected:?}");
    assert_eq!(expected.stdout, b"score=21");
    for shared in ["1", "0"] {
        let output = cli()
            .env("ACCORD_BACKEND", "fast_x64")
            .env("ACCORD_DEV_DLL", shared)
            .arg("build")
            .arg(&source)
            .args(["--target", "native", "--out"])
            .arg(&dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            Command::new(dir.join("main.exe")).output().unwrap(),
            expected
        );
        check_frames(&fs::read(dir.join("main.obj")).unwrap(), 5);
        let exe = fs::read(dir.join("main.exe")).unwrap();
        let name = env!("ACCORD_RUNTIME_DLL_NAME");
        assert_eq!(
            exe.windows(name.len()).any(|w| w == name.as_bytes()),
            shared == "1"
        );
        if shared == "1" {
            assert_eq!(
                fs::read(dir.join(name)).unwrap(),
                include_bytes!(env!("ACCORD_RUNTIME_DLL")).as_slice()
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ram_parity() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("accord-ram-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut edges: Vec<u8> = (0..128).collect();
    edges.extend_from_slice(b"\xff\xc0\x80\xed\xa0\x80");
    edges.extend_from_slice("\u{3000}abc\u{a0}\u{1f642}\n".as_bytes());
    edges.extend_from_slice(b"\xe2\x80");
    fs::write(dir.join("edges.txt"), edges).unwrap();
    let mut boundary = vec![b'a'; 65535];
    boundary.extend_from_slice("\u{1f642}\u{3000}tail\n".as_bytes());
    fs::write(dir.join("boundary.txt"), boundary).unwrap();
    fs::write(dir.join("files"), b"edges.txt\0boundary.txt\0").unwrap();
    let run = |source: &std::path::Path, args: &[&str], ram: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_accord"));
        cmd.current_dir(&dir)
            .env("LC_ALL", "C.UTF-8")
            .env_remove("POSIXLY_CORRECT")
            .env_remove("ACCORD_BACKEND");
        if ram {
            cmd.env("ACCORD_BACKEND", "fast_x64_ram")
                .env("ACCORD_CLANG", "missing.exe");
        }
        cmd.arg("run").arg(source).args(args).output().unwrap()
    };
    let scalar = dir.join("main.accord");
    fs::write(
        &scalar,
        "fn main(args: List<Text>) -> i32 { if length(args) == 2 { 7 } else { 1 } }",
    )
    .unwrap();
    for (source, code) in [
        (scalar.clone(), 7),
        (root.join("tests/fixtures/fast_x64.accord"), 21),
        (root.join("tests/fixtures/fast_x64_multi.accord"), 21),
    ] {
        let expected = run(&source, &["one", "two"], false);
        assert_eq!(expected.status.code(), Some(code), "{expected:?}");
        assert_eq!(run(&source, &["one", "two"], true), expected);
    }
    fs::write(
        &scalar,
        r#"fn size(xs: List<Text>) -> i64 { length(xs) }
        fn main(args: List<Text>) -> i32 { if size(xs: ["x"]) == 2 { 7 } else { 1 } }"#,
    )
    .unwrap();
    let unsupported = run(&scalar, &[], true);
    assert!(
        String::from_utf8_lossy(&unsupported.stderr).contains("unsupported operation"),
        "{unsupported:?}"
    );
    let wc = root
        .join("../../conformance/programs/wc")
        .canonicalize()
        .unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_accord"))
        .env("ACCORD_BACKEND", "fast_x64")
        .env(
            "ACCORD_DEV_DLL",
            if cfg!(accord_shared_runtime) {
                "1"
            } else {
                "0"
            },
        )
        .arg("build")
        .arg(&wc)
        .args(["--target", "native", "--out"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    // 78 reachable definitions, plus the C entry shim.
    assert!(check_frames(&fs::read(dir.join("wc.obj")).unwrap(), 79));
    for args in [
        &["-lwcm", "edges.txt"][..],
        &["-L", "edges.txt"],
        &["-lwcm", "boundary.txt"],
        &["-L", "boundary.txt"],
        &["-l", "edges.txt"],
        &["--files0-from=files", "-l"],
        &["missing.txt"],
    ] {
        let expected = run(&wc, args, false);
        assert_eq!(
            expected.status.code(),
            Some(if args[0] == "missing.txt" { 1 } else { 0 }),
            "{args:?} {expected:?}"
        );
        let actual = run(&wc, args, true);
        assert_eq!(actual, expected, "RAM {args:?}");
        let linked = Command::new(dir.join("wc.exe"))
            .current_dir(&dir)
            .env("LC_ALL", "C.UTF-8")
            .env_remove("POSIXLY_CORRECT")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(linked, expected, "COFF {args:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}
