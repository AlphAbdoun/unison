import { dbToSlider, formatDb, formatMs, formatPpm, formatRate, formatSignedMs, sliderToDb } from "../lib/format";
import { displayName, presetLatencyMs, secondaryName, transportLabel } from "../lib/model";
import type { OutputView } from "../lib/model";
import { useActions, useAppState } from "../lib/store";
import type { SinkState } from "../lib/types";
import { Chip, Slider, StereoMeter, Stepper, Toggle } from "./Controls";
import { AlertIcon, MuteIcon, SpeakerIcon, TargetIcon, TransportIcon } from "./Icons";

const STATE_CHIP: Record<SinkState, { tone: "ok" | "warn" | "bad" | "idle" | "info"; label: string }> = {
  starting: { tone: "info", label: "Starting" },
  streaming: { tone: "ok", label: "In sync" },
  stalled: { tone: "warn", label: "Not accepting audio" },
  disconnected: { tone: "bad", label: "Disconnected" },
  calibrating: { tone: "info", label: "Measuring" },
  failed: { tone: "bad", label: "Failed" },
};

export function OutputCard({ view }: { view: OutputView }) {
  const { device, settings, status, isSource } = view;
  const { settings: engine, status: engineStatus } = useAppState();
  const { updateSink, openCalibration } = useActions();

  const enabled = settings.enabled && !isSource;
  const running = engine.running && engineStatus.running;
  const externalMs = settings.calibratedMs ?? presetLatencyMs(device.transport);
  const calibrated = settings.calibratedMs !== null;
  const muted = settings.muted || settings.gainDb <= -60;
  const connected = device.state === "active";
  const isBottleneck = engineStatus.bottleneck === device.id;

  let chip: { tone: "ok" | "warn" | "bad" | "idle" | "info"; label: string };
  if (isSource) chip = { tone: "info", label: "Capture source" };
  else if (!connected) chip = { tone: "idle", label: "Not connected" };
  else if (!enabled) chip = { tone: "idle", label: "Off" };
  else if (engineStatus.calibrating === device.id) chip = STATE_CHIP.calibrating;
  else if (!running) chip = { tone: "idle", label: "Ready" };
  else chip = status ? STATE_CHIP[status.state] : STATE_CHIP.starting;

  const format = device.format ?? status?.format ?? null;

  return (
    <article className="card output" data-enabled={enabled} data-transport={device.transport} data-source={isSource}>
      <header className="output-head">
        <span className="transport-badge">
          <TransportIcon transport={device.transport} size={20} />
        </span>
        <div className="output-titles">
          <h3 title={displayName(device)}>{displayName(device)}</h3>
          <p>
            {secondaryName(device) || transportLabel(device.transport)}
            <span className="dot-sep" />
            {transportLabel(device.transport)}
            {format ? (
              <>
                <span className="dot-sep" />
                {formatRate(format.sampleRate)}
                {format.channels === 1 ? " mono" : ""}
              </>
            ) : null}
          </p>
        </div>
        {isSource ? null : (
          <Toggle
            checked={settings.enabled}
            label={`Listen on ${displayName(device)}`}
            disabled={!connected && !settings.enabled}
            onChange={(on) => updateSink(device.id, { enabled: on })}
          />
        )}
      </header>

      <div className="output-status">
        <Chip tone={chip.tone}>{chip.label}</Chip>
        {isBottleneck && running ? <span className="pace-tag">Sets the pace</span> : null}
      </div>

      {isSource ? (
        <p className="output-note">
          Unison listens to this output and plays it everywhere else. Nobody needs to hear it directly.
        </p>
      ) : (
        <>
          <div className="output-volume">
            <button
              type="button"
              className="icon-button small"
              aria-label={muted ? "Unmute" : "Mute"}
              onClick={() => updateSink(device.id, { muted: !settings.muted })}
            >
              {muted ? <MuteIcon size={16} /> : <SpeakerIcon size={16} />}
            </button>
            <Slider
              label={`Volume for ${displayName(device)}`}
              value={dbToSlider(settings.gainDb)}
              onChange={(p) => updateSink(device.id, { gainDb: sliderToDb(p) })}
            />
            <span className="output-volume-value">{settings.muted ? "Muted" : formatDb(settings.gainDb)}</span>
          </div>
          <StereoMeter peak={status?.peak ?? [0, 0]} active={enabled && running && status?.state === "streaming"} />

          <div className="output-latency">
            <div className="output-latency-item">
              <span className="label">Device latency</span>
              <span className="value">{formatMs(externalMs)}</span>
              <span className="tag" data-calibrated={calibrated}>
                {calibrated ? `Measured, ${Math.round((settings.calibrationConfidence ?? 0) * 100)}% sure` : "Typical value"}
              </span>
            </div>
            <div className="output-latency-item">
              <span className="label">Fine-tune</span>
              <Stepper
                label="Fine-tune"
                value={settings.trimMs}
                step={1}
                display={formatSignedMs(settings.trimMs)}
                onChange={(trimMs) => updateSink(device.id, { trimMs })}
              />
              <span className="tag">Shift by ear</span>
            </div>
          </div>

          <footer className="output-foot">
            <button
              type="button"
              className="button secondary"
              disabled={!connected || engineStatus.calibrating !== null}
              onClick={() => openCalibration(device.id)}
            >
              <TargetIcon size={15} />
              {calibrated ? "Measure again" : "Measure latency"}
            </button>
            {status && enabled && running ? (
              <span className="diagnostics" title="Clock drift corrected and buffer dropouts">
                {formatPpm(status.driftPpm)}
                <span className="dot-sep" />
                {status.underruns === 0 ? "no dropouts" : `${status.underruns} dropouts`}
              </span>
            ) : null}
          </footer>
        </>
      )}

      {device.isHandsFree && !isSource ? (
        <p className="output-warning">
          <AlertIcon size={15} />
          This is the hands-free side of a headset. It sounds like a phone call. Use its stereo output instead.
        </p>
      ) : null}
      {enabled && status?.state === "stalled" ? (
        <p className="output-warning">
          <AlertIcon size={15} />
          Windows is not taking audio for this output. Many built-in Bluetooth radios can stream to only one or two headsets
          at a time. A USB Bluetooth transmitter per headset works reliably.
        </p>
      ) : null}
      {enabled && status?.late ? (
        <p className="output-warning">
          <AlertIcon size={15} />
          This output cannot be delayed enough to line up and plays slightly late.
        </p>
      ) : null}
      {enabled && status?.message && (status.state === "failed" || status.state === "disconnected") ? (
        <p className="output-warning">
          <AlertIcon size={15} />
          {status.message}
        </p>
      ) : null}
    </article>
  );
}
