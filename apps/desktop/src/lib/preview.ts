import type { Api, Unlisten } from "./api";
import { DEFAULT_SINK, presetLatencyMs } from "./model";
import { planAlignment } from "./plan";
import type {
  CalibrationResult,
  DeviceInfo,
  EngineSettings,
  EngineStatus,
  SinkStatus,
  Snapshot,
} from "./types";
import { DEFAULT_SETTINGS, STOPPED } from "./types";

/**
 * In-browser stand-in for the engine, used when the interface runs outside the desktop app
 * (UI development and documentation screenshots). It mirrors the simulated living room of the
 * Rust engine and the same alignment rules, but produces no sound.
 */

interface PreviewDevice {
  info: DeviceInfo;
  trueLatencyMs: number;
  ppm: number;
}

function output(
  id: string,
  name: string,
  adapter: string,
  transport: DeviceInfo["transport"],
  rate: number,
  extra: Partial<DeviceInfo> = {},
): DeviceInfo {
  return {
    id,
    name,
    adapter,
    flow: "render",
    transport,
    formFactor: "headphones",
    state: "active",
    isDefault: false,
    isHandsFree: false,
    format: { sampleRate: rate, channels: 2 },
    ...extra,
  };
}

const DEVICES: PreviewDevice[] = [
  {
    info: output("sim:cable", "CABLE Input", "VB-Audio Virtual Cable", "virtual", 48000, {
      formFactor: "speakers",
      isDefault: true,
    }),
    trueLatencyMs: 0,
    ppm: 0,
  },
  {
    info: output("sim:bt-sony", "Headphones", "WH-1000XM4", "bluetooth", 44100),
    trueLatencyMs: 212.4,
    ppm: -38,
  },
  {
    info: output("sim:bt-buds", "Headphones", "Galaxy Buds2 Pro", "bluetooth", 48000),
    trueLatencyMs: 168.1,
    ppm: 51,
  },
  {
    info: output("sim:usb", "Headset Earphone", "Jabra Evolve2 65", "usb", 48000),
    trueLatencyMs: 8.5,
    ppm: 62,
  },
  {
    info: output("sim:jack", "Headphones", "Realtek(R) Audio", "wired", 48000),
    trueLatencyMs: 1.2,
    ppm: 4,
  },
  {
    info: output("sim:speakers", "Speakers", "Realtek(R) Audio", "wired", 48000, {
      formFactor: "speakers",
    }),
    trueLatencyMs: 1.5,
    ppm: 4,
  },
  {
    info: output("sim:bt-sony-hf", "Headset", "WH-1000XM4 Hands-Free", "bluetooth", 16000, {
      formFactor: "headset",
      isHandsFree: true,
      format: { sampleRate: 16000, channels: 1 },
    }),
    trueLatencyMs: 150,
    ppm: -38,
  },
  {
    info: {
      id: "sim:mic",
      name: "Microphone Array",
      adapter: "Realtek(R) Audio",
      flow: "capture",
      transport: "wired",
      formFactor: "microphone",
      state: "active",
      isDefault: true,
      isHandsFree: false,
      format: { sampleRate: 48000, channels: 1 },
    },
    trueLatencyMs: 0,
    ppm: 0,
  },
];

const MIN_PIPELINE_MS = 58.7;
const TICK_MS = 50;

function readInitialSettings(): EngineSettings {
  const params = new URLSearchParams(window.location.search);
  if (!params.has("demo")) {
    return structuredClone(DEFAULT_SETTINGS);
  }
  return {
    ...structuredClone(DEFAULT_SETTINGS),
    running: true,
    sinks: {
      "sim:bt-sony": { ...DEFAULT_SINK, enabled: true, calibratedMs: 212.4, calibrationConfidence: 0.94 },
      "sim:bt-buds": { ...DEFAULT_SINK, enabled: true, gainDb: -3 },
      "sim:jack": { ...DEFAULT_SINK, enabled: true, calibratedMs: 1.2, calibrationConfidence: 0.97 },
      "sim:usb": { ...DEFAULT_SINK, enabled: true, trimMs: 2 },
    },
  };
}

export function createPreviewApi(): Api {
  let settings = readInitialSettings();
  let status: EngineStatus = STOPPED;
  let calibrating: string | null = null;
  let startedAt = performance.now();
  const sinceStart = new Map<string, number>();
  const statusHandlers = new Set<(s: EngineStatus) => void>();
  const settingsHandlers = new Set<(s: EngineSettings) => void>();

  const devices = DEVICES.map((d) => d.info);
  const source = (): PreviewDevice | undefined =>
    settings.source.kind === "device"
      ? DEVICES.find((d) => settings.source.kind === "device" && d.info.id === settings.source.id)
      : DEVICES.find((d) => d.info.isDefault && d.info.flow === "render");

  const music = (t: number, offset: number): number => {
    const beat = (t * 2 + offset) % 1;
    const envelope = 0.35 + 0.45 * Math.exp(-beat * 4) + 0.1 * Math.sin(t * 0.7 + offset);
    return Math.min(0.98, envelope * (0.9 + 0.1 * Math.random()));
  };

  const tick = (): void => {
    const now = performance.now();
    const t = (now - startedAt) / 1000;
    const src = source();
    const enabled = Object.entries(settings.sinks).filter(([id, s]) => s?.enabled && id !== src?.info.id);
    const clash = src !== undefined && Object.entries(settings.sinks).some(([id, s]) => s?.enabled && id === src.info.id);

    if (!settings.running || calibrating !== null || src === undefined || clash) {
      sinceStart.clear();
      status = {
        ...STOPPED,
        calibrating,
        problem: clash
          ? `${src?.info.adapter ?? "This output"} is the capture source, so it can't also be a listener output. Pick another source or turn this output off.`
          : null,
      };
    } else {
      const live = enabled.flatMap(([id, s]) => {
        const device = DEVICES.find((d) => d.info.id === id);
        return device && s ? [{ device, settings: s }] : [];
      });
      const plan = planAlignment(
        live.map(({ device, settings: s }) => ({
          minPipelineMs: MIN_PIPELINE_MS,
          externalMs: s.calibratedMs ?? presetLatencyMs(device.info.transport),
          trimMs: s.trimMs,
        })),
        settings.marginMs,
      );

      const sinks: SinkStatus[] = live.map(({ device, settings: s }, i) => {
        const target = plan.targets[i];
        if (!sinceStart.has(device.info.id)) sinceStart.set(device.info.id, now);
        const age = (now - (sinceStart.get(device.info.id) ?? now)) / 1000;
        const externalMs = s.calibratedMs ?? presetLatencyMs(device.info.transport);
        const level = s.muted ? 0 : music(t, i * 0.37) * 10 ** (s.gainDb / 20);
        const settle = Math.exp(-age / 6);
        return {
          id: device.info.id,
          name: `${device.info.name} (${device.info.adapter})`,
          transport: device.info.transport,
          state: age < 0.4 ? "starting" : "streaming",
          message: null,
          format: device.info.format,
          targetMs: target?.pipelineMs ?? 0,
          measuredMs: (target?.pipelineMs ?? 0) + (Math.random() - 0.5) * 0.12,
          minPipelineMs: MIN_PIPELINE_MS,
          externalMs,
          calibrated: s.calibratedMs !== null,
          heardMs: (target?.pipelineMs ?? 0) + externalMs,
          driftPpm: -device.ppm * (1 - settle),
          underruns: 0,
          resyncs: 1,
          peak: [level, level * (0.85 + 0.15 * Math.sin(t * 3 + i))],
          late: target?.late ?? false,
        };
      });

      const sourceLevel = music(t, 0);
      status = {
        running: true,
        source: {
          id: src.info.id,
          name: `${src.info.name} (${src.info.adapter})`,
          state: "capturing",
          format: src.info.format,
          peak: [sourceLevel, sourceLevel * 0.92],
        },
        commonLatencyMs: plan.commonLatencyMs,
        bottleneck: plan.bottleneck === null ? null : (live[plan.bottleneck]?.device.info.id ?? null),
        sinks,
        problem: null,
        calibrating,
      };
    }
    statusHandlers.forEach((h) => h(status));
  };

  window.setInterval(tick, TICK_MS);
  tick();

  const change = async (mutate: (s: EngineSettings) => void): Promise<EngineSettings> => {
    const next = structuredClone(settings);
    mutate(next);
    settings = next;
    if (!next.running) startedAt = performance.now();
    settingsHandlers.forEach((h) => h(settings));
    return settings;
  };

  const subscribe = <T,>(set: Set<(v: T) => void>, handler: (v: T) => void): Unlisten => {
    set.add(handler);
    return () => set.delete(handler);
  };

  return {
    snapshot: async (): Promise<Snapshot> => ({
      backend: { name: "Browser preview", simulated: true },
      settings,
      devices,
      status,
    }),
    setRunning: (running) => change((s) => (s.running = running)),
    setSource: (selection) =>
      change((s) => {
        if (selection.kind === "device") {
          const existing = s.sinks[selection.id];
          if (existing) existing.enabled = false;
        }
        s.source = selection;
      }),
    updateSink: (id, patch) =>
      change((s) => {
        const sink = { ...(s.sinks[id] ?? DEFAULT_SINK) };
        if (patch.enabled !== undefined) sink.enabled = patch.enabled;
        if (patch.gainDb !== undefined) sink.gainDb = Math.max(-60, Math.min(6, patch.gainDb));
        if (patch.muted !== undefined) sink.muted = patch.muted;
        if (patch.trimMs !== undefined) sink.trimMs = Math.max(-250, Math.min(250, patch.trimMs));
        if (patch.clearCalibration) {
          sink.calibratedMs = null;
          sink.calibrationConfidence = null;
        }
        s.sinks[id] = sink;
      }),
    setMicrophone: (id) => change((s) => (s.microphone = id)),
    setMargin: (marginMs) => change((s) => (s.marginMs = Math.max(0, Math.min(100, marginMs)))),
    refreshDevices: async () => undefined,
    calibrate: async (id): Promise<CalibrationResult> => {
      calibrating = id;
      await new Promise((resolve) => window.setTimeout(resolve, 4200));
      calibrating = null;
      const device = DEVICES.find((d) => d.info.id === id);
      const truth = device?.trueLatencyMs ?? 20;
      const bursts = [0, 1, 2].map(() => truth + (Math.random() - 0.5) * 0.4);
      const sorted = [...bursts].sort((a, b) => a - b);
      const result: CalibrationResult = {
        device: id,
        externalMs: sorted[1] ?? truth,
        spreadMs: (sorted[2] ?? 0) - (sorted[0] ?? 0),
        confidence: 0.9 + Math.random() * 0.08,
        accepted: true,
        burstsMs: bursts,
      };
      await change((s) => {
        const sink = { ...(s.sinks[id] ?? DEFAULT_SINK) };
        sink.calibratedMs = result.externalMs;
        sink.calibrationConfidence = result.confidence;
        s.sinks[id] = sink;
      });
      return result;
    },
    onStatus: (handler) => subscribe(statusHandlers, handler),
    onDevices: () => () => undefined,
    onSettings: (handler) => subscribe(settingsHandlers, handler),
  };
}
