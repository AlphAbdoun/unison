export function formatMs(ms: number): string {
  const abs = Math.abs(ms);
  if (abs < 10) return `${ms.toFixed(1)} ms`;
  return `${Math.round(ms)} ms`;
}

export function formatSignedMs(ms: number): string {
  if (Math.abs(ms) < 0.05) return "0 ms";
  const sign = ms > 0 ? "+" : "\u2212";
  return `${sign}${formatMs(Math.abs(ms))}`;
}

export function formatDb(db: number): string {
  if (db <= -60) return "Off";
  if (Math.abs(db) < 0.05) return "0 dB";
  const sign = db > 0 ? "+" : "\u2212";
  return `${sign}${Math.abs(db).toFixed(1)} dB`;
}

export function formatPpm(ppm: number): string {
  const rounded = Math.round(ppm);
  if (rounded === 0) return "0 ppm";
  return `${rounded > 0 ? "+" : "\u2212"}${Math.abs(rounded)} ppm`;
}

export function formatRate(rate: number): string {
  return rate % 1000 === 0 ? `${rate / 1000} kHz` : `${(rate / 1000).toFixed(1)} kHz`;
}

/** Maps a linear peak to 0..1 on a -60..0 dB scale, the range a level meter shows. */
export function meterLevel(peak: number): number {
  if (peak <= 0.001) return 0;
  const db = 20 * Math.log10(Math.min(peak, 1));
  return Math.max(0, Math.min(1, (db + 60) / 60));
}

/** Slider position 0..1 to gain in dB, with a taper that gives fine control near unity. */
export function sliderToDb(position: number): number {
  if (position <= 0) return -60;
  return Math.round((40 * Math.log10(position) + 6) * 10) / 10;
}

export function dbToSlider(db: number): number {
  if (db <= -60) return 0;
  return Math.min(1, Math.max(0, 10 ** ((db - 6) / 40)));
}
