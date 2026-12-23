//! Alignment planner: picks one common latency and a pipeline target for every sink.
//!
//! A sink is heard `pipeline + external` seconds after the source. The planner chooses the
//! smallest common latency every sink can reach and asks each sink to hold
//! `common - external + trim` in its pipeline, so that all of them are heard together. `trim`
//! lets a listener nudge one device later (positive) or earlier (negative) by ear.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SinkTiming {
    /// Smallest delay the sink's pipeline can hold without underruns, in seconds.
    pub min_pipeline: f64,
    /// Latency outside the PC (Bluetooth codec, radio, headset buffer), in seconds.
    pub external: f64,
    /// Manual shift, in seconds. Positive makes this device play later.
    pub trim: f64,
}

impl SinkTiming {
    fn requirement(&self) -> f64 {
        self.min_pipeline + self.external - self.trim
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlannerConfig {
    /// Headroom added above the slowest sink, in seconds.
    pub margin: f64,
    /// The common latency only decreases when it can drop by more than this, in seconds.
    pub hysteresis: f64,
    /// Upper bound on the common latency, in seconds.
    pub max_latency: f64,
}

impl Default for PlannerConfig {
    fn default() -> Self {
        Self {
            margin: 0.010,
            hysteresis: 0.020,
            max_latency: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SinkTarget {
    /// Delay the sink's pipeline should hold, in seconds.
    pub pipeline: f64,
    /// When the listener hears the source, relative to capture, in seconds.
    pub heard: f64,
    /// True when this sink cannot reach the common latency and will be late.
    pub late: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlignmentPlan {
    pub common_latency: f64,
    pub targets: Vec<SinkTarget>,
    /// Index of the sink that sets the common latency.
    pub bottleneck: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Planner {
    config: PlannerConfig,
    current: Option<f64>,
}

impl Planner {
    pub const fn new(config: PlannerConfig) -> Self {
        Self {
            config,
            current: None,
        }
    }

    pub fn config(&self) -> PlannerConfig {
        self.config
    }

    pub fn set_config(&mut self, config: PlannerConfig) {
        self.config = config;
        self.current = None;
    }

    /// Forgets the held latency, so the next plan starts from the requirement alone.
    pub fn reset(&mut self) {
        self.current = None;
    }

    pub fn plan(&mut self, sinks: &[SinkTiming]) -> AlignmentPlan {
        let bottleneck = sinks
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.requirement().total_cmp(&b.1.requirement()))
            .map(|(i, _)| i);

        let Some(index) = bottleneck else {
            self.current = None;
            return AlignmentPlan {
                common_latency: 0.0,
                targets: Vec::new(),
                bottleneck: None,
            };
        };

        let desired =
            (sinks[index].requirement() + self.config.margin).clamp(0.0, self.config.max_latency);
        let common = match self.current {
            Some(current) if desired <= current && current - desired <= self.config.hysteresis => {
                current
            }
            _ => desired,
        };
        self.current = Some(common);

        let targets = sinks
            .iter()
            .map(|s| {
                let wanted = common - s.external + s.trim;
                let pipeline = wanted.max(s.min_pipeline);
                SinkTarget {
                    pipeline,
                    heard: pipeline + s.external,
                    late: wanted < s.min_pipeline - 1e-9,
                }
            })
            .collect();

        AlignmentPlan {
            common_latency: common,
            targets,
            bottleneck,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(min_pipeline: f64, external: f64) -> SinkTiming {
        SinkTiming {
            min_pipeline,
            external,
            trim: 0.0,
        }
    }

    #[test]
    fn wired_is_held_back_to_bluetooth() {
        let mut p = Planner::new(PlannerConfig::default());
        let plan = p.plan(&[sink(0.02, 0.002), sink(0.03, 0.180), sink(0.03, 0.220)]);
        assert!((plan.common_latency - 0.26).abs() < 1e-9);
        assert_eq!(plan.bottleneck, Some(2));
        for t in &plan.targets {
            assert!((t.heard - 0.26).abs() < 1e-9);
            assert!(!t.late);
        }
        assert!((plan.targets[0].pipeline - 0.258).abs() < 1e-9);
    }

    #[test]
    fn trim_shifts_one_device() {
        let mut p = Planner::new(PlannerConfig::default());
        let mut sinks = [sink(0.02, 0.0), sink(0.02, 0.15)];
        sinks[0].trim = 0.005;
        let plan = p.plan(&sinks);
        assert!((plan.targets[0].heard - plan.targets[1].heard - 0.005).abs() < 1e-9);
    }

    #[test]
    fn negative_trim_on_the_slowest_raises_latency() {
        let mut p = Planner::new(PlannerConfig::default());
        let mut sinks = [sink(0.02, 0.0), sink(0.02, 0.15)];
        sinks[1].trim = -0.01;
        let plan = p.plan(&sinks);
        assert!((plan.common_latency - 0.19).abs() < 1e-9);
        assert!((plan.targets[1].heard - 0.18).abs() < 1e-9);
    }

    #[test]
    fn hysteresis_holds_latency_when_slowest_leaves() {
        let mut p = Planner::new(PlannerConfig::default());
        p.plan(&[sink(0.02, 0.0), sink(0.02, 0.20)]);
        let small_drop = p.plan(&[sink(0.02, 0.0), sink(0.02, 0.19)]);
        assert!((small_drop.common_latency - 0.23).abs() < 1e-9);
        let large_drop = p.plan(&[sink(0.02, 0.0)]);
        assert!((large_drop.common_latency - 0.03).abs() < 1e-9);
    }

    #[test]
    fn increase_is_immediate() {
        let mut p = Planner::new(PlannerConfig::default());
        p.plan(&[sink(0.02, 0.0)]);
        let plan = p.plan(&[sink(0.02, 0.0), sink(0.02, 0.2)]);
        assert!((plan.common_latency - 0.23).abs() < 1e-9);
    }

    #[test]
    fn cap_marks_unreachable_sinks_late() {
        let mut p = Planner::new(PlannerConfig {
            max_latency: 0.1,
            ..PlannerConfig::default()
        });
        let plan = p.plan(&[sink(0.02, 0.0), sink(0.02, 0.3)]);
        assert!((plan.common_latency - 0.1).abs() < 1e-9);
        assert!(!plan.targets[0].late);
        assert!(plan.targets[1].late);
        assert!((plan.targets[1].pipeline - 0.02).abs() < 1e-9);
    }

    #[test]
    fn empty_plan() {
        let mut p = Planner::new(PlannerConfig::default());
        let plan = p.plan(&[]);
        assert_eq!(plan.targets.len(), 0);
        assert_eq!(plan.bottleneck, None);
    }
}
