import { resetStores } from "@/test/stores";
import { runSteeringCommand, setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { useToasts } from "@/state/toasts";
import { createDemoCommandApi } from "./commands";
import { demoSnapshot } from "./fixtures";

beforeEach(() => {
  vi.useFakeTimers();
  resetStores();
  setCommandApiFactory(createDemoCommandApi);
  useBot.getState().onSnapshot(demoSnapshot(Date.now()), Date.now());
  useBot.getState().onConn({ phase: "live" }, Date.now());
});
afterEach(() => {
  setCommandApiFactory(null);
  vi.useRealTimers();
});

const run = async <T>(p: Promise<T>) => {
  await vi.advanceTimersByTimeAsync(1_000);
  return p;
};
const ayla = () => useBot.getState().data!.characters[0];

it("pause_changes_the_local_store_and_undo_reverts_it", async () => {
  await run(runSteeringCommand({ type: "pause", character: "Ayla" }));
  expect(useBot.getState().data?.control.paused).toEqual(["Ayla"]);
  expect(ayla().supervisor.state).toBe("paused");
  await run(useToasts.getState().runUndo(useToasts.getState().toasts[0].id));
  expect(useBot.getState().data?.control.paused).toEqual([]);
  expect(ayla().supervisor.state).toBe("running");
});

it("pin_marks_the_goal_and_a_hard_blocked_one_is_refused", async () => {
  await run(runSteeringCommand({ type: "pin", character: "Ayla", achievement: "chicken_slayer", objective: null }));
  expect(ayla().goal?.source).toBe("pinned");
  expect(useBot.getState().data?.planner.ranked[0].pinned_by).toEqual(["Ayla"]);
  const ok = await run(runSteeringCommand({ type: "pin", character: "Ayla", achievement: "dragon_slayer", objective: 0 }));
  expect(ok).toBe(false);
  expect(useBot.getState().data?.control.pins[0].achievement).toBe("chicken_slayer");
});
