#[cfg(accord_shared_runtime)]
use super::super::{Clang, compile};
use super::super::{Native, Scratch, direct_link, program};
use crate::{
    Sources,
    interpret::{self, Value},
};
use std::process::Command;
#[cfg(accord_shared_runtime)]
use std::time::Instant;

pub(super) fn native(source: &str) -> Native {
    program(&Sources::files(vec![("main.accord".into(), source.into())])).unwrap()
}

#[test]
fn overflow_stop() {
    // As in native::differential, enter below the proof gate only in
    // this test. The CLI must reject these unproved programs.
    for case in [
        "nested-too-deep",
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
        direct_link(
            &n,
            &crate::Solvers::from_env().unwrap(),
            "main.accord",
            &dir.0.join("main.obj"),
            &exe,
            cfg!(accord_shared_runtime),
        )
        .unwrap();
        let out = Command::new(exe).output().unwrap();
        assert_eq!(out.status.code(), Some(4), "{case}: {out:?}");
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("main.accord: {reason}\n")
        );
    }
}

#[cfg(accord_shared_runtime)]
#[test]
fn linked_timings() {
    let n = native(include_str!(
        "../../../tests/fixtures/fast_x64_multi.accord"
    ));
    let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
    let clang = Clang::from_env().unwrap();
    let exe = dir.0.join("main.exe");
    let obj = dir.0.join("main.obj");
    let ll = dir.0.join("main.ll");
    let mut samples = [vec![], vec![], vec![], vec![]];
    for round in 0..6 {
        for j in 0..4 {
            let i = (round + j) % 4;
            let start = Instant::now();
            if i < 2 {
                direct_link(
                    &n,
                    &crate::Solvers::from_env().unwrap(),
                    "main.accord",
                    &obj,
                    &exe,
                    i == 0,
                )
                .unwrap();
            } else {
                std::fs::write(&ll, n.emit("main.accord").unwrap()).unwrap();
                compile(
                    &clang,
                    &ll,
                    &exe,
                    &[if i == 2 { "-O0" } else { "-O2" }, "-fuse-ld=lld"],
                )
                .unwrap();
            }
            let ms = start.elapsed().as_secs_f64() * 1000.;
            if round > 0 {
                samples[i].push(ms);
            }
            let out = Command::new(&exe).output().unwrap();
            assert_eq!(out.status.code(), Some(21), "{out:?}");
            assert_eq!(out.stdout, "score=21".as_bytes());
            assert!(out.stderr.is_empty());
        }
    }
    println!(
        "E8 lower + emit + link, clang {}, lld-link, rotating order, one warmup",
        clang.version()
    );
    for (label, mut times) in [
        "fast_x64 + DLL",
        "fast_x64 + static",
        "clang -O0",
        "clang -O2",
    ]
    .into_iter()
    .zip(samples)
    {
        times.sort_by(f64::total_cmp);
        println!("{label}: median {:.3} ms, sorted ms {times:.3?}", times[2]);
    }
}

#[cfg(accord_shared_runtime)]
#[test]
fn fast_x64_exports() {
    let result = Command::new("llvm-readobj")
        .args(["--coff-exports", env!("ACCORD_RUNTIME_DLL")])
        .output()
        .unwrap();
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    let exports: std::collections::BTreeSet<_> = output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Name: accord_"))
        .collect();
    let mut expected = std::collections::BTreeSet::new();
    for file in std::fs::read_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../accord-runtime/src"),
    )
    .unwrap()
    {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let source = std::fs::read_to_string(path).unwrap();
            for (_, rest) in source
                .lines()
                .filter_map(|line| line.split_once(" fn accord_"))
            {
                expected.insert(rest.split_once('(').unwrap().0.to_owned());
            }
        }
    }
    assert!(expected.len() >= 61);
    assert_eq!(exports, expected.iter().map(String::as_str).collect());
    println!("verified {} runtime exports", exports.len());
}

#[test]
fn multi_function_faults() {
    let n = native(include_str!(
        "../../../tests/fixtures/fast_x64_multi.accord"
    ));
    let fs = super::reachable(&n, &crate::Solvers::from_env().unwrap()).unwrap();
    let mut image = super::build(&fs, false, Some(&n.program)).unwrap();
    let check = |image: &super::Image| super::decode(&fs, image, false, Some(&n.program));
    check(&image).unwrap();
    for at in 0..image.bytes.len() {
        image.bytes[at] ^= 1;
        assert!(check(&image).is_err(), "accepted code fault at {at}");
        image.bytes[at] ^= 1;
    }
    for i in 0..image.refs.len() {
        let saved = std::mem::replace(&mut image.refs[i].1, super::Reference::External("wrong"));
        assert!(check(&image).is_err(), "accepted relocation fault at {i}");
        image.refs[i].1 = saved;
    }
    println!(
        "rejected {} code faults and {} relocation substitutions across {} functions",
        image.bytes.len(),
        image.refs.len(),
        fs.len()
    );
}

pub(super) fn wc() -> Native {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/programs/wc");
    program(&crate::load(&root).unwrap()).unwrap()
}

#[test]
fn wc_translation() {
    let n = wc();
    let fs = super::reachable(&n, &crate::Solvers::from_env().unwrap()).unwrap();
    let mut image = super::build(&fs, false, Some(&n.program)).unwrap();
    let check = |image: &super::Image| super::decode(&fs, image, false, Some(&n.program));
    check(&image).unwrap();
    for &at in &image.entries {
        image.bytes[at] ^= 1;
        assert!(check(&image).is_err());
        image.bytes[at] ^= 1;
    }
}
