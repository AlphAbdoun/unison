export interface Timing {
  minPipelineMs: number;
  externalMs: number;
  trimMs: number;
}

export interface Target {
  pipelineMs: number;
  heardMs: number;
  late: boolean;
}

export interface Plan {
  commonLatencyMs: number;
  targets: Target[];
  bottleneck: number | null;
}

/** Same rule as the engine planner, without hysteresis: the slowest output sets the pace. */
export function planAlignment(timings: Timing[], marginMs: number, maxLatencyMs = 1300): Plan {
  if (timings.length === 0) {
    return { commonLatencyMs: 0, targets: [], bottleneck: null };
  }
  const requirements = timings.map((t) => t.minPipelineMs + t.externalMs - t.trimMs);
  const worst = Math.max(...requirements);
  const bottleneck = requirements.indexOf(worst);
  const common = Math.min(Math.max(0, worst + marginMs), maxLatencyMs);
  const targets = timings.map((t) => {
    const wanted = common - t.externalMs + t.trimMs;
    const pipelineMs = Math.max(wanted, t.minPipelineMs);
    return { pipelineMs, heardMs: pipelineMs + t.externalMs, late: wanted < t.minPipelineMs - 1e-6 };
  });
  return { commonLatencyMs: common, targets, bottleneck };
}
