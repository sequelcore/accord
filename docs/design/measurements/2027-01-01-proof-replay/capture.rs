// Append this test to the solver module in a disposable source tree.
// Only the selected postcondition is saved. Its key must match the
// corresponding obligation in an unmodified compiler's receipt.
#[test]
fn capture_proof_inputs() {
    use crate::{check, identity, obligation, syntax};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::path::PathBuf::from(std::env::var_os("ACCORD_CAPTURE").unwrap());
    let solvers = Solvers::from_env().unwrap();
    for name in ["next", "fault", "list-equal"] {
        let path = match name {
            "list-equal" => root.join("conformance/cases/list-equal.accord"),
            _ => dir.join(format!("{name}.accord")),
        };
        let mut p = syntax::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        check::check(&mut p, &[]).unwrap();
        let units = identity::units(&p);
        assert_eq!(units.len(), 1);
        let mut posts = obligation::unit_obligations(&units[0].program)
            .into_iter()
            .filter(|o| matches!(o.claim, obligation::Claim::Ensures(_)));
        let post = posts.next().unwrap();
        assert!(posts.next().is_none());
        let query = solvers.script(&post.script);
        assert_eq!(query.0, post.script);
        std::fs::write(dir.join(format!("{name}.smt2")), &query.0).unwrap();
    }
}
