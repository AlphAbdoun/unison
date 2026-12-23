import { displayName, microphones, resolveSource, secondaryName } from "../lib/model";
import type { DeviceInfo } from "../lib/types";
import { useActions, useAppState } from "../lib/store";
import type { SourceSelection } from "../lib/types";
import { Slider } from "./Controls";
import { Dialog } from "./Dialog";

const DEFAULT_VALUE = "__default__";

function optionLabel(device: DeviceInfo): string {
  const second = secondaryName(device);
  return second ? `${displayName(device)} (${second})` : displayName(device);
}

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const { settings, devices, backend } = useAppState();
  const { setSource, setMicrophone, setMargin } = useActions();
  const outputs = devices.filter((d) => d.flow === "render" && d.state === "active");
  const mics = microphones(devices);
  const defaultOutput = devices.find((d) => d.flow === "render" && d.isDefault);
  const source = resolveSource(settings, devices);

  const sourceValue = settings.source.kind === "device" ? settings.source.id : DEFAULT_VALUE;

  return (
    <Dialog title="Settings" onClose={onClose}>
      <div className="settings">
        <label className="field">
          <span className="field-label">Capture source</span>
          <select
            value={sourceValue}
            onChange={(e) => {
              const value = e.currentTarget.value;
              const next: SourceSelection = value === DEFAULT_VALUE ? { kind: "defaultOutput" } : { kind: "device", id: value };
              setSource(next);
            }}
          >
            <option value={DEFAULT_VALUE}>
              Windows default output{defaultOutput ? ` (${displayName(defaultOutput)})` : ""}
            </option>
            {outputs.map((d) => (
              <option key={d.id} value={d.id}>
                {optionLabel(d)}
              </option>
            ))}
          </select>
          <span className="field-help">
            Unison records what this output plays. Choose an output nobody listens to, ideally a virtual cable set as the
            Windows default, so the original sound does not reach anyone early.
          </span>
        </label>

        {source && source.transport !== "virtual" ? (
          <p className="field-note">
            {displayName(source)} is a real output, so it keeps playing the sound without delay. Install a virtual cable such
            as VB-CABLE and make it the default output for the cleanest result.
          </p>
        ) : null}

        <label className="field">
          <span className="field-label">Microphone for measurements</span>
          <select
            value={settings.microphone ?? DEFAULT_VALUE}
            onChange={(e) => {
              const value = e.currentTarget.value;
              setMicrophone(value === DEFAULT_VALUE ? null : value);
            }}
          >
            <option value={DEFAULT_VALUE}>Default input</option>
            {mics.map((d) => (
              <option key={d.id} value={d.id}>
                {optionLabel(d)}
              </option>
            ))}
          </select>
        </label>

        <div className="field">
          <span className="field-label">
            Safety margin <strong>{Math.round(settings.marginMs)} ms</strong>
          </span>
          <Slider label="Safety margin" min={0} max={50} step={1} value={settings.marginMs} onChange={setMargin} />
          <span className="field-help">
            Extra headroom above the slowest output. Raise it if you hear dropouts on a busy PC; lower it for less delay.
          </span>
        </div>

        <div className="about">
          <span>Unison 0.1.0</span>
          <span>Audio backend: {backend?.name ?? "unknown"}</span>
        </div>
      </div>
    </Dialog>
  );
}
