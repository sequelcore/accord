//! The receipt: one check's report, as text for people and as JSON for
//! agents. Both carry the same record. The JSON schema is documented in
//! `docs/receipt-json.md`; it is versioned and may change until the first release.

mod diagnostics;
mod json;
mod review;
mod text;

pub use json::{NativeOutput, json, native_json, rejection};
pub use text::text;

use crate::Standing;

/// A count of explored states, as prose: "1 state", "4 states".
pub(crate) fn states(count: usize) -> String {
    if count == 1 {
        "1 state".to_string()
    } else {
        format!("{count} states")
    }
}

/// The receipt schema's version.
pub const VERSION: u32 = 19;

impl Standing {
    /// The standing's name, as the receipt writes it.
    pub fn name(self) -> &'static str {
        match self {
            Standing::Verified => "verified",
            Standing::NoPostcondition => "no_postcondition",
            Standing::Incomplete => "incomplete",
            Standing::Failed => "failed",
            Standing::Unverified => "unverified",
        }
    }
}
