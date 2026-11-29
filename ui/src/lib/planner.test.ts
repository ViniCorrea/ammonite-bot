import { character, demoSnapshot } from "@/demo/fixtures";
import type { ObjectiveView } from "@/protocol/ObjectiveView";
import type { RankedView } from "@/protocol/RankedView";
import type { SkipView } from "@/protocol/SkipView";
import { activeSkips, canPin, skipObjective } from "./planner";

const o = (index: number, over: Partial<ObjectiveView> = {}): ObjectiveView => ({
  index,
  remaining: 5,
  total: 10,
  work: "Kill chicken",
  prerequisite: null,
  eta_seconds: null,
  executors: [],
  blocked: null,
  ...over,
});
const r = (objectives: ObjectiveView[]): RankedView => ({
  code: "a",
  points: 1,
  points_per_hour: 1,
  eta_seconds: null,
  assigned_to: [],
  pinned_by: [],
  blocked: null,
  objectives,
});

it("pin_is_possible_unless_no_objective_is_workable", () => {
  const hard = { blocked: "NoSource" };
  // `executors` é da conta inteira: não listar ninguém não impede.
  expect(canPin(r([o(0)]))).toBe(true);
  expect(canPin(r([o(0, { blocked: "SkillTooLow", prerequisite: "Ayla mining to level 5" })]))).toBe(true);
  expect(canPin(r([o(0, hard), o(1)]))).toBe(true);
  expect(canPin(r([o(0, hard), o(1, { remaining: 0 })]))).toBe(false);
  expect(canPin(r([]))).toBe(false);
});

it("skip_prefers_the_current_goal_then_executors_then_the_first_remaining", () => {
  const view = r([o(0, { remaining: 0 }), o(1), o(2, { executors: ["Ayla"] }), o(3)]);
  const goal = { ...demoSnapshot(0).characters[0].goal!, achievement: "a", objective: 3 };
  expect(skipObjective(view, character({ name: "Ayla", goal }))).toBe(3);
  expect(skipObjective(view, character({ name: "Ayla" }))).toBe(2);
  expect(skipObjective(view, character({ name: "Brom" }))).toBe(1);
  expect(skipObjective(r([o(0, { remaining: 0 })]), character())).toBeNull();
});

it("expired_one_hour_skips_are_hidden_by_bot_time_session_and_unreadable_stay", () => {
  const botNow = Date.parse("2026-11-29T12:00:00Z");
  const skip = (expires_at: string | null, over: Partial<SkipView> = {}): SkipView => ({
    character: "Ayla",
    achievement: "a",
    objective: 0,
    duration: "one_hour",
    expires_at,
    ...over,
  });
  const live = skip("2026-11-29T12:30:00Z");
  const expired = skip("2026-11-29T11:59:59Z");
  const exact = skip("2026-11-29T12:00:00Z");
  const session = skip(null, { duration: "session" });
  const unreadable = skip("nope");
  expect(activeSkips([live, expired, exact, session, unreadable], botNow)).toEqual([live, session, unreadable]);
});
