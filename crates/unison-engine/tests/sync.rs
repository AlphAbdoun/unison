//! End-to-end tests on the simulated backend: real threads, real clocks, drifting devices.
//!
//! The tests run one at a time: each one drives a dozen real-time threads, and running them
//! concurrently on a small CI machine would measure the scheduler rather than the engine.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use unison_engine::sim::{Program, SimBackend, SimDevice};
use unison_engine::{
    DeviceId, Engine, EngineSettings, EngineStatus, FormFactor, SinkSettings, SinkState,
    SourceSelection, Transport,
};

const SOURCE: &str = "sim:cable";
const JACK: &str = "sim:jack";
const USB: &str = "sim:usb";
const BT_A: &str = "sim:bt-a";
const BT_B: &str = "sim:bt-b";
const MIC: &str = "sim:mic";

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn room(program: Program) -> SimBackend {
    let devices = vec![
        SimDevice::output(
            SOURCE,
            "CABLE Input",
            "VB-Audio",
            Transport::Virtual,
            48_000,
        )
        .with_form_factor(FormFactor::Speakers),
        SimDevice::output(JACK, "Headphones", "Realtek", Transport::Wired, 48_000)
            .with_ppm(40.0)
            .with_external(0.0012),
        SimDevice::output(USB, "Headset", "USB", Transport::Usb, 48_000)
            .with_ppm(-70.0)
            .with_external(0.009),
        SimDevice::output(BT_A, "Headphones", "BT A", Transport::Bluetooth, 44_100)
            .with_ppm(55.0)
            .with_external(0.205),
        SimDevice::output(BT_B, "Headphones", "BT B", Transport::Bluetooth, 48_000)
            .with_ppm(-25.0)
            .with_external(0.162),
        SimDevice::microphone(MIC, "Microphone", "Realtek", 48_000),
    ];
    SimBackend::new(devices, Some(DeviceId::new(SOURCE)), program)
}

fn sink(calibrated_ms: Option<f64>) -> SinkSettings {
    SinkSettings {
        enabled: true,
        calibrated_ms,
        ..SinkSettings::default()
    }
}

fn settings(sinks: &[(&str, Option<f64>)]) -> EngineSettings {
    EngineSettings {
        source: SourceSelection::DefaultOutput,
        sinks: sinks
            .iter()
            .map(|(id, ms)| (DeviceId::new(*id), sink(*ms)))
            .collect(),
        running: true,
        ..EngineSettings::default()
    }
}

fn engine(backend: &SimBackend) -> Engine {
    Engine::new(Arc::new(backend.clone()), Arc::new(|_| {})).unwrap()
}

fn wait_for(engine: &Engine, timeout: Duration, check: impl Fn(&EngineStatus) -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if check(&engine.status()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Onsets heard on every listed output for the same clicks, after `after` seconds of host time.
fn matched_onsets(backend: &SimBackend, ids: &[&str], after: f64) -> Vec<Vec<f64>> {
    let reference: Vec<f64> = backend
        .onsets(&DeviceId::new(ids[0]))
        .into_iter()
        .filter(|t| *t > after)
        .collect();
    reference
        .iter()
        .filter_map(|&r| {
            let row: Option<Vec<f64>> = ids
                .iter()
                .map(|id| {
                    backend
                        .onsets(&DeviceId::new(*id))
                        .into_iter()
                        .find(|t| (t - r).abs() < 0.4)
                })
                .collect();
            row
        })
        .collect()
}

#[test]
fn wired_usb_and_bluetooth_play_together() {
    let _serial = serial();
    let backend = room(Program::Clicks);
    let engine = engine(&backend);
    let ids = [JACK, USB, BT_A, BT_B];
    engine.apply(settings(&[
        (JACK, Some(1.2)),
        (USB, Some(9.0)),
        (BT_A, Some(205.0)),
        (BT_B, Some(162.0)),
    ]));

    assert!(wait_for(&engine, Duration::from_secs(5), |s| {
        s.sinks.len() == 4 && s.sinks.iter().all(|k| k.state == SinkState::Streaming)
    }));
    std::thread::sleep(Duration::from_secs(6));

    let status = engine.status();
    assert!(
        status.common_latency_ms > 205.0 && status.common_latency_ms < 290.0,
        "common latency {}",
        status.common_latency_ms
    );
    assert_eq!(status.bottleneck, Some(DeviceId::new(BT_A)));
    for s in &status.sinks {
        assert!(
            (s.measured_ms - s.target_ms).abs() < 1.0,
            "{} measured {} target {}",
            s.id,
            s.measured_ms,
            s.target_ms
        );
    }

    let rows = matched_onsets(&backend, &ids, 3.0);
    assert!(rows.len() >= 3, "only {} clicks matched", rows.len());
    for row in rows {
        let spread = row.iter().copied().fold(f64::MIN, f64::max)
            - row.iter().copied().fold(f64::MAX, f64::min);
        assert!(
            spread < 0.001,
            "outputs disagree by {:.3} ms",
            spread * 1000.0
        );
    }
}

#[test]
fn idle_source_keeps_alignment_when_audio_resumes() {
    let _serial = serial();
    let backend = room(Program::Idle);
    let engine = engine(&backend);
    engine.apply(settings(&[(JACK, Some(1.2)), (BT_A, Some(205.0))]));
    assert!(wait_for(&engine, Duration::from_secs(5), |s| {
        s.sinks
            .iter()
            .filter(|k| k.state == SinkState::Streaming)
            .count()
            == 2
    }));
    std::thread::sleep(Duration::from_millis(1500));
    backend.set_program(Program::Clicks);
    std::thread::sleep(Duration::from_secs(5));

    let rows = matched_onsets(&backend, &[JACK, BT_A], 0.0);
    assert!(rows.len() >= 2);
    for row in rows.iter().skip(1) {
        assert!((row[0] - row[1]).abs() < 0.001, "{row:?}");
    }
}

#[test]
fn unplugged_output_recovers_without_disturbing_others() {
    let _serial = serial();
    let backend = room(Program::Clicks);
    let engine = engine(&backend);
    engine.apply(settings(&[(JACK, Some(1.2)), (BT_B, Some(162.0))]));
    assert!(wait_for(&engine, Duration::from_secs(5), |s| {
        s.sinks
            .iter()
            .filter(|k| k.state == SinkState::Streaming)
            .count()
            == 2
    }));

    backend.set_present(&DeviceId::new(BT_B), false);
    assert!(wait_for(&engine, Duration::from_secs(3), |s| {
        s.sinks
            .iter()
            .any(|k| k.id.as_str() == BT_B && k.state == SinkState::Disconnected)
    }));
    let jack_streaming = |s: &EngineStatus| {
        s.sinks
            .iter()
            .any(|k| k.id.as_str() == JACK && k.state == SinkState::Streaming)
    };
    assert!(jack_streaming(&engine.status()));

    backend.set_present(&DeviceId::new(BT_B), true);
    assert!(wait_for(&engine, Duration::from_secs(6), |s| {
        s.sinks
            .iter()
            .filter(|k| k.state == SinkState::Streaming)
            .count()
            == 2
    }));
}

#[test]
fn source_cannot_also_be_a_listener() {
    let _serial = serial();
    let backend = room(Program::Clicks);
    let engine = engine(&backend);
    engine.apply(settings(&[(SOURCE, None), (JACK, None)]));
    assert!(wait_for(&engine, Duration::from_secs(2), |s| {
        !s.running
            && s.problem
                .as_deref()
                .is_some_and(|p| p.contains("capture source"))
    }));
}

#[test]
fn presets_are_used_until_calibrated() {
    let _serial = serial();
    let backend = room(Program::Clicks);
    let engine = engine(&backend);
    engine.apply(settings(&[(JACK, None), (BT_A, None)]));
    assert!(wait_for(&engine, Duration::from_secs(5), |s| {
        s.sinks
            .iter()
            .filter(|k| k.state == SinkState::Streaming)
            .count()
            == 2
    }));
    let status = engine.status();
    let bt = status.sinks.iter().find(|s| s.id.as_str() == BT_A).unwrap();
    assert!(!bt.calibrated);
    assert!((bt.external_ms - Transport::Bluetooth.preset_external_ms()).abs() < 1e-9);
}

#[test]
fn calibration_measures_bluetooth_latency() {
    let _serial = serial();
    let backend = room(Program::Music);
    let engine = engine(&backend);
    let result = engine
        .calibrate(DeviceId::new(BT_A), Some(DeviceId::new(MIC)))
        .unwrap();
    assert!(result.accepted, "confidence {}", result.confidence);
    assert!(
        (result.external_ms - 205.0).abs() < 1.0,
        "measured {} ms",
        result.external_ms
    );

    let wired = engine
        .calibrate(DeviceId::new(JACK), Some(DeviceId::new(MIC)))
        .unwrap();
    assert!(wired.accepted);
    assert!(
        (wired.external_ms - 1.2).abs() < 1.0,
        "measured {} ms",
        wired.external_ms
    );
}

#[test]
fn stopping_releases_every_stream() {
    let _serial = serial();
    let backend = room(Program::Music);
    let engine = engine(&backend);
    engine.apply(settings(&[(JACK, None), (USB, None)]));
    assert!(wait_for(&engine, Duration::from_secs(5), |s| s.running));
    let mut stopped = settings(&[(JACK, None), (USB, None)]);
    stopped.running = false;
    engine.apply(stopped);
    assert!(wait_for(&engine, Duration::from_secs(2), |s| !s.running
        && s.sinks.is_empty()));
}
