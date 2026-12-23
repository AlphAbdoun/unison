import { describe, expect, it } from "vitest";
import { dbToSlider, formatDb, formatMs, formatPpm, formatSignedMs, meterLevel, sliderToDb } from "./format";

describe("format", () => {
  it("formats latencies with sensible precision", () => {
    expect(formatMs(1.234)).toBe("1.2 ms");
    expect(formatMs(212.4)).toBe("212 ms");
    expect(formatSignedMs(3)).toBe("+3.0 ms");
    expect(formatSignedMs(-12)).toBe("\u221212 ms");
    expect(formatSignedMs(0)).toBe("0 ms");
  });

  it("formats gain and drift", () => {
    expect(formatDb(0)).toBe("0 dB");
    expect(formatDb(-6)).toBe("\u22126.0 dB");
    expect(formatDb(-60)).toBe("Off");
    expect(formatPpm(51.4)).toBe("+51 ppm");
    expect(formatPpm(-38)).toBe("\u221238 ppm");
  });

  it("maps peaks onto a decibel meter", () => {
    expect(meterLevel(0)).toBe(0);
    expect(meterLevel(1)).toBe(1);
    expect(meterLevel(0.001)).toBe(0);
    expect(meterLevel(0.0316)).toBeCloseTo(0.5, 2);
  });

  it("round-trips the volume taper", () => {
    for (const db of [-40, -12, -3, 0, 6]) {
      expect(sliderToDb(dbToSlider(db))).toBeCloseTo(db, 1);
    }
    expect(sliderToDb(0)).toBe(-60);
    expect(dbToSlider(-60)).toBe(0);
  });
});
