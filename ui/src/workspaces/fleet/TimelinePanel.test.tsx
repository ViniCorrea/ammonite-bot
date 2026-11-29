import { act, render, screen, within } from "@testing-library/react";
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
  const step = { tick: 4, kind: "gather" as const, label: "Gather <b>ore</b>", decision: "d" };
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
  const step = { tick: 1, kind: "fight" as const, label: "Fight", decision: "d" };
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
