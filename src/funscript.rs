use crate::errors::FunscriptError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::BufReader;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunscriptAction {
    pub at: i64,  // Timestamp in milliseconds
    pub pos: i32, // Position from 0 to 100
}

/// Normalized command for linear stroking devices (The Handy, OSR2, etc.)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearCommand {
    pub target_pos: f64,  // Normalized 0.0 ..= 1.0
    pub duration_ms: u32, // Duration in milliseconds to reach target position
}

/// Normalized command for vibrational or scalar actuator devices
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct ScalarCommand {
    pub speed: f64, // Normalized 0.0 ..= 1.0 speed/intensity
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FunscriptMetadata {
    pub creator: Option<String>,
    pub description: Option<String>,
    pub duration: Option<i64>,
    pub license: Option<String>,
    pub notes: Option<String>,
    pub title: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Funscript {
    pub version: Option<String>,
    pub inverted: Option<bool>,
    pub range: Option<i32>,
    pub actions: Vec<FunscriptAction>,
    pub metadata: Option<FunscriptMetadata>,
    /// In-memory sorted vector of (u64, u8) keyframes: (timestamp in ms, target position 0..=100)
    #[serde(skip)]
    pub keyframes: Vec<(u64, u8)>,
}

impl Funscript {
    /// Builds and sorts in-memory keyframe representations, normalizing `range` and `inverted` metadata.
    pub fn rebuild_keyframes(&mut self) {
        self.actions.sort_by_key(|a| a.at);
        let invert = self.inverted.unwrap_or(false);
        let range = self.range.map(|r| r.clamp(0, 100));
        // Deduplicate identical timestamps while keeping the latest action written for each timestamp.
        let mut coalesced: Vec<FunscriptAction> = Vec::with_capacity(self.actions.len());
        for mut action in self.actions.drain(..) {
            action.at = action.at.max(0);
            let mut pos = action.pos.clamp(0, 100);
            if let Some(r) = range {
                pos = (pos * r + 50) / 100;
            }
            if invert {
                pos = 100 - pos;
            }
            action.pos = pos.clamp(0, 100);
            if let Some(last) = coalesced.last_mut() {
                if last.at == action.at {
                    *last = action;
                    continue;
                }
            }
            coalesced.push(action);
        }
        self.actions = coalesced;
        // Mark metadata applied so subsequent `rebuild_keyframes()` calls remain idempotent.
        self.inverted = Some(false);
        self.range = None;
        self.keyframes = self
            .actions
            .iter()
            .map(|a| (a.at as u64, a.pos as u8))
            .collect();
    }

    /// Loads and parses a funscript file from disk using buffered streaming, sorting actions by timestamp
    /// and populating the contiguous (u64, u8) keyframe vector.
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, FunscriptError> {
        let path_ref = path.as_ref();
        let file = match fs::File::open(path_ref) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(FunscriptError::NotFound(path_ref.to_path_buf()));
            }
            Err(e) => return Err(FunscriptError::Io(e)),
        };
        let reader = BufReader::new(file);
        let mut script: Funscript = serde_json::from_reader(reader)?;
        if script.actions.is_empty() {
            return Err(FunscriptError::EmptyScript);
        }
        script.rebuild_keyframes();
        Ok(script)
    }

    /// Locates the active segment (previous keyframe, next keyframe) using binary search (partition_point).
    /// Returns None if out of bounds or empty.
    pub fn active_segment(&self, time_ms: u64) -> Option<((u64, u8), (u64, u8))> {
        if self.keyframes.len() < 2 {
            return None;
        }

        // partition_point finds the first index where k.0 > time_ms
        let idx = self.keyframes.partition_point(|k| k.0 <= time_ms);
        if idx == 0 || idx >= self.keyframes.len() {
            None
        } else {
            Some((self.keyframes[idx - 1], self.keyframes[idx]))
        }
    }

    /// Translates script delta at timestamp into a LinearCmd (normalized target pos 0.0..=1.0 and duration in ms).
    pub fn interpolate_linear_cmd(&self, time_ms: u64) -> Option<LinearCommand> {
        if let Some((_, k2)) = self.active_segment(time_ms) {
            let duration_ms = (k2.0.saturating_sub(time_ms)).max(20) as u32;
            let target_pos = (k2.1 as f64 / 100.0).clamp(0.0, 1.0);
            Some(LinearCommand {
                target_pos,
                duration_ms,
            })
        } else {
            None
        }
    }

    /// Translates script state at timestamp into a ScalarCmd (normalized velocity 0.0..=1.0).
    #[allow(dead_code)]
    pub fn interpolate_scalar_cmd(&self, time_ms: u64, smooth_curves: bool) -> ScalarCommand {
        let (_, vel, _, _, _) = self.evaluate_at_mode(time_ms as i64, smooth_curves);
        ScalarCommand {
            speed: (vel as f64 / 400.0).clamp(0.0, 1.0),
        }
    }

    /// Evaluates the script at a given timestamp (in milliseconds).
    /// Defaults to standard linear evaluation.
    pub fn evaluate_at(&self, time_ms: i64) -> (f32, f32, bool, bool) {
        let (pos, vel, rev, up, _) = self.evaluate_at_mode(time_ms, false);
        (pos, vel, rev, up)
    }

    /// Evaluates the script at a given timestamp (in milliseconds).
    /// When `smooth_curves` is enabled, applies cosine easing:
    /// - Position accelerates smoothly into each stroke and decelerates into turnaround points.
    /// - Velocity is the continuous analytic derivative (smooth bell curve peaking at mid-stroke and 0 at turnaround endpoints).
    ///
    /// Returns:
    /// - interpolated position: 0.0 .. 100.0
    /// - instantaneous velocity: units (% per second)
    /// - is_reversal: true if timestamp is near a direction change peak/trough
    /// - is_upstroke: true if position is increasing
    /// - is_active_stroke: true if within script bounds and currently moving (not in flat rest)
    pub fn evaluate_at_mode(&self, time_ms: i64, smooth_curves: bool) -> (f32, f32, bool, bool, bool) {
        if self.actions.is_empty() {
            return (0.0, 0.0, false, false, false);
        }

        if time_ms <= self.actions[0].at {
            return (self.actions[0].pos as f32, 0.0, false, false, false);
        }

        let last_idx = self.actions.len() - 1;
        if time_ms >= self.actions[last_idx].at {
            return (self.actions[last_idx].pos as f32, 0.0, false, false, false);
        }

        // Fast binary search to find segment
        let idx = match self.actions.binary_search_by_key(&time_ms, |a| a.at) {
            Ok(exact) => exact,
            Err(insert_idx) => insert_idx - 1,
        };

        if idx >= last_idx {
            return (self.actions[last_idx].pos as f32, 0.0, false, false, false);
        }

        let a1 = &self.actions[idx];
        let a2 = &self.actions[idx + 1];

        if a2.at <= a1.at {
            let pos = (a2.pos as f32).clamp(0.0, 100.0);
            return (pos, 0.0, false, false, false);
        }

        let dt = (a2.at - a1.at) as f32; // ms
        let dp = (a2.pos - a1.pos) as f32;
        let progress = ((time_ms - a1.at) as f32 / dt).clamp(0.0, 1.0);

        let (pos, velocity) = if smooth_curves {
            // Harmonic cosine easing: 0.5 * (1 - cos(pi * t))
            let smooth_progress = 0.5 * (1.0 - (progress * std::f32::consts::PI).cos());
            let pos = a1.pos as f32 + dp * smooth_progress;

            // Analytic derivative: (pi / 2) * sin(pi * t) * (dp / dt)
            let vel_peak = (dp.abs() / dt) * 1000.0 * (std::f32::consts::PI / 2.0);
            let vel = vel_peak * (progress * std::f32::consts::PI).sin();
            (pos, vel)
        } else {
            let pos = a1.pos as f32 + dp * progress;
            let velocity = (dp.abs() / dt) * 1000.0; // % per second
            (pos, velocity)
        };

        let is_upstroke = dp > 0.0;
        let is_active_stroke = dp.abs() >= 1.0;

        // Check if near an endpoint reversal (within 50ms of a node where direction flips)
        let mut is_reversal = false;
        if (time_ms - a1.at).abs() < 50 && idx > 0 {
            let prev_dp = (a1.pos - self.actions[idx - 1].pos) as f32;
            if (prev_dp > 0.0 && dp < 0.0) || (prev_dp < 0.0 && dp > 0.0) {
                is_reversal = true;
            }
        }
        if (time_ms - a2.at).abs() < 50 && idx + 2 < self.actions.len() {
            let next_dp = (self.actions[idx + 2].pos - a2.pos) as f32;
            if (dp > 0.0 && next_dp < 0.0) || (dp < 0.0 && next_dp > 0.0) {
                is_reversal = true;
            }
        }

        (pos, velocity, is_reversal, is_upstroke, is_active_stroke)
    }

    /// Computes extrema proximity:
    /// Returns `(is_at_extrema, ms_until_next_extrema)`
    /// - `is_at_extrema`: true if current timestamp is within 20ms of a direction turnaround
    /// - `ms_until_next_extrema`: remaining milliseconds until the next turnaround, if within the current stroke
    pub fn extrema_proximity(&self, time_ms: i64) -> (bool, Option<i64>) {
        if self.actions.len() < 2 {
            return (false, None);
        }

        let last_idx = self.actions.len() - 1;
        if time_ms < self.actions[0].at || time_ms >= self.actions[last_idx].at {
            return (false, None);
        }

        let idx = match self.actions.binary_search_by_key(&time_ms, |a| a.at) {
            Ok(exact) => exact,
            Err(insert_idx) => insert_idx - 1,
        };

        if idx >= last_idx {
            return (false, None);
        }

        let a1 = &self.actions[idx];
        let a2 = &self.actions[idx + 1];
        let dp = (a2.pos - a1.pos) as f32;

        // Check if currently at an extrema near a1
        let is_at_a1_extrema = if (time_ms - a1.at).abs() <= 20 && idx > 0 {
            let prev_dp = (a1.pos - self.actions[idx - 1].pos) as f32;
            (prev_dp > 0.0 && dp < 0.0) || (prev_dp < 0.0 && dp > 0.0)
        } else {
            false
        };

        // Check if currently at an extrema near a2
        let is_at_a2_extrema = if (time_ms - a2.at).abs() <= 20 && idx + 2 < self.actions.len() {
            let next_dp = (self.actions[idx + 2].pos - a2.pos) as f32;
            (dp > 0.0 && next_dp < 0.0) || (dp < 0.0 && next_dp > 0.0)
        } else {
            false
        };

        let is_at_extrema = is_at_a1_extrema || is_at_a2_extrema;

        // Check time remaining until next turnaround (at a2)
        let ms_until_next = if idx + 2 < self.actions.len() {
            let next_dp = (self.actions[idx + 2].pos - a2.pos) as f32;
            let is_a2_reversal = (dp > 0.0 && next_dp < 0.0) || (dp < 0.0 && next_dp > 0.0);
            if is_a2_reversal && a2.at >= time_ms {
                Some(a2.at - time_ms)
            } else {
                None
            }
        } else {
            None
        };

        (is_at_extrema, ms_until_next)
    }

    /// Computes duration in milliseconds.
    pub fn duration_ms(&self) -> i64 {
        self.actions.last().map(|a| a.at).unwrap_or(0)
    }

    /// Computes an intensity heatmap with `num_buckets` normalized values (0.0 to 1.0).
    pub fn generate_heatmap(&self, num_buckets: usize) -> Vec<f32> {
        let duration = self.duration_ms();
        if duration <= 0 || num_buckets == 0 || self.actions.len() < 2 {
            return vec![0.0; num_buckets];
        }

        let bucket_duration = duration as f64 / num_buckets as f64;
        let mut heatmap = vec![0.0f32; num_buckets];

        // Aggregate peak velocity across every bucket overlapped by each action segment
        // so brief high-speed strokes between bucket boundaries are never missed.
        for pair in self.actions.windows(2) {
            let a1 = &pair[0];
            let a2 = &pair[1];
            let dt_ms = a2.at - a1.at;
            if dt_ms <= 0 {
                continue;
            }
            let vel = ((a2.pos - a1.pos).abs() as f32) / (dt_ms as f32 / 1000.0);
            let intensity = (vel / 400.0).clamp(0.0, 1.0);
            if intensity <= 0.0 {
                continue;
            }
            let b_start = ((a1.at.max(0) as f64) / bucket_duration)
                .floor()
                .clamp(0.0, (num_buckets - 1) as f64) as usize;
            let b_end = (((a2.at.max(0) as f64) - f64::EPSILON) / bucket_duration)
                .floor()
                .clamp(b_start as f64, (num_buckets - 1) as f64) as usize;
            for cell in heatmap.iter_mut().take(b_end + 1).skip(b_start) {
                if intensity > *cell {
                    *cell = intensity;
                }
            }
        }

        heatmap
    }

    /// Precomputes normalized curve points (0.0 to 1.0) along the duration for seekbar Bézier/curve drawing
    pub fn generate_curve_points(&self, num_points: usize) -> Vec<f32> {
        let duration = self.duration_ms();
        if duration <= 0 || num_points < 2 || self.actions.is_empty() {
            return vec![0.0; num_points];
        }

        let dt = duration as f64 / (num_points - 1) as f64;
        let mut points = Vec::with_capacity(num_points);
        let first_at = self.actions[0].at;
        let first_pos = (self.actions[0].pos as f32 / 100.0).clamp(0.0, 1.0);
        let last_idx = self.actions.len() - 1;
        let last_at = self.actions[last_idx].at;
        let last_pos = (self.actions[last_idx].pos as f32 / 100.0).clamp(0.0, 1.0);
        let mut idx = 0usize;

        for i in 0..num_points {
            let t = (i as f64 * dt) as i64;
            if t <= first_at {
                points.push(first_pos);
                continue;
            }
            if t >= last_at {
                points.push(last_pos);
                continue;
            }
            while idx + 1 < last_idx && self.actions[idx + 1].at <= t {
                idx += 1;
            }
            let a1 = &self.actions[idx];
            let a2 = &self.actions[idx + 1];
            let seg_dt = (a2.at - a1.at) as f32;
            let pos = if seg_dt <= 0.0 {
                a2.pos as f32
            } else {
                let progress = ((t - a1.at) as f32 / seg_dt).clamp(0.0, 1.0);
                let smooth_progress = 0.5 * (1.0 - (progress * std::f32::consts::PI).cos());
                a1.pos as f32 + (a2.pos - a1.pos) as f32 * smooth_progress
            };
            points.push((pos / 100.0).clamp(0.0, 1.0));
        }

        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_evaluation() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        let (pos, vel, _, is_up) = script.evaluate_at(500);
        assert!((pos - 50.0).abs() < 1.0);
        assert!((vel - 100.0).abs() < 2.0); // 100% in 1 sec = 100%/s
        assert!(is_up);

        let (pos2, vel2, _, is_up2) = script.evaluate_at(1500);
        assert!((pos2 - 50.0).abs() < 1.0);
        assert!((vel2 - 100.0).abs() < 2.0);
        assert!(!is_up2);
    }

    #[test]
    fn test_binary_search_active_segment_and_commands() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        let seg = script.active_segment(500).expect("segment should exist");
        assert_eq!(seg.0, (0, 0));
        assert_eq!(seg.1, (1000, 100));

        let linear_cmd = script.interpolate_linear_cmd(500).expect("linear cmd should exist");
        assert_eq!(linear_cmd.target_pos, 1.0);
        assert_eq!(linear_cmd.duration_ms, 500);

        let scalar_cmd = script.interpolate_scalar_cmd(500, true);
        assert!(scalar_cmd.speed > 0.3 && scalar_cmd.speed < 0.5); // ~157 %/s / 400
    }

    #[test]
    fn test_smooth_evaluation() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        // At t=0 (stroke start), velocity must be ~0.0
        let (pos_start, vel_start, _, _, is_active_start) = script.evaluate_at_mode(0, true);
        assert_eq!(pos_start, 0.0);
        assert_eq!(vel_start, 0.0);
        assert!(!is_active_start);

        // At t=500ms (mid-stroke), pos is 50.0 and velocity is at its smooth peak (pi/2 * 100 = 157 %/s)
        let (pos_mid, vel_mid, _, is_up, is_active_mid) = script.evaluate_at_mode(500, true);
        assert!((pos_mid - 50.0).abs() < 0.1);
        assert!((vel_mid - 157.08).abs() < 1.0);
        assert!(is_up);
        assert!(is_active_mid);

        // At t=1000ms (turnaround peak), velocity must be ~0.0
        let (pos_peak, vel_peak, is_rev, _, is_active_peak) = script.evaluate_at_mode(1000, true);
        assert_eq!(pos_peak, 100.0);
        assert!(vel_peak < 0.01);
        assert!(is_rev);
        assert!(is_active_peak);

        // Downstroke at t=1500ms: velocity peaks smoothly on the way down
        let (pos_down_mid, vel_down_mid, _, is_up2, is_active_down) = script.evaluate_at_mode(1500, true);
        assert!((pos_down_mid - 50.0).abs() < 0.1);
        assert!((vel_down_mid - 157.08).abs() < 1.0);
        assert!(!is_up2);
        assert!(is_active_down);
    }

    #[test]
    fn test_extrema_proximity() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        // At 980ms, turnaround is in 20ms and within extrema window
        let (is_at, ms_to) = script.extrema_proximity(980);
        assert!(is_at);
        assert_eq!(ms_to, Some(20));

        // At 500ms, not at extrema, but next turnaround at 1000ms is 500ms away
        let (is_at, ms_to) = script.extrema_proximity(500);
        assert!(!is_at);
        assert_eq!(ms_to, Some(500));
    }

    #[test]
    fn test_duplicate_timestamp_coalescing() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 500, pos: 20 },
                FunscriptAction { at: 500, pos: 90 },
                FunscriptAction { at: 1000, pos: 10 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        assert_eq!(script.actions.len(), 3);
        assert_eq!(script.actions[1], FunscriptAction { at: 500, pos: 90 });
        let (pos, vel, _, _) = script.evaluate_at(500);
        assert!((pos - 90.0).abs() < 0.01);
        assert!(vel.is_finite());
    }

    #[test]
    fn test_heatmap_bucket_peak_captures_brief_strokes() {
        let mut script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 400, pos: 0 },
                FunscriptAction { at: 500, pos: 100 }, // 1000%/sec pulse inside bucket 0 (0..1000ms)
                FunscriptAction { at: 600, pos: 0 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();

        // Point-sampling at t=0ms would have yielded 0.0, whereas bucket-peak captures the burst in bucket 0.
        let heatmap = script.generate_heatmap(2);
        assert_eq!(heatmap.len(), 2);
        assert!((heatmap[0] - 1.0).abs() < 0.001);
        assert!(heatmap[1] <= 0.01);
    }

    #[test]
    fn test_inverted_range_metadata_and_linear_curve_scan() {
        let mut script = Funscript {
            inverted: Some(true),
            range: Some(80),
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };
        script.rebuild_keyframes();
        // Rebuild is idempotent and applies range (0..80) + inversion (100..20)
        script.rebuild_keyframes();
        assert_eq!(script.actions[0].pos, 100);
        assert_eq!(script.actions[1].pos, 20);
        assert_eq!(script.actions[2].pos, 100);

        let curve = script.generate_curve_points(21);
        assert_eq!(curve.len(), 21);
        assert!((curve[0] - 1.0).abs() < 0.01);
        assert!((curve[10] - 0.2).abs() < 0.01);
        assert!((curve[20] - 1.0).abs() < 0.01);
    }
}
