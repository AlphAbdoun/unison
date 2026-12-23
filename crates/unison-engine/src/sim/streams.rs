//! Simulated capture and render streams.

use super::{SimDevice, World};
use crate::backend::{CaptureStream, Packet, RenderStream};
use crate::error::{BackendError, BackendResult};
use crate::model::StreamFormat;
use std::sync::Arc;
use std::time::Duration;

struct Jitter(u64);

impl Jitter {
    fn next(&mut self, max: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * max
    }
}

fn sleep_until(world: &World, deadline: f64) {
    let wait = deadline - world.now();
    if wait > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(wait));
    }
}

fn effective_rate(device: &SimDevice) -> f64 {
    f64::from(device.format.sample_rate) * (1.0 + device.ppm * 1e-6)
}

enum Kind {
    Loopback,
    Microphone,
}

pub(super) struct SimCapture {
    world: Arc<World>,
    device: SimDevice,
    kind: Kind,
    rate: f64,
    started: f64,
    produced: u64,
    buf: Vec<f32>,
    jitter: Jitter,
    noise: Jitter,
}

impl SimCapture {
    pub(super) fn loopback(world: Arc<World>, device: SimDevice) -> Self {
        Self::new(world, device, Kind::Loopback)
    }

    pub(super) fn microphone(world: Arc<World>, device: SimDevice) -> Self {
        Self::new(world, device, Kind::Microphone)
    }

    fn new(world: Arc<World>, device: SimDevice, kind: Kind) -> Self {
        let channels = usize::from(device.format.channels);
        Self {
            rate: effective_rate(&device),
            buf: vec![0.0; device.period_frames * channels],
            world,
            device,
            kind,
            started: 0.0,
            produced: 0,
            jitter: Jitter(0xA076_1D64_78BD_642F),
            noise: Jitter(0xE703_7ED1_A0B4_28DB),
        }
    }

    fn fill(&mut self, time: f64) {
        let channels = usize::from(self.device.format.channels);
        let nominal = f64::from(self.device.format.sample_rate);
        let program = self.world.program();
        for (i, frame) in self.buf.chunks_exact_mut(channels).enumerate() {
            match self.kind {
                Kind::Loopback => {
                    let device_time = (self.produced as f64 + i as f64) / nominal;
                    let [l, r] = program.sample(device_time);
                    frame[0] = l;
                    if channels > 1 {
                        frame[1] = r;
                    }
                }
                Kind::Microphone => {
                    let t = time + i as f64 / self.rate;
                    let hiss = (self.noise.next(2.0) - 1.0) as f32 * 0.01;
                    frame.fill(self.world.listen(t) * 0.5 + hiss);
                }
            }
        }
    }
}

impl CaptureStream for SimCapture {
    fn format(&self) -> StreamFormat {
        self.device.format
    }

    fn period(&self) -> f64 {
        self.device.period_frames as f64 / f64::from(self.device.format.sample_rate)
    }

    fn start(&mut self) -> BackendResult<()> {
        self.started = self.world.now();
        Ok(())
    }

    fn read(
        &mut self,
        timeout: Duration,
        on_packet: &mut dyn FnMut(Packet<'_>),
    ) -> BackendResult<bool> {
        let deadline = self.world.now() + timeout.as_secs_f64();
        let period = self.device.period_frames as u64;
        loop {
            if !self.world.present(&self.device.id) {
                return Err(BackendError::invalidated("the device was removed"));
            }
            let now = self.world.now();
            let due = ((now - self.started) * self.rate).floor() as u64;
            let mut delivered = false;
            while due >= self.produced + period {
                let time = self.started + self.produced as f64 / self.rate;
                let silent = matches!(self.kind, Kind::Loopback)
                    && self.world.program() == super::Program::Idle;
                if !silent {
                    self.fill(time);
                    on_packet(Packet {
                        data: &self.buf,
                        frames: self.device.period_frames,
                        time,
                    });
                    delivered = true;
                }
                self.produced += period;
            }
            if delivered {
                return Ok(true);
            }
            if now >= deadline {
                return Ok(false);
            }
            let next = self.started
                + (self.produced + period) as f64 / self.rate
                + self.jitter.next(self.device.jitter);
            sleep_until(&self.world, next.min(deadline));
        }
    }
}

pub(super) struct SimRender {
    world: Arc<World>,
    device: SimDevice,
    rate: f64,
    started: Option<f64>,
    written: u64,
    jitter: Jitter,
}

impl SimRender {
    pub(super) fn new(world: Arc<World>, device: SimDevice) -> Self {
        Self {
            rate: effective_rate(&device),
            world,
            device,
            started: None,
            written: 0,
            jitter: Jitter(0x8EBC_6AF0_9C88_C6E3),
        }
    }

    fn played(&self, now: f64) -> u64 {
        self.started
            .map_or(0, |s| ((now - s) * self.rate).max(0.0).floor() as u64)
    }

    fn check(&self) -> BackendResult<()> {
        if self.world.present(&self.device.id) {
            Ok(())
        } else {
            Err(BackendError::invalidated("the device was removed"))
        }
    }
}

impl RenderStream for SimRender {
    fn format(&self) -> StreamFormat {
        self.device.format
    }

    fn buffer_frames(&self) -> usize {
        self.device.buffer_frames
    }

    fn period(&self) -> f64 {
        self.device.period_frames as f64 / f64::from(self.device.format.sample_rate)
    }

    fn latency(&self) -> f64 {
        self.device.stream_latency
    }

    fn start(&mut self) -> BackendResult<()> {
        self.check()?;
        let now = self.world.now();
        self.started = Some(now);
        let heard = now + self.device.stream_latency + self.device.external;
        self.world.open_track(&self.device.id, heard, self.rate);
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> BackendResult<bool> {
        self.check()?;
        let Some(started) = self.started else {
            return Ok(true);
        };
        let now = self.world.now();
        let room = (self.device.buffer_frames - self.device.period_frames) as u64;
        let target = self.written.saturating_sub(room);
        let ready = started + target as f64 / self.rate + self.jitter.next(self.device.jitter);
        let deadline = now + timeout.as_secs_f64();
        if ready > deadline {
            sleep_until(&self.world, deadline);
            return Ok(false);
        }
        sleep_until(&self.world, ready);
        Ok(true)
    }

    fn padding(&mut self) -> BackendResult<usize> {
        self.check()?;
        let played = self.played(self.world.now());
        if played > self.written {
            self.written = played;
        }
        Ok((self.written - played) as usize)
    }

    fn write(&mut self, data: &[f32]) -> BackendResult<()> {
        self.check()?;
        let channels = usize::from(self.device.format.channels);
        if self.started.is_some() {
            for (i, frame) in data.chunks_exact(channels).enumerate() {
                let mono = frame.iter().sum::<f32>() / channels as f32;
                self.world
                    .hear(&self.device.id, self.written + i as u64, mono);
            }
        }
        self.written += (data.len() / channels) as u64;
        Ok(())
    }
}
