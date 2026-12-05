import { renderHook } from "@testing-library/react";
import { setPlatformForTest } from "@/platform";
import { browserAdapter } from "@/platform/browser";
import type { Hello } from "@/protocol/Hello";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { ATTEMPTED_KEY, CHECK_INTERVAL_MS, STARTUP_BOT_WAIT_MS, useAutoUpdate } from "./useAutoUpdate";

const install = vi.fn(async () => {});
const notify = vi.fn(async () => {});
const checkUpdate = vi.fn(async () => ({ version: "0.2.1", protocol: 9, install }));

beforeEach(() => {
  resetStores();
  vi.clearAllMocks();
  vi.useFakeTimers();
  setPlatformForTest({ ...browserAdapter, supportsUpdates: true, checkUpdate, notify });
});
afterEach(() => {
  vi.useRealTimers();
  setPlatformForTest(null);
});

const botLive = () => useBot.setState({ conn: { phase: "live" }, hello: { protocol_version: 9 } as Hello });
const settle = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

it("startup_installs_when_bot_protocol_matches", async () => {
  botLive();
  renderHook(() => useAutoUpdate());
  await settle();
  expect(install).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem(ATTEMPTED_KEY)).toBe("0.2.1");
});

it("startup_installs_when_the_bot_connects_within_the_wait", async () => {
  renderHook(() => useAutoUpdate());
  await settle(1_000);
  botLive();
  await settle();
  expect(install).toHaveBeenCalledTimes(1);
});

it("startup_waits_for_the_bot_then_gives_up", async () => {
  renderHook(() => useAutoUpdate());
  await settle(STARTUP_BOT_WAIT_MS);
  botLive();
  await settle();
  expect(install).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledTimes(1);
});

it("same_version_is_not_auto_installed_twice", async () => {
  localStorage.setItem(ATTEMPTED_KEY, "0.2.1");
  botLive();
  renderHook(() => useAutoUpdate());
  await settle();
  expect(install).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledTimes(1);
});

it("switch_off_means_notify_only", async () => {
  useSettings.setState({ autoUpdate: false });
  botLive();
  renderHook(() => useAutoUpdate());
  await settle();
  expect(install).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledTimes(1);
});

it("periodic_check_only_notifies_once_per_version", async () => {
  checkUpdate.mockResolvedValueOnce(null as never);
  botLive();
  renderHook(() => useAutoUpdate());
  await settle(2 * CHECK_INTERVAL_MS);
  expect(checkUpdate).toHaveBeenCalledTimes(3);
  expect(install).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledTimes(1);
});

it("browser_adapter_never_checks", async () => {
  setPlatformForTest({ ...browserAdapter, checkUpdate });
  renderHook(() => useAutoUpdate());
  await settle(CHECK_INTERVAL_MS);
  expect(checkUpdate).not.toHaveBeenCalled();
});

it("notifications_off_means_no_notify", async () => {
  useSettings.setState({ notifications: { ...useSettings.getState().notifications, enabled: false } });
  renderHook(() => useAutoUpdate());
  await settle(STARTUP_BOT_WAIT_MS);
  expect(notify).not.toHaveBeenCalled();
});
