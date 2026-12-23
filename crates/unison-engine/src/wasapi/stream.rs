//! Event-driven shared-mode capture and render streams.

use super::WinResultExt;
use crate::backend::{CaptureStream, Packet, RenderStream};
use crate::error::{BackendError, BackendResult};
use crate::model::StreamFormat;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// 100-nanosecond units per second, the unit of `REFERENCE_TIME` and QPC packet positions.
const HNS_PER_SECOND: f64 = 10_000_000.0;

/// Capture buffer length. Loopback packets are drained every period; the slack only absorbs a
/// late wake-up.
const CAPTURE_BUFFER_HNS: i64 = 1_000_000;

struct Event(HANDLE);

impl Event {
    fn new() -> BackendResult<Self> {
        // SAFETY: creates an unnamed auto-reset event owned by this wrapper.
        unsafe { CreateEventW(None, false, false, None) }
            .backend()
            .map(Self)
    }

    fn wait(&self, timeout: Duration) -> bool {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the handle is valid for the lifetime of `self`.
        unsafe { WaitForSingleObject(self.0, millis) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle was created by CreateEventW and is closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Float32 format at the endpoint's mix rate and channel count.
fn float_format(client: &IAudioClient) -> BackendResult<(WAVEFORMATEXTENSIBLE, StreamFormat)> {
    // SAFETY: GetMixFormat returns a CoTaskMem block freed right after reading two fields.
    let (rate, channels, mask) = unsafe {
        let mix = client.GetMixFormat().backend()?;
        let rate = (*mix).nSamplesPerSec;
        let channels = (*mix).nChannels;
        let mask = if u32::from((*mix).wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
            (*mix.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask
        } else {
            0
        };
        CoTaskMemFree(Some(mix as *const _));
        (rate, channels, mask)
    };

    let block_align = channels * 4;
    let format = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    };
    Ok((
        format,
        StreamFormat {
            sample_rate: rate,
            channels,
        },
    ))
}

pub(super) struct WasapiCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Event,
    format: StreamFormat,
    period: f64,
    silence: Vec<f32>,
}

impl WasapiCapture {
    pub(super) fn open(device: &IMMDevice, loopback: bool) -> BackendResult<Self> {
        // SAFETY: COM calls on an initialised thread with valid format and event handles.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).backend()?;
            let (wave, format) = float_format(&client)?;
            let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if loopback {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    CAPTURE_BUFFER_HNS,
                    0,
                    std::ptr::from_ref(&wave).cast::<WAVEFORMATEX>(),
                    None,
                )
                .backend()?;

            let event = Event::new()?;
            client.SetEventHandle(event.0).backend()?;
            let capture: IAudioCaptureClient = client.GetService().backend()?;

            let mut default_period = 0_i64;
            client
                .GetDevicePeriod(Some(&mut default_period), None)
                .backend()?;
            let buffer = client.GetBufferSize().backend()? as usize;

            Ok(Self {
                client,
                capture,
                event,
                format,
                period: default_period as f64 / HNS_PER_SECOND,
                silence: vec![0.0; buffer * usize::from(format.channels)],
            })
        }
    }
}

impl CaptureStream for WasapiCapture {
    fn format(&self) -> StreamFormat {
        self.format
    }

    fn period(&self) -> f64 {
        self.period
    }

    fn start(&mut self) -> BackendResult<()> {
        // SAFETY: COM call on the owning thread.
        unsafe { self.client.Start() }.backend()
    }

    fn read(
        &mut self,
        timeout: Duration,
        on_packet: &mut dyn FnMut(Packet<'_>),
    ) -> BackendResult<bool> {
        self.event.wait(timeout);
        let channels = usize::from(self.format.channels);
        let mut delivered = false;

        loop {
            // SAFETY: COM call on the owning thread.
            let pending = unsafe { self.capture.GetNextPacketSize() }.backend()?;
            if pending == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            let mut qpc = 0_u64;
            // SAFETY: the out pointers are valid; the buffer stays valid until ReleaseBuffer.
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
                    .backend()?;
            }
            let count = frames as usize;
            let samples = count * channels;
            let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null();
            let slice: &[f32] = if silent {
                if self.silence.len() < samples {
                    self.silence.resize(samples, 0.0);
                }
                &self.silence[..samples]
            } else {
                // SAFETY: WASAPI hands out `frames` frames of float32 in the negotiated format,
                // aligned and valid until ReleaseBuffer below.
                unsafe { std::slice::from_raw_parts(data.cast::<f32>(), samples) }
            };
            on_packet(Packet {
                data: slice,
                frames: count,
                time: qpc as f64 / HNS_PER_SECOND,
            });
            // SAFETY: releases exactly the frames obtained from GetBuffer.
            unsafe { self.capture.ReleaseBuffer(frames) }.backend()?;
            delivered = true;
        }

        Ok(delivered)
    }
}

impl Drop for WasapiCapture {
    fn drop(&mut self) {
        // SAFETY: COM call on the owning thread.
        let _ = unsafe { self.client.Stop() };
    }
}

pub(super) struct WasapiRender {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: Event,
    format: StreamFormat,
    buffer_frames: usize,
    period: f64,
    latency: f64,
}

impl WasapiRender {
    pub(super) fn open(device: &IMMDevice) -> BackendResult<Self> {
        // SAFETY: COM calls on an initialised thread with valid format and event handles.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).backend()?;
            let (wave, format) = float_format(&client)?;
            let mut default_period = 0_i64;
            client
                .GetDevicePeriod(Some(&mut default_period), None)
                .backend()?;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    default_period * 2,
                    0,
                    std::ptr::from_ref(&wave).cast::<WAVEFORMATEX>(),
                    None,
                )
                .backend()?;

            let event = Event::new()?;
            client.SetEventHandle(event.0).backend()?;
            let render: IAudioRenderClient = client.GetService().backend()?;
            let buffer_frames = client.GetBufferSize().backend()? as usize;
            let latency = client.GetStreamLatency().backend()?;

            Ok(Self {
                client,
                render,
                event,
                format,
                buffer_frames,
                period: default_period as f64 / HNS_PER_SECOND,
                latency: latency as f64 / HNS_PER_SECOND,
            })
        }
    }
}

impl RenderStream for WasapiRender {
    fn format(&self) -> StreamFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn period(&self) -> f64 {
        self.period
    }

    fn latency(&self) -> f64 {
        self.latency
    }

    fn start(&mut self) -> BackendResult<()> {
        // SAFETY: COM call on the owning thread.
        unsafe { self.client.Start() }.backend()
    }

    fn wait(&mut self, timeout: Duration) -> BackendResult<bool> {
        Ok(self.event.wait(timeout))
    }

    fn padding(&mut self) -> BackendResult<usize> {
        // SAFETY: COM call on the owning thread.
        unsafe { self.client.GetCurrentPadding() }
            .backend()
            .map(|p| p as usize)
    }

    fn write(&mut self, data: &[f32]) -> BackendResult<()> {
        let channels = usize::from(self.format.channels);
        let frames = data.len() / channels;
        if frames == 0 {
            return Ok(());
        }
        let count =
            u32::try_from(frames).map_err(|_| BackendError::other("render block is too large"))?;
        // SAFETY: GetBuffer returns room for `frames` frames of the negotiated float32 format;
        // exactly that many samples are copied before ReleaseBuffer.
        unsafe {
            let buffer = self.render.GetBuffer(count).backend()?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), buffer.cast::<f32>(), frames * channels);
            self.render.ReleaseBuffer(count, 0).backend()
        }
    }
}

impl Drop for WasapiRender {
    fn drop(&mut self) {
        // SAFETY: COM call on the owning thread.
        let _ = unsafe { self.client.Stop() };
    }
}
