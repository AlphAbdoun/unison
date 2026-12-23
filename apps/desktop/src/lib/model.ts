import type {
  DeviceId,
  DeviceInfo,
  EngineSettings,
  EngineStatus,
  SinkSettings,
  SinkStatus,
  Transport,
} from "./types";

export const DEFAULT_SINK: SinkSettings = {
  enabled: false,
  gainDb: 0,
  muted: false,
  trimMs: 0,
  calibratedMs: null,
  calibrationConfidence: null,
};

/** Typical latency outside the PC per transport, in milliseconds. Mirrors the engine presets. */
export function presetLatencyMs(transport: Transport): number {
  switch (transport) {
    case "wired":
    case "virtual":
      return 1;
    case "usb":
      return 8;
    case "hdmi":
      return 25;
    case "bluetooth":
      return 190;
    case "bluetoothLe":
      return 70;
    case "unknown":
      return 20;
  }
}

export function transportLabel(transport: Transport): string {
  switch (transport) {
    case "wired":
      return "Wired";
    case "usb":
      return "USB";
    case "bluetooth":
      return "Bluetooth";
    case "bluetoothLe":
      return "LE Audio";
    case "hdmi":
      return "HDMI";
    case "virtual":
      return "Virtual";
    case "unknown":
      return "Output";
  }
}

const PRODUCT_NAMED: Transport[] = ["bluetooth", "bluetoothLe", "usb"];

/**
 * The name a listener recognises. Bluetooth and USB endpoints carry the product name in their
 * adapter ("WH-1000XM4"); built-in jacks share one adapter ("Realtek(R) Audio") and are told apart
 * by their endpoint name ("Headphones", "Speakers").
 */
export function displayName(device: DeviceInfo): string {
  if (device.adapter.length > 0 && PRODUCT_NAMED.includes(device.transport)) return device.adapter;
  return device.name;
}

/** The other half of the device's name, shown under `displayName`. */
export function secondaryName(device: DeviceInfo): string {
  return displayName(device) === device.name ? device.adapter : device.name;
}

export function sinkSettings(settings: EngineSettings, id: DeviceId): SinkSettings {
  return settings.sinks[id] ?? DEFAULT_SINK;
}

/** The endpoint the engine captures from, resolved against the current device list. */
export function resolveSource(settings: EngineSettings, devices: DeviceInfo[]): DeviceInfo | null {
  if (settings.source.kind === "device") {
    const { id } = settings.source;
    return devices.find((d) => d.id === id) ?? null;
  }
  return devices.find((d) => d.flow === "render" && d.isDefault) ?? null;
}

export interface OutputView {
  device: DeviceInfo;
  settings: SinkSettings;
  status: SinkStatus | null;
  isSource: boolean;
}

const TRANSPORT_ORDER: Transport[] = ["bluetooth", "bluetoothLe", "usb", "wired", "hdmi", "unknown", "virtual"];

/** Every output the listener can pick, enabled ones first. */
export function outputViews(
  devices: DeviceInfo[],
  settings: EngineSettings,
  status: EngineStatus,
): OutputView[] {
  const source = resolveSource(settings, devices);
  const byId = new Map(status.sinks.map((s) => [s.id, s]));
  const known = new Set(devices.map((d) => d.id));

  const views: OutputView[] = devices
    .filter((d) => d.flow === "render" && (d.state === "active" || sinkSettings(settings, d.id).enabled))
    .map((device) => ({
      device,
      settings: sinkSettings(settings, device.id),
      status: byId.get(device.id) ?? null,
      isSource: source?.id === device.id,
    }));

  for (const sink of status.sinks) {
    if (!known.has(sink.id)) {
      views.push({
        device: {
          id: sink.id,
          name: sink.name,
          adapter: "",
          flow: "render",
          transport: sink.transport,
          formFactor: "headphones",
          state: "notPresent",
          isDefault: false,
          isHandsFree: false,
          format: sink.format,
        },
        settings: sinkSettings(settings, sink.id),
        status: sink,
        isSource: false,
      });
    }
  }

  return views.sort((a, b) => {
    if (a.isSource !== b.isSource) return a.isSource ? 1 : -1;
    if (a.settings.enabled !== b.settings.enabled) return a.settings.enabled ? -1 : 1;
    const ta = TRANSPORT_ORDER.indexOf(a.device.transport);
    const tb = TRANSPORT_ORDER.indexOf(b.device.transport);
    if (ta !== tb) return ta - tb;
    return displayName(a.device).localeCompare(displayName(b.device));
  });
}

export function microphones(devices: DeviceInfo[]): DeviceInfo[] {
  return devices.filter((d) => d.flow === "capture" && d.state === "active");
}
