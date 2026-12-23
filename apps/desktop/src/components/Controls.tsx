import type { CSSProperties, ReactNode } from "react";
import { meterLevel } from "../lib/format";
import { MinusIcon, PlusIcon } from "./Icons";

export function Toggle({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className="toggle"
      data-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="toggle-thumb" />
    </button>
  );
}

export function Slider({
  value,
  onChange,
  label,
  min = 0,
  max = 1,
  step = 0.001,
  disabled = false,
}: {
  value: number;
  onChange: (value: number) => void;
  label: string;
  min?: number;
  max?: number;
  step?: number;
  disabled?: boolean;
}) {
  const fill = ((value - min) / (max - min)) * 100;
  return (
    <input
      className="slider"
      type="range"
      aria-label={label}
      min={min}
      max={max}
      step={step}
      value={value}
      disabled={disabled}
      style={{ "--fill": `${fill}%` } as CSSProperties}
      onChange={(e) => onChange(Number(e.currentTarget.value))}
    />
  );
}

export function StereoMeter({ peak, active }: { peak: readonly [number, number]; active: boolean }) {
  return (
    <div className="meter" data-active={active} aria-hidden="true">
      {peak.map((p, i) => (
        <div key={i} className="meter-track">
          <div className="meter-fill" style={{ transform: `scaleX(${active ? meterLevel(p) : 0})` }} />
        </div>
      ))}
    </div>
  );
}

export function Stepper({
  value,
  display,
  onChange,
  step,
  label,
  disabled = false,
}: {
  value: number;
  display: string;
  onChange: (value: number) => void;
  step: number;
  label: string;
  disabled?: boolean;
}) {
  return (
    <div className="stepper" aria-label={label} role="group">
      <button type="button" aria-label={`${label}: earlier`} disabled={disabled} onClick={() => onChange(value - step)}>
        <MinusIcon size={14} />
      </button>
      <span className="stepper-value">{display}</span>
      <button type="button" aria-label={`${label}: later`} disabled={disabled} onClick={() => onChange(value + step)}>
        <PlusIcon size={14} />
      </button>
    </div>
  );
}

export function Chip({ tone, children }: { tone: "ok" | "warn" | "bad" | "idle" | "info"; children: ReactNode }) {
  return (
    <span className="chip" data-tone={tone}>
      <span className="chip-dot" />
      {children}
    </span>
  );
}

export function Stat({ label, value, hint }: { label: string; value: ReactNode; hint?: ReactNode }) {
  return (
    <div className="stat">
      <span className="stat-label">{label}</span>
      <span className="stat-value">{value}</span>
      {hint === undefined ? null : <span className="stat-hint">{hint}</span>}
    </div>
  );
}
