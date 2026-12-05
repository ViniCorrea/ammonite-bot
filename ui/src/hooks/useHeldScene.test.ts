import { act, renderHook } from "@testing-library/react";
import type { Pose, Scene } from "@/lib/scene";
import { useHeldScene } from "./useHeldScene";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const view = (pose: Pose) => ({
  scene: { pose, character: "c", target: null, item: null, tool: null, ground: null, groundFrom: null } satisfies Scene,
  kind: null,
});
const setup = (first: Pose) => renderHook(({ pose }) => useHeldScene(view(pose)), { initialProps: { pose: first } });

it("keeps the action through the short gap between two countdowns", () => {
  const h = setup("fight");
  h.rerender({ pose: "waiting" });
  act(() => vi.advanceTimersByTime(500));
  expect(h.result.current.scene.pose).toBe("fight");
  h.rerender({ pose: "gather" });
  expect(h.result.current.scene.pose).toBe("gather");
});

it("goes to waiting when the gap is longer, and can start again", () => {
  const h = setup("fight");
  h.rerender({ pose: "waiting" });
  act(() => vi.advanceTimersByTime(800));
  expect(h.result.current.scene.pose).toBe("waiting");
  h.rerender({ pose: "fight" });
  h.rerender({ pose: "waiting" });
  expect(h.result.current.scene.pose).toBe("fight");
});

it("never delays grey, nor waiting right after grey or on mount", () => {
  const h = setup("fight");
  h.rerender({ pose: "frozen" });
  expect(h.result.current.scene.pose).toBe("frozen");
  h.rerender({ pose: "waiting" });
  expect(h.result.current.scene.pose).toBe("waiting");
  expect(setup("waiting").result.current.scene.pose).toBe("waiting");
});
