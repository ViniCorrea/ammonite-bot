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

it("the_first_frame_after_enabling_already_has_the_new_time", () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  const seen: number[] = [];
  const { rerender } = renderHook(
    ({ on }) => {
      const now = useNow(60_000, on);
      seen.push(now);
      return now;
    },
    { initialProps: { on: false } },
  );
  const before = seen[0];
  vi.setSystemTime(before + 3_600_000);
  rerender({ on: true });
  // O layout effect corrige antes da pintura; o último render (o que vai à tela) tem a hora nova.
  expect(seen.at(-1)).toBeGreaterThanOrEqual(before + 3_600_000);
});
