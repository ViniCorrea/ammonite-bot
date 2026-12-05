import { character, snapshot } from "@/demo/fixtures";
import { fromSnapshot } from "@/state/reducer";
import type { Snapshot } from "@/protocol/Snapshot";
import { trayStatus } from "./trayStatus";

const data = (over: Partial<Snapshot> = {}) => fromSnapshot(snapshot(over), { local: 0, bot: 0 });

it("says_how_the_fleet_is", () => {
  const d = data({
    characters: [
      character({ name: "A" }),
      character({ name: "B", supervisor: { state: "sleeping", reason: "failure", restarts_last_hour: 1, next_restart_at: null } }),
    ],
  });
  expect(trayStatus(d, true, "en")).toBe("Artifacts Control\n1 running · 1 restarting\n1 need attention");
  expect(trayStatus(d, true, "pt-BR")).toBe("Artifacts Control\n1 rodando · 1 reiniciando\n1 precisando de atenção");
});

it("stopped_and_offline", () => {
  const stopped = data({ bot: { state: "stopped", since: "2026-11-29T12:00:00Z", ended: null } });
  expect(trayStatus(stopped, true, "en")).toBe("Artifacts Control\nBot stopped");
  expect(trayStatus(stopped, false, "en")).toBe("Artifacts Control\nNot connected");
  expect(trayStatus(null, false, "pt-BR")).toBe("Artifacts Control\nSem conexão");
});

// O Windows corta a dica da bandeja em 127 caracteres.
it("fits_the_windows_tooltip", () => {
  const many = (state: "running" | "paused" | "given_up" | "sleeping", reason: "failure" | null = null) =>
    Array.from({ length: 99 }, (_, i) =>
      character({ name: `${state}${reason}${i}`, supervisor: { state, reason, restarts_last_hour: 0, next_restart_at: null } }),
    );
  const d = data({
    characters: [...many("running"), ...many("paused"), ...many("given_up"), ...many("sleeping"), ...many("sleeping", "failure")],
  });
  expect(trayStatus(d, true, "pt-BR").length).toBeLessThanOrEqual(127);
});
