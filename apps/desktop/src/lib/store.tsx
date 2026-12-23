import { createContext, useCallback, useContext, useEffect, useMemo, useReducer, useRef } from "react";
import type { ReactNode } from "react";
import { connect } from "./api";
import type { Api } from "./api";
import type {
  BackendInfo,
  CalibrationResult,
  DeviceId,
  DeviceInfo,
  EngineSettings,
  EngineStatus,
  SinkPatch,
  SourceSelection,
} from "./types";
import { DEFAULT_SETTINGS, STOPPED } from "./types";

export type CalibrationPhase =
  | { phase: "closed" }
  | { phase: "ready"; id: DeviceId }
  | { phase: "measuring"; id: DeviceId; startedAt: number }
  | { phase: "done"; id: DeviceId; result: CalibrationResult }
  | { phase: "failed"; id: DeviceId; error: string };

interface State {
  ready: boolean;
  backend: BackendInfo | null;
  settings: EngineSettings;
  devices: DeviceInfo[];
  status: EngineStatus;
  calibration: CalibrationPhase;
  error: string | null;
}

type Action =
  | { type: "loaded"; backend: BackendInfo; settings: EngineSettings; devices: DeviceInfo[]; status: EngineStatus }
  | { type: "status"; status: EngineStatus }
  | { type: "devices"; devices: DeviceInfo[] }
  | { type: "settings"; settings: EngineSettings }
  | { type: "calibration"; calibration: CalibrationPhase }
  | { type: "error"; error: string | null };

const initial: State = {
  ready: false,
  backend: null,
  settings: DEFAULT_SETTINGS,
  devices: [],
  status: STOPPED,
  calibration: { phase: "closed" },
  error: null,
};

function reduce(state: State, action: Action): State {
  switch (action.type) {
    case "loaded":
      return { ...state, ready: true, backend: action.backend, settings: action.settings, devices: action.devices, status: action.status };
    case "status":
      return { ...state, status: action.status };
    case "devices":
      return { ...state, devices: action.devices };
    case "settings":
      return { ...state, settings: action.settings };
    case "calibration":
      return { ...state, calibration: action.calibration };
    case "error":
      return { ...state, error: action.error };
  }
}

export interface Actions {
  setRunning(running: boolean): void;
  setSource(source: SourceSelection): void;
  updateSink(id: DeviceId, patch: SinkPatch): void;
  setMicrophone(id: DeviceId | null): void;
  setMargin(marginMs: number): void;
  openCalibration(id: DeviceId): void;
  startCalibration(): void;
  closeCalibration(): void;
  dismissError(): void;
}

const StateContext = createContext<State>(initial);
const ActionsContext = createContext<Actions | null>(null);

function describe(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "Something went wrong.";
}

export function AppProvider({ children }: { children: ReactNode }) {
  const [state, dispatch] = useReducer(reduce, initial);
  const api = useRef<Api | null>(null);
  const calibration = useRef<CalibrationPhase>(initial.calibration);
  calibration.current = state.calibration;

  useEffect(() => {
    let disposed = false;
    const releases: Array<() => void> = [];
    void connect().then(async (connected) => {
      if (disposed) return;
      api.current = connected;
      releases.push(
        connected.onStatus((status) => dispatch({ type: "status", status })),
        connected.onDevices((devices) => dispatch({ type: "devices", devices })),
        connected.onSettings((settings) => dispatch({ type: "settings", settings })),
      );
      try {
        const snapshot = await connected.snapshot();
        if (!disposed) dispatch({ type: "loaded", ...snapshot });
      } catch (error) {
        dispatch({ type: "error", error: describe(error) });
      }
    });
    return () => {
      disposed = true;
      releases.forEach((release) => release());
    };
  }, []);

  const run = useCallback((task: (api: Api) => Promise<EngineSettings>) => {
    const current = api.current;
    if (!current) return;
    task(current).then(
      (settings) => dispatch({ type: "settings", settings }),
      (error: unknown) => dispatch({ type: "error", error: describe(error) }),
    );
  }, []);

  const actions = useMemo<Actions>(
    () => ({
      setRunning: (running) => run((a) => a.setRunning(running)),
      setSource: (source) => run((a) => a.setSource(source)),
      updateSink: (id, patch) => run((a) => a.updateSink(id, patch)),
      setMicrophone: (id) => run((a) => a.setMicrophone(id)),
      setMargin: (marginMs) => run((a) => a.setMargin(marginMs)),
      openCalibration: (id) => dispatch({ type: "calibration", calibration: { phase: "ready", id } }),
      startCalibration: () => {
        const current = api.current;
        const phase = calibration.current;
        if (!current || phase.phase === "closed" || phase.phase === "measuring") return;
        const { id } = phase;
        dispatch({ type: "calibration", calibration: { phase: "measuring", id, startedAt: performance.now() } });
        current.calibrate(id).then(
          async (result) => {
            dispatch({ type: "calibration", calibration: { phase: "done", id, result } });
            const snapshot = await current.snapshot();
            dispatch({ type: "settings", settings: snapshot.settings });
          },
          (error: unknown) => dispatch({ type: "calibration", calibration: { phase: "failed", id, error: describe(error) } }),
        );
      },
      closeCalibration: () => {
        if (calibration.current.phase !== "measuring") {
          dispatch({ type: "calibration", calibration: { phase: "closed" } });
        }
      },
      dismissError: () => dispatch({ type: "error", error: null }),
    }),
    [run],
  );

  return (
    <StateContext.Provider value={state}>
      <ActionsContext.Provider value={actions}>{children}</ActionsContext.Provider>
    </StateContext.Provider>
  );
}

export function useAppState(): State {
  return useContext(StateContext);
}

export function useActions(): Actions {
  const actions = useContext(ActionsContext);
  if (!actions) throw new Error("useActions must be used inside AppProvider");
  return actions;
}
