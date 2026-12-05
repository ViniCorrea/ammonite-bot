import { act } from "@testing-library/react";
import { sceneFor } from "@/lib/scene";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { demoSnapshot } from "./fixtures";
import { startDemoScenes } from "./scenes";

beforeEach(() => {
  resetStores();
  vi.useFakeTimers();
});
afterEach(() => vi.useRealTimers());

it("walks the demo characters through every pose", () => {
  useBot.getState().onSnapshot(demoSnapshot(Date.now()), Date.now());
  const seen = new Set<string>();
  const stop = startDemoScenes(1_000);
  for (let i = 0; i < 13; i++) {
    act(() => vi.advanceTimersByTime(1_000));
    const d = useBot.getState().data!;
    const c = d.characters[0];
    seen.add(sceneFor({ c, frozen: false, active: true, stepTile: d.stepTile[c.name] }).pose);
    expect(d.awaitingCooldown[c.name]).toBeUndefined();
  }
  stop();
  expect([...seen].sort()).toEqual(["craft", "deposit", "eat", "equip", "fight", "gather", "hand", "move", "rest", "withdraw"]);
});

it("every demo character has a face and a place", () => {
  const all = demoSnapshot(Date.now()).characters;
  expect(all.every((c) => c.skin !== "" && c.tile !== null)).toBe(true);
});
