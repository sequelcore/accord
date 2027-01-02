//! A pull request that changes only documentation skips most tests. A page that
//! a skipped test reads must count as code in `scope.yml`, or a change to the
//! page could break that test on `main`.

use std::fs;
use std::path::Path;

/// Finds pages named whole in quotes, as `include_str!` and the E2 check name
/// them. `scope.yml` lists by hand the folders whose pages are named in parts.
#[test]
fn pages_read_by_skipped_tests_count_as_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scope = fs::read_to_string(root.join(".github/workflows/scope.yml")).expect("readable");
    // The first rule that makes a change code comes before the one for pages.
    let code: Vec<&str> = scope
        .lines()
        .take_while(|line| !line.contains("docs_only=true"))
        .find_map(|line| line.trim().strip_suffix(") docs_only=false; break ;;"))
        .expect("a rule for code before the documentation rule")
        .split('|')
        .collect();
    // E2 constructs paths inside both folders, so a quoted filename search
    // alone cannot tell whether the workflow covers them.
    for folder in [
        "docs/design/e2-human-review/*",
        "docs/design/stage-7-review/*",
    ] {
        assert!(code.contains(&folder), "missing code pattern {folder}");
    }
    let (mut found, mut missing) = (0, Vec::new());
    let mut folders: Vec<_> = ["crates", "scripts", "conformance/programs"]
        .map(|folder| root.join(folder))
        .into();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder") {
            let entry = entry.expect("an entry");
            let path = entry.path();
            if entry.file_type().expect("a file type").is_dir() {
                if !path.ends_with("node_modules") {
                    folders.push(path);
                }
                continue;
            }
            let source = path
                .extension()
                .is_some_and(|e| e == "rs" || e == "mjs" || e == "accord");
            // The documentation job runs this one.
            if !source || path.ends_with("tests/documentation.rs") {
                continue;
            }
            let text = fs::read_to_string(&path).expect("UTF-8");
            for quoted in text.split('"') {
                let page = quoted.trim_start_matches("../");
                let from_root = page != quoted || page.starts_with("docs/");
                if from_root && page.ends_with(".md") && root.join(page).is_file() {
                    found += 1;
                    if !code.iter().any(|pattern| {
                        *pattern == page
                            || pattern
                                .strip_suffix('*')
                                .is_some_and(|p| page.starts_with(p))
                    }) {
                        missing.push(format!("{page}, read by {}", path.display()));
                    }
                }
            }
        }
    }
    assert!(found > 0, "no page found, so this test finds nothing");
    assert!(missing.is_empty(), "missing code patterns: {missing:#?}");
}
