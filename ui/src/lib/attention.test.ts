import { character } from "@/demo/fixtures";
import type { SupervisorView } from "@/protocol/SupervisorView";
import { attentionItems, historyProblem } from "./attention";

const sup = (over: Partial<SupervisorView>): SupervisorView => ({
  state: "running",
  restarts_last_hour: 0,
  next_restart_at: null,
  reason: null,
  ...over,
});

it("a_healthy_fleet_needs_nothing", () => {
  const idle = character({ name: "B", supervisor: sup({ state: "sleeping", reason: "idle" }) });
  const paused = character({ name: "C", supervisor: sup({ state: "paused" }) });
  expect(attentionItems([character(), idle, paused], "running")).toEqual([]);
});

it("lists_problems_with_the_worst_first", () => {
  const items = attentionItems(
    [
      character({ name: "Stuck", stuck: "sem progresso" }),
      character({ name: "Burst", supervisor: sup({ restarts_last_hour: 3 }) }),
      character({ name: "Fail", supervisor: sup({ state: "sleeping", reason: "failure", restarts_last_hour: 4 }) }),
      character({ name: "Cap", supervisor: sup({ state: "sleeping", reason: "restart_cap" }) }),
      character({ name: "Gone", supervisor: sup({ state: "given_up" }) }),
      character({ name: "Lost", supervisor: sup({ state: "finished", reason: "not_found" }) }),
      character({ name: "Done", supervisor: sup({ state: "finished" }) }),
    ],
    "running",
  );
  expect(items.map((i) => `${i.name}:${i.problem}`)).toEqual([
    "Gone:given_up",
    "Lost:not_found",
    "Cap:restart_cap",
    "Fail:restarting",
    "Done:finished",
    "Stuck:stuck",
    "Burst:restart_burst",
  ]);
});

it("a_stopped_bot_asks_for_nothing", () => {
  expect(attentionItems([character({ stuck: "x" })], "stopped")).toEqual([]);
  expect(attentionItems([character({ supervisor: sup({ state: "finished" }) })], "stopping")).toEqual([]);
});

it("history_problems_come_from_the_status", () => {
  expect([historyProblem("ok"), historyProblem(null)]).toEqual([null, null]);
  expect(historyProblem("degraded")).toBe("history_incomplete");
  expect(historyProblem("unavailable")).toBe("history_unavailable");
});
