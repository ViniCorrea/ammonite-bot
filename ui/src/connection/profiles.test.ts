import { DEFAULT_PROFILE, loadProfiles, normalizeUrl, saveProfiles, wsUrl } from "./profiles";

const store = (value: string | null) => ({ getItem: () => value });

it("missing_or_corrupt_storage_gives_only_the_default", () => {
  const only = { profiles: [DEFAULT_PROFILE], activeId: "wsl" };
  expect(loadProfiles(store(null))).toEqual(only);
  expect(loadProfiles(store("{nope"))).toEqual(only);
  expect(loadProfiles(store('{"profiles":[],"activeId":"x"}'))).toEqual(only);
  expect(loadProfiles(store('{"profiles":[{"id":1}],"activeId":"x"}'))).toEqual(only);
  const throwing = {
    getItem: () => {
      throw new Error("blocked");
    },
  };
  expect(loadProfiles(throwing)).toEqual(only);
});

it("saved_profiles_round_trip_and_unknown_active_falls_back_to_the_first", () => {
  let saved = "";
  const vm = { id: "vm", name: "VM", url: "http://vm:7878", token: "t" };
  saveProfiles({ setItem: (_k, v) => (saved = v) }, { profiles: [vm, DEFAULT_PROFILE], activeId: "wsl" });
  expect(loadProfiles(store(saved))).toEqual({ profiles: [vm, DEFAULT_PROFILE], activeId: "wsl" });
  const orphan = JSON.stringify({ profiles: [vm], activeId: "gone" });
  expect(loadProfiles(store(orphan))).toEqual({ profiles: [vm], activeId: "vm" });
});

it("storage_errors_on_save_are_swallowed", () => {
  const full = {
    setItem: () => {
      throw new Error("quota");
    },
  };
  expect(() => saveProfiles(full, { profiles: [DEFAULT_PROFILE], activeId: "wsl" })).not.toThrow();
});

it("normalize_url", () => {
  expect(normalizeUrl("localhost:7878/")).toBe("http://localhost:7878");
  expect(normalizeUrl("  https://VM:7878//  ")).toBe("https://vm:7878");
  expect(normalizeUrl("http://vm:7878/bot/")).toBe("http://vm:7878/bot");
  expect(normalizeUrl("ftp://x")).toBeNull();
  expect(normalizeUrl("")).toBeNull();
  expect(normalizeUrl("http://")).toBeNull();
});

it("ws_url", () => {
  expect(wsUrl("https://vm:7878", "a b")).toBe("wss://vm:7878/api/ws?token=a%20b");
  expect(wsUrl("http://localhost:7878", "")).toBe("ws://localhost:7878/api/ws");
});
