import { act, renderHook } from "@testing-library/react";
import { character, snapshot } from "@/demo/fixtures";
import { setPlatformForTest } from "@/platform";
import { browserAdapter } from "@/platform/browser";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { useTrayStatus } from "./useTrayStatus";

beforeEach(resetStores);

it("sends_the_tooltip_only_when_it_changes", () => {
  const setTrayStatus = vi.fn(async () => {});
  setPlatformForTest({ ...browserAdapter, setTrayStatus });
  renderHook(() => useTrayStatus());
  expect(setTrayStatus).toHaveBeenLastCalledWith("Artifacts Control\nNot connected");
  act(() => {
    useBot.getState().onSnapshot(snapshot(), Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  expect(setTrayStatus).toHaveBeenLastCalledWith("Artifacts Control\n1 running");
  const calls = setTrayStatus.mock.calls.length;
  act(() => useBot.getState().onSnapshot(snapshot({ characters: [character({ gold: 999 })] }), Date.now()));
  expect(setTrayStatus).toHaveBeenCalledTimes(calls);
});
