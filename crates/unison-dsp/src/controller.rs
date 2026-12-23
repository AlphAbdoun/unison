//! Delay controller that holds a sink's pipeline delay on its target.
//!
//! The plant is simple: when the sink consumes input faster than it arrives by a fraction `e`,
//! the delay held upstream shrinks by `e` seconds per second. Clock drift between the source and
//! the sink is a constant disturbance of the same form. A PI controller on the smoothed error
//! cancels the drift exactly in steady state through its integral term.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControllerConfig {
    /// Proportional gain, per second.
    pub kp: f64,
    /// Integral gain, per second squared.
    pub ki: f64,
    /// Largest speed correction, as a fraction. 0.002 is 2000 ppm, far below audible pitch change.
    pub max_correction: f64,
    /// Error, in seconds, beyond which the sink jumps instead of slewing.
    pub resync_threshold: f64,
    /// Time constant of the error smoothing, in seconds.
    pub smoothing: f64,
}

impl Default for ControllerConfig {
    fn default() -> Self {
        Self {
            kp: 0.5,
            ki: 0.05,
            max_correction: 0.002,
            resync_threshold: 0.015,
            smoothing: 0.25,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Adjustment {
    /// Keep streaming at this consumption speed.
    Track { speed: f64 },
    /// Jump by this many source frames: positive inserts silence, negative drops input.
    Resync { frames: i64 },
}

#[derive(Debug, Clone)]
pub struct DelayController {
    config: ControllerConfig,
    rate: f64,
    filtered: Option<f64>,
    integral: f64,
    speed: f64,
    drift: f64,
}

/// Time constant of the drift estimate shown to the listener, in seconds.
const DRIFT_SMOOTHING: f64 = 15.0;

impl DelayController {
    /// `source_rate` converts resync amounts to frames.
    pub fn new(config: ControllerConfig, source_rate: u32) -> Self {
        Self {
            config,
            rate: f64::from(source_rate),
            filtered: None,
            integral: 0.0,
            speed: 1.0,
            drift: 0.0,
        }
    }

    pub const fn speed(&self) -> f64 {
        self.speed
    }

    /// Smoothed delay error in seconds, positive when the sink is late.
    pub fn error(&self) -> f64 {
        self.filtered.unwrap_or(0.0)
    }

    /// Estimated clock drift between source and sink, in ppm: the long-term average of the speed
    /// correction, which in steady state is exactly the rate mismatch being cancelled.
    pub fn drift_ppm(&self) -> f64 {
        self.drift * 1e6
    }

    pub fn reset(&mut self) {
        self.filtered = None;
        self.integral = 0.0;
        self.speed = 1.0;
        self.drift = 0.0;
    }

    /// Feeds one measurement taken `dt` seconds after the previous one.
    pub fn update(&mut self, measured: f64, target: f64, dt: f64) -> Adjustment {
        let error = measured - target;
        if error.abs() > self.config.resync_threshold {
            self.filtered = None;
            return Adjustment::Resync {
                frames: (-error * self.rate).round() as i64,
            };
        }

        let alpha = 1.0 - (-dt / self.config.smoothing).exp();
        let filtered = match self.filtered {
            Some(previous) => previous + alpha * (error - previous),
            None => error,
        };
        self.filtered = Some(filtered);

        let integral_limit = self.config.max_correction / self.config.ki;
        self.integral = (self.integral + filtered * dt).clamp(-integral_limit, integral_limit);

        let correction = (self.config.kp * filtered + self.config.ki * self.integral)
            .clamp(-self.config.max_correction, self.config.max_correction);
        self.speed = 1.0 + correction;
        self.drift += (correction - self.drift) * (dt / DRIFT_SMOOTHING).min(1.0);
        Adjustment::Track { speed: self.speed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Plant {
        delay: f64,
        drift: f64,
    }

    impl Plant {
        fn step(&mut self, speed: f64, dt: f64) {
            self.delay += (self.drift - (speed - 1.0)) * dt;
        }
    }

    fn noise(state: &mut u64) -> f64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state as f64 / u64::MAX as f64) * 2.0 - 1.0
    }

    fn simulate(drift: f64, initial: f64, target: f64, seconds: f64) -> (Plant, DelayController) {
        let dt = 0.01;
        let mut plant = Plant {
            delay: initial,
            drift,
        };
        let mut ctl = DelayController::new(ControllerConfig::default(), 48_000);
        let mut rng = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..(seconds / dt) as usize {
            let measured = plant.delay + 0.0003 * noise(&mut rng);
            match ctl.update(measured, target, dt) {
                Adjustment::Track { speed } => plant.step(speed, dt),
                Adjustment::Resync { frames } => plant.delay += frames as f64 / 48_000.0,
            }
        }
        (plant, ctl)
    }

    #[test]
    fn large_error_triggers_resync() {
        let mut ctl = DelayController::new(ControllerConfig::default(), 48_000);
        assert_eq!(
            ctl.update(0.02, 0.25, 0.01),
            Adjustment::Resync { frames: 11_040 }
        );
        assert_eq!(
            ctl.update(0.30, 0.25, 0.01),
            Adjustment::Resync { frames: -2_400 }
        );
    }

    #[test]
    fn converges_and_cancels_drift() {
        let (plant, ctl) = simulate(150e-6, 0.02, 0.25, 180.0);
        assert!((plant.delay - 0.25).abs() < 0.0003, "delay {}", plant.delay);
        assert!(
            (ctl.drift_ppm() - 150.0).abs() < 15.0,
            "drift {}",
            ctl.drift_ppm()
        );
    }

    #[test]
    fn handles_negative_drift() {
        let (plant, ctl) = simulate(-180e-6, 0.12, 0.11, 180.0);
        assert!((plant.delay - 0.11).abs() < 0.0003);
        assert!((ctl.drift_ppm() + 180.0).abs() < 15.0);
    }

    #[test]
    fn correction_is_bounded() {
        let mut ctl = DelayController::new(ControllerConfig::default(), 48_000);
        for _ in 0..10_000 {
            if let Adjustment::Track { speed } = ctl.update(0.26, 0.25, 0.01) {
                assert!((speed - 1.0).abs() <= 0.002 + 1e-12);
            }
        }
    }
}
