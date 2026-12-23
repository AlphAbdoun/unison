import { describe, expect, it } from "vitest";
import { planAlignment } from "./plan";

describe("planAlignment", () => {
  it("holds the wired output back to the slowest Bluetooth headset", () => {
    const plan = planAlignment(
      [
        { minPipelineMs: 20, externalMs: 2, trimMs: 0 },
        { minPipelineMs: 30, externalMs: 180, trimMs: 0 },
        { minPipelineMs: 30, externalMs: 220, trimMs: 0 },
      ],
      10,
    );
    expect(plan.commonLatencyMs).toBeCloseTo(260);
    expect(plan.bottleneck).toBe(2);
    for (const t of plan.targets) {
      expect(t.heardMs).toBeCloseTo(260);
      expect(t.late).toBe(false);
    }
    expect(plan.targets[0]?.pipelineMs).toBeCloseTo(258);
  });

  it("shifts one output by its trim", () => {
    const plan = planAlignment(
      [
        { minPipelineMs: 20, externalMs: 0, trimMs: 5 },
        { minPipelineMs: 20, externalMs: 150, trimMs: 0 },
      ],
      10,
    );
    expect((plan.targets[0]?.heardMs ?? 0) - (plan.targets[1]?.heardMs ?? 0)).toBeCloseTo(5);
  });

  it("marks outputs that cannot reach a capped latency as late", () => {
    const plan = planAlignment(
      [
        { minPipelineMs: 20, externalMs: 0, trimMs: 0 },
        { minPipelineMs: 20, externalMs: 300, trimMs: 0 },
      ],
      10,
      100,
    );
    expect(plan.commonLatencyMs).toBe(100);
    expect(plan.targets[1]?.late).toBe(true);
  });

  it("is empty without outputs", () => {
    expect(planAlignment([], 10)).toEqual({ commonLatencyMs: 0, targets: [], bottleneck: null });
  });
});
