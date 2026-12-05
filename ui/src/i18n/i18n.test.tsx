import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "@/App";
import { character, demoSnapshot, snapshot } from "@/demo/fixtures";
import { goalSummary } from "@/lib/fleet";
import { duration, integer, pointsPerHour } from "@/lib/format";
import { createSettings, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { badgeKey } from "@/workspaces/fleet/CharacterCard";

function memory() {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
}

beforeEach(() => {
  resetStores();
  useSettings.setState({ language: "pt-BR" });
});

it("portuguese_is_the_default_and_the_choice_persists", () => {
  const storage = memory();
  const store = createSettings(storage);
  expect(store.getState().language).toBe("pt-BR");
  store.getState().setLanguage("en");
  store.getState().setReducedMotion("on");
  const again = createSettings(storage).getState();
  expect([again.language, again.reducedMotion]).toEqual(["en", "on"]);
});

it("numbers_and_durations_follow_the_language", () => {
  expect([integer(15155, "pt-BR"), integer(15155, "en")]).toEqual(["15.155", "15,155"]);
  expect([pointsPerHour(0.19, "pt-BR"), pointsPerHour(0.19, "en")]).toEqual(["0,19", "0.19"]);
  expect(pointsPerHour(0.001, "pt-BR")).toBe("<0,01");
  expect([duration(71_436, "pt-BR"), duration(71_436, "en")]).toEqual(["19 h 50 min", "19h 50m"]);
  expect(duration(45, "pt-BR")).toBe("45 s");
});

it("goal_summaries_are_translated_keeping_names_and_codes", () => {
  const [, brom] = demoSnapshot(Date.now()).characters;
  expect(goalSummary(brom, "pt-BR")).toMatchObject({ headline: "Treinar weaponcrafting até o nível 15", sub: "libera Master smith" });
});

it("switching_in_settings_changes_the_screen_at_once", async () => {
  const user = userEvent.setup();
  act(() => useSettings.getState().go("settings"));
  render(<App demo />);
  expect(document.documentElement.lang).toBe("pt-BR");
  expect(screen.getByRole("heading", { level: 1, name: "Ajustes" })).toBeInTheDocument();
  await user.click(screen.getByRole("radio", { name: "English" }));
  expect(screen.getByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
  expect(document.documentElement.lang).toBe("en");
});

it("the_fleet_is_in_portuguese", () => {
  act(() => {
    useBot.getState().onSnapshot(demoSnapshot(Date.now()), Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  render(<App demo />);
  expect(screen.getByText("Pontos de conquista")).toBeInTheDocument();
  expect(screen.getByText("Última hora")).toBeInTheDocument();
  // 940 + 215 + 1320 + 100 + 100 nos personagens + 12 480 no banco = 15.155.
  expect(screen.getByText("15.155")).toBeInTheDocument();
  expect(screen.getByText("0,19")).toBeInTheDocument();
  expect(screen.getByText(/Lutador/)).toBeInTheDocument();
  expect(screen.getByText("Derrotar chicken")).toBeInTheDocument();
});

it("switching_language_while_fleet_is_mounted_updates_numbers_and_rings_at_once", () => {
  const now = Date.now();
  const demo = demoSnapshot(now);
  demo.characters[0] = {
    ...demo.characters[0],
    cooldown: { expires_at: new Date(now - 5_000).toISOString(), total_seconds: 40, reason: "fight" },
  };
  act(() => {
    useSettings.setState({ language: "pt-BR", reducedMotion: "on" });
    useBot.getState().onSnapshot(demo, now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
  render(<App demo />);
  expect(screen.getByText("15.155")).toBeInTheDocument();
  expect(screen.getByText("0,19")).toBeInTheDocument();
  expect(screen.getByText("pronto")).toBeInTheDocument();

  act(() => useSettings.getState().setLanguage("en"));
  expect(screen.getByText("15,155")).toBeInTheDocument();
  expect(screen.getByText("0.19")).toBeInTheDocument();
  expect(screen.getByText("ready")).toBeInTheDocument();
});

it("portuguese_status_countdown_keeps_same_badge_key", () => {
  expect(badgeKey("Reiniciando em 9 min", "warning")).toBe(badgeKey("Reiniciando em 8 min", "warning"));
  expect(badgeKey("Muitos reinícios · volta em 1 h 5 min", "serious")).toBe(
    badgeKey("Muitos reinícios · volta em 1 h 4 min", "serious"),
  );
  expect(badgeKey("Reiniciando em 45 s", "warning")).toBe(badgeKey("Reiniciando em 44 s", "warning"));
  // Sem regressão no inglês nem mistura de estados.
  expect(badgeKey("Restarting in 9m", "warning")).toBe(badgeKey("Restarting in 8m", "warning"));
  expect(badgeKey("Rodando", "good")).not.toBe(badgeKey("Parado", "critical"));
});

it("fleet_snapshot_with_portuguese_step_translates_card_and_timeline", () => {
  const now = Date.now();
  const s = snapshot({
    characters: [
      character({
        name: "Brom",
        role: "crafter",
        step: { tick: 1, kind: "craft", label: "Craft copper_bar", decision: "Craft", item: null, flow: null },
      }),
    ],
  });
  act(() => {
    useBot.getState().onSnapshot(s, now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
  render(<App demo />);
  expect(screen.getByText("Fabricar copper bar")).toBeInTheDocument();
  expect(screen.getByText(/Artesão/)).toBeInTheDocument();
});

it("the_palette_searches_the_visible_language_ignoring_accents_and_switches_language", async () => {
  const user = userEvent.setup();
  act(() => useSettings.getState().setPaletteOpen(true));
  render(<App demo />);
  await user.type(screen.getByPlaceholderText("Digite um comando ou busque…"), "saude");
  expect(screen.getByRole("option", { name: /Ir para Saúde/ })).toBeInTheDocument();
  await user.clear(screen.getByPlaceholderText("Digite um comando ou busque…"));
  await user.click(screen.getByRole("option", { name: /English/ }));
  expect(useSettings.getState().language).toBe("en");
});
