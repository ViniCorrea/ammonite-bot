import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "@/App";
import { character, demoSnapshot, snapshot } from "@/demo/fixtures";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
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
  for (const name of ["Achievement points", "Planned points / hour", "Gold"]) {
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
