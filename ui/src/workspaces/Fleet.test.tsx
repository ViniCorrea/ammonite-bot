import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "@/App";
import { character, demoSnapshot, snapshot } from "@/demo/fixtures";
import type { Snapshot } from "@/protocol/Snapshot";
import { createDemoCommandApi } from "@/demo/commands";
import { useSettings } from "@/state/settings";
import { setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Fleet } from "./Fleet";

beforeEach(resetStores);

function load(s: Snapshot) {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(s, now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
}

const cards = () => Array.from(document.querySelectorAll<HTMLElement>("[data-character-card]"));
const card = (name: string) => document.querySelector<HTMLElement>(`[data-character-card="${name}"]`)!;
const tile = (name: string) => screen.getByRole("group", { name });

it("demo_shows_five_cards_with_their_status", () => {
  // "back in 9m" vira "8m" se passar 1 s entre montar a demo e desenhar o cartão; com a linha do
  // tempo o desenho é pesado no jsdom e, numa máquina carregada, passa disso. O relógio fica parado.
  vi.useFakeTimers({ toFake: ["Date"] });
  onTestFinished(() => {
    vi.useRealTimers();
  });
  load(demoSnapshot(Date.now()));
  render(<Fleet />);
  expect(cards().map((c) => c.dataset.characterCard)).toEqual(["Ayla", "Brom", "Cleo", "Dara", "Edric"]);
  expect(within(card("Ayla")).getByText("Running")).toBeInTheDocument();
  expect(within(card("Ayla")).getByText("Kill chicken")).toBeInTheDocument();
  expect(within(card("Ayla")).getByText(/2,359 \/ 6,000/)).toBeInTheDocument();
  expect(within(card("Brom")).getByText("Train weaponcrafting to level 15")).toBeInTheDocument();
  expect(within(card("Brom")).getByText("unblocks Master smith")).toBeInTheDocument();
  expect(within(card("Cleo")).getByText("Gather copper ore at copper rocks")).toBeInTheDocument();
  expect(within(card("Dara")).getByText("Idle · back in 9m")).toBeInTheDocument();
  expect(within(card("Edric")).getByText("Restarting in 2m")).toBeInTheDocument();
  expect(within(card("Edric")).getByText("No goal assigned")).toBeInTheDocument();
});

it("cards_show_hp_bag_and_gold", () => {
  load(demoSnapshot(Date.now()));
  render(<Fleet />);
  const hp = within(card("Ayla")).getByRole("meter", { name: "HP" });
  expect(hp).toHaveAttribute("aria-valuenow", "310");
  expect(hp).toHaveAttribute("aria-valuemax", "420");
  expect(card("Ayla")).toHaveTextContent("310/420");
  const bag = within(card("Ayla")).getByRole("meter", { name: "Bag" });
  expect(bag).toHaveAttribute("aria-valuenow", "10");
  expect(card("Ayla")).toHaveTextContent("10/100");
  expect(card("Ayla")).toHaveTextContent("Gold940");
});

it("an_unloaded_card_shows_dashes_for_hp_bag_and_gold", () => {
  load(snapshot({ characters: [character({ loaded: false, hp: 0, max_hp: 0, gold: 0, inventory_max: 0 })] }));
  render(<Fleet />);
  expect(within(card("Ayla")).queryByRole("meter", { name: "HP" })).toBeNull();
  expect(card("Ayla")).toHaveTextContent("HP—");
  expect(card("Ayla")).toHaveTextContent("Bag—");
  expect(card("Ayla")).toHaveTextContent("Gold—");
});

it("demo_tiles", () => {
  load(demoSnapshot(Date.now()));
  render(<Fleet />);
  expect(tile("Achievement points")).toHaveTextContent("12 / 210");
  expect(tile("Achievement points")).toHaveTextContent("+2 today");
  expect(tile("Planned points / hour")).toHaveTextContent("0.19");
  expect(tile("Planned points / hour")).toHaveTextContent("estimate from the current plan");
  // 940 + 215 + 1320 + 100 + 100 nos personagens, 12 480 no banco.
  expect(tile("Gold")).toHaveTextContent("15,155");
  expect(tile("Gold")).toHaveTextContent("spent today 60 / 200");
  const health = tile("Fleet health");
  expect(health).toHaveTextContent("3 running");
  expect(health).toHaveTextContent("1 waiting");
  expect(health).toHaveTextContent("1 restarting");
  expect(health).not.toHaveTextContent("stopped");
  expect(health).toHaveTextContent("3 restarts in the last hour");
});

it("no_points_today_says_so", () => {
  const s = demoSnapshot(Date.now());
  load({ ...s, account: { ...s.account, points_today: 0 } });
  render(<Fleet />);
  expect(tile("Achievement points")).toHaveTextContent("none today");
});

it("fresh_boot_waits_instead_of_inventing_numbers", () => {
  const names = ["Ayla", "Brom", "Cleo"];
  load(
    snapshot({
      account: {
        account: "a",
        points_earned: 0,
        points_total: 0,
        points_today: 0,
        bank_gold: 0,
        spent_today: 0,
        daily_cap: 0,
        tick: 0,
      },
      characters: names.map((name) => character({ name, loaded: false, level: 0, gold: 0, hp: 0, max_hp: 0, inventory_max: 0 })),
      planner: { ranked: [], plan_ms: 0, generation: 0, next_refresh_tick: 0, planned_points_per_hour: 0, trend: [] },
    }),
  );
  const { container } = render(<Fleet />);
  expect(screen.getAllByText("Starting…")).toHaveLength(3);
  // Personagem não carregado: o anel não sabe nada, então nada de "ready".
  expect(screen.queryByText("ready")).not.toBeInTheDocument();
  expect(cards().map((c) => within(c).getAllByText("—").length > 0)).toEqual([true, true, true]);
  // Nada carregado e supervisores no padrão: "3 running" seria um palpite.
  expect(tile("Fleet health")).not.toHaveTextContent("running");
  for (const name of ["Achievement points", "Planned points / hour", "Gold", "Fleet health"]) {
    expect(tile(name)).toHaveTextContent("—");
    expect(tile(name)).toHaveTextContent("waiting…");
  }
  const text = container.textContent ?? "";
  for (const bad of ["NaN", "undefined", "Infinity", "0%"]) expect(text).not.toContain(bad);
});

it("arrow_keys_move_focus_and_escape_clears_it", async () => {
  const user = userEvent.setup();
  load(demoSnapshot(Date.now()));
  render(<Fleet />);
  // Um só ponto de parada do Tab no grupo.
  expect(cards().filter((c) => c.tabIndex === 0)).toHaveLength(1);
  // O item de "precisa de atenção" (Edric reiniciando) vem antes dos cartões.
  await user.tab();
  expect(screen.getByRole("button", { name: /Edric/ })).toHaveFocus();
  await user.tab();
  expect(card("Ayla")).toHaveFocus();
  expect(useSettings.getState().focusedCharacter).toBe("Ayla");
  await user.keyboard("{ArrowRight}");
  expect(card("Brom")).toHaveFocus();
  await user.keyboard("{ArrowDown}");
  expect(card("Cleo")).toHaveFocus();
  await user.keyboard("{ArrowLeft}");
  expect(card("Brom")).toHaveFocus();
  await user.keyboard("{End}");
  expect(card("Edric")).toHaveFocus();
  await user.keyboard("{Home}");
  expect(card("Ayla")).toHaveFocus();
  await user.keyboard("{ArrowLeft}");
  expect(card("Ayla")).toHaveFocus();
  expect(card("Ayla")).toHaveAttribute("data-focused");
  await user.keyboard("{Escape}");
  expect(useSettings.getState().focusedCharacter).toBeNull();
  expect(card("Ayla")).not.toHaveAttribute("data-focused");
  expect(card("Ayla")).not.toHaveFocus();
});

it("focus_character_from_the_store_focuses_that_card", () => {
  load(demoSnapshot(Date.now()));
  render(<Fleet />);
  act(() => useSettings.getState().focusCharacter("Cleo"));
  expect(card("Cleo")).toHaveFocus();
  expect(card("Cleo")).toHaveAttribute("data-focused");
  expect(card("Cleo").tabIndex).toBe(0);
});

it("choosing_a_character_in_the_palette_leaves_its_card_focused", async () => {
  const user = userEvent.setup();
  load(demoSnapshot(Date.now()));
  render(<App demo />);
  act(() => useSettings.getState().go("planner"));
  // Foco num botão da barra lateral: é para ele que a paleta tenta devolver o foco ao fechar.
  screen.getByRole("button", { name: "Planner" }).focus();
  await user.keyboard("{Control>}k{/Control}");
  await user.type(await screen.findByPlaceholderText("Type a command or search…"), "Show Dara");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await waitFor(() => expect(card("Dara")).toHaveFocus());
  expect(useSettings.getState().workspace).toBe("fleet");
});

it("fleet_health_shows_a_given_up_character_even_if_none_loaded", () => {
  load(
    snapshot({
      characters: [
        character({ name: "Ayla", loaded: false }),
        character({
          name: "Ghost",
          loaded: false,
          supervisor: { state: "given_up", restarts_last_hour: 0, next_restart_at: null, reason: "not_found" },
        }),
      ],
    }),
  );
  render(<Fleet />);
  expect(tile("Fleet health")).toHaveTextContent("1 stopped");
  expect(tile("Fleet health")).toHaveTextContent("1 running");
  expect(within(card("Ghost")).getByText("Character not found")).toBeInTheDocument();
});

it("rings_freeze_when_the_connection_is_not_live", () => {
  load(demoSnapshot(Date.now()));
  act(() => useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now()));
  render(<Fleet />);
  for (const c of cards()) expect(within(c).queryByText(/^(\d+s|\d+:\d\d|ready)$/)).not.toBeInTheDocument();
  expect(within(card("Ayla")).getByText("—")).toBeInTheDocument();
});

it("restart_countdown_uses_the_bot_clock", () => {
  const now = Date.now();
  const offset = 3 * 60_000;
  load(
    snapshot({
      characters: [
        character({
          name: "Edric",
          supervisor: {
            state: "sleeping",
            restarts_last_hour: 1,
            // 5 min no relógio do bot; no local seriam 8.
            next_restart_at: new Date(now + offset + 5 * 60_000).toISOString(),
            reason: "failure",
          },
        }),
      ],
    }),
  );
  act(() => useBot.setState({ clockOffsetMs: offset }));
  render(<Fleet />);
  expect(within(card("Edric")).getByText("Restarting in 5m")).toBeInTheDocument();
});

it("show_for_the_already_focused_character_still_focuses_its_card", async () => {
  const user = userEvent.setup();
  load(demoSnapshot(Date.now()));
  render(<App demo />);
  act(() => card("Dara").focus());
  expect(useSettings.getState().focusedCharacter).toBe("Dara");
  screen.getByRole("button", { name: "Planner" }).focus();
  await user.keyboard("{Control>}k{/Control}");
  await user.type(await screen.findByPlaceholderText("Type a command or search…"), "Show Dara");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await waitFor(() => expect(card("Dara")).toHaveFocus());
});

function steered(): Snapshot {
  const goal = demoSnapshot(Date.now()).characters[0].goal!;
  return snapshot({
    characters: [
      character({ name: "Ayla", goal: { ...goal, source: "pinned" }, stuck: "sem progresso" }),
      character({ name: "Brom", supervisor: { state: "paused", restarts_last_hour: 0, next_restart_at: null, reason: null } }),
    ],
    control: { pins: [{ character: "Ayla", achievement: goal.achievement, objective: 0 }], skips: [], paused: ["Brom"] },
  });
}

it("cards_show_pinned_paused_and_stuck", () => {
  load(steered());
  render(<Fleet />);
  expect(within(card("Ayla")).getByText("pinned")).toBeInTheDocument();
  expect(within(card("Ayla")).getByText("Stuck")).toHaveAttribute("title", "sem progresso");
  expect(within(card("Brom")).getByText("Paused")).toBeInTheDocument();
  expect(tile("Fleet health")).toHaveTextContent("1 paused");
  act(() => useSettings.getState().setLanguage("pt-BR"));
  expect(within(card("Ayla")).getByText("fixado")).toBeInTheDocument();
  expect(within(card("Ayla")).getByText("Travado")).toBeInTheDocument();
  expect(within(card("Brom")).getByText("Pausado")).toBeInTheDocument();
  expect(tile("Saúde da frota")).toHaveTextContent("1 pausado");
});

it("right_click_on_a_card_opens_its_menu_and_steers_without_opening_details", async () => {
  const user = userEvent.setup();
  const api = createDemoCommandApi();
  const resume = vi.spyOn(api, "resume");
  setCommandApiFactory(() => api);
  onTestFinished(() => setCommandApiFactory(null));
  load(steered());
  render(<Fleet />);

  fireEvent.contextMenu(card("Ayla"));
  for (const name of ["Open details", "Pause", "Skip current goal", "Unpin", "Automatic mode"]) {
    expect(await screen.findByRole("menuitem", { name })).toBeInTheDocument();
  }
  await user.keyboard("{Escape}");

  fireEvent.contextMenu(card("Brom"));
  expect(await screen.findByRole("menuitem", { name: "Skip current goal" })).toHaveAttribute("data-disabled");
  expect(screen.queryByRole("menuitem", { name: "Unpin" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("menuitem", { name: "Resume" }));
  expect(resume).toHaveBeenCalledWith("Brom");
  expect(useSettings.getState().detailCharacter).toBeNull();

  fireEvent.contextMenu(card("Brom"));
  await user.click(await screen.findByRole("menuitem", { name: "Open details" }));
  expect(useSettings.getState().detailCharacter).toBe("Brom");
});

it("a_stopped_bot_says_so_and_offers_to_start", async () => {
  const start = vi.fn(async () => ({ ok: true, error: null, control: { pins: [], skips: [], paused: [] } }));
  setCommandApiFactory(() => ({ ...createDemoCommandApi(), start }));
  onTestFinished(() => setCommandApiFactory(null));
  load(snapshot({ bot: { state: "stopped", since: new Date().toISOString(), ended: "gave_up" }, characters: [character({ name: "Ayla" })] }));
  render(<Fleet />);
  expect(screen.getByText("The bot is stopped.")).toBeInTheDocument();
  expect(screen.getByText("Every character was given up on. Check the log.")).toBeInTheDocument();
  expect(within(card("Ayla")).getByText("Stopped")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Start bot" }));
  await waitFor(() => expect(start).toHaveBeenCalledTimes(1));
});

it("a_running_bot_shows_no_stopped_banner", () => {
  load(snapshot({ characters: [character({ name: "Ayla" })] }));
  render(<Fleet />);
  expect(screen.queryByText("The bot is stopped.")).not.toBeInTheDocument();
});

it("card_menu_controls_are_off_while_the_bot_is_stopped", async () => {
  load(snapshot({ bot: { state: "stopped", since: new Date().toISOString(), ended: null }, characters: [character({ name: "Ayla" })] }));
  render(<Fleet />);
  fireEvent.contextMenu(card("Ayla"));
  expect(await screen.findByRole("menuitem", { name: "Pause" })).toHaveAttribute("data-disabled");
  expect(screen.getByRole("menuitem", { name: "Automatic mode" })).toHaveAttribute("data-disabled");
  expect(screen.getByRole("menuitem", { name: "Open details" })).not.toHaveAttribute("data-disabled");
});

it("a_never_started_bot_does_not_claim_to_be_loading_characters", () => {
  load(snapshot({ bot: { state: "stopped", since: new Date().toISOString(), ended: null }, characters: [character({ name: "Ayla", role: "fighter", loaded: false })] }));
  render(<Fleet />);
  expect(within(card("Ayla")).queryByText("Loading character…")).not.toBeInTheDocument();
  expect(within(card("Ayla")).getByText("Ayla")).toBeInTheDocument();
});

it("the_health_tile_counts_nobody_as_running_while_the_bot_is_stopped", () => {
  load(snapshot({ bot: { state: "stopped", since: new Date().toISOString(), ended: null }, characters: [character({ name: "Ayla" }), character({ name: "Brom" })] }));
  render(<Fleet />);
  const health = tile("Fleet health");
  expect(health).toHaveTextContent("2 stopped");
  expect(health).not.toHaveTextContent("running");
});

it("each card has a scene, grey when the character is not running", () => {
  const asleep = { state: "sleeping" as const, restarts_last_hour: 0, next_restart_at: null, reason: "idle" as const };
  load(snapshot({ characters: [character({ name: "Ayla", skin: "men1" }), character({ name: "Dara", skin: "men2", supervisor: asleep })] }));
  render(<Fleet />);
  expect(card("Ayla").querySelector("[data-scene]")).toHaveAttribute("data-scene", "waiting");
  expect(card("Dara").querySelector("[data-scene]")).toHaveAttribute("data-scene", "frozen");
});

it("a_broken_history_asks_for_attention_even_with_the_bot_stopped", () => {
  useSettings.setState({ language: "pt-BR" });
  const stopped = snapshot().bot;
  load(snapshot({ bot: { ...stopped, state: "stopped" }, history: "unavailable" }));
  render(<Fleet />);
  const panel = screen.getByRole("region", { name: "Precisa de atenção" });
  fireEvent.click(within(panel).getByRole("button", { name: /O histórico não está sendo gravado/ }));
  expect(useSettings.getState().workspace).toBe("history");
  expect(within(panel).getByText("O histórico não está sendo gravado")).toBeInTheDocument();

  load(snapshot({ history: "degraded" }));
  expect(screen.getByText("O histórico está incompleto")).toBeInTheDocument();
  load(snapshot({ history: "ok" }));
  expect(screen.queryByRole("region", { name: "Precisa de atenção" })).not.toBeInTheDocument();
});
