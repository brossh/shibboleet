//! How many connections a large file is worth. On a long line one connection
//! uses only a part of the bandwidth; on a short one more of them only cost.

use std::time::Duration;

use tokio::time::Instant;

/// A number of connections is measured at least so long, after half of that for getting going.
const WINDOW: Duration = Duration::from_millis(200);
/// So much faster it has to be with more connections.
const BETTER: f64 = 1.1;
/// After more were of no use, the next try is so much later.
const CONTENT: Duration = Duration::from_secs(15);

/// Asks for more connections as long as the file comes faster for it, and gives
/// up the ones that brought nothing.
#[derive(Debug, Default)]
pub(crate) struct Ramp {
    /// How many were best, and how fast they were, in bytes a second.
    best: Option<(usize, f64)>,
    content: Option<Instant>,
    /// Whether the connections got going already, and what had come at what time.
    mark: Option<(bool, Instant, u64)>,
}

impl Ramp {
    pub fn best(&self) -> Option<(usize, f64)> { self.best }

    /// Something disturbed the measurement, for example a connection that broke.
    pub fn interrupt(&mut self, now: Instant) { (self.mark, self.content) = (None, Some(now)); }

    /// Is told again and again how much has come while all of the `count`
    /// connections are at work. Returns now and then how many there should be.
    pub fn measure(&mut self, count: usize, received: u64, round_trip: Duration, now: Instant) -> Option<usize> {
        let window = WINDOW.max(round_trip * 8);
        let Some((going, since, before)) = self.mark else {
            self.mark = Some((false, now, received));
            return None;
        };
        let time = now - since;
        if time < window / 4 { return None; }
        let rate = (received - before) as f64 / time.as_secs_f64();
        let wanted = match self.best {
            // Half of what could be gained at best is enough to be sure, although the new ones are not at their full speed yet.
            Some((best, fastest)) if count > best && rate > fastest * (1.0 + (count as f64 / best as f64 - 1.0) / 2.0).max(BETTER) => {
                self.best = Some((count, rate.max(fastest * 0.9 * count as f64 / best as f64)));
                count * 2
            }
            _ if !going => {
                if time >= window / 2 { self.mark = Some((true, now, received)); }
                return None;
            }
            _ if time < window => return None,
            Some((best, fastest)) if count > best && rate <= fastest * BETTER => {
                self.content = Some(now);
                best
            }
            Some((best, _)) if count <= best => {
                self.best = Some((count, rate));
                if self.content.is_none_or(|since| now - since >= CONTENT) { count + 1 } else { count }
            }
            _ => {
                self.best = Some((count, rate));
                count * 2
            }
        };
        self.mark = None;
        Some(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies for some seconds over a line where one connection gets `one` bytes
    /// a second and all together `all`. A new one takes a while to get going.
    fn copy(one: f64, all: f64, round_trip: Duration, seconds: u32) -> (Vec<usize>, usize) {
        let (mut ramp, begun, step) = (Ramp::default(), Instant::now(), Duration::from_millis(50));
        let (mut ages, mut received, mut counts) = (vec![0.0], 0.0, vec![1]);
        for tick in 1..seconds * 20 {
            let speeds: f64 = ages.iter().map(|age: &f64| one * (age / 6.0).min(1.0)).sum();
            received += speeds.min(all) * step.as_secs_f64();
            for age in &mut ages { *age += step.as_secs_f64() / round_trip.as_secs_f64(); }
            let Some(wanted) = ramp.measure(ages.len(), received as u64, round_trip, begun + step * tick) else { continue };
            let wanted = wanted.min(8);
            if wanted != ages.len() { counts.push(wanted); }
            ages.resize(wanted, 0.0);
        }
        (counts, ages.len())
    }

    #[test]
    fn connections_are_added_as_long_as_they_bring_something() {
        let far = Duration::from_millis(80);
        assert_eq!(copy(5e6, 1e9, far, 10), (vec![1, 2, 4, 8], 8));
        assert_eq!(copy(5e6, 1e9, Duration::from_millis(5), 10), (vec![1, 2, 4, 8], 8));
        // Three would do, four are not less.
        let (counts, last) = copy(5e6, 15e6, far, 10);
        assert_eq!((&counts[..5], last), (&[1, 2, 4, 8, 4][..], 4), "{counts:?}");
    }

    #[test]
    fn a_line_that_one_connection_fills_gets_no_second_one_for_long() {
        let (counts, last) = copy(10e6, 10e6, Duration::from_millis(30), 14);
        assert_eq!((counts, last), (vec![1, 2, 1], 1));
        // Much later it is tried once more, because lines change.
        assert_eq!(copy(10e6, 10e6, Duration::from_millis(30), 18).0, [1, 2, 1, 2, 1]);
    }

    #[test]
    fn the_start_of_the_first_connection_is_not_taken_for_a_gain() {
        // It gets going for a second while the line is full with it alone.
        let (counts, _) = copy(20e6, 20e6, Duration::from_millis(160), 12);
        assert_eq!(counts, [1, 2, 1]);
    }
}
