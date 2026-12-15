//! Private interface to the playground worker. One fresh instance per file.
//! Only solver transport changes. Parsing replies, settling disagreements,
//! replaying witnesses and emitting the receipt stay in Accord.
use super::{Answer, Solvers, parse_answer};
use crate::{receipt, verify};

#[link(wasm_import_module = "playground")]
unsafe extern "C" {
    fn read_source(dest: *mut u8, size: usize);
    fn write_output(data: *const u8, size: usize);
    fn write_standing(data: *const u8, size: usize);
    fn solve(
        solver: u32,
        script: *const u8,
        size: usize,
        reply: *mut u8,
        capacity: usize,
        milliseconds: u32,
        units: u32,
    ) -> usize;
}

fn report_standing(standing: crate::Standing) {
    let name = standing.name();
    // SAFETY: the worker reads this static string synchronously.
    unsafe { write_standing(name.as_ptr(), name.len()) };
}

fn with_source(size: usize, run: impl FnOnce(&str) -> String) {
    if size == 0 || size > 16 * 1024 {
        return;
    }
    let mut source = vec![0; size];
    // SAFETY: the worker copies exactly size bytes into this live allocation.
    unsafe { read_source(source.as_mut_ptr(), size) };
    let Ok(source) = str::from_utf8(&source) else {
        return;
    };
    let json = run(source);
    // SAFETY: the host reads the JSON synchronously, before it is dropped.
    unsafe { write_output(json.as_ptr(), json.len()) };
}

#[unsafe(no_mangle)]
extern "C" fn analyze_file(size: usize) {
    with_source(size, |source| {
        let mut index = serde_json::Map::new();
        for (name, decl) in crate::syntax::analysis::functions(source) {
            index.insert(
                name,
                serde_json::json!({
                    "signature": decl.signature, "intent": decl.intent,
                    "line": decl.line, "occurrences": decl.occurrences,
                }),
            );
        }
        serde_json::Value::Object(index).to_string()
    });
}

#[unsafe(no_mangle)]
extern "C" fn check_file(size: usize) {
    with_source(size, |source| {
        let mut solvers = Solvers::new("z3".into(), "cvc5".into()).with_mutation();
        solvers.on_strength = Some(report_standing);
        match verify(source, &solvers) {
            Ok(report) => receipt::json(&report, "play.accord"),
            Err(error) => receipt::rejection(&error, "play.accord"),
        }
    });
}

pub(super) fn answers(solvers: &Solvers, script: &str, params: &[String]) -> (Answer, Answer) {
    let query = |solver, units: u64| {
        let mut reply = vec![0; 1 << 20];
        // SAFETY: solve reads only this script and writes at most capacity
        // bytes, synchronously. A transport failure aborts the worker.
        let n = unsafe {
            solve(
                solver,
                script.as_ptr(),
                script.len(),
                reply.as_mut_ptr(),
                reply.len(),
                solvers.timeout.as_millis().clamp(1, u32::MAX.into()) as u32,
                units.min(u32::MAX.into()) as u32,
            )
        };
        match reply.get(..n).and_then(|bytes| str::from_utf8(bytes).ok()) {
            Some(output) => parse_answer(output, params),
            None => Answer::Unknown("invalid browser solver reply".into()),
        }
    };
    (query(0, solvers.z3_units), query(1, solvers.cvc5_units))
}
