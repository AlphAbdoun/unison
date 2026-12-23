import type { BackendInfo } from "../bindings/BackendInfo";
import type { DeviceInfo } from "../bindings/DeviceInfo";
import type { EngineSettings } from "../bindings/EngineSettings";
import type { EngineStatus } from "../bindings/EngineStatus";

export type { BackendInfo } from "../bindings/BackendInfo";
export type { CalibrationResult } from "../bindings/CalibrationResult";
export type { DeviceId } from "../bindings/DeviceId";
export type { DeviceInfo } from "../bindings/DeviceInfo";
export type { EngineSettings } from "../bindings/EngineSettings";
export type { EngineStatus } from "../bindings/EngineStatus";
export type { SinkSettings } from "../bindings/SinkSettings";
export type { SinkState } from "../bindings/SinkState";
export type { SinkStatus } from "../bindings/SinkStatus";
export type { SourceSelection } from "../bindings/SourceSelection";
export type { Transport } from "../bindings/Transport";

export interface Snapshot {
  backend: BackendInfo;
  settings: EngineSettings;
  devices: DeviceInfo[];
  status: EngineStatus;
}

export interface SinkPatch {
  enabled?: boolean;
  gainDb?: number;
  muted?: boolean;
  trimMs?: number;
  clearCalibration?: boolean;
}

export const STOPPED: EngineStatus = {
  running: false,
  source: null,
  commonLatencyMs: 0,
  bottleneck: null,
  sinks: [],
  problem: null,
  calibrating: null,
};

export const DEFAULT_SETTINGS: EngineSettings = {
  source: { kind: "defaultOutput" },
  sinks: {},
  microphone: null,
  marginMs: 10,
  running: false,
};
