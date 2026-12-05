import { act, renderHook } from "@testing-library/react";
import { snapshot } from "@/demo/fixtures";
import { AWAY_MS, useAway } from "@/state/away";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { useAwayWatch } from "./useAwayWatch";

const T0 = Date.parse("2026-11-29T08:00:00Z");
const profile = { id: "p", name: "P", url: "http://localhost:7878", token: "" };

beforeEach(() => {
  resetStores();
  useAway.setState({ key: null, from: null });
  vi.useFakeTimers({ now: T0 });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("only_remembers_while_the_window_has_focus_and_sums_up_on_return", () => {
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  renderHook(() => useAwayWatch(profile));
  act(() => {
    useBot.getState().onSnapshot(snapshot(), Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  act(() => vi.advanceTimersByTime(60_000));
  focus.mockReturnValue(false);
  act(() => vi.advanceTimersByTime(AWAY_MS));
  expect(useAway.getState().from).toBeNull();
  focus.mockReturnValue(true);
  act(() => void window.dispatchEvent(new Event("focus")));
  expect(useAway.getState().from).not.toBeNull();
});
