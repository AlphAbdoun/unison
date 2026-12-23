import { formatMs } from "../lib/format";
import { useActions, useAppState } from "../lib/store";
import { StereoMeter } from "./Controls";
import { PowerIcon } from "./Icons";

export function Hero() {
  const { settings, status } = useAppState();
  const { setRunning } = useActions();
  const enabled = Object.values(settings.sinks).filter((s) => s?.enabled).length;
  const streaming = status.sinks.filter((s) => s.state === "streaming").length;
  const calibrated = status.sinks.filter((s) => s.calibrated).length;
  const on = settings.running;
  const live = status.running && streaming > 0;
  const worstDrift = status.sinks.reduce((max, s) => Math.max(max, Math.abs(s.driftPpm)), 0);

  let title: string;
  let detail: string;
  if (status.calibrating) {
    title = "Measuring an output";
    detail = "Playback resumes as soon as the measurement ends.";
  } else if (!on) {
    title = "Ready when you are";
    detail = enabled === 0 ? "Turn on the headphones you want below, then start." : `${enabled} ${enabled === 1 ? "output is" : "outputs are"} ready to listen together.`;
  } else if (live) {
    title = "Listening together";
    detail = `${streaming} ${streaming === 1 ? "output" : "outputs"} in sync, captured from ${status.source?.name ?? "the PC"}.`;
  } else if (status.problem) {
    title = "Waiting";
    detail = "Unison will start as soon as the problem below is solved.";
  } else {
    title = "Starting";
    detail = enabled === 0 ? "Turn on at least one output below." : "Opening the outputs and filling the sync buffers.";
  }

  return (
    <section className="hero card">
      <button
        type="button"
        className="power"
        data-on={on}
        data-live={live}
        aria-pressed={on}
        aria-label={on ? "Stop listening" : "Start listening"}
        onClick={() => setRunning(!on)}
      >
        <span className="power-ring" />
        <PowerIcon size={34} />
      </button>

      <div className="hero-copy">
        <h1>{title}</h1>
        <p>{detail}</p>
        {status.source ? (
          <div className="hero-source">
            <span>Source level</span>
            <StereoMeter peak={status.source.peak} active={status.source.state === "capturing"} />
          </div>
        ) : null}
      </div>

      <div className="hero-stats">
        <div className="latency" data-live={live}>
          <span className="latency-value">{live ? formatMs(status.commonLatencyMs) : "--"}</span>
          <span className="latency-label">Shared latency</span>
          {live ? (
            <span className="latency-hint">
              For lip sync, set your video player's audio delay to <strong>{`\u2212${Math.round(status.commonLatencyMs)} ms`}</strong>
            </span>
          ) : (
            <span className="latency-hint">Every listener hears each sound at the same instant.</span>
          )}
        </div>
        <div className="hero-mini">
          <div>
            <strong>{live ? `${calibrated}/${streaming}` : "--"}</strong>
            <span>calibrated</span>
          </div>
          <div>
            <strong>{live ? `${Math.round(worstDrift)} ppm` : "--"}</strong>
            <span>drift corrected</span>
          </div>
        </div>
      </div>
    </section>
  );
}
