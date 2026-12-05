import { act, renderHook } from "@testing-library/react";
import type { Profile } from "@/connection/profiles";
import { character, event, snapshot } from "@/demo/fixtures";
import { useNotifications } from "@/hooks/useNotifications";
import { CONNECTION_LOST_NOTIFY_MS, detectDataNotifications } from "@/lib/notifications";
import { setPlatformForTest, type PlatformAdapter } from "@/platform";
import type { GoalView } from "@/protocol/GoalView";
import { fromSnapshot } from "@/state/reducer";
import type { NotificationPrefs } from "@/state/settings";
import { useBot } from "@/state/store";
import type { BotData } from "@/state/types";
import { resetStores } from "@/test/stores";

const ALL_ON: NotificationPrefs = {
  enabled: true,
  characterStopped: true,
  restartBurst: true,
  achievementEarned: true,
  pinnedStuck: true,
  connectionLost: true,
};

const CLOCK = { local: 1_000_000, bot: 1_000_000 };

function makeData(over: Parameters<typeof snapshot>[0] = {}): BotData {
  return fromSnapshot(snapshot(over), CLOCK);
}

function pinnedGoal(over: Partial<GoalView> = {}): GoalView {
  return {
    achievement: "chicken_slayer",
    objective: 0,
    work: "Kill chicken",
    prerequisite: null,
    points: 1,
    done: 0,
    total: 100,
    eta_seconds: null,
    why: null,
    source: "pinned",
    ...over,
  };
}

function fakePlatform(notify: (title: string, body: string) => void): PlatformAdapter {
  return {
    isDesktop: false,
    hasWindowControls: false,
    supportsAutostart: false,
    minimizeWindow: async () => {},
    toggleMaximizeWindow: async () => {},
    isWindowMaximized: async () => false,
    onWindowMaximizedChange: async () => () => {},
    closeWindow: async () => {},
    notificationPermission: async () => "granted",
    requestNotificationPermission: async () => "granted",
    notify: (title, body) => {
      notify(title, body);
      return Promise.resolve();
    },
    isAutostartEnabled: async () => false,
    setAutostartEnabled: async () => {},
    setTrayStatus: async () => {},
    supportsUpdates: false,
    appVersion: async () => null,
    checkUpdate: async () => null,
  };
}

beforeEach(() => {
  resetStores();
});

afterEach(() => {
  setPlatformForTest(null);
  vi.useRealTimers();
});

it("fires_on_character_given_up_or_finished_transition_only", () => {
  const running = makeData({
    seq: 1,
    characters: [
      character({
        name: "Ayla",
        supervisor: { state: "running", restarts_last_hour: 0, next_restart_at: null, reason: null },
      }),
      character({
        name: "Brom",
        supervisor: { state: "running", restarts_last_hour: 0, next_restart_at: null, reason: null },
      }),
    ],
  });
  const stopped = makeData({
    seq: 2,
    characters: [
      character({
        name: "Ayla",
        supervisor: { state: "given_up", restarts_last_hour: 0, next_restart_at: null, reason: null },
      }),
      character({
        name: "Brom",
        supervisor: { state: "finished", restarts_last_hour: 0, next_restart_at: null, reason: null },
      }),
    ],
  });

  const first = detectDataNotifications(running, stopped, ALL_ON, "en");
  expect(first).toHaveLength(2);
  expect(first.map((n) => n.title)).toEqual(["Ayla stopped", "Brom finished"]);

  // Continuar em given_up / finished não dispara novamente.
  const again = detectDataNotifications(stopped, { ...stopped, seq: 3 }, ALL_ON, "en");
  expect(again).toEqual([]);
});

it("fires_on_restart_burst_crossing_3_without_spam", () => {
  const at = (seq: number, restarts: number) =>
    makeData({
      seq,
      characters: [
        character({
          name: "Ayla",
          supervisor: { state: "running", restarts_last_hour: restarts, next_restart_at: null, reason: null },
        }),
      ],
    });

  // 2 -> 3 dispara uma vez.
  const crossed = detectDataNotifications(at(1, 2), at(2, 3), ALL_ON, "en");
  expect(crossed).toHaveLength(1);
  expect(crossed[0].title).toContain("Ayla");

  // 3 -> 3 e 3 -> 4 não disparam de novo.
  expect(detectDataNotifications(at(2, 3), at(3, 3), ALL_ON, "en")).toEqual([]);
  expect(detectDataNotifications(at(3, 3), at(4, 4), ALL_ON, "en")).toEqual([]);

  // Só dispara de novo após cair abaixo de 3 e cruzar novamente.
  expect(detectDataNotifications(at(4, 4), at(5, 2), ALL_ON, "en")).toEqual([]);
  const recrossed = detectDataNotifications(at(5, 2), at(6, 3), ALL_ON, "en");
  expect(recrossed).toHaveLength(1);
});

it("fires_on_new_live_achievement_only", () => {
  const oldAch = event(5, { kind: "AchievementEarned", code: "old_ach", points: 1 });
  const newAch = event(8, { kind: "AchievementEarned", code: "copper_king", points: 5 });

  const prev = makeData({ seq: 6, recent_events: [oldAch] });
  const next = makeData({ seq: 8, recent_events: [oldAch, newAch] });

  const alerts = detectDataNotifications(prev, next, ALL_ON, "en");
  expect(alerts).toHaveLength(1);
  expect(alerts[0].title).toBe("Achievement earned");
  expect(alerts[0].body).toContain("Copper king");
  expect(alerts[0].body).toContain("+5 pts");

  // Sem novas conquistas acima de prev.seq -> 0 alertas.
  const noNew = detectDataNotifications(next, { ...next, seq: 9 }, ALL_ON, "en");
  expect(noNew).toEqual([]);
});

it("fires_on_pinned_goal_stuck_transition_and_reason_change", () => {
  const mk = (seq: number, stuck: string | null, source: "pinned" | "auto" = "pinned") =>
    makeData({
      seq,
      characters: [character({ name: "Ayla", goal: pinnedGoal({ source }), stuck })],
    });

  // null -> "sem progresso" dispara uma vez.
  const first = detectDataNotifications(mk(1, null), mk(2, "sem progresso"), ALL_ON, "en");
  expect(first).toHaveLength(1);
  expect(first[0].body).toBe("sem progresso");

  // Mesmo motivo não re-dispara.
  expect(detectDataNotifications(mk(2, "sem progresso"), mk(3, "sem progresso"), ALL_ON, "en")).toEqual([]);

  // Mudar de motivo dispara uma vez.
  const changed = detectDataNotifications(mk(3, "sem progresso"), mk(4, "banco cheio"), ALL_ON, "en");
  expect(changed).toHaveLength(1);
  expect(changed[0].body).toBe("banco cheio");

  // Objetivo automático travado não dispara o alerta de objetivo fixado.
  expect(detectDataNotifications(mk(4, null, "auto"), mk(5, "sem progresso", "auto"), ALL_ON, "en")).toEqual([]);

  // Motivo vazio ("") em objetivo fixado não dispara notificação sem corpo.
  expect(detectDataNotifications(mk(5, null, "pinned"), mk(6, "", "pinned"), ALL_ON, "en")).toEqual([]);
});

it("respects_master_and_per_trigger_prefs", () => {
  const prev = makeData({
    seq: 1,
    characters: [
      character({
        name: "Ayla",
        goal: pinnedGoal(),
        stuck: null,
        supervisor: { state: "running", restarts_last_hour: 2, next_restart_at: null, reason: null },
      }),
    ],
  });
  const next = makeData({
    seq: 2,
    characters: [
      character({
        name: "Ayla",
        goal: pinnedGoal(),
        stuck: "sem progresso",
        supervisor: { state: "given_up", restarts_last_hour: 3, next_restart_at: null, reason: null },
      }),
    ],
    recent_events: [event(2, { kind: "AchievementEarned", code: "first_blood", points: 2 })],
  });

  // Todos ligados -> 4 alertas (stopped, restartBurst, pinnedStuck, achievementEarned).
  expect(detectDataNotifications(prev, next, ALL_ON, "en")).toHaveLength(4);

  // Chave geral desligada -> suprime tudo.
  expect(detectDataNotifications(prev, next, { ...ALL_ON, enabled: false }, "en")).toEqual([]);

  // Desligar cada gatilho individualmente suprime apenas ele.
  expect(detectDataNotifications(prev, next, { ...ALL_ON, characterStopped: false }, "en")).toHaveLength(3);
  expect(detectDataNotifications(prev, next, { ...ALL_ON, restartBurst: false }, "en")).toHaveLength(3);
  expect(detectDataNotifications(prev, next, { ...ALL_ON, achievementEarned: false }, "en")).toHaveLength(3);
  expect(detectDataNotifications(prev, next, { ...ALL_ON, pinnedStuck: false }, "en")).toHaveLength(3);
});

it("useNotifications_ignores_initial_snapshot_resync_and_fires_connection_lost_after_30s", () => {
  vi.useFakeTimers();
  const notify = vi.fn();
  setPlatformForTest(fakePlatform(notify));

  const profileA: Profile = { id: "wsl", name: "WSL", url: "http://localhost:7878", token: "" };
  const profileB: Profile = { id: "vm", name: "VM", url: "http://vm:7878", token: "" };

  const { rerender } = renderHook(({ profile }) => useNotifications(profile), {
    initialProps: { profile: profileA },
  });

  const noisySnapshot = snapshot({
    seq: 10,
    characters: [
      character({
        name: "Ayla",
        goal: pinnedGoal(),
        stuck: "x",
        supervisor: { state: "given_up", restarts_last_hour: 4, next_restart_at: null, reason: null },
      }),
    ],
    recent_events: [event(10, { kind: "AchievementEarned", code: "old_ach", points: 3 })],
  });

  // Snapshot inicial com todos os estados críticos já presentes -> 0 notificações.
  act(() => {
    useBot.getState().onSnapshot(noisySnapshot, Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  expect(notify).not.toHaveBeenCalled();

  // Resync (novo Snapshot substituindo dados com seq mais alto e nova conquista) -> 0 notificações.
  act(() => {
    useBot.getState().onSnapshot(
      snapshot({
        seq: 20,
        characters: [
          character({
            name: "Ayla",
            goal: pinnedGoal(),
            stuck: "novo motivo",
            supervisor: { state: "finished", restarts_last_hour: 5, next_restart_at: null, reason: null },
          }),
        ],
        recent_events: [event(20, { kind: "AchievementEarned", code: "resync_ach", points: 1 })],
      }),
      Date.now(),
    );
  });
  expect(notify).not.toHaveBeenCalled();

  // Queda de conexão: 29 s -> 0; aos 30 s -> 1 notificação "Connection lost".
  act(() => {
    useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now());
  });
  act(() => {
    vi.advanceTimersByTime(CONNECTION_LOST_NOTIFY_MS - 1_000);
  });
  expect(notify).not.toHaveBeenCalled();

  act(() => {
    vi.advanceTimersByTime(1_000);
  });
  expect(notify).toHaveBeenCalledTimes(1);
  expect(notify).toHaveBeenLastCalledWith("Connection lost", expect.stringContaining("WSL"));

  // Permanecer fora (mesmo alternando connecting <-> down) não duplica o alerta.
  act(() => {
    useBot.getState().onConn({ phase: "connecting" }, Date.now());
    useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now());
    vi.advanceTimersByTime(CONNECTION_LOST_NOTIFY_MS * 2);
  });
  expect(notify).toHaveBeenCalledTimes(1);

  // Recuperar para live antes dos 30 s cancela o temporizador.
  act(() => {
    useBot.getState().onConn({ phase: "live" }, Date.now());
    useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now());
    vi.advanceTimersByTime(15_000);
    useBot.getState().onConn({ phase: "live" }, Date.now());
    vi.advanceTimersByTime(CONNECTION_LOST_NOTIFY_MS);
  });
  expect(notify).toHaveBeenCalledTimes(1);

  // Trocar de perfil reinicia a linha de base: snapshot inicial do novo perfil emite 0 alertas.
  rerender({ profile: profileB });
  act(() => {
    useBot.getState().reset();
    useBot.getState().onSnapshot(noisySnapshot, Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  expect(notify).toHaveBeenCalledTimes(1);

  // Evento ao vivo depois do snapshot dispara notificação normalmente.
  act(() => {
    useBot.getState().onEvent(event(11, { kind: "AchievementEarned", code: "live_win", points: 2 }), Date.now());
  });
  expect(notify).toHaveBeenCalledTimes(2);
  expect(notify).toHaveBeenLastCalledWith("Achievement earned", expect.stringContaining("Live win"));
});

it("useNotifications_does_not_fire_connection_lost_before_ever_going_live", () => {
  vi.useFakeTimers();
  const notify = vi.fn();
  setPlatformForTest(fakePlatform(notify));

  const profile: Profile = { id: "wsl", name: "WSL", url: "http://localhost:7878", token: "" };
  renderHook(() => useNotifications(profile));

  act(() => {
    useBot.getState().onConn({ phase: "down", reason: "unreachable" }, Date.now());
    vi.advanceTimersByTime(CONNECTION_LOST_NOTIFY_MS * 2);
  });
  expect(notify).not.toHaveBeenCalled();
});

describe("fim de personagem e o estado da frota", () => {
  const sup = (state: "running" | "finished" | "given_up") => ({ state, restarts_last_hour: 0, next_restart_at: null, reason: null });
  const at = (state: "running" | "stopping" | "stopped", s: "running" | "finished" | "given_up") =>
    makeData({
      bot: { state, since: "2026-12-01T00:00:00Z", ended: null },
      characters: [character({ name: "Ayla", supervisor: sup(s) }), character({ name: "Brom", supervisor: sup(s) })],
    });
  const keys = (next: BotData) => detectDataNotifications(at("running", "running"), next, ALL_ON, "en").map((n) => n.key);

  it("announces_a_character_that_finishes_on_its_own", () => {
    expect(keys(at("running", "finished"))).toEqual(["stopped:Ayla:finished", "stopped:Brom:finished"]);
  });

  it("stays_quiet_when_the_operator_stopped_the_bot", () => {
    expect(keys(at("stopping", "finished"))).toEqual([]);
    expect(keys(at("stopped", "finished"))).toEqual([]);
  });

  it("still_announces_a_character_given_up_on", () => {
    expect(keys(at("stopping", "given_up"))).toEqual(["stopped:Ayla:given_up", "stopped:Brom:given_up"]);
  });
});
