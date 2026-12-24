//! Write the tables beside a file of benchmark records.

use std::io::{self, Error, ErrorKind};
use std::path::PathBuf;
use std::{env, fs};

#[path = "../../../tools/bench/results.rs"]
mod results;

fn main() -> io::Result<()> {
    let mut args = env::args_os();
    let Some(input) = args.nth(1).map(PathBuf::from) else {
        return Err(Error::new(ErrorKind::InvalidInput, "expected a .tsv file"));
    };
    if input.extension().is_none_or(|ext| ext != "tsv") || args.next().is_some() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected one .tsv file",
        ));
    }
    let tables = results::render(&fs::read_to_string(&input)?)?;
    fs::write(input.with_extension("results.md"), tables)
}
