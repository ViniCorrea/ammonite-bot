import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { character, demoSnapshot, snapshot } from "@/demo/fixtures";
import type { Event } from "@/protocol/Event";
import type { Snapshot } from "@/protocol/Snapshot";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { TimelinePanel } from "./TimelinePanel";

beforeEach(resetStores);

function load(s: Snapshot, now = Date.now()) {
  act(() => {
    useBot.getState().onSnapshot(s, now);
    useBot.getState().onConn({ phase: "live" }, now);
  });
}

const iso = (ms: number) => new Date(ms).toISOString();

it("shows_the_legend_and_a_lane_per_character", () => {
  load(demoSnapshot(Date.now()));
  render(<TimelinePanel />);
  expect(screen.getByRole("heading", { name: "Last hour" })).toBeInTheDocument();
  const legend = screen.getByRole("list", { name: "Legend" });
  for (const label of ["Fight", "Gather", "Craft", "Bank & move", "Rest", "Error", "Idle"])
    expect(within(legend).getByText(label)).toBeInTheDocument();
  const lanes = screen.getAllByRole("list", { name: /activity$/ });
  expect(lanes.map((l) => l.getAttribute("aria-label"))).toEqual([
    "Ayla activity",
    "Brom activity",
    "Cleo activity",
    "Dara activity",
    "Edric activity",
  ]);
  // A demo tem uma falha para Ayla e uma para Edric.
  expect(screen.getAllByText("1 error")).toHaveLength(2);
});

it("table_toggle_lists_every_character", async () => {
  const user = userEvent.setup();
  load(demoSnapshot(Date.now()));
  render(<TimelinePanel />);
  await user.click(screen.getByRole("radio", { name: "Table" }));
  expect(screen.getByRole("radio", { name: "Table" })).toHaveAttribute("aria-checked", "true");
  expect(screen.getByRole("radio", { name: "Chart" })).toHaveAttribute("aria-checked", "false");
  const table = screen.getByRole("table");
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map((r) => within(r).getByRole("rowheader").textContent)).toEqual([
    "Ayla",
    "Brom",
    "Cleo",
    "Dara",
    "Edric",
  ]);
  for (const h of ["Fight", "Gather", "Craft", "Bank & move", "Rest", "Errors"])
    expect(within(table).getByRole("columnheader", { name: h })).toBeInTheDocument();
  // A legenda continua visível na tabela.
  expect(screen.getByRole("list", { name: "Legend" })).toBeInTheDocument();
  const text = document.body.textContent ?? "";
  for (const bad of ["NaN", "undefined", "Infinity"]) expect(text).not.toContain(bad);
});

it("empty_history_shows_the_placeholder", () => {
  load(snapshot({ characters: [character({ name: "Ayla" }), character({ name: "Brom" })] }));
  render(<TimelinePanel />);
  expect(screen.getByText("No activity recorded yet")).toBeInTheDocument();
  expect(screen.getByRole("list", { name: "Legend" })).toBeInTheDocument();
});

function failing(now: number, message: string): Snapshot {
  const step = { tick: 4, kind: "gather" as const, label: "Gather <b>ore</b>", decision: "d", item: null, flow: null };
  const events: Event[] = [
    { seq: 1, at: iso(now - 90_000), payload: { kind: "StepStarted", character: "Ayla", step } },
    {
      seq: 2,
      at: iso(now - 30_000),
      payload: { kind: "StepFinished", character: "Ayla", step, ok: false, error_code: 497, message },
    },
  ];
  return snapshot({ characters: [character({ name: "Ayla" })], recent_events: events });
}

it("focus_on_a_block_shows_its_details_as_plain_text", async () => {
  load(failing(Date.now(), "<img src=x onerror=alert(1)>"));
  render(<TimelinePanel />);
  const block = document.querySelector<HTMLElement>('[data-segment][tabindex="0"]')!;
  act(() => block.focus());
  const tip = await screen.findByRole("tooltip");
  expect(tip).toHaveTextContent("Gather");
  expect(tip).toHaveTextContent("Gather <b>ore</b>");
  expect(tip).toHaveTextContent("1m 0s");
  expect(tip).toHaveTextContent("1 action");
  expect(tip).toHaveTextContent("<img src=x onerror=alert(1)>");
  expect(document.querySelector("img")).toBeNull();
  expect(document.querySelector("b")).toBeNull();
  expect(block).toHaveAttribute("aria-describedby", tip.id);
  // A falha tem um marcador acima da faixa, além da cor.
  expect(document.querySelectorAll("[data-error-marker]")).toHaveLength(1);
});

it("now_freezes_when_the_data_goes_stale", async () => {
  const now = Date.now();
  const step = { tick: 1, kind: "fight" as const, label: "Fight", decision: "d", item: null, flow: null };
  load(
    snapshot({
      characters: [character({ name: "Ayla" })],
      recent_events: [{ seq: 1, at: iso(now - 120_000), payload: { kind: "StepStarted", character: "Ayla", step } }],
    }),
    now,
  );
  // Caiu um minuto depois do início do passo; o passo aberto para ali.
  act(() => useBot.getState().onConn({ phase: "down", reason: "lost" }, now - 60_000));
  render(<TimelinePanel />);
  act(() => document.querySelector<HTMLElement>('[data-segment][tabindex="0"]')!.focus());
  expect(await screen.findByRole("tooltip")).toHaveTextContent("1m 0s");
  expect(screen.getByText(/^frozen at /)).toBeInTheDocument();
});

type Step = { tick: number; kind: "fight" | "gather" | "craft"; label: string; decision: string; item: null; flow: null };
const step = (tick: number, kind: Step["kind"], label: string): Step => ({ tick, kind, label, decision: "d", item: null, flow: null });
function pair(seq: number, name: string, s: Step, from: number, to: number, message: string | null = null): Event[] {
  return [
    { seq, at: iso(from), payload: { kind: "StepStarted", character: name, step: s } },
    {
      seq: seq + 1,
      at: iso(to),
      payload: { kind: "StepFinished", character: name, step: s, ok: message === null, error_code: null, message },
    },
  ];
}
const tabbable = (lane = 0) => document.querySelector<HTMLElement>(`[data-lane="${lane}"] [data-segment][tabindex="0"]`)!;

it("focus_and_tooltip_stay_on_the_same_step_as_the_window_slides", () => {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
  onTestFinished(() => {
    vi.useRealTimers();
  });
  const now = Date.now();
  const min = 60_000;
  load(
    snapshot({
      characters: [character({ name: "Ayla" })],
      recent_events: [
        // O mais velho sai da janela em 30 s.
        ...pair(1, "Ayla", step(1, "fight", "Fight"), now - 60 * min - 30_000, now - 60 * min + 30_000),
        ...pair(3, "Ayla", step(2, "gather", "Gather"), now - 40 * min, now - 39 * min),
        ...pair(5, "Ayla", step(3, "craft", "Craft copper_bar"), now - 20 * min, now - 19 * min),
      ],
    }),
    now,
  );
  render(<TimelinePanel />);
  expect(document.querySelectorAll("[data-segment]")).toHaveLength(3);
  const block = tabbable();
  act(() => block.focus());
  // Vai para o bloco do meio (Gather) com a seta.
  act(() => {
    block.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
  });
  const gather = document.activeElement as HTMLElement;
  expect(screen.getByRole("tooltip")).toHaveTextContent("Gather");
  act(() => {
    vi.advanceTimersByTime(60_000);
  });
  expect(document.querySelectorAll("[data-segment]")).toHaveLength(2);
  expect(document.activeElement).toBe(gather);
  expect(gather.isConnected).toBe(true);
  expect(screen.getByRole("tooltip")).toHaveTextContent("Gather");
  expect(screen.getByRole("tooltip")).not.toHaveTextContent("Craft");
});

it("a_step_newer_than_the_clock_shows_at_once_while_live", () => {
  const now = Date.now();
  load(
    snapshot({
      characters: [character({ name: "Ayla" })],
      // O relógio do bot deu um passo à frente do medido: o evento é "do futuro".
      recent_events: [{ seq: 1, at: iso(now + 5_000), payload: { kind: "StepStarted", character: "Ayla", step: step(1, "fight", "Fight") } }],
    }),
    now,
  );
  render(<TimelinePanel />);
  expect(document.querySelectorAll("[data-segment]")).toHaveLength(1);
});

it("tooltip_shows_the_full_extent_of_a_block_cut_by_the_left_edge", () => {
  const now = Date.now();
  load(
    snapshot({
      characters: [character({ name: "Ayla" })],
      recent_events: pair(1, "Ayla", step(1, "fight", "Fight"), now - 61 * 60_000, now - 59 * 60_000),
    }),
    now,
  );
  render(<TimelinePanel />);
  act(() => tabbable().focus());
  expect(screen.getByRole("tooltip")).toHaveTextContent("2m 0s");
});

it("leaving_another_block_with_the_pointer_keeps_the_focused_tooltip_and_escape_closes_hover", async () => {
  const user = userEvent.setup();
  const now = Date.now();
  load(
    snapshot({
      characters: [character({ name: "Ayla" })],
      recent_events: [
        ...pair(1, "Ayla", step(1, "gather", "Gather"), now - 40 * 60_000, now - 39 * 60_000),
        ...pair(3, "Ayla", step(2, "craft", "Craft copper_bar"), now - 20 * 60_000, now - 19 * 60_000),
      ],
    }),
    now,
  );
  render(<TimelinePanel />);
  const [gather, craft] = Array.from(document.querySelectorAll<HTMLElement>("[data-segment]"));
  act(() => craft.focus());
  expect(screen.getByRole("tooltip")).toHaveTextContent("Craft copper bar");
  await user.hover(gather);
  expect(screen.getByRole("tooltip")).toHaveTextContent("Gather");
  await user.unhover(gather);
  expect(screen.getByRole("tooltip")).toHaveTextContent("Craft copper bar");
  expect(craft).toHaveFocus();
  // Esc fecha o balão do mouse mesmo com o foco fora da linha do tempo.
  act(() => craft.blur());
  await user.hover(gather);
  expect(screen.getByRole("tooltip")).toHaveTextContent("Gather");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("tooltip")).not.toBeInTheDocument());
});
