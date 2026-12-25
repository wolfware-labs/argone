//! Render four rounds of benchmark records as Markdown tables.

use std::fmt::Write;
use std::io::{self, Error, ErrorKind::InvalidData};

#[allow(
    clippy::duplicate_mod,
    reason = "the writers also check benchmark names"
)]
mod name;

fn record<'a, T>(groups: &mut Vec<(&'a str, Vec<T>)>, name: &'a str, sample: T) {
    if let Some((_, rounds)) = groups.iter_mut().find(|(key, _)| *key == name) {
        rounds.push(sample);
    } else {
        groups.push((name, vec![sample]));
    }
}

fn four<T>(name: &str, rounds: Vec<T>) -> io::Result<[T; 4]> {
    rounds
        .try_into()
        .map_err(|_| Error::new(InvalidData, format!("expected four rounds for {name}")))
}

fn equal_size_rounds(
    name: &str,
    field: &str,
    rounds: Vec<(u64, u64)>,
) -> io::Result<(u64, [u64; 4])> {
    let rounds = four(name, rounds)?;
    let size = rounds[0].0;
    if rounds.iter().any(|(n, _)| *n != size) {
        return Err(Error::new(
            InvalidData,
            format!("{field} changed for {name}"),
        ));
    }
    Ok((size, rounds.map(|(_, ns)| ns)))
}

fn sorted(mut warm: [u64; 3]) -> [u64; 3] {
    warm.sort_unstable();
    warm
}

fn first_and_warm<const N: usize>(
    [first, a, b, c]: [[u64; N]; 4],
) -> [(&'static str, [u64; N]); 2] {
    let median = std::array::from_fn(|i| sorted([a[i], b[i], c[i]])[1]);
    [("First", first), ("Warm median", median)]
}

fn latency_rounds(name: &str, events: &[(u64, u64)]) -> io::Result<[[u64; 4]; 4]> {
    let mut rounds = Vec::new();
    for round in events.chunk_by(|_, next| next.0 != 1) {
        let mut times = Vec::with_capacity(round.len());
        for (index, &(id, elapsed)) in round.iter().enumerate() {
            if id != index as u64 + 1 {
                return Err(Error::new(
                    InvalidData,
                    format!("events out of order for {name}"),
                ));
            }
            times.push(elapsed);
        }
        times.sort_unstable();
        let n = times.len();
        let a = times[(n - 1) / 2];
        let b = times[n / 2];
        let median = a + (b - a) / 2;
        let rank = n - n / 20;
        rounds.push([n as u64, median, times[rank - 1], times[n - 1]]);
    }
    four(name, rounds)
}

fn time(total: u64, count: u64) -> String {
    let mut value = total as f64 / count as f64;
    for unit in ["ns", "µs", "ms"] {
        let hundredths = (value * 100.0).round();
        if hundredths < 100_000.0 {
            return format!("{value:.2} {unit}");
        }
        value /= 1000.0;
    }
    format!("{value:.2} s")
}

/// Render four rounds per kind and name. The last three rounds are warm.
/// Event IDs restart at one each round. Timing counts and throughput
/// byte counts must stay the same across rounds. Empty input,
/// malformed lines or any violation of these rules return `InvalidData`.
pub(crate) fn render(records: &str) -> io::Result<String> {
    if records.is_empty() {
        return Err(Error::new(InvalidData, "line 1: no records"));
    }
    let mut timings = Vec::new();
    let mut memory = Vec::new();
    let mut latencies = Vec::new();
    let mut throughputs = Vec::new();
    for (index, line) in records.lines().enumerate() {
        let invalid = || Error::new(InvalidData, format!("invalid record on line {}", index + 1));
        let number = |field: &str| {
            if !field.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            field.parse::<u64>().map_err(|_| invalid())
        };
        let fields: Vec<_> = line.split('\t').collect();
        let ["v1", kind, name, values @ ..] = fields.as_slice() else {
            return Err(invalid());
        };
        name::check(name).map_err(|_| invalid())?;
        match (*kind, values) {
            ("timing", [count, total]) => {
                let count = number(count)?;
                if count == 0 {
                    return Err(invalid());
                }
                record(&mut timings, name, (count, number(total)?));
            }
            ("memory", [rss, pss, anon, file, shmem]) => record(
                &mut memory,
                name,
                [
                    number(rss)?,
                    number(pss)?,
                    number(anon)?,
                    number(file)?,
                    number(shmem)?,
                ],
            ),
            ("latency", [id, start, end]) => {
                let id = number(id)?;
                let start = number(start)?;
                let end = number(end)?;
                if id == 0 || end < start {
                    return Err(invalid());
                }
                record(&mut latencies, name, (id, end - start));
            }
            ("throughput", [bytes, ns]) => {
                let bytes = number(bytes)?;
                let ns = number(ns)?;
                if bytes == 0 || ns == 0 {
                    return Err(invalid());
                }
                record(&mut throughputs, name, (bytes, ns));
            }
            _ => return Err(invalid()),
        }
    }

    let mut output = "\
# Benchmark results

Generated by `cargo run --locked -p argone --example results -- <records.tsv>`. Do not edit.
"
    .to_owned();
    if !timings.is_empty() {
        output.push_str(
            "
| Operation | Count | First round | Warm median | Warm range |
|---|---|---|---|---|
",
        );
        for (name, rounds) in timings {
            let (count, [first, a, b, c]) = equal_size_rounds(name, "count", rounds)?;
            let [low, median, high] = sorted([a, b, c]).map(|total| time(total, count));
            writeln!(
                output,
                "| `{name}` | {count} | {} | {median} | {low} to {high} |",
                time(first, count)
            )
            .unwrap();
        }
    }
    if !memory.is_empty() {
        output.push_str(
            "
| Operation | Round | RSS | PSS | Anonymous PSS | File PSS | Shared-memory PSS |
|---|---|---|---|---|---|---|
",
        );
        for (name, rounds) in memory {
            for (label, values) in first_and_warm(four(name, rounds)?) {
                write!(output, "| `{name}` | {label} |").unwrap();
                for bytes in values {
                    write!(output, " {:.2} MB |", bytes as f64 / 1_000_000.0).unwrap();
                }
                output.push('\n');
            }
        }
    }
    if !latencies.is_empty() {
        output.push_str(
            "
| Operation | Round | Count | Median | 95th percentile | Longest |
|---|---|---|---|---|---|
",
        );
        for (name, events) in latencies {
            for (label, [count, median, p95, longest]) in
                first_and_warm(latency_rounds(name, &events)?)
            {
                writeln!(
                    output,
                    "| `{name}` | {label} | {count} | {} | {} | {} |",
                    time(median, 1),
                    time(p95, 1),
                    time(longest, 1)
                )
                .unwrap();
            }
        }
    }
    if !throughputs.is_empty() {
        output.push_str(
            "
| Operation | Bytes | First round | Warm median | Warm range |
|---|---|---|---|---|
",
        );
        for (name, rounds) in throughputs {
            let (bytes, [first, a, b, c]) = equal_size_rounds(name, "bytes", rounds)?;
            let mb = bytes as f64 / 1_000_000.0;
            let rate = |ns: u64| format!("{:.2} MB/s", bytes as f64 * 1000.0 / ns as f64);
            let [high, median, low] = sorted([a, b, c]).map(rate);
            writeln!(
                output,
                "| `{name}` | {mb:.2} MB | {} | {median} | {low} to {high} |",
                rate(first)
            )
            .unwrap();
        }
    }
    Ok(output)
}
