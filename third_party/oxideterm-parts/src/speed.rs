// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const SPEED_WINDOW: Duration = Duration::from_secs(2); // Smooth bursts from parallel file workers.
const SPEED_SAMPLE_INTERVAL: Duration = Duration::from_millis(100); // Keep rolling history bounded at high event rates.

/// Speed of a transfer over the last moments, for one file or for a folder.
#[derive(Debug, Default)]
pub struct RollingSpeed {
    transferred_bytes: u64,
    speed_samples: VecDeque<(Instant, u64)>,
}

impl RollingSpeed {
    /// Bytes per second after `transferred_bytes` in all have been moved.
    pub fn update(&mut self, transferred_bytes: u64) -> u64 {
        self.update_at(transferred_bytes, Instant::now())
    }

    fn update_at(&mut self, transferred_bytes: u64, now: Instant) -> u64 {
        if transferred_bytes < self.transferred_bytes {
            // A restarted file can make the aggregate counter move backwards.
            self.speed_samples.clear();
        }
        self.transferred_bytes = transferred_bytes;
        self.aggregate_speed(now)
    }

    fn aggregate_speed(&mut self, now: Instant) -> u64 {
        let window_start = now.checked_sub(SPEED_WINDOW);
        while self.speed_samples.len() > 1
            && window_start.is_some_and(|window_start| {
                self.speed_samples
                    .get(1)
                    .is_some_and(|(sampled_at, _)| *sampled_at <= window_start)
            })
        {
            self.speed_samples.pop_front();
        }

        let speed = self
            .speed_samples
            .front()
            .and_then(|(sampled_at, sampled_bytes)| {
                now.checked_duration_since(*sampled_at)
                    .map(|elapsed| (elapsed, *sampled_bytes))
            })
            .filter(|(elapsed, _)| !elapsed.is_zero())
            .map(|(elapsed, sampled_bytes)| {
                (self.transferred_bytes.saturating_sub(sampled_bytes) as f64
                    / elapsed.as_secs_f64()) as u64
            })
            .unwrap_or(0);

        let should_sample = self.speed_samples.back().is_none_or(|(sampled_at, _)| {
            now.checked_duration_since(*sampled_at)
                .is_some_and(|elapsed| elapsed >= SPEED_SAMPLE_INTERVAL)
        });
        if should_sample {
            self.speed_samples.push_back((now, self.transferred_bytes));
        }

        speed
    }
}

/// Seconds until the rest is moved.
pub fn eta_seconds(transferred_bytes: u64, total_bytes: u64, speed: u64) -> Option<u64> {
    (speed > 0 && total_bytes > transferred_bytes).then(|| (total_bytes - transferred_bytes).div_ceil(speed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_uses_only_the_rolling_window() {
        let started_at = Instant::now();
        let mut speed = RollingSpeed::default();
        assert_eq!(speed.update_at(0, started_at), 0);
        speed.update_at(100, started_at + Duration::from_secs(1));
        let recent = speed.update_at(500, started_at + Duration::from_secs(3));
        assert_eq!(recent, 200);
        assert_eq!(eta_seconds(500, 1_000, recent), Some(3));
    }

    #[test]
    fn speed_resets_when_bytes_move_backwards() {
        let started_at = Instant::now();
        let mut speed = RollingSpeed::default();
        speed.update_at(500, started_at);
        assert_eq!(speed.update_at(700, started_at + Duration::from_secs(1)), 200);
        assert_eq!(speed.update_at(200, started_at + Duration::from_secs(2)), 0);
        assert_eq!(eta_seconds(200, 1_000, 0), None);
    }
}
