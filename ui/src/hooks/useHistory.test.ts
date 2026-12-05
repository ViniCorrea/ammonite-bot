import { act, renderHook } from "@testing-library/react";
import { setHistoryFetcher, type HistoryQuery, type HistoryRange } from "@/connection/history";
import type { Profile } from "@/connection/profiles";
import type { HistoryView } from "@/protocol/HistoryView";
import { useSettings } from "@/state/settings";
import { resetStores } from "@/test/stores";
import { HISTORY_REFRESH_MS, useHistory } from "./useHistory";

type Call = { profile: Profile; q: HistoryQuery; ok: (v: HistoryView) => Promise<void>; fail: () => Promise<void> };
const calls: Call[] = [];
const view = (to: number) => ({ to }) as HistoryView;

beforeEach(() => {
  vi.useFakeTimers();
  resetStores();
  calls.length = 0;
  setHistoryFetcher(
    (profile, q) =>
      new Promise((resolve, reject) => {
        calls.push({
          profile,
          q,
          ok: (v) => act(async () => resolve(v)),
          fail: () => act(async () => reject(new Error("x"))),
        });
      }),
  );
});
afterEach(() => {
  setHistoryFetcher(null);
  vi.useRealTimers();
});

const mount = () =>
  renderHook(({ range, character }) => useHistory(range, character), {
    initialProps: { range: "24h" as HistoryRange, character: null as string | null },
  });
const tick = () => act(async () => void vi.advanceTimersByTime(HISTORY_REFRESH_MS));

it("fetches_on_mount_then_every_minute_and_stops_on_unmount", async () => {
  const { result, unmount } = mount();
  expect(result.current).toEqual({ data: null, error: false, loading: true });
  expect(calls).toHaveLength(1);
  expect(calls[0].q).toEqual({ range: "24h", character: null, tz: -new Date().getTimezoneOffset() });
  await calls[0].ok(view(1));
  expect(result.current).toEqual({ data: view(1), error: false, loading: false });
  await tick();
  expect(calls).toHaveLength(2);
  unmount();
  await tick();
  expect(calls).toHaveLength(2);
});

it("an_old_answer_arriving_after_a_newer_one_is_ignored", async () => {
  const { result } = mount();
  await tick();
  await calls[1].ok(view(2));
  await calls[0].ok(view(1));
  expect(result.current.data).toEqual(view(2));
  await calls[0].fail();
  expect(result.current.error).toBe(false);
});

it("a_failed_refresh_keeps_the_data_and_flags_the_error", async () => {
  const { result } = mount();
  await calls[0].ok(view(1));
  await tick();
  await calls[1].fail();
  expect(result.current).toEqual({ data: view(1), error: true, loading: false });
  await tick();
  await calls[2].ok(view(3));
  expect(result.current).toEqual({ data: view(3), error: false, loading: false });
});

it("changing_range_character_or_profile_drops_the_data_until_the_new_answer", async () => {
  const { result, rerender } = mount();
  await calls[0].ok(view(1));
  const changes = [
    () => rerender({ range: "7d", character: null }),
    () => rerender({ range: "7d", character: "Ana" }),
    () =>
      act(() => {
        const s = useSettings.getState();
        s.saveProfile({ id: "vm", name: "vm", url: "http://vm:7878", token: "" });
        s.setActive("vm");
      }),
  ];
  for (const change of changes) {
    const before = calls.length;
    change();
    expect(result.current).toEqual({ data: null, error: false, loading: true });
    expect(calls.length).toBeGreaterThan(before);
    await calls[calls.length - 1].ok(view(calls.length));
    expect(result.current.data).toEqual(view(calls.length));
  }
  expect(calls[calls.length - 1].profile.url).toBe("http://vm:7878");
});
