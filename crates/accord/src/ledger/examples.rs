//! A pass has no variable payload. Authenticate the exact marker for this
//! replay key, so even a valid marker copied from another key is a miss.

use super::{Ledger, ct_eq, digest, hex_encode, hmac_sha256};
use crate::Run;

const DOMAIN: &str = "example-pass-v1";
const ENGINE: &str = "accord-interpreter-v1";

impl Ledger {
    pub(crate) fn example_run(&self, replay: &str, execute: impl FnOnce() -> Run) -> Run {
        let key = digest(&[DOMAIN, &self.compiler, ENGINE, replay]);
        let root = self.dir.with_file_name("examples");
        let mac = hmac_sha256(&self.secret, format!("{DOMAIN}\n{key}").as_bytes());
        let signed = serde_json::json!({ "mac": hex_encode(&mac) }).to_string();
        let valid = |bytes: &[u8]| ct_eq(bytes, signed.as_bytes());
        if Self::read(&root, &key).as_deref().is_some_and(valid) {
            return Run::Passed;
        }
        let run = execute();
        if run == Run::Passed {
            let path = Self::entry_path(&root, &key);
            self.write(&root, &path, &signed, valid);
        }
        run
    }
}
