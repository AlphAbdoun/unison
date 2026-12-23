import type {
  CalibrationResult,
  DeviceId,
  DeviceInfo,
  EngineSettings,
  EngineStatus,
  SinkPatch,
  Snapshot,
  SourceSelection,
} from "./types";

export type Unlisten = () => void;

/** Everything the interface can ask of the engine. */
export interface Api {
  snapshot(): Promise<Snapshot>;
  setRunning(running: boolean): Promise<EngineSettings>;
  setSource(source: SourceSelection): Promise<EngineSettings>;
  updateSink(id: DeviceId, patch: SinkPatch): Promise<EngineSettings>;
  setMicrophone(id: DeviceId | null): Promise<EngineSettings>;
  setMargin(marginMs: number): Promise<EngineSettings>;
  refreshDevices(): Promise<void>;
  calibrate(id: DeviceId): Promise<CalibrationResult>;
  onStatus(handler: (status: EngineStatus) => void): Unlisten;
  onDevices(handler: (devices: DeviceInfo[]) => void): Unlisten;
  onSettings(handler: (settings: EngineSettings) => void): Unlisten;
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

async function tauriApi(): Promise<Api> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");

  const subscribe = <T,>(event: string, handler: (payload: T) => void): Unlisten => {
    let active = true;
    let release: Unlisten | null = null;
    void listen<T>(event, (e) => handler(e.payload)).then((unlisten) => {
      if (active) {
        release = unlisten;
      } else {
        unlisten();
      }
    });
    return () => {
      active = false;
      release?.();
    };
  };

  return {
    snapshot: () => invoke<Snapshot>("snapshot"),
    setRunning: (running) => invoke("set_running", { running }),
    setSource: (source) => invoke("set_source", { source }),
    updateSink: (id, patch) => invoke("update_sink", { id, patch }),
    setMicrophone: (id) => invoke("set_microphone", { id }),
    setMargin: (marginMs) => invoke("set_margin", { marginMs }),
    refreshDevices: () => invoke("refresh_devices"),
    calibrate: (id) => invoke("calibrate", { id }),
    onStatus: (handler) => subscribe("engine://status", handler),
    onDevices: (handler) => subscribe("engine://devices", handler),
    onSettings: (handler) => subscribe("settings://changed", handler),
  };
}

/** The Tauri bridge inside the app, the in-browser preview everywhere else. */
export async function connect(): Promise<Api> {
  if (isTauri()) {
    return tauriApi();
  }
  const { createPreviewApi } = await import("./preview");
  return createPreviewApi();
}
