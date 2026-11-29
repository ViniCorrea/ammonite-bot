import { act, renderHook } from "@testing-library/react";
import { DEFAULT_PROFILE } from "@/connection/profiles";
import { FakeSocket, stubNetwork } from "@/test/fakeSocket";
import { resetStores } from "@/test/stores";
import { RECONNECT_DEBOUNCE_MS, useBotConnection } from "./useBotConnection";

beforeEach(() => {
  resetStores();
  stubNetwork();
  vi.useFakeTimers({ toFake: ["Date"] });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("reconnect_now_is_debounced", () => {
  const { result } = renderHook(() => useBotConnection(DEFAULT_PROFILE));
  const start = FakeSocket.instances.length;
  act(() => {
    result.current.reconnectNow();
    result.current.reconnectNow();
    result.current.reconnectNow();
  });
  expect(FakeSocket.instances.length).toBe(start + 1);
  vi.setSystemTime(Date.now() + RECONNECT_DEBOUNCE_MS - 1);
  act(() => result.current.reconnectNow());
  expect(FakeSocket.instances.length).toBe(start + 1);
  vi.setSystemTime(Date.now() + 1);
  act(() => result.current.reconnectNow());
  expect(FakeSocket.instances.length).toBe(start + 2);
  expect(FakeSocket.open()).toHaveLength(1);
});

it("online_reconnects_at_once_when_down", () => {
  renderHook(() => useBotConnection(DEFAULT_PROFILE));
  const s = FakeSocket.open()[0];
  s.goLive();
  s.drop();
  const before = FakeSocket.instances.length;
  act(() => {
    window.dispatchEvent(new Event("online"));
  });
  expect(FakeSocket.instances.length).toBe(before + 1);
});
