import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "@/App";
import { createDemoCommandApi } from "@/demo/commands";
import { character, snapshot } from "@/demo/fixtures";
import type { RankedView } from "@/protocol/RankedView";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
import { setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";

const objective = (over: Partial<RankedView["objectives"][number]> = {}) => ({
  index: 0,
  remaining: 90,
  total: 100,
  work: "Kill chicken",
  prerequisite: null,
  eta_seconds: 3_600,
  executors: ["Ayla"],
  blocked: null,
  ...over,
});

const ranked = (code: string, over: Partial<RankedView> = {}): RankedView => ({
  code,
  points: 2,
  points_per_hour: 0.5,
  eta_seconds: 3_600,
  assigned_to: [],
  pinned_by: [],
  blocked: null,
  objectives: [objective()],
  ...over,
});

function data(): Snapshot {
  return snapshot({
    account: { ...snapshot().account, tick: 10 },
    characters: [character({ name: "Ayla" }), character({ name: "Brom" })],
    planner: {
      ...snapshot().planner,
      generation: 6,
      plan_ms: 38,
      next_refresh_tick: 50,
      ranked: [
        ranked("chicken_slayer", { assigned_to: ["Ayla"] }),
        ranked("copper_collector", { points_per_hour: 0.25, pinned_by: ["Brom"] }),
        ranked("dragon_slayer", {
          points_per_hour: 0,
          eta_seconds: null,
          blocked: "MonsterTooStrong",
          objectives: [objective({ work: "", executors: [], eta_seconds: null, blocked: "MonsterTooStrong" })],
        }),
      ],
    },
    control: { pins: [{ character: "Brom", achievement: "copper_collector", objective: 0 }], skips: [], paused: [] },
  });
}

function mount() {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(data(), now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "planner" });
  return render(<App demo />);
}

const list = () => screen.getByRole("listbox");
const rows = () => within(list()).queryAllByRole("option");
const row = (name: RegExp) => within(list()).getByRole("option", { name });
const inspector = () => screen.getByTestId("inspector");

beforeEach(() => {
  resetStores();
  setCommandApiFactory(createDemoCommandApi);
});
afterEach(() => setCommandApiFactory(null));

it("lists_ranked_achievements_with_rate_assignees_pins_and_blocked_rows", () => {
  const { container } = mount();
  expect(rows()).toHaveLength(3);
  expect(rows()[0]).toHaveTextContent("Chicken slayer");
  expect(rows()[0]).toHaveTextContent("0.50 pts/h");
  expect(rows()[0]).toHaveTextContent("Ayla");
  expect(rows()[1]).toHaveTextContent("Pinned");
  expect(rows()[2]).toHaveAttribute("data-blocked");
  expect(rows()[2]).toHaveTextContent("No one can beat the monster");
  expect(rows()[2]).toHaveTextContent("— pts/h");
  expect(screen.getByText("Plan #6")).toBeInTheDocument();
  expect(screen.getByText("computed in 38 ms")).toBeInTheDocument();
  expect(screen.getByText("next refresh in 40 ticks")).toBeInTheDocument();
  expect(container.textContent).not.toMatch(/NaN|undefined|Infinity/);
});

it("filters_by_search_ignoring_accents_and_by_status", async () => {
  const user = userEvent.setup();
  mount();
  await user.type(screen.getByRole("searchbox"), "cópper");
  expect(rows()).toHaveLength(1);
  await user.clear(screen.getByRole("searchbox"));
  for (const [name, want] of [["Active", "Chicken"], ["Blocked", "Dragon"], ["Pinned", "Copper"]] as const) {
    await user.click(screen.getByRole("radio", { name }));
    expect(rows()).toHaveLength(1);
    expect(rows()[0]).toHaveTextContent(want);
  }
  await user.type(screen.getByRole("searchbox"), "zzz");
  expect(screen.getByText("No objectives match")).toBeInTheDocument();
});

it("the_top_achievement_is_open_before_any_click_and_follows_the_filter", async () => {
  const user = userEvent.setup();
  mount();
  expect(within(inspector()).getByRole("heading", { name: "Chicken slayer" })).toBeInTheDocument();
  expect(row(/Chicken slayer/)).toHaveAttribute("aria-selected", "true");
  await user.type(screen.getByRole("searchbox"), "copper");
  expect(within(inspector()).getByRole("heading", { name: "Copper collector" })).toBeInTheDocument();
});

it("selection_and_arrows_drive_the_inspector", async () => {
  const user = userEvent.setup();
  mount();
  // Nada escolhido ainda: o inspetor já abre na primeira do ranking.
  expect(inspector()).toHaveTextContent("Chicken slayer");
  await user.click(row(/Chicken slayer/));
  for (const text of ["2 points", "0.50", "Kill chicken", "10 / 100", "Can be done by", "Ayla"]) {
    expect(inspector()).toHaveTextContent(text);
  }
  await user.keyboard("{ArrowDown}");
  expect(row(/Copper collector/)).toHaveFocus();
  expect(row(/Copper collector/)).toHaveAttribute("aria-selected", "true");
  expect(inspector()).toHaveTextContent("Brom");
  await user.keyboard("{End}{ArrowUp}{ArrowUp}{ArrowUp}");
  expect(row(/Chicken slayer/)).toHaveFocus();
});

it("inspector_hides_one_hour_skips_that_already_expired_on_the_bot_clock", async () => {
  const user = userEvent.setup();
  const now = Date.now();
  const iso = (ms: number) => new Date(ms).toISOString();
  const skip = (character: string, expires_at: string | null) => ({
    character,
    achievement: "chicken_slayer",
    objective: 0,
    duration: expires_at === null ? ("session" as const) : ("one_hour" as const),
    expires_at,
  });
  const snap = data();
  snap.control.skips = [skip("Ayla", iso(now - 60_000)), skip("Brom", iso(now + 30 * 60_000))];
  act(() => {
    useBot.getState().onSnapshot(snap, now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "planner" });
  render(<App demo />);
  await user.click(row(/Chicken slayer/));
  expect(within(inspector()).getByRole("button", { name: "Stop skipping (Brom)" })).toBeInTheDocument();
  expect(within(inspector()).queryByRole("button", { name: "Stop skipping (Ayla)" })).toBeNull();
  expect(inspector()).toHaveTextContent("Skips");
});

it("pin_skip_unskip_and_replan_send_commands_with_undo", async () => {
  const user = userEvent.setup();
  const api = createDemoCommandApi();
  const pin = vi.spyOn(api, "pin");
  const skip = vi.spyOn(api, "skip");
  const unskip = vi.spyOn(api, "unskip");
  const replan = vi.spyOn(api, "replan");
  setCommandApiFactory(() => api);
  mount();

  await user.click(screen.getByRole("button", { name: "Re-plan now" }));
  expect(replan).toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Re-plan now" })).toHaveAttribute("aria-busy", "true");
  expect(await screen.findByText("Plan updated")).toBeInTheDocument();

  await user.click(row(/Chicken slayer/));
  await user.click(within(inspector()).getByRole("button", { name: "Pin to…" }));
  // Brom não está em `executors`, mas o bot valida por personagem: fica habilitado.
  expect(await screen.findByRole("menuitem", { name: "Brom" })).not.toHaveAttribute("data-disabled");
  await user.click(screen.getByRole("menuitem", { name: "Ayla" }));
  expect(pin).toHaveBeenCalledWith({ character: "Ayla", achievement: "chicken_slayer", objective: null });
  expect(await screen.findByText("chicken_slayer pinned to Ayla")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: "Undo" }).length).toBeGreaterThan(0);

  await user.click(within(inspector()).getByRole("button", { name: "Skip for…" }));
  await user.click(await screen.findByRole("menuitem", { name: "Ayla · 1 hour" }));
  expect(skip).toHaveBeenCalledWith({ character: "Ayla", achievement: "chicken_slayer", objective: 0, duration: "one_hour" });
  expect(await screen.findByText("Ayla skips chicken_slayer")).toBeInTheDocument();

  await user.click(within(inspector()).getByRole("button", { name: /Stop skipping.*Ayla/ }));
  expect(unskip).toHaveBeenCalledWith({ character: "Ayla", achievement: "chicken_slayer", objective: 0 });
}, 15_000);

it("right_click_on_a_row_offers_pin_and_skip", async () => {
  const user = userEvent.setup();
  const api = createDemoCommandApi();
  const skip = vi.spyOn(api, "skip");
  setCommandApiFactory(() => api);
  mount();
  fireEvent.contextMenu(row(/Chicken slayer/));
  expect(await screen.findByRole("menuitem", { name: "Pin for…" })).toBeInTheDocument();
  // Submenu pelo teclado: no jsdom o ponteiro não atravessa de um menu ao outro.
  act(() => screen.getByRole("menuitem", { name: "Skip for…" }).focus());
  await user.keyboard("{ArrowRight}");
  act(() => screen.getByRole("menuitem", { name: "Ayla · Until the bot restarts" }).focus());
  await user.keyboard("{Enter}");
  expect(skip).toHaveBeenCalledWith({ character: "Ayla", achievement: "chicken_slayer", objective: 0, duration: "session" });
});

it("pin_is_disabled_only_when_nobody_can_work_on_it", async () => {
  const user = userEvent.setup();
  mount();
  await user.click(row(/Dragon slayer/));
  await user.click(within(inspector()).getByRole("button", { name: "Pin to…" }));
  for (const name of ["Ayla", "Brom"]) {
    expect(await screen.findByRole("menuitem", { name: `${name} · No one can beat the monster` })).toHaveAttribute(
      "data-disabled",
    );
  }
});

it("controls_are_disabled_while_not_live", async () => {
  const user = userEvent.setup();
  mount();
  await user.click(row(/Chicken slayer/));
  act(() => useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now()));
  expect(screen.getByRole("button", { name: "Re-plan now" })).toBeDisabled();
  for (const name of ["Pin to…", "Skip for…"]) expect(within(inspector()).getByRole("button", { name })).toBeDisabled();
});

it("portuguese_labels", async () => {
  const user = userEvent.setup();
  mount();
  act(() => useSettings.getState().setLanguage("pt-BR"));
  expect(screen.getByRole("button", { name: "Replanejar agora" })).toBeInTheDocument();
  for (const name of ["Todos", "Ativos", "Bloqueados", "Fixados"]) expect(screen.getByRole("radio", { name })).toBeInTheDocument();
  expect(rows()[2]).toHaveTextContent("Ninguém vence o monstro");
  await user.click(row(/Chicken slayer/));
  expect(inspector()).toHaveTextContent("Quem pode fazer");
  expect(within(inspector()).getByRole("button", { name: "Fixar em…" })).toBeInTheDocument();
});

it("no_plan_yet", () => {
  act(() => {
    useBot.getState().onSnapshot(
      snapshot({ planner: { ...snapshot().planner, generation: 0, plan_ms: 0, next_refresh_tick: 0 } }),
      Date.now(),
    );
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  useSettings.setState({ workspace: "planner" });
  render(<App demo />);
  expect(screen.getByText("No plan yet")).toBeInTheDocument();
  expect(screen.queryByText(/computed in/)).not.toBeInTheDocument();
});

it("controls_are_disabled_while_the_bot_is_stopped", async () => {
  const user = userEvent.setup();
  mount();
  await user.click(row(/Chicken slayer/));
  act(() => {
    useBot.getState().onSnapshot({ ...data(), bot: { state: "stopped", since: new Date().toISOString(), ended: null } }, Date.now());
  });
  expect(screen.getByRole("button", { name: "Re-plan now" })).toBeDisabled();
  for (const name of ["Pin to…", "Skip for…"]) expect(within(inspector()).getByRole("button", { name })).toBeDisabled();
});
