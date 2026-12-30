use super::super::windows::{native, wc};
use super::{Generation, Image, RamRunner, Verified, load};
use crate::{
    Solvers,
    native::{Clang, Scratch, compile, direct_link},
};
use std::{
    cell::Cell,
    process::Command,
    sync::{Arc, mpsc},
    time::Instant,
};

thread_local! {
    pub(super) static ALLOCATIONS:Cell<usize>=const{Cell::new(0)};
    static CORRUPT:Cell<bool>=const{Cell::new(false)};
}
pub(super) fn inject(mut image: Image) -> Image {
    if CORRUPT.replace(false) {
        image.bytes[0] ^= 1;
    }
    image
}

#[repr(C)]
#[derive(Default)]
struct Region {
    base: usize,
    allocation: usize,
    initial: u32,
    partition: u16,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(address: usize, info: &mut Region, len: usize) -> usize;
    fn RtlLookupFunctionEntry(pc: usize, base: &mut usize, history: usize) -> usize;
}

pub(super) fn protection(base: usize, len: usize, expected: u32) {
    let mut region = Region::default();
    // SAFETY: Windows fills the repr(C) MEMORY_BASIC_INFORMATION.
    assert_eq!(
        unsafe { VirtualQuery(base, &mut region, size_of::<Region>()) },
        size_of::<Region>()
    );
    assert_eq!(region.base, base);
    assert_eq!(region.size, len);
    assert_eq!(region.initial, super::RW);
    assert_eq!(region.protect, expected);
}

const OVERFLOW: &str =
    include_str!("../../../../../../conformance/native/overflow-add-i32/main.accord");
const DEPTH: &str =
    include_str!("../../../../../../conformance/native/nested-too-deep/main.accord");

#[test]
fn publication_gates() {
    let solvers = Solvers::from_env().unwrap();
    let runner = RamRunner::default();
    let n = native("fn main(args: List<Text>) -> i32 { 42 }");
    let good = Verified::check(&n, &solvers).unwrap();
    let current = runner.publish(&good, &solvers).unwrap();
    let mut base = 0;
    // SAFETY: the pinned image and the output parameter are live.
    let table = unsafe { RtlLookupFunctionEntry(current.mapping.base, &mut base, 0) };
    assert_eq!(Some(table), current.mapping.table);
    assert_eq!(base, current.mapping.base);
    let before = ALLOCATIONS.get();
    assert!(Verified::check(&native(OVERFLOW), &solvers).is_err());
    CORRUPT.set(true);
    assert!(runner.publish(&good, &solvers).is_err());
    assert!(!CORRUPT.get());
    assert_eq!(ALLOCATIONS.get(), before);
    assert!(Arc::ptr_eq(
        &current,
        runner.0.lock().unwrap().as_ref().unwrap()
    ));
    assert_eq!(current.execute(&[]), Ok(42));
}

#[test]
fn thousand_edits() {
    let solvers = Solvers::from_env().unwrap();
    // A deliberately refuted fixture exercises the lower boundary alone.
    // It has no Verified token and can never be passed to publish.
    let bad = native(OVERFLOW);
    assert!(Verified::check(&bad, &solvers).is_err());
    let overflow = Generation {
        mapping: load(&bad, &solvers).unwrap(),
        _stamp: Arc::from([]),
    };
    let deep = native(DEPTH);
    let depth = Verified::check(&deep, &solvers).unwrap();
    let runner = RamRunner::default();
    let mut images = Vec::new();
    std::thread::scope(|scope| {
        // An unsynchronized reader also races the actual swap. The caller and
        // callee encode the same edit independently. A mismatch returns 255.
        let (finish, done) = mpsc::channel::<()>();
        let table = &runner;
        let racing = scope.spawn(move || {
            let mut runs = 0;
            while matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let pin = table.0.lock().unwrap().clone();
                if let Some(image) = pin {
                    match image.execute(&[]) {
                        Ok(code) => assert!(code < 251),
                        Err(reason) => assert!(reason.contains("more than 1000 calls"), "{reason}"),
                    }
                    runs += 1;
                }
                std::thread::yield_now();
            }
            runs
        });
        let mut workers = Vec::new();
        for _ in 0..2 {
            let (jobs, receive) = mpsc::sync_channel::<(usize, Arc<[String]>)>(0);
            let (pinned, ack) = mpsc::sync_channel(0);
            let (resume, ready) = mpsc::sync_channel(0);
            let table = &runner;
            let trap = &overflow;
            scope.spawn(move || {
                while let Ok((edit, stamp)) = receive.recv() {
                    let image = table.0.lock().unwrap().as_ref().unwrap().clone();
                    assert_eq!(image._stamp, stamp);
                    pinned.send(()).unwrap();
                    // Force retirement before execution, including deep unwinds.
                    ready.recv().unwrap();
                    if edit % 20 == 0 {
                        let reason = image.execute(&[]).unwrap_err();
                        assert!(reason.contains("more than 1000 calls"), "{reason}");
                    } else {
                        assert_eq!(image.execute(&[]), Ok((edit % 251) as u8));
                    }
                    let reason = trap.execute(&[]).unwrap_err();
                    assert!(reason.contains("overflow"), "{reason}");
                }
            });
            workers.push((jobs, ack, resume));
        }
        for edit in 0..1000 {
            let generation = if edit % 20 == 0 {
                runner.publish(&depth, &solvers).unwrap()
            } else {
                let n = native(&format!(
                    "fn tag(args: List<Text>) -> i32 {{ {edit} }}
                     fn main(args: List<Text>) -> i32 {{
                         if tag(args) == {edit} {{ {} }} else {{ 255 }}
                     }}",
                    edit % 251
                ));
                runner
                    .publish(&Verified::check(&n, &solvers).unwrap(), &solvers)
                    .unwrap()
            };
            images.push(Arc::downgrade(&generation));
            for (_, _, resume) in &workers {
                if edit > 0 {
                    resume.send(()).unwrap();
                }
            }
            for (jobs, _, _) in &workers {
                jobs.send((edit, generation._stamp.clone())).unwrap();
            }
            for (_, ack, _) in &workers {
                ack.recv().unwrap();
            }
        }
        for (_, _, resume) in workers {
            resume.send(()).unwrap();
        }
        finish.send(()).unwrap();
        let runs = racing.join().unwrap();
        assert!(runs > 0);
        println!("{runs} additional executions racing publication");
    });
    let live = runner.0.lock().unwrap().as_ref().unwrap().mapping.size;
    let retained: usize = images
        .iter()
        .filter_map(|i| i.upgrade())
        .map(|i| i.mapping.size)
        .sum();
    assert_eq!(retained, live);
    drop(runner);
    assert!(images.iter().all(|i| i.upgrade().is_none()));
    println!(
        "1000 publications, 1900 tagged returns, 100 depth and 2000 overflow unwinds; {retained}/{live} image bytes after drain, 0 after drop"
    );
}

#[test]
#[ignore = "release measurement, 88 builds"]
fn wc_latency() {
    let n = wc();
    let solvers = Solvers::from_env().unwrap().with_shared_ledger();
    let verified = Verified::check(&n, &solvers).unwrap();
    let runner = RamRunner::default();
    let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
    let exe = dir.0.join("wc.exe");
    let obj = dir.0.join("wc.obj");
    let ll = dir.0.join("wc.ll");
    let file = dir.0.join("input.txt");
    std::fs::write(&file, b"hello world\n").unwrap();
    let args = ["-l".to_string(), file.display().to_string()];
    let clang = Clang::from_env().unwrap();
    let mut samples = [vec![], vec![], vec![], vec![]];
    for round in 0..22 {
        for step in 0..4 {
            let i = (round + step) % 4;
            let start = Instant::now();
            let gen_pin = match i {
                0 => Some(runner.publish(&verified, &solvers).unwrap()),
                1 => {
                    direct_link(&n, &solvers, "wc", &obj, &exe, true).unwrap();
                    None
                }
                _ => {
                    std::fs::write(&ll, n.emit_with("wc", Some(&solvers), None).unwrap()).unwrap();
                    compile(
                        &clang,
                        &ll,
                        &exe,
                        &[if i == 2 { "-O0" } else { "-O2" }, "-fuse-ld=lld"],
                    )
                    .unwrap();
                    None
                }
            };
            let ms = start.elapsed().as_secs_f64() * 1000.;
            if round >= 2 {
                samples[i].push(ms);
            }
            if let Some(image) = gen_pin {
                assert_eq!(image.execute(&args), Ok(0));
            } else {
                let out = Command::new(&exe).args(&args).output().unwrap();
                assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
                assert_eq!(out.stdout, format!("1 {}\n", args[1]).as_bytes());
            }
        }
    }
    for (label, mut ms) in ["RAM", "COFF", "clang -O0", "clang -O2"]
        .into_iter()
        .zip(samples)
    {
        println!("{label} samples ms {ms:.6?}");
        ms.sort_by(f64::total_cmp);
        println!(
            "{label} median {:.6} p95 {:.6} min {:.6} max {:.6}",
            (ms[9] + ms[10]) / 2.,
            ms[18],
            ms[0],
            ms[19]
        );
    }
    // Separate diagnostic outside the measured rounds.
    let start = Instant::now();
    let fs = super::reachable(&n, &solvers).unwrap();
    let lowered = start.elapsed();
    let image = super::build(&fs, false, Some(&n.program)).unwrap();
    let emitted = start.elapsed();
    super::decode(&fs, &image, false, Some(&n.program)).unwrap();
    let decoded = start.elapsed();
    let _mapping = super::install(image).unwrap();
    println!(
        "Diagnostic only: lower and validate {lowered:?}, emit {:?}, decode {:?}, install {:?}",
        emitted - lowered,
        decoded - emitted,
        start.elapsed() - decoded
    );
}
