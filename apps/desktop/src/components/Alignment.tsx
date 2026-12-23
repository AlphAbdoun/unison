import type { CSSProperties } from "react";
import { formatMs } from "../lib/format";
import { displayName, transportLabel } from "../lib/model";
import { useAppState } from "../lib/store";
import { TransportIcon } from "./Icons";

function ticks(max: number): number[] {
  const step = max > 600 ? 200 : max > 250 ? 100 : max > 120 ? 50 : 25;
  const out: number[] = [];
  for (let t = 0; t <= max; t += step) out.push(t);
  return out;
}

export function Alignment() {
  const { status, devices } = useAppState();
  const nameOf = (id: string, fallback: string) => {
    const device = devices.find((d) => d.id === id);
    return device ? displayName(device) : fallback;
  };
  const sinks = status.sinks.filter((s) => s.state === "streaming" || s.state === "starting" || s.state === "stalled");

  if (!status.running || sinks.length === 0) {
    return (
      <section className="card alignment empty">
        <header className="section-head">
          <h2>Alignment</h2>
        </header>
        <p className="muted">
          When Unison runs, this shows how long each output is held back so that slow Bluetooth headphones and instant wired
          ones are heard together.
        </p>
      </section>
    );
  }

  const longest = Math.max(status.commonLatencyMs, ...sinks.map((s) => s.heardMs));
  const scale = Math.max(100, longest * 1.12);
  const pct = (ms: number) => `${Math.max(0, Math.min(100, (ms / scale) * 100))}%`;

  return (
    <section className="card alignment">
      <header className="section-head">
        <h2>Alignment</h2>
        <div className="legend">
          <span className="legend-item held">Held by Unison</span>
          <span className="legend-item device">Device and radio</span>
          <span className="legend-item line">Heard together</span>
        </div>
      </header>

      <div className="lanes" style={{ "--common-f": Math.min(1, status.commonLatencyMs / scale) } as CSSProperties}>
        <div className="lane-axis">
          {ticks(scale).map((t) => (
            <span key={t} style={{ left: pct(t) }}>
              {t} ms
            </span>
          ))}
        </div>
        <div className="common-line">
          <span>{formatMs(status.commonLatencyMs)}</span>
        </div>
        {sinks.map((s) => (
          <div key={s.id} className="lane" data-transport={s.transport} data-late={s.late}>
            <div className="lane-label">
              <span className="lane-icon">
                <TransportIcon transport={s.transport} size={14} />
              </span>
              <span className="lane-name" title={s.name}>
                {nameOf(s.id, s.name)}
              </span>
              <span className="lane-kind">{transportLabel(s.transport)}</span>
            </div>
            <div className="lane-track">
              <div className="lane-held" style={{ width: pct(s.measuredMs) }}>
                <span>{formatMs(s.measuredMs)}</span>
              </div>
              <div className="lane-device" style={{ left: pct(s.measuredMs), width: pct(s.externalMs) }}>
                {s.externalMs / scale > 0.08 ? <span>{formatMs(s.externalMs)}</span> : null}
              </div>
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}
