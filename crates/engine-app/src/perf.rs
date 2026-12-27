//! Frame/simulation performance tracking (app-only; never enters sim state).

use std::collections::VecDeque;

/// Rolling window of samples with cheap summary statistics.
#[derive(Clone, Debug)]
pub struct RollingStats {
    capacity: usize,
    samples: VecDeque<f32>,
}

impl RollingStats {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            samples: VecDeque::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, value: f32) {
        let value = if value.is_finite() { value } else { 0.0 };
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn samples(&self) -> &VecDeque<f32> {
        &self.samples
    }

    pub fn latest(&self) -> f32 {
        self.samples.back().copied().unwrap_or(0.0)
    }

    pub fn avg(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        self.samples.iter().sum::<f32>() / self.samples.len() as f32
    }

    pub fn min(&self) -> f32 {
        if self.samples.is_empty() {
            0.0
        } else {
            self.samples
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min)
        }
    }

    pub fn max(&self) -> f32 {
        if self.samples.is_empty() {
            0.0
        } else {
            self.samples
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max)
        }
    }

    /// Nearest-rank percentile (p in 0..=100); 0.0 when empty.
    pub fn percentile(&self, p: f32) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<f32> = self.samples.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let p = p.clamp(0.0, 100.0);
        let rank = ((p / 100.0) * sorted.len() as f32).ceil() as isize - 1;
        sorted[rank.clamp(0, sorted.len() as isize - 1) as usize]
    }
}

/// One recorded frame sample (all times in milliseconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerfSample {
    pub frame_ms: f32,
    pub fps: f32,
    pub sim_ms: f32,
    pub ui_ms: f32,
    pub steps: u32,
    pub step_ms: f32,
    pub entities: usize,
    pub explicit: usize,
}

#[derive(Clone, Debug)]
pub struct PerfTracker {
    pub frame_ms: RollingStats,
    pub fps: RollingStats,
    pub sim_ms: RollingStats,
    pub ui_ms: RollingStats,
    pub step_ms: RollingStats,
    pub latest: Option<PerfSample>,
    pub frames: u64,
}

impl PerfTracker {
    pub fn new(capacity: usize) -> Self {
        Self {
            frame_ms: RollingStats::new(capacity),
            fps: RollingStats::new(capacity),
            sim_ms: RollingStats::new(capacity),
            ui_ms: RollingStats::new(capacity),
            step_ms: RollingStats::new(capacity),
            latest: None,
            frames: 0,
        }
    }

    pub fn record(
        &mut self,
        frame_ms: f32,
        sim_ms: f32,
        steps: u32,
        entities: usize,
        explicit: usize,
    ) {
        let frame_ms = if frame_ms.is_finite() && frame_ms > 0.0 {
            frame_ms
        } else {
            0.0
        };
        let fps = if frame_ms > 0.0 { 1000.0 / frame_ms } else { 0.0 };
        let sim_ms = if sim_ms.is_finite() && sim_ms >= 0.0 {
            sim_ms
        } else {
            0.0
        };
        let ui_ms = (frame_ms - sim_ms).max(0.0);
        let step_ms = if steps > 0 { sim_ms / steps as f32 } else { 0.0 };
        self.frame_ms.push(frame_ms);
        self.fps.push(fps);
        self.sim_ms.push(sim_ms);
        self.ui_ms.push(ui_ms);
        if steps > 0 {
            self.step_ms.push(step_ms);
        }
        self.latest = Some(PerfSample {
            frame_ms,
            fps,
            sim_ms,
            ui_ms,
            steps,
            step_ms,
            entities,
            explicit,
        });
        self.frames += 1;
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.frame_ms.clear();
        self.fps.clear();
        self.sim_ms.clear();
        self.ui_ms.clear();
        self.step_ms.clear();
        self.latest = None;
        self.frames = 0;
    }

    /// One-line rolling summary (used by `--perf` and the Perf tab).
    pub fn summary_line(&self) -> String {
        let sample = self.latest;
        format!(
            "perf: frames={} fps avg={:.1} min={:.1} | frame ms avg={:.2} min={:.2} max={:.2} p95={:.2} | sim ms avg={:.2} | step ms avg={:.3} | ui ms avg={:.2} | last steps={} entities={} ({} explicit) | window={}",
            self.frames,
            self.fps.avg(),
            self.fps.min(),
            self.frame_ms.avg(),
            self.frame_ms.min(),
            self.frame_ms.max(),
            self.frame_ms.percentile(95.0),
            self.sim_ms.avg(),
            self.step_ms.avg(),
            self.ui_ms.avg(),
            sample.map(|s| s.steps).unwrap_or(0),
            sample.map(|s| s.entities).unwrap_or(0),
            sample.map(|s| s.explicit).unwrap_or(0),
            self.frame_ms.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stats_are_zero() {
        let stats = RollingStats::new(4);
        assert!(stats.is_empty());
        assert_eq!(stats.len(), 0);
        assert_eq!(stats.avg(), 0.0);
        assert_eq!(stats.min(), 0.0);
        assert_eq!(stats.max(), 0.0);
        assert_eq!(stats.latest(), 0.0);
        assert_eq!(stats.percentile(95.0), 0.0);
    }

    #[test]
    fn rolling_window_keeps_last_n_and_stats() {
        let mut stats = RollingStats::new(3);
        for v in [10.0, 20.0, 30.0, 40.0] {
            stats.push(v);
        }
        assert_eq!(stats.len(), 3);
        assert_eq!(stats.samples().iter().copied().collect::<Vec<_>>(), vec![20.0, 30.0, 40.0]);
        assert_eq!(stats.latest(), 40.0);
        assert!((stats.avg() - 30.0).abs() < 1.0e-5);
        assert_eq!(stats.min(), 20.0);
        assert_eq!(stats.max(), 40.0);
        assert_eq!(stats.percentile(50.0), 30.0);
        assert_eq!(stats.percentile(95.0), 40.0);
        // Non-finite values are sanitized to zero.
        stats.push(f32::NAN);
        assert_eq!(stats.latest(), 0.0);
    }

    #[test]
    fn tracker_derives_fps_ui_and_step_ms_and_resets() {
        let mut tracker = PerfTracker::new(120);
        tracker.record(16.0, 4.0, 2, 256, 1);
        let s = tracker.latest.unwrap();
        assert!((s.fps - 62.5).abs() < 1.0e-3);
        assert_eq!(s.ui_ms, 12.0);
        assert!((s.step_ms - 2.0).abs() < 1.0e-5);
        assert_eq!(s.entities, 256);
        assert_eq!(s.explicit, 1);
        assert_eq!(tracker.frames, 1);
        // Paused frame: no steps recorded into step_ms history.
        tracker.record(10.0, 0.1, 0, 256, 1);
        assert_eq!(tracker.step_ms.len(), 1);
        assert_eq!(tracker.step_ms.latest(), 2.0);
        assert_eq!(tracker.latest.unwrap().steps, 0);
        // Degenerate frame timing is sanitized.
        tracker.record(0.0, 0.0, 0, 0, 0);
        assert_eq!(tracker.latest.unwrap().fps, 0.0);
        let line = tracker.summary_line();
        assert!(line.contains("frames=3"));
        assert!(line.contains("fps avg="));
        tracker.reset();
        assert_eq!(tracker.frames, 0);
        assert!(tracker.latest.is_none());
        assert!(tracker.frame_ms.is_empty());
        assert!(tracker.step_ms.is_empty());
    }
}
