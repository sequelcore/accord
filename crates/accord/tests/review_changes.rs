//! Stage 17's whole-change acceptance cases on the three roadmap ports.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Revisions {
    original: PathBuf,
    edited: PathBuf,
}

impl Revisions {
    fn new(conformance: &Path, scratch: &Path, port: &str) -> Self {
        let folder = Path::new("programs").join(port);
        copy_sources(conformance, scratch, &folder);
        Self {
            original: conformance.join(&folder),
            edited: scratch.join(&folder),
        }
    }

    fn diff(&self, file: &str, before: &str, after: &str, case: &str) -> Output {
        let original = fs::read_to_string(self.original.join(file)).unwrap();
        let source = original.replace("\r\n", "\n");
        assert_ne!(before, after, "{case}: the edit must change the source");
        assert_eq!(
            source.matches(before).count(),
            1,
            "{case}: expected one edit location in {file}"
        );
        let path = self.edited.join(file);
        fs::write(&path, source.replace(before, after)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg("diff")
            .arg(&self.original)
            .arg(&self.edited)
            .arg("--json")
            .output()
            .expect("accord runs");
        // Each case compares one independent edit against the original port.
        fs::write(path, original).unwrap();
        output
    }
}

fn copy_sources(conformance: &Path, scratch: &Path, folder: &Path) {
    let target = scratch.join(folder);
    fs::create_dir_all(&target).unwrap();
    for entry in fs::read_dir(conformance.join(folder)).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "accord")
            || path.file_name().is_some_and(|name| name == "accord.toml")
        {
            fs::copy(&path, target.join(path.file_name().unwrap())).unwrap();
        }
    }
}

fn verdict(output: &Output, code: i32, expected: &str, case: &str) -> Value {
    assert_eq!(output.status.code(), Some(code), "{case}: {output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{case}: invalid diff report: {error}: {output:?}"));
    assert_eq!(report["verdict"], expected, "{case}: {report}");
    report
}

#[test]
fn reviews_whole_changes_to_the_roadmap_ports() {
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let conformance = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
    let scratch =
        std::env::temp_dir().join(format!("accord-review-changes-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let scratch = Scratch(scratch);

    let cedar = Revisions::new(&conformance, &scratch.0, "cedar");
    let axios = Revisions::new(&conformance, &scratch.0, "axios-retry");
    let guard = Revisions::new(&conformance, &scratch.0, "safety-net");
    // Preserve the paths in the guard's manifest and each imported package.
    for package in ["delete", "git", "hook", "shell", "text", "verdict"] {
        let folder = Path::new("packages/safety-net").join(package);
        copy_sources(&conformance, &scratch.0, &folder);
    }
    copy_sources(&conformance, &scratch.0, Path::new("packages/e2-data/json"));

    const RETRY_INTENT: &str = "    intent \"Retry unless the request was aborted, when no response came, or the response was a 429 or a server error.\"\n";
    for (port, file, case, before, after, function, witness) in [
        (
            &cedar,
            "partial-decision.accord",
            "Cedar no longer rules out allow on a satisfied forbid",
            concat!(
                "    ensures satisfied_forbid or (not satisfied_permit and not residual_permit) implies result == Deny\n",
                "    ensures result == Allow implies not satisfied_forbid and satisfied_permit and not residual_forbid\n",
            ),
            "",
            "partial_decision",
            "allows",
        ),
        (
            &axios,
            "retry.accord",
            "axios-retry rejects errors without an HTTP response",
            RETRY_INTENT,
            &format!("{RETRY_INTENT}    requires has_response\n"),
            "retryable_error",
            "rejects",
        ),
        (
            &axios,
            "retry.accord",
            "axios-retry leaves rate-limit handling open",
            RETRY_INTENT,
            &format!("{RETRY_INTENT}    open when status == 429\n"),
            "retryable_error",
            "opens",
        ),
        (
            &guard,
            "main.accord",
            "cc-safety-net gains permission to write files",
            "/ { stdin, input, env, stdout }",
            "/ { stdin, input, env, stdout, files_write }",
            "main",
            "effects",
        ),
    ] {
        let output = port.diff(file, before, after, case);
        let report = verdict(&output, 1, "weakened", case);
        assert!(
            report["functions"].as_array().unwrap().iter().any(|entry| {
                entry["name"] == function
                    && entry["change"] == "weaker"
                    && !entry["loosening"][witness].is_null()
            }),
            "{case}: missing {witness} witness for {function}: {report}"
        );
    }

    let case = "cc-safety-net loses an example of its option parsing";
    let output = guard.diff(
        "main.accord",
        "example option_width(\"--rcfile\") == 2\n",
        "",
        case,
    );
    let report = verdict(&output, 1, "weakened", case);
    assert!(
        report["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["name"] == "option_width" && entry["change"] == "removed" }),
        "{case}: {report}"
    );

    let case = "Cedar changes a decision's value outside Accord";
    let output = cedar.diff(
        "policy-set.accord",
        "pub enum Decision { Allow, Deny }",
        "pub enum Decision { Allow = \"granted\", Deny }",
        case,
    );
    let report = verdict(&output, 3, "undecided", case);
    assert!(
        report["functions"].as_array().unwrap().iter().any(|entry| {
            entry["name"] == "is_authorized" && entry["change"] == "signature_changed"
        }),
        "{case}: {report}"
    );

    let case = "Cedar's edited partial decision calls a nonexistent helper";
    let output = cedar.diff(
        "policy-set.accord",
        "    partial_decision(\n",
        "    missing_decision(\n",
        case,
    );
    assert_eq!(output.status.code(), Some(4), "{case}: {output:?}");
    assert!(output.stdout.is_empty(), "{case}: {output:?}");
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostic.contains("policy-set.accord:") && diagnostic.contains("missing_decision"),
        "{case}: {diagnostic}"
    );

    let mut false_positives = Vec::new();
    let mut undecided = Vec::new();
    for (port, file, case, before, after) in [
        (
            &cedar,
            "policy-set.accord",
            "Cedar clarifies a doc comment",
            "/// A concrete authorization decision.",
            "/// The final authorization decision after policy evaluation.",
        ),
        (
            &cedar,
            "partial-decision.accord",
            "Cedar commutes a conjunction in a postcondition",
            "    ensures result == Allow implies not satisfied_forbid and satisfied_permit and not residual_forbid",
            "    ensures result == Allow implies satisfied_permit and not satisfied_forbid and not residual_forbid",
        ),
        (
            &cedar,
            "policy-set.accord",
            "Cedar adds a concrete allow example",
            "example is_authorized(effects: [], evaluations: []) == Deny\n",
            "example is_authorized(effects: [], evaluations: []) == Deny\nexample is_authorized(effects: [Permit], evaluations: [Satisfied]) == Allow\n",
        ),
        (
            &cedar,
            "policy-set.accord",
            "Cedar reverses the sides of an equality",
            "    ensures result == (any k in indices(effects): effects[k] == effect and evaluations[k] == evaluation)",
            "    ensures (any k in indices(effects): effects[k] == effect and evaluations[k] == evaluation) == result",
        ),
        (
            &axios,
            "retry.accord",
            "axios-retry clarifies the safe-request intent",
            "intent \"Retry a safe request when its failure is retryable.\"",
            "intent \"Retry a failed GET, HEAD, or OPTIONS only when the error is retryable.\"",
        ),
        (
            &axios,
            "retry.accord",
            "axios-retry reorders named call arguments",
            "    method in [\"get\", \"head\", \"options\"] and retryable_error(code: code, has_response: has_response, status: status)",
            "    method in [\"get\", \"head\", \"options\"] and retryable_error(status: status, code: code, has_response: has_response)",
        ),
        (
            &axios,
            "retry.accord",
            "axios-retry documents the upper 5xx boundary",
            "example retryable_error(code: \"\", has_response: true, status: 503) == true\n",
            "example retryable_error(code: \"\", has_response: true, status: 503) == true\nexample retryable_error(code: \"\", has_response: true, status: 599) == true\n",
        ),
        (
            &guard,
            "main.accord",
            "cc-safety-net reorders effect permissions",
            "/ { stdin, input, env, stdout }",
            "/ { env, input, stdin, stdout }",
        ),
        (
            &guard,
            "main.accord",
            "cc-safety-net puts the ordinary environment case first",
            "if value == \"\" { fallback } else { value }",
            "if value != \"\" { value } else { fallback }",
        ),
        (
            &guard,
            "main.accord",
            "cc-safety-net adds an example at the byte boundary",
            "example low_bits(170) == 42\n",
            "example low_bits(170) == 42\nexample low_bits(255) == 127\n",
        ),
    ] {
        let output = port.diff(file, before, after, case);
        match output.status.code() {
            Some(0) => {
                verdict(&output, 0, "kept", case);
            }
            Some(1) => {
                verdict(&output, 1, "weakened", case);
                false_positives.push(case);
            }
            Some(3) => {
                verdict(&output, 3, "undecided", case);
                undecided.push(case);
            }
            _ => panic!("{case}: comparison failed: {output:?}"),
        }
    }
    assert!(
        false_positives.len() <= 1,
        "at most one of the ten harmless edits may be called weaker: {false_positives:?}"
    );
    eprintln!("Harmless edits called weaker: {false_positives:?}");
    eprintln!("Harmless edits left undecided: {undecided:?}");
}
