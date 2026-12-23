//! Sample process memory on Linux and write benchmark records.

use std::fs::File;
use std::io::{self, Error, ErrorKind, Read, Write};

#[allow(
    clippy::duplicate_mod,
    reason = "a target can include the timer and the memory probe"
)]
mod name;

const MAX_BYTES: usize = 64 * 1024;

/// Memory totals for one process. All fields are in bytes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Memory {
    pub(crate) rss: u64,
    pub(crate) pss: u64,
    pub(crate) anon: u64,
    pub(crate) file: u64,
    pub(crate) shmem: u64,
}

impl Memory {
    /// Write the name followed by RSS, PSS, anonymous PSS, file PSS and shared-memory PSS.
    /// Use 1 to 64 ASCII letters, digits, dots, underscores or hyphens for the name.
    pub(crate) fn write_record(&self, mut output: impl Write, name: &str) -> io::Result<()> {
        name::check(name)?;
        writeln!(
            output,
            "v1\tmemory\t{name}\t{}\t{}\t{}\t{}\t{}",
            self.rss, self.pss, self.anon, self.file, self.shmem
        )?;
        output.flush()
    }
}

pub(crate) fn parse_rollup(bytes: &[u8]) -> io::Result<Memory> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "smaps_rollup too large"));
    }
    let text = str::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
    let field = |key: &str| {
        let invalid = || {
            Error::new(
                ErrorKind::InvalidData,
                format!("invalid smaps_rollup field {key}"),
            )
        };
        let mut values = text
            .lines()
            .filter_map(|line| line.trim_ascii().strip_prefix(key));
        let mut words = values.next().ok_or_else(invalid)?.split_ascii_whitespace();
        let number = words.next().ok_or_else(invalid)?;
        if !number.bytes().all(|b| b.is_ascii_digit())
            || words.next() != Some("kB")
            || words.next().is_some()
            || values.next().is_some()
        {
            return Err(invalid());
        }
        number
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(1024))
            .ok_or_else(invalid)
    };

    let sample = Memory {
        rss: field("Rss:")?,
        pss: field("Pss:")?,
        anon: field("Pss_Anon:")?,
        file: field("Pss_File:")?,
        shmem: field("Pss_Shmem:")?,
    };
    if sample.pss == 0 || sample.pss > sample.rss {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "invalid PSS or RSS total",
        ));
    }
    Ok(sample)
}

/// Read only the calling process's memory. Return `Unsupported` outside Linux.
pub(crate) fn snapshot() -> io::Result<Memory> {
    if !cfg!(target_os = "linux") {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "memory sampling requires Linux",
        ));
    }

    let mut bytes = Vec::new();
    File::open("/proc/self/smaps_rollup")?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    parse_rollup(&bytes)
}
