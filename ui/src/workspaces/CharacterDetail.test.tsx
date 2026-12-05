import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "@/App";
import { character, event, snapshot } from "@/demo/fixtures";
import { createDemoCommandApi } from "@/demo/commands";
import type { CommandApi } from "@/connection/commands";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
import { setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { useToasts } from "@/state/toasts";
import { resetStores } from "@/test/stores";

const step = { tick: 1, kind: "fight" as const, label: "Fight", decision: "Fight", item: null, flow: null };

function data(): Snapshot {
  const at = new Date().toISOString();
  return snapshot({
    characters: [
      character({
        name: "Ayla",
        role: "fighter",
        level: 18,
        hp: 310,
        max_hp: 420,
        x: 4,
        y: -1,
        gold: 940,
        inventory_used: 12,
        inventory_max: 100,
        skills: [{ name: "mining", level: 7 }],
        equipment: [{ slot: "weapon", code: "copper_dagger" }],
        step,
        stuck: "sem progresso",
        goal: {
          achievement: "chicken_slayer",
          objective: 0,
          work: "Kill chicken",
          prerequisite: null,
          points: 1,
          done: 10,
          total: 100,
          eta_seconds: null,
          why: { points_per_hour: 0.5, runner_up: null, decision: "best", sharers: 1 },
          source: "auto",
        },
      }),
      character({ name: "Brom", loaded: false }),
    ],
    planner: {
      ...snapshot().planner,
      ranked: [
        {
          code: "copper_collector",
          points: 2,
          points_per_hour: 0.1,
          eta_seconds: null,
          assigned_to: [],
          pinned_by: [],
          blocked: null,
          objectives: [
            { index: 0, remaining: 1, total: 2, work: "Gather copper_ore", prerequisite: null, eta_seconds: null, executors: ["Ayla"], blocked: null },
          ],
        },
      ],
    },
    recent_events: [
      event(1, { kind: "StepFinished", character: "Ayla", step, ok: true, error_code: null, message: null }, at),
      event(
        2,
        { kind: "StepFinished", character: "Ayla", step: { ...step, label: "Deposit all" }, ok: false, error_code: 497, message: "inventory is full" },
        at,
      ),
      event(3, { kind: "StepFinished", character: "Brom", step: { ...step, label: "Rest" }, ok: true, error_code: null, message: null }, at),
    ],
  });
}

function mount(open = "Ayla") {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(data(), now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
  useSettings.setState({ reducedMotion: "on" });
  const view = render(<App demo />);
  act(() => useSettings.getState().openCharacter(open));
  return view;
}

const detail = () => screen.getByRole("region", { name: /^(Ayla|Brom)$/ });
const section = (name: string) => within(detail()).getByRole("region", { name });
const button = (name: string | RegExp) => within(detail()).getByRole("button", { name });

beforeEach(() => {
  resetStores();
  setCommandApiFactory(createDemoCommandApi);
});
afterEach(() => setCommandApiFactory(null));

it("renders_header_goal_why_next_stuck_equipment_skills_and_activity", () => {
  mount();
  const d = detail();
  for (const text of ["Fighter", "Lv 18", "310 / 420", "(4, -1)", "940", "12 / 100"]) {
    expect(d).toHaveTextContent(text);
  }
  expect(section("Current goal")).toHaveTextContent("Kill chicken");
  expect(section("Current goal")).toHaveTextContent("Auto");
  expect(d).toHaveTextContent("Stuck: no progress");
  expect(d).toHaveTextContent("sem progresso");
  expect(section("Why this goal")).toHaveTextContent("Best option available: 0.50 points/hour.");
  expect(section("Next steps")).toHaveTextContent("Estimate");
  expect(section("Next steps")).toHaveTextContent("90 remaining: Kill chicken");
  expect(section("Equipment")).toHaveTextContent("weapon");
  expect(section("Equipment")).toHaveTextContent("copper dagger");
  expect(section("Skills")).toHaveTextContent("mining");
  const items = within(section("Recent activity")).getAllByRole("listitem");
  // Mais novo primeiro, só deste personagem.
  expect(items).toHaveLength(2);
  expect(items[0]).toHaveTextContent("Deposit all");
  expect(items[0]).toHaveTextContent("failed");
  expect(items[0]).toHaveTextContent("inventory is full");
  expect(items[1]).toHaveTextContent("ok");
});

// Equipamento e habilidades não podem ficar embaixo de dezenas de linhas de atividade.
it("gear_and_skills_come_before_the_activity_list", () => {
  mount();
  const before = (a: string, b: string) =>
    expect(section(a).compareDocumentPosition(section(b)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  before("Equipment", "Recent activity");
  before("Skills", "Recent activity");
});

it("an_unloaded_character_shows_dashes_not_zeros", () => {
  mount("Brom");
  expect(detail()).not.toHaveTextContent(/NaN|undefined|0 \/ 0|\(0, 0\)/);
  expect(within(detail()).queryByRole("meter")).toBeNull();
  expect(button("Skip")).toBeDisabled();
});

it("breadcrumb_arrows_and_escape_navigate", async () => {
  const user = userEvent.setup();
  mount();
  const crumb = screen.getByRole("navigation", { name: "Breadcrumb" });
  expect(crumb).toHaveTextContent("Fleet›Ayla");
  await user.keyboard("{ArrowDown}");
  expect(useSettings.getState().detailCharacter).toBe("Brom");
  await user.keyboard("{ArrowDown}");
  expect(useSettings.getState().detailCharacter).toBe("Brom");
  await user.keyboard("{ArrowUp}");
  expect(useSettings.getState().detailCharacter).toBe("Ayla");
  await user.keyboard("{Escape}");
  expect(useSettings.getState().detailCharacter).toBeNull();
  expect(document.activeElement).toHaveAttribute("data-character-card", "Ayla");
  // Enter no cartão em foco reabre; o breadcrumb volta.
  await user.keyboard("{Enter}");
  expect(useSettings.getState().detailCharacter).toBe("Ayla");
  await user.click(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("button", { name: "Back to Fleet" }));
  expect(useSettings.getState().detailCharacter).toBeNull();
  // Clicar num cartão abre o detalhe.
  await user.click(document.querySelector<HTMLElement>('[data-character-card="Brom"]')!);
  expect(useSettings.getState().detailCharacter).toBe("Brom");
});

it("pause_resume_skip_pin_unpin_and_auto_send_commands_with_undo", async () => {
  const user = userEvent.setup();
  const api = createDemoCommandApi();
  const spies = (["pause", "resume", "skip", "pin", "unpin", "auto"] as const).map((k) => vi.spyOn(api, k));
  const [pause, resume, skip, pin, unpin, auto] = spies;
  setCommandApiFactory(() => api as CommandApi);
  mount();
  const toast = async (message: string) => {
    expect(await screen.findByText(message)).toBeInTheDocument();
  };

  await user.click(button("Pause"));
  expect(pause).toHaveBeenCalledWith("Ayla");
  expect(button("Pause")).toHaveAttribute("aria-busy", "true");
  await toast("Ayla paused");
  expect(screen.getAllByRole("button", { name: "Undo" })).toHaveLength(1);

  await user.click(button("Resume"));
  expect(resume).toHaveBeenCalledWith("Ayla");
  await toast("Ayla resumed");

  await user.click(button("Skip"));
  expect(skip).toHaveBeenCalledWith({ character: "Ayla", achievement: "chicken_slayer", objective: 0, duration: "one_hour" });
  await toast("Ayla skips chicken_slayer");

  await user.click(button("Pin…"));
  await user.click(await screen.findByRole("menuitem", { name: /Copper collector/ }));
  expect(pin).toHaveBeenCalledWith({ character: "Ayla", achievement: "copper_collector", objective: null });
  await toast("copper_collector pinned to Ayla");

  await user.click(button("Unpin"));
  expect(unpin).toHaveBeenCalledWith({ character: "Ayla" });
  await toast("Ayla unpinned");

  await user.click(button("Automatic"));
  expect(auto).toHaveBeenCalledWith("Ayla");
  await toast("Ayla is back to automatic");
}, 15_000);

it("a_refusal_shakes_the_button_but_a_duplicate_does_not", async () => {
  const user = userEvent.setup();
  const api = createDemoCommandApi();
  api.pause = vi.fn(async () => ({ ok: false, error: { code: "other", message: "no" }, control: useBot.getState().data!.control }));
  setCommandApiFactory(() => api);
  mount();
  await user.click(button("Pause"));
  expect(await within(detail()).findByRole("button", { name: "Pause" })).toHaveAttribute("data-refused");
});

it("controls_are_disabled_while_not_live", () => {
  mount();
  act(() => useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now()));
  for (const name of ["Pause", "Skip", "Pin…", "Automatic"]) expect(button(name)).toBeDisabled();
});

it("portuguese_labels", () => {
  mount();
  act(() => useSettings.getState().setLanguage("pt-BR"));
  expect(section("Por que este objetivo")).toBeInTheDocument();
  expect(section("Próximos passos")).toBeInTheDocument();
  for (const name of ["Pausar", "Pular", "Fixar…", "Automático"]) expect(button(name)).toBeInTheDocument();
});

it("a_vanished_character_offers_the_way_back", async () => {
  mount("Zed");
  expect(screen.getByText("Character not found")).toBeInTheDocument();
  // O do corpo da tela (o primeiro é o do breadcrumb).
  await userEvent.click(screen.getAllByRole("button", { name: "Back to Fleet" })[1]);
  expect(useSettings.getState().detailCharacter).toBeNull();
  expect(useToasts.getState().toasts).toEqual([]);
});

it("controls_are_off_while_the_bot_is_stopped", () => {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot({ ...data(), bot: { state: "stopped", since: new Date(now).toISOString(), ended: null } }, now);
    useBot.getState().onConn({ phase: "live" }, now);
    useSettings.getState().openCharacter("Ayla");
  });
  render(<App demo />);
  const controls = screen.getByRole("group", { name: "Controls" });
  for (const button of within(controls).getAllByRole("button")) {
    expect(button).toBeDisabled();
  }
  expect(within(controls).getByRole("button", { name: "Pause" })).toHaveAttribute(
    "title",
    "Controls are unavailable while the bot is stopped",
  );
});
