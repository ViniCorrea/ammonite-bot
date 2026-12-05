import { act, renderHook } from "@testing-library/react";
import { useCountdownRunning } from "./useCountdownRunning";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const anchor = (leftMs: number) => ({ expiresAt: "a", endsAt: Date.now() + leftMs, totalMs: 5_000 });

it("runs until the countdown ends, then stops on its own", () => {
  const a = anchor(5_000);
  const { result } = renderHook(() => useCountdownRunning(a, false));
  expect(result.current).toBe(true);
  act(() => vi.advanceTimersByTime(5_000));
  expect(result.current).toBe(false);
});

it("is off for an expired, missing or awaited countdown", () => {
  const past = anchor(-1);
  const ahead = anchor(5_000);
  expect(renderHook(() => useCountdownRunning(past, false)).result.current).toBe(false);
  expect(renderHook(() => useCountdownRunning(undefined, false)).result.current).toBe(false);
  expect(renderHook(() => useCountdownRunning(ahead, true)).result.current).toBe(false);
});
