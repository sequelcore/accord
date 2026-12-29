use super::super::{Clang, Native, Scratch, compile, direct_link, program};
use crate::{
    Sources,
    interpret::{self, Value},
};
use std::{process::Command, time::Instant};

fn native(source: &str) -> Native {
    program(&Sources::files(vec![("main.accord".into(), source.into())])).unwrap()
}

#[test]
fn overflow_stop() {
    // As in native::differential, enter below the proof gate only in
    // this test. The CLI must reject these unproved programs.
    for case in [
        "overflow-add-i32",
        "overflow-mul-i64",
        "overflow-sub-u8",
        "overflow-neg-i64",
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../conformance/native")
            .join(case);
        let n = native(&std::fs::read_to_string(path.join("main.accord")).unwrap());
        let entry = &n.program.functions[n.index];
        let given = [(entry.params[0].0.clone(), Value::list(vec![]))];
        let Err(reason) = interpret::execute(entry, &given, &n.program.functions, None) else {
            panic!("{case}")
        };
        let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
        let exe = dir.0.join("main.exe");
        direct_link(&n, "main.accord", &dir.0.join("main.obj"), &exe).unwrap();
        let out = Command::new(exe).output().unwrap();
        assert_eq!(out.status.code(), Some(4), "{case}: {out:?}");
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("main.accord: {reason}\n")
        );
    }
}

#[test]
fn linked_timings() {
    let n = native(include_str!("../../../tests/fixtures/fast_x64.accord"));
    let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
    let clang = Clang::from_env().unwrap();
    let exe = dir.0.join("main.exe");
    let obj = dir.0.join("main.obj");
    let ll = dir.0.join("main.ll");
    let mut samples = [vec![], vec![], vec![]];
    for round in 0..6 {
        for j in 0..3 {
            let i = (round + j) % 3;
            let start = Instant::now();
            if i == 0 {
                direct_link(&n, "main.accord", &obj, &exe).unwrap();
            } else {
                std::fs::write(&ll, n.emit("main.accord").unwrap()).unwrap();
                compile(
                    &clang,
                    &ll,
                    &exe,
                    &[if i == 1 { "-O0" } else { "-O2" }, "-fuse-ld=lld"],
                )
                .unwrap();
            }
            let ms = start.elapsed().as_secs_f64() * 1000.;
            if round > 0 {
                samples[i].push(ms);
            }
            let out = Command::new(&exe).output().unwrap();
            assert_eq!(out.status.code(), Some(21), "{out:?}");
            assert_eq!(out.stdout, "hello 🌎!".as_bytes());
            assert!(out.stderr.is_empty());
        }
    }
    println!(
        "E5 lower + emit + link, clang {}, lld-link, rotating order, one warmup",
        clang.version()
    );
    for (label, mut times) in ["fast_x64 + validation", "clang -O0", "clang -O2"]
        .into_iter()
        .zip(samples)
    {
        times.sort_by(f64::total_cmp);
        println!("{label}: median {:.3} ms, sorted ms {times:.3?}", times[2]);
    }
}
