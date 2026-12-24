//! Write the tables beside a file of benchmark records.

use std::io::{self, Error, ErrorKind};
use std::path::PathBuf;
use std::{env, fs};

#[path = "../../../tools/bench/results.rs"]
mod results;

fn main() -> io::Result<()> {
    let mut args = env::args_os();
    let input = args
        .nth(1)
        .map(PathBuf::from)
        .filter(|path| path.extension().is_some_and(|ext| ext == "tsv"));
    let (Some(input), None) = (input, args.next()) else {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected one .tsv file",
        ));
    };
    let tables = results::render(&fs::read_to_string(&input)?)?;
    fs::write(input.with_extension("results.md"), tables)
}
