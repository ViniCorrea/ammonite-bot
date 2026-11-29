import { fromSnapshot } from "@/state/reducer";
import { demoSnapshot } from "./fixtures";

const NOW = Date.parse("2026-11-29T12:00:00Z");

it("o demo cobre os cinco estados, uma hora de histórico e a tendência", () => {
  const s = demoSnapshot(NOW);
  const [plain, prereq, gather, idle, failed] = s.characters;
  expect(s.characters).toHaveLength(5);
  expect(plain.goal?.prerequisite).toBeNull();
  expect(plain.goal!.done).toBeGreaterThan(0);
  expect(prereq.goal?.prerequisite).not.toBeNull();
  expect(gather.step?.kind).toBe("gather");
  expect(idle.supervisor).toMatchObject({ state: "sleeping", reason: "idle" });
  expect(failed.supervisor).toMatchObject({ state: "sleeping", reason: "failure", restarts_last_hour: 3 });

  const times = s.recent_events.map((e) => Date.parse(e.at));
  expect(times).toEqual([...times].sort((a, b) => a - b));
  expect(NOW - times[0]).toBeGreaterThanOrEqual(55 * 60_000);
  expect(times.at(-1)!).toBeLessThanOrEqual(NOW);
  const failures = s.recent_events.flatMap((e) =>
    e.payload.kind === "StepFinished" && !e.payload.ok ? [e.payload] : [],
  );
  expect(failures.length).toBeGreaterThanOrEqual(3);
  expect(new Set(failures.map((p) => p.error_code))).toEqual(new Set([497, 499, 500]));

  const logs = s.recent_events.flatMap((e) => (e.payload.kind === "Log" ? [e.payload] : []));
  expect(logs.length).toBeGreaterThanOrEqual(4);
  expect(logs.some((p) => p.character === null)).toBe(true);
  expect(logs.some((p) => p.character === "Edric" && /circuit-breaker/i.test(p.line))).toBe(true);
  expect(s.recent_events.every((e) => e.seq <= s.seq)).toBe(true);

  expect(s.health.samples).toHaveLength(40);
  const sampleTimes = s.health.samples.map((sample) => Date.parse(sample.at));
  expect(sampleTimes).toEqual([...sampleTimes].sort((a, b) => a - b));
  expect(NOW - sampleTimes[0]).toBeGreaterThanOrEqual(40 * 60_000);
  expect(NOW - sampleTimes[0]).toBeLessThanOrEqual(60 * 60_000);
  expect(sampleTimes.at(-1)!).toBeLessThanOrEqual(NOW);
  expect(s.health.samples.every((sample) => sample.rate.length === 2 && sample.latency_ms !== null)).toBe(true);
  const latencies = s.health.samples.map((sample) => sample.latency_ms!);
  expect(Math.max(...latencies)).toBeGreaterThan(Math.min(...latencies));

  expect(s.health.errors_by_code.map((e) => e.code).sort((a, b) => a - b)).toEqual([497, 499, 500]);
  expect(s.health.errors_by_code.every((e) => e.count > 0)).toBe(true);
  expect(s.health.circuit_breaker_trips).toHaveLength(1);
  expect(s.health.circuit_breaker_trips[0].character).toBe("Edric");
  expect(s.health.circuit_breaker_total).toBe(1);

  expect(s.planner.trend).toHaveLength(6);
  expect(s.planner.trend.at(-1)).toBe(s.planner.planned_points_per_hour);
  const data = fromSnapshot(s, { local: NOW, bot: NOW });
  expect(data.activity).toHaveLength(s.recent_events.filter((e) => e.payload.kind !== "Log").length);
  expect(data.feed).toHaveLength(s.recent_events.filter((e) => e.payload.kind !== "StepStarted").length);
});
