use std::process::ExitCode;

use accord::native::{ProbeOutcome, probe};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = std::thread::Builder::new()
        .stack_size(accord::STACK)
        .spawn(move || probe(&args))
        .map_err(|e| e.to_string())
        .and_then(|h| h.join().map_err(|_| "the probe panicked".to_string()));
    match outcome {
        Ok(ProbeOutcome::Answer(text)) => {
            print!("{text}");
            if !text.ends_with('\n') && !text.contains('\n') {
                println!();
            }
            ExitCode::SUCCESS
        }
        Ok(ProbeOutcome::Unsupported(reason)) => {
            println!("unsupported");
            eprintln!("{reason}");
            ExitCode::from(2)
        }
        Ok(ProbeOutcome::Fail(reason)) | Err(reason) => {
            println!("fail");
            eprintln!("{reason}");
            ExitCode::from(1)
        }
    }
}
