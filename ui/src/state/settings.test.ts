import { DEFAULT_PROFILE } from "@/connection/profiles";
import { createSettings } from "./settings";

// Armazenamento em memória com a mesma interface do localStorage.
function memory() {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
}

const vm = { id: "vm", name: "VM", url: "vm:7878", token: "t" };

it("starts_with_the_default_profile_on_fleet", () => {
  const s = createSettings(memory()).getState();
  expect(s.profiles).toEqual([DEFAULT_PROFILE]);
  expect(s.activeId).toBe(DEFAULT_PROFILE.id);
  expect(s.workspace).toBe("fleet");
  expect(s.reducedMotion).toBe("system");
});

it("save_normalizes_the_url_and_refuses_bad_ones", () => {
  const store = createSettings(memory());
  store.getState().saveProfile(vm);
  expect(store.getState().profiles.find((p) => p.id === "vm")?.url).toBe("http://vm:7878");
  store.getState().saveProfile({ ...vm, id: "bad", url: "ftp://x" });
  expect(store.getState().profiles.some((p) => p.id === "bad")).toBe(false);
});

it("save_replaces_a_profile_with_the_same_id", () => {
  const store = createSettings(memory());
  store.getState().saveProfile({ ...DEFAULT_PROFILE, name: "Home" });
  expect(store.getState().profiles).toEqual([{ ...DEFAULT_PROFILE, name: "Home" }]);
});

it("an_empty_name_falls_back_to_the_host", () => {
  const store = createSettings(memory());
  store.getState().saveProfile({ ...vm, name: "  " });
  expect(store.getState().profiles.find((p) => p.id === "vm")?.name).toBe("vm:7878");
});

it("profiles_and_motion_survive_a_reload", () => {
  const storage = memory();
  const first = createSettings(storage);
  first.getState().saveProfile(vm);
  first.getState().setActive("vm");
  first.getState().setReducedMotion("on");
  first.getState().go("health");
  const again = createSettings(storage).getState();
  expect(again.profiles.map((p) => p.id)).toEqual(["wsl", "vm"]);
  expect(again.activeId).toBe("vm");
  expect(again.reducedMotion).toBe("on");
  // Só perfis e movimento persistem; a tela aberta não.
  expect(again.workspace).toBe("fleet");
});

it("the_last_profile_cannot_be_removed", () => {
  const store = createSettings(memory());
  store.getState().removeProfile("wsl");
  expect(store.getState().profiles).toHaveLength(1);
});

it("removing_the_active_profile_activates_another", () => {
  const store = createSettings(memory());
  store.getState().saveProfile(vm);
  store.getState().setActive("vm");
  store.getState().removeProfile("vm");
  expect(store.getState().activeId).toBe("wsl");
});

it("set_active_ignores_unknown_ids", () => {
  const store = createSettings(memory());
  store.getState().setActive("nope");
  expect(store.getState().activeId).toBe("wsl");
});

it("broken_storage_still_gives_a_usable_store", () => {
  const broken = {
    getItem: () => {
      throw new Error("blocked");
    },
    setItem: () => {
      throw new Error("blocked");
    },
  };
  const store = createSettings(broken);
  store.getState().setReducedMotion("off");
  expect(store.getState().reducedMotion).toBe("off");
});

it("switching_or_deleting_the_active_profile_drops_the_focused_character", () => {
  const store = createSettings(memory());
  store.getState().saveProfile(vm);
  store.getState().focusCharacter("Ayla");
  store.getState().setActive("vm");
  expect(store.getState().focusedCharacter).toBeNull();
  store.getState().focusCharacter("Brom");
  store.getState().removeProfile("wsl");
  expect(store.getState().focusedCharacter).toBe("Brom");
  store.getState().saveProfile({ ...vm, id: "vm2" });
  store.getState().removeProfile("vm");
  expect(store.getState().focusedCharacter).toBeNull();
});

it("starts_with_portuguese_by_default", () => {
  expect(createSettings(memory()).getState().language).toBe("pt-BR");
});

it("language_persists_alongside_reduced_motion", () => {
  const storage = memory();
  const store = createSettings(storage);
  store.getState().setLanguage("en");
  store.getState().setReducedMotion("on");
  const reloaded = createSettings(storage).getState();
  expect(reloaded.language).toBe("en");
  expect(reloaded.reducedMotion).toBe("on");
  // Trocar o idioma depois não pode apagar o movimento reduzido salvo.
  const second = createSettings(storage);
  second.getState().setLanguage("pt-BR");
  const third = createSettings(storage).getState();
  expect(third.language).toBe("pt-BR");
  expect(third.reducedMotion).toBe("on");
});

it("legacy_prefs_without_language_keeps_motion_and_defaults_to_pt_br", () => {
  const storage = memory();
  storage.setItem("ammonite.prefs", JSON.stringify({ reducedMotion: "on" }));
  const state = createSettings(storage).getState();
  expect(state.reducedMotion).toBe("on");
  expect(state.language).toBe("pt-BR");
});

it("split_sizes_persist_clamped_and_detail_character_is_per_session", () => {
  const storage = memory();
  const a = createSettings(storage).getState();
  a.openCharacter("Ayla");
  a.setSplitSize("detail", 62);
  a.setSplitSize("planner", 140);
  a.setSplitSize("bad", Number.NaN);
  const b = createSettings(storage).getState();
  expect(b.splitSizes).toEqual({ detail: 62, planner: 100 });
  expect(b.detailCharacter).toBeNull();
  storage.setItem("ammonite.prefs", JSON.stringify({ splitSizes: { detail: "x", planner: 30, huge: 900 } }));
  expect(createSettings(storage).getState().splitSizes).toEqual({ planner: 30 });
});

it("notifications_default_to_all_true_persist_and_tolerate_corrupt_storage", () => {
  const storage = memory();
  const initial = createSettings(storage).getState();
  expect(initial.notifications).toEqual({
    enabled: true,
    characterStopped: true,
    restartBurst: true,
    achievementEarned: true,
    pinnedStuck: true,
    connectionLost: true,
  });

  initial.setNotificationPref("restartBurst", false);
  initial.setNotificationPref("connectionLost", false);
  const reloaded = createSettings(storage).getState();
  expect(reloaded.notifications).toEqual({
    enabled: true,
    characterStopped: true,
    restartBurst: false,
    achievementEarned: true,
    pinnedStuck: true,
    connectionLost: false,
  });

  // Objeto parcial ou com valores inválidos cai no padrão `true` para chaves ruins/ausentes.
  storage.setItem(
    "ammonite.prefs",
    JSON.stringify({ notifications: { enabled: false, restartBurst: "nope", pinnedStuck: 123 } }),
  );
  expect(createSettings(storage).getState().notifications).toEqual({
    enabled: false,
    characterStopped: true,
    restartBurst: true,
    achievementEarned: true,
    pinnedStuck: true,
    connectionLost: true,
  });

  storage.setItem("ammonite.prefs", JSON.stringify({ notifications: "corrupt" }));
  expect(createSettings(storage).getState().notifications.enabled).toBe(true);
});

it("auto_update_defaults_on_and_survives_reload", () => {
  localStorage.clear();
  expect(createSettings(localStorage).getState().autoUpdate).toBe(true);
  createSettings(localStorage).getState().setAutoUpdate(false);
  expect(createSettings(localStorage).getState().autoUpdate).toBe(false);
  localStorage.setItem("ammonite.prefs", JSON.stringify({ autoUpdate: "nope" }));
  expect(createSettings(localStorage).getState().autoUpdate).toBe(true);
});
