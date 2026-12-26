use artic_platform::StageTimes;
use std::io;
use std::ops::Range;
use std::time::Duration;

/// One input and the first frame that displayed its revision.
#[derive(Default, Debug)]
pub struct Row {
    /// Script event class, either key or wheel.
    pub kind: &'static str,
    /// Revision produced by this event.
    pub revision: u64,
    /// Host time just before dispatch.
    pub start: Duration,
    /// Host time just after frame submission.
    pub end: Duration,
    /// CPU stage durations for the frame.
    pub stages: StageTimes,
    /// Time waiting for the window image, excluded from the render stage.
    pub wait: Duration,
    /// GPU drawing time when the timer supplied a reading for this frame.
    pub gpu: Option<Duration>,
}

/// Inputs arrive in revision order. A single frame can complete several.
#[derive(Default)]
pub struct Pairs {
    rows: Vec<Row>,
    completed: usize,
    latest: Option<Range<usize>>,
}

impl Pairs {
    /// Record an edit or scroll with the revision it produced.
    pub fn pressed(&mut self, kind: &'static str, revision: u64, at: Duration) {
        self.rows.push(Row {
            kind,
            revision,
            start: at,
            ..Row::default()
        });
    }

    /// Return the rows that first appeared in this frame for stage accounting.
    pub fn submitted(&mut self, drawn: u64, at: Duration) -> &mut [Row] {
        let first = self.completed;
        for row in &mut self.rows[first..] {
            if row.revision > drawn {
                break;
            }
            row.end = at;
            self.completed += 1;
        }
        self.latest = Some(first..self.completed);
        &mut self.rows[first..self.completed]
    }

    /// Only the latest submitted frame can own the timer's reading, even on a redraw.
    pub fn gpu_time(&mut self, enabled: bool, reading: Option<Duration>) -> io::Result<()> {
        if let Some(range) = self.latest.take()
            && enabled
        {
            let time = reading.ok_or_else(|| io::Error::other("missing GPU time after a frame"))?;
            for row in &mut self.rows[range] {
                row.gpu = Some(time);
            }
        }
        Ok(())
    }

    /// Return the rows in input order if every revision appeared in a submitted frame.
    pub fn finish(self) -> io::Result<Vec<Row>> {
        if self.completed != self.rows.len() {
            return Err(io::Error::other("input never drawn"));
        }
        Ok(self.rows)
    }
}

/// Sort the times in nanoseconds and return the median, 95th percentile and maximum.
/// The benchmark supplies an even number of times, at least two.
pub fn summary(times: &mut [u128]) -> (u128, u128, u128) {
    times.sort_unstable();
    let n = times.len();
    let median = (times[n / 2 - 1] + times[n / 2]) / 2;
    let p95 = times[(95 * n).div_ceil(100) - 1];
    let max = times[n - 1];
    (median, p95, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_figures_of_500_times() {
        let mut times: Vec<_> = (0..500u128)
            .map(|i| {
                let k = (i * 7) % 500 + 1;
                k * k
            })
            .collect();
        assert_eq!(summary(&mut times), (62_750, 225_625, 250_000));
    }

    #[test]
    fn pairs_wait_for_their_revision() {
        let ms = Duration::from_millis;
        let mut pairs = Pairs::default();
        pairs.pressed("key", 1, ms(10));
        pairs.pressed("key", 2, ms(12));
        pairs.pressed("wheel", 3, ms(14));
        assert_eq!(pairs.submitted(2, ms(16)).len(), 2);
        assert!(pairs.submitted(2, ms(18)).is_empty());
        assert_eq!(pairs.submitted(3, ms(20)).len(), 1);
        let rows = pairs.finish().unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.kind, r.revision, r.start, r.end))
                .collect::<Vec<_>>(),
            [
                ("key", 1, ms(10), ms(16)),
                ("key", 2, ms(12), ms(16)),
                ("wheel", 3, ms(14), ms(20)),
            ]
        );
    }

    #[test]
    fn pairs_refuse_an_undrawn_input() {
        let mut pairs = Pairs::default();
        pairs.pressed("key", 1, Duration::ZERO);
        assert!(pairs.finish().is_err());
    }

    #[test]
    fn gpu_time_belongs_only_to_the_last_frame_since_the_last_read() {
        let ms = Duration::from_millis;
        let mut pairs = Pairs::default();
        pairs.pressed("key", 1, ms(1));
        pairs.submitted(1, ms(3));
        pairs.pressed("key", 2, ms(4));
        pairs.pressed("key", 3, ms(5));
        pairs.submitted(3, ms(7));
        pairs.gpu_time(true, Some(ms(2))).unwrap();
        pairs.gpu_time(true, None).unwrap();
        pairs.pressed("wheel", 4, ms(8));
        pairs.submitted(4, ms(9));
        pairs.submitted(4, ms(10));
        pairs.gpu_time(true, Some(ms(1))).unwrap();
        let rows = pairs.finish().unwrap();
        assert_eq!(
            rows.iter().map(|r| r.gpu).collect::<Vec<_>>(),
            [None, Some(ms(2)), Some(ms(2)), None]
        );
    }

    #[test]
    fn missing_gpu_time_fails_only_with_a_running_timer_and_a_frame() {
        let mut pairs = Pairs::default();
        pairs.submitted(0, Duration::ZERO);
        pairs.gpu_time(false, None).unwrap();
        pairs.submitted(0, Duration::ZERO);
        assert!(pairs.gpu_time(true, None).is_err());
    }
}
