//! Whole-value host operations, delegating to [`accord_runtime::os`] so the
//! interpreter and native executables share one implementation.
use super::Value;

fn variant(ty: &str, tag: &str, fields: Vec<(String, Value)>) -> Value {
    Value::Variant(ty.into(), tag.into(), fields)
}

pub(super) fn bytes(values: &[Value]) -> Option<Vec<u8>> {
    values
        .iter()
        .map(|v| match v {
            Value::Int(i) => u8::try_from(*i).ok(),
            _ => None,
        })
        .collect()
}

/// A `WriteResult`: `Written`, or `WriteFailed` with why.
pub(super) fn write_result(written: Result<(), String>) -> Value {
    match written {
        Ok(()) => variant("WriteResult", "Written", vec![]),
        Err(message) => variant(
            "WriteResult",
            "WriteFailed",
            vec![("message".into(), Value::Text(message))],
        ),
    }
}

pub(super) fn call(name: &str, args: &[(String, Value)]) -> Option<Value> {
    use Value::{Int, List, Text};
    Some(match (name, args) {
        ("sha256", [(_, List(data))]) => Text(accord_runtime::os::sha256_hex(&bytes(data)?)),
        ("utf8", [(_, Text(text))]) => {
            Value::list(text.bytes().map(|b| Int(i128::from(b))).collect())
        }
        ("write_file", [(_, Text(path)), (_, List(data))]) => {
            write_result(accord_runtime::os::write_file(path, &bytes(data)?))
        }
        ("make_dir", [(_, Text(path))]) => variant(
            "Made",
            if accord_runtime::os::make_dir(path) {
                "Created"
            } else {
                "CreateFailed"
            },
            vec![],
        ),
        ("remove_dir", [(_, Text(path))]) => variant(
            "Removed",
            if accord_runtime::os::remove_dir(path) {
                "Deleted"
            } else {
                "DeleteFailed"
            },
            vec![],
        ),
        ("temp_dir", [(_, Text(prefix))]) => match accord_runtime::os::temp_dir(prefix) {
            Some(path) => variant("Temporary", "Ready", vec![("path".into(), Text(path))]),
            None => variant("Temporary", "TempFailed", vec![]),
        },
        ("list_dir", [(_, Text(path))]) => match accord_runtime::os::list_dir(path) {
            accord_runtime::os::Listing::Entries(names) => variant(
                "Listing",
                "Entries",
                vec![(
                    "names".into(),
                    Value::List(std::sync::Arc::new(
                        names.into_iter().map(Value::Text).collect(),
                    )),
                )],
            ),
            accord_runtime::os::Listing::Missing => variant("Listing", "Missing", vec![]),
            accord_runtime::os::Listing::Failed => variant("Listing", "ListFailed", vec![]),
        },
        (
            "run_process",
            [
                (_, Text(program)),
                (_, List(args)),
                (_, Text(cwd)),
                (_, Int(ms)),
            ],
        ) => {
            let args = args
                .iter()
                .map(|v| match v {
                    Text(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            match accord_runtime::os::run_process(program, &args, cwd, *ms) {
                accord_runtime::os::ProcessOutcome::Exited {
                    code,
                    output,
                    errors,
                } => variant(
                    "ProcessResult",
                    "Exited",
                    vec![
                        ("code".into(), Int(i128::from(code))),
                        ("output".into(), Text(output)),
                        ("errors".into(), Text(errors)),
                    ],
                ),
                accord_runtime::os::ProcessOutcome::LaunchFailed => {
                    variant("ProcessResult", "LaunchFailed", vec![])
                }
                accord_runtime::os::ProcessOutcome::TimedOut => {
                    variant("ProcessResult", "TimedOut", vec![])
                }
                accord_runtime::os::ProcessOutcome::DecodeFailed => {
                    variant("ProcessResult", "DecodeFailed", vec![])
                }
                accord_runtime::os::ProcessOutcome::CaptureFailed => {
                    variant("ProcessResult", "CaptureFailed", vec![])
                }
            }
        }
        _ => return None,
    })
}
