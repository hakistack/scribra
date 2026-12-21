//! Regenerates `tests/differential/golden.jsonl` by running every
//! differential case through the reference-engine oracle.
//!
//! ```text
//! SCRIBRA_ORACLE=/path/to/scriban-oracle cargo run -p scribra-tests --bin differential-golden
//! ```

use scribra_tests::differential::{all_cases, run_oracle, write_golden};

fn main() {
    let Ok(oracle) = std::env::var("SCRIBRA_ORACLE") else {
        eprintln!("set SCRIBRA_ORACLE to the oracle executable (see tools/scriban-oracle)");
        std::process::exit(2);
    };
    let cases = all_cases();
    match run_oracle(&oracle, &cases) {
        Ok(golden) => {
            if let Err(e) = write_golden(&golden) {
                eprintln!("cannot write golden file: {e}");
                std::process::exit(1);
            }
            println!("wrote {} reference results", golden.len());
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
