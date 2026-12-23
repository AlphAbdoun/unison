import { useEffect, useState } from "react";
import { formatMs } from "../lib/format";
import { displayName } from "../lib/model";
import { useActions, useAppState } from "../lib/store";
import { Dialog } from "./Dialog";
import { CheckIcon, MicIcon, TransportIcon } from "./Icons";

const EXPECTED_SECONDS = 4.2;

function Progress({ startedAt }: { startedAt: number }) {
  const [now, setNow] = useState(performance.now());
  useEffect(() => {
    let frame = requestAnimationFrame(function loop() {
      setNow(performance.now());
      frame = requestAnimationFrame(loop);
    });
    return () => cancelAnimationFrame(frame);
  }, []);
  const fraction = Math.min(0.97, (now - startedAt) / 1000 / EXPECTED_SECONDS);
  const circumference = 2 * Math.PI * 44;
  return (
    <div className="calibration-progress">
      <svg viewBox="0 0 100 100" width="120" height="120" aria-hidden="true">
        <circle cx="50" cy="50" r="44" className="track" />
        <circle
          cx="50"
          cy="50"
          r="44"
          className="bar"
          strokeDasharray={circumference}
          strokeDashoffset={circumference * (1 - fraction)}
        />
      </svg>
      <div className="calibration-pulse">
        <span />
        <span />
        <span />
      </div>
    </div>
  );
}

export function CalibrationDialog() {
  const { calibration, devices, settings } = useAppState();
  const { startCalibration, closeCalibration } = useActions();
  if (calibration.phase === "closed") return null;

  const device = devices.find((d) => d.id === calibration.id);
  const name = device ? displayName(device) : "this output";
  const microphone = settings.microphone
    ? devices.find((d) => d.id === settings.microphone)
    : devices.find((d) => d.flow === "capture" && d.isDefault);
  const measuring = calibration.phase === "measuring";

  let body;
  let footer;
  switch (calibration.phase) {
    case "ready":
      body = (
        <div className="calibration">
          <div className="calibration-scene" aria-hidden="true">
            <span className="scene-device">{device ? <TransportIcon transport={device.transport} size={30} /> : null}</span>
            <span className="scene-waves">
              <i />
              <i />
              <i />
            </span>
            <span className="scene-mic">
              <MicIcon size={30} />
            </span>
          </div>
          <ol className="steps">
            <li>Put {name} on, or hold one ear cup right against the microphone.</li>
            <li>Keep the room quiet for about four seconds.</li>
            <li>Unison plays three short sweeps and times how long they take to arrive.</li>
          </ol>
          <p className="muted small">
            Microphone: {microphone ? displayName(microphone) : "default input"}. Playback pauses during the measurement.
          </p>
        </div>
      );
      footer = (
        <>
          <button type="button" className="button ghost" onClick={closeCalibration}>
            Cancel
          </button>
          <button type="button" className="button primary" onClick={startCalibration}>
            Start measuring
          </button>
        </>
      );
      break;
    case "measuring":
      body = (
        <div className="calibration center">
          <Progress startedAt={calibration.startedAt} />
          <p>Listening for the sweeps on {name}...</p>
        </div>
      );
      footer = null;
      break;
    case "done": {
      const { result } = calibration;
      body = result.accepted ? (
        <div className="calibration center">
          <span className="result-icon ok">
            <CheckIcon size={28} />
          </span>
          <p className="result-value">{formatMs(result.externalMs)}</p>
          <p>
            {name} adds this much delay after the PC. Unison now lines everything else up to it.
          </p>
          <p className="muted small">
            {Math.round(result.confidence * 100)}% confidence. The three sweeps agreed within {result.spreadMs.toFixed(2)} ms.
          </p>
        </div>
      ) : (
        <div className="calibration center">
          <span className="result-icon warn">!</span>
          <p>The sweeps were not clear enough to trust, so nothing changed.</p>
          <p className="muted small">
            Hold the ear cup closer to the microphone, lower other sounds, and try again. You can also fine-tune by ear.
          </p>
        </div>
      );
      footer = (
        <>
          {result.accepted ? null : (
            <button type="button" className="button ghost" onClick={startCalibration}>
              Try again
            </button>
          )}
          <button type="button" className="button primary" onClick={closeCalibration}>
            Done
          </button>
        </>
      );
      break;
    }
    case "failed":
      body = (
        <div className="calibration center">
          <span className="result-icon warn">!</span>
          <p>The measurement could not run.</p>
          <p className="muted small">{calibration.error}</p>
        </div>
      );
      footer = (
        <>
          <button type="button" className="button ghost" onClick={closeCalibration}>
            Close
          </button>
          <button type="button" className="button primary" onClick={startCalibration}>
            Try again
          </button>
        </>
      );
      break;
  }

  return (
    <Dialog title={`Measure ${name}`} onClose={closeCalibration} closable={!measuring} footer={footer}>
      {body}
    </Dialog>
  );
}
