use crate::funscript::Funscript;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VibrationMode {
    Speed,
    DirectPosition,
    InvertedPosition,
    Reversals,
    UpStrokeOnly,
    DownStrokeOnly,
    Hybrid,
    Pulse,
}

impl VibrationMode {
    pub const ALL: [VibrationMode; 8] = [
        VibrationMode::Speed,
        VibrationMode::DirectPosition,
        VibrationMode::InvertedPosition,
        VibrationMode::Reversals,
        VibrationMode::UpStrokeOnly,
        VibrationMode::DownStrokeOnly,
        VibrationMode::Hybrid,
        VibrationMode::Pulse,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            VibrationMode::Speed => "Speed (Velocity)",
            VibrationMode::DirectPosition => "Direct Position (Depth)",
            VibrationMode::InvertedPosition => "Inverted Position",
            VibrationMode::Reversals => "Impact / Reversals",
            VibrationMode::UpStrokeOnly => "Up-Stroke Only",
            VibrationMode::DownStrokeOnly => "Down-Stroke Only",
            VibrationMode::Hybrid => "Hybrid (Speed × Depth)",
            VibrationMode::Pulse => "Pulse / Cadence",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            VibrationMode::Speed => "Vibration intensity follows stroke velocity. Faster strokes = stronger buzz.",
            VibrationMode::DirectPosition => "Vibration directly tracks funscript position (0% = off, 100% = max).",
            VibrationMode::InvertedPosition => "Vibration peaks at the bottom of the stroke (100% - pos).",
            VibrationMode::Reversals => "Sharp pulse at the apex/base when direction reverses, then fades.",
            VibrationMode::UpStrokeOnly => "Vibrates only while moving upward.",
            VibrationMode::DownStrokeOnly => "Vibrates only while moving downward.",
            VibrationMode::Hybrid => "Combines velocity with stroke depth: deep, fast strokes produce peak sensation.",
            VibrationMode::Pulse => "Rhythmic pulses locked to the stroke frequency.",
        }
    }
}

fn default_smoothing_ms() -> u32 {
    100
}

fn default_pre_spin_ms() -> u32 {
    35
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotorConfig {
    pub name: String,
    pub enabled: bool,
    pub mode: VibrationMode,
    pub offset_ms: i64,
    pub floor: f32,       // Minimum active motor power (e.g. 0.10 to prevent stall)
    pub ceiling: f32,     // Maximum motor power cap (e.g. 0.85)
    pub gamma: f32,       // Response curve (1.0 = linear, >1.0 = softer low end)
    #[serde(default = "default_smoothing_ms")]
    pub smoothing_ms: u32, // Glide / transition smoothing in milliseconds (0 = raw, 100 = smooth)
    #[serde(default = "default_true")]
    pub smooth_curves: bool, // S-curve / cosine stroke easing
    #[serde(default = "default_pre_spin_ms")]
    pub pre_spin_ms: u32, // Adaptive velocity pre-spin lead (0 = off, 35 = optimal rotor inertia lead)
    #[serde(default = "default_true")]
    pub extrema_sync: bool, // Extrema-synchronized packet scheduling
    #[serde(default, alias = "invert")]
    pub inverted: bool, // Invert funscript stroke position (0% ↔ 100%) and direction
    pub mute: bool,
    pub solo: bool,
}

impl MotorConfig {
    pub fn new(name: impl Into<String>, mode: VibrationMode) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            mode,
            offset_ms: 0,
            floor: 0.05,
            ceiling: 0.85,
            gamma: 1.1,
            smoothing_ms: 100,
            smooth_curves: true,
            pre_spin_ms: 35,
            extrema_sync: true,
            inverted: false,
            mute: false,
            solo: false,
        }
    }

    /// Directly evaluates vibration level for this motor from position, velocity, reversal, upstroke, and active flags.
    /// This is used both by funscript playback and direct motor evaluation.
    pub fn evaluate_direct(
        &self,
        pos: f32,
        vel: f32,
        is_reversal: bool,
        is_upstroke: bool,
        is_active: bool,
        any_solo_active: bool,
    ) -> f32 {
        if !self.enabled || self.mute || (any_solo_active && !self.solo) {
            return 0.0;
        }

        // If outside script/pattern or resting in flat section, motor is off
        if !is_active {
            return 0.0;
        }

        // Invert funscript stroke position (0% ↔ 100%) and stroke direction if enabled for this motor
        let (pos, is_upstroke) = if self.inverted {
            ((100.0 - pos).clamp(0.0, 100.0), !is_upstroke)
        } else {
            (pos, is_upstroke)
        };

        // Compute raw intensity (0.0 to 1.0)
        let raw_intensity = match self.mode {
            VibrationMode::Speed => {
                // 350 %/s considered near max standard speed
                (vel / 350.0).clamp(0.0, 1.0)
            }
            VibrationMode::DirectPosition => (pos / 100.0).clamp(0.0, 1.0),
            VibrationMode::InvertedPosition => ((100.0 - pos) / 100.0).clamp(0.0, 1.0),
            VibrationMode::Reversals => {
                if is_reversal {
                    1.0
                } else {
                    0.0
                }
            }
            VibrationMode::UpStrokeOnly => {
                if is_upstroke {
                    (vel / 350.0).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            VibrationMode::DownStrokeOnly => {
                if !is_upstroke {
                    (vel / 350.0).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            VibrationMode::Hybrid => {
                let speed_factor = (vel / 350.0).clamp(0.0, 1.0);
                let depth_factor = (pos / 100.0).clamp(0.0, 1.0);
                speed_factor * depth_factor
            }
            VibrationMode::Pulse => {
                if vel > 20.0 {
                    // Smooth cadence locked to stroke position cycle, eliminating 10Hz BLE aliasing
                    let cycle = (pos / 100.0) * std::f32::consts::PI * 2.0;
                    let wave = (cycle.sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                    wave * (vel / 350.0).clamp(0.2, 1.0)
                } else {
                    0.0
                }
            }
        };

        // Gated / velocity / directional modes should turn off completely when inactive (`0.0`)
        // instead of humming continuously at `floor`.
        if raw_intensity <= 0.0
            && matches!(
                self.mode,
                VibrationMode::Speed
                    | VibrationMode::Reversals
                    | VibrationMode::UpStrokeOnly
                    | VibrationMode::DownStrokeOnly
                    | VibrationMode::Hybrid
                    | VibrationMode::Pulse
            )
        {
            return 0.0;
        }

        // Apply gamma response curve
        let curved = raw_intensity.powf(self.gamma.max(0.1));

        // Remap to [floor, ceiling]
        let mapped = self.floor + curved * (self.ceiling - self.floor).max(0.0);
        mapped.clamp(0.0, 1.0)
    }

    /// Evaluates vibration level for this motor at timestamp `playhead_ms`.
    /// Returns a scalar in `0.0 ..= 1.0`.
    pub fn evaluate(
        &self,
        playhead_ms: i64,
        script: &Funscript,
        any_solo_active: bool,
        playback_speed: f64,
    ) -> f32 {
        if !self.enabled || self.mute || (any_solo_active && !self.solo) {
            return 0.0;
        }

        let effective_time = playhead_ms + self.offset_ms;
        if effective_time < 0 {
            return 0.0;
        }

        let speed = (playback_speed.max(0.1)) as f32;
        let base_eval = script.evaluate_at_mode(effective_time, self.smooth_curves);

        // Adaptive Velocity Pre-Spin:
        // Physical motors have rotor inertia (~30-60ms spin-up).
        // By evaluating ahead proportionally to upcoming stroke velocity,
        // the motor voltage ramps early and reaches target RPM right on the visual stroke.
        let (pos, vel, is_reversal, is_upstroke, is_active_stroke) = if self.pre_spin_ms > 0 {
            let effective_lead_vel = base_eval.1 * speed;
            if base_eval.4 && effective_lead_vel > 10.0 {
                let lead_factor = (effective_lead_vel / 350.0).clamp(0.15, 1.0);
                let lead_ms = (self.pre_spin_ms as f32 * lead_factor * speed) as i64;
                if lead_ms > 0 {
                    script.evaluate_at_mode(effective_time + lead_ms, self.smooth_curves)
                } else {
                    base_eval
                }
            } else {
                base_eval
            }
        } else {
            base_eval
        };

        let effective_vel = vel * speed;

        self.evaluate_direct(
            pos,
            effective_vel,
            is_reversal,
            is_upstroke,
            is_active_stroke,
            any_solo_active,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::funscript::FunscriptAction;

    #[test]
    fn test_motor_modes() {
        let script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 500, pos: 100 },
                FunscriptAction { at: 1000, pos: 0 },
            ],
            ..Default::default()
        };

        let mut config = MotorConfig::new("Test", VibrationMode::DirectPosition);
        config.floor = 0.0;
        config.ceiling = 1.0;
        config.gamma = 1.0;
        config.pre_spin_ms = 0;

        // At 250ms, pos is 50 -> intensity 0.5
        let val = config.evaluate(250, &script, false, 1.0);
        assert!((val - 0.5).abs() < 0.05);

        // Test Speed mode: with smooth_curves = false (linear: 200 %/s = ~0.57)
        config.mode = VibrationMode::Speed;
        config.smooth_curves = false;
        let speed_val = config.evaluate(250, &script, false, 1.0);
        assert!(speed_val > 0.4 && speed_val < 0.7);

        // Test Speed mode: with smooth_curves = true (cosine peak at midpoint: ~314 %/s = ~0.90)
        config.smooth_curves = true;
        let speed_smooth_val = config.evaluate(250, &script, false, 1.0);
        assert!(speed_smooth_val > 0.8 && speed_smooth_val < 1.0);

        // Test UpStroke vs DownStroke
        config.mode = VibrationMode::UpStrokeOnly;
        assert!(config.evaluate(250, &script, false, 1.0) > 0.0);
        assert_eq!(config.evaluate(750, &script, false, 1.0), 0.0);

        config.mode = VibrationMode::DownStrokeOnly;
        assert_eq!(config.evaluate(250, &script, false, 1.0), 0.0);
        assert!(config.evaluate(750, &script, false, 1.0) > 0.0);
    }

    #[test]
    fn test_config_backwards_compatibility() {
        // Old config JSON without smoothing_ms or smooth_curves
        let json = r#"{
            "name": "Edge 2 — Head (Tip)",
            "enabled": true,
            "mode": "DirectPosition",
            "offset_ms": 0,
            "floor": 0.05,
            "ceiling": 0.85,
            "gamma": 1.1,
            "mute": false,
            "solo": false
        }"#;

        let parsed: MotorConfig = serde_json::from_str(json).expect("Failed to deserialize old config");
        assert_eq!(parsed.smoothing_ms, 100);
        assert!(parsed.smooth_curves);
        assert_eq!(parsed.pre_spin_ms, 35);
        assert!(parsed.extrema_sync);
        assert!(!parsed.inverted);
    }

    #[test]
    fn test_adaptive_pre_spin() {
        let script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };

        let mut config_no_prespin = MotorConfig::new("Test", VibrationMode::DirectPosition);
        config_no_prespin.pre_spin_ms = 0;
        config_no_prespin.floor = 0.0;
        config_no_prespin.ceiling = 1.0;
        config_no_prespin.gamma = 1.0;

        let mut config_prespin = config_no_prespin.clone();
        config_prespin.pre_spin_ms = 50;

        // At t=400ms moving upward: pre-spin evaluates further ahead in the stroke
        let val_no_prespin = config_no_prespin.evaluate(400, &script, false, 1.0);
        let val_prespin = config_prespin.evaluate(400, &script, false, 1.0);

        // Position is monotonically increasing on upstroke, so pre-spin value must be higher
        assert!(val_prespin > val_no_prespin);
    }

    #[test]
    fn test_playback_speed_scaling() {
        let script = Funscript {
            actions: vec![
                FunscriptAction { at: 0, pos: 0 },
                FunscriptAction { at: 1000, pos: 100 },
                FunscriptAction { at: 2000, pos: 0 },
            ],
            ..Default::default()
        };

        let mut config = MotorConfig::new("SpeedScaleTest", VibrationMode::Speed);
        config.floor = 0.0;
        config.ceiling = 1.0;
        config.gamma = 1.0;
        config.pre_spin_ms = 0;
        config.smooth_curves = false;

        // At 1.0x speed, velocity is 100 %/s
        let val_1x = config.evaluate(500, &script, false, 1.0);
        // At 2.0x speed, effective velocity is doubled to 200 %/s
        let val_2x = config.evaluate(500, &script, false, 2.0);

        assert!(val_2x > val_1x, "2x speed ({val_2x}) should produce higher vibration than 1x speed ({val_1x})");
    }

    #[test]
    fn test_evaluate_direct() {
        let mut config = MotorConfig::new("MotorTest", VibrationMode::DirectPosition);
        config.floor = 0.1;
        config.ceiling = 0.9;
        config.gamma = 1.0;

        // When inactive, evaluates to 0.0
        assert_eq!(config.evaluate_direct(50.0, 100.0, false, true, false, false), 0.0);

        // When active, pos 50% maps to floor + 0.5 * (ceiling - floor) = 0.1 + 0.4 = 0.5
        let val = config.evaluate_direct(50.0, 100.0, false, true, true, false);
        assert!((val - 0.5).abs() < 0.01);

        // Test Reversal mode (turns completely off when not at reversal)
        config.mode = VibrationMode::Reversals;
        assert_eq!(config.evaluate_direct(0.0, 0.0, false, true, true, false), 0.0);
        assert_eq!(config.evaluate_direct(0.0, 0.0, true, true, true, false), 0.9); // ceiling

        // Test inverted DirectPosition:
        // pos 80% inverted becomes 20%, mapping to floor + 0.2 * (ceiling - floor) = 0.1 + 0.2 * 0.8 = 0.26
        config.mode = VibrationMode::DirectPosition;
        config.inverted = true;
        let val_inv = config.evaluate_direct(80.0, 100.0, false, true, true, false);
        assert!((val_inv - 0.26).abs() < 0.01);
        // Active DirectPosition at minimum (pos=100% inverted -> 0%) still rests at floor (0.1)
        assert_eq!(config.evaluate_direct(100.0, 0.0, false, true, true, false), 0.1);

        // Test inverted stroke direction:
        config.mode = VibrationMode::UpStrokeOnly;
        // With is_upstroke = true, inverted makes it false -> gated off to 0.0
        let val_up_inv = config.evaluate_direct(50.0, 100.0, false, true, true, false);
        assert_eq!(val_up_inv, 0.0);
        // With is_upstroke = false, inverted makes it true -> should evaluate with velocity
        let val_down_inv = config.evaluate_direct(50.0, 100.0, false, false, true, false);
        assert!(val_down_inv > 0.1);
    }
}
