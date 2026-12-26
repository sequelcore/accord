//! The language server behind `accord lsp`: what the compiler knows of the
//! files an editor has open, over the Language Server Protocol.

mod index;
mod position;
mod rpc;
mod server;
mod uri;

pub use server::{run_io, run_stdio};
