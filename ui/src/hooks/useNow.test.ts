import { renderHook, waitFor } from "@testing-library/react";
import { useNow } from "./useNow";

afterEach(() => vi.useRealTimers());

it("re_enabling_refreshes_at_once", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  const { result, rerender } = renderHook(({ on }) => useNow(60_000, on), { initialProps: { on: false } });
  const before = result.current;
  vi.setSystemTime(before + 3_600_000);
  rerender({ on: true });
  await waitFor(() => expect(result.current).toBeGreaterThanOrEqual(before + 3_600_000));
});
