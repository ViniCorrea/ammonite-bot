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
  const failures = s.recent_events.filter((e) => e.payload.kind === "StepFinished" && !e.payload.ok);
  expect(failures).toHaveLength(2);
  expect(s.recent_events.every((e) => e.seq <= s.seq)).toBe(true);

  expect(s.planner.trend).toHaveLength(6);
  expect(s.planner.trend.at(-1)).toBe(s.planner.planned_points_per_hour);
  expect(fromSnapshot(s, { local: NOW, bot: NOW }).activity).toHaveLength(s.recent_events.length);
});
