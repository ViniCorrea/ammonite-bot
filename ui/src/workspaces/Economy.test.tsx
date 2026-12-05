import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TooltipProvider } from "@/components/ui/tooltip";
import { snapshot } from "@/demo/fixtures";
import { emptyEconomy, goldMarkers, goldSeries } from "@/lib/economy";
import type { EconomyView } from "@/protocol/EconomyView";
import type { OrderView } from "@/protocol/OrderView";
import type { TradeView } from "@/protocol/TradeView";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Economy } from "./Economy";
import { ByItem } from "./economy/ByItem";

const NOW = Date.parse("2026-12-05T12:00:00.000Z");

const order = (over: Partial<OrderView> = {}): OrderView => ({
  id: "o1",
  code: "emerald",
  quantity: 1,
  price: 2497,
  rival: 1999,
  typical: 900,
  created_at: "2026-12-05T01:00:00Z",
  overpriced: true,
  undercut: true,
  wont_cancel: true,
  ...over,
});

const trade = (over: Partial<TradeView> = {}): TradeView => ({
  at: "2026-12-05T11:00:00Z",
  kind: "sold",
  code: "sap",
  quantity: 10,
  price: 2,
  total: 20,
  character: null,
  reason: null,
  ...over,
});

const filled = (over: Partial<EconomyView> = {}) =>
  emptyEconomy({
    as_of: "2026-12-05T11:59:00Z",
    bank_gold: 5074,
    hand_gold: 300,
    spent_today: 12,
    daily_cap: 200,
    bank_slots: 50,
    bank_slots_used: 12,
    next_expansion_cost: 3500,
    sold_7d: 862,
    bought_7d: 523,
    listed_asking: 7190,
    listed_typical: 3360,
    unpriced_orders: 1,
    orders: [order()],
    trades: [trade()],
    ...over,
  });

function seed(economy: EconomyView, over: Partial<Snapshot> = {}) {
  vi.setSystemTime(NOW);
  act(() => {
    useBot.getState().onSnapshot(snapshot({ economy, ...over }), NOW);
    useBot.getState().onConn({ phase: "live" }, NOW);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "economy" });
  render(
    <TooltipProvider delayDuration={0}>
      <Economy />
    </TooltipProvider>,
  );
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  resetStores();
});

afterEach(() => {
  vi.useRealTimers();
});

const tile = (name: string) => screen.getByRole("group", { name });

it("with_nothing_read_it_asks_to_start_the_bot_and_shows_no_balances", () => {
  seed(emptyEconomy());
  expect(screen.getByText("Nothing read yet. Start the bot to collect economy data.")).toBeInTheDocument();
  expect(screen.queryByRole("group", { name: "Total gold" })).not.toBeInTheDocument();
});

it("shows_five_numbers", () => {
  seed(filled());
  expect(tile("Total gold")).toHaveTextContent("5,374");
  expect(tile("Sales, 7 days")).toHaveTextContent("862");
  expect(tile("Sales, 7 days")).toHaveTextContent("523");
  expect(tile("Sales, 7 days")).toHaveTextContent("+339");
  expect(tile("Spent today")).toHaveTextContent("12");
  expect(tile("Spent today")).toHaveTextContent("200");
  expect(tile("Listed for sale")).toHaveTextContent("7,190");
  expect(tile("Listed for sale")).toHaveTextContent("3,360");
  expect(tile("Listed for sale")).toHaveTextContent("1 without enough sales");
  expect(tile("Bank slots")).toHaveTextContent("12 / 50");
  expect(tile("Bank slots")).toHaveTextContent("3,500");
});

it("unknown_gold_is_a_dash", () => {
  seed(filled({ hand_gold: null }));
  expect(tile("Total gold")).toHaveTextContent("—");
  expect(tile("Total gold")).not.toHaveTextContent("5,074");
});

it("flags_an_order_and_explains_each_flag", async () => {
  const user = userEvent.setup();
  seed(filled());
  const row = screen.getByRole("row", { name: /Emerald/ });
  for (const label of ["Overpriced", "Undercut", "Won't be cancelled"]) {
    expect(within(row).getByRole("button", { name: label })).toBeInTheDocument();
  }
  await user.hover(within(row).getByRole("button", { name: "Overpriced" }));
  expect((await screen.findAllByText(/more than 1\.5 times/)).length).toBeGreaterThan(0);
});

it("an_order_without_typical_price_says_not_enough_sales", () => {
  seed(filled({ orders: [order({ typical: null, rival: null, overpriced: false, undercut: false, wont_cancel: false })] }));
  const row = screen.getByRole("row", { name: /Emerald/ });
  expect(row).toHaveTextContent("not enough sales");
  expect(within(row).queryByRole("button")).not.toBeInTheDocument();
});

it("a_trade_without_character_or_reason_shows_dashes_and_a_known_one_explains_itself", () => {
  seed(
    filled({
      trades: [
        trade(),
        trade({ at: "2026-12-05T10:00:00Z", kind: "bought", code: "copper_bar", character: "Vang_Smith", reason: { key: "gear_buy", item: "copper_helmet" } }),
        trade({ at: "2026-12-05T09:00:00Z", kind: "withdrew", code: null, price: null, quantity: 0, total: 50 }),
      ],
    }),
  );
  const items = within(screen.getByRole("list", { name: "Trades" })).getAllByRole("listitem");
  expect(items[0]).toHaveTextContent("Sold");
  expect(items[0]).toHaveTextContent("Sap");
  expect(within(items[0]).getAllByText("—")).toHaveLength(2);
  expect(items[1]).toHaveTextContent("Vang_Smith");
  expect(items[1]).toHaveTextContent("Gear: Copper helmet");
  expect(items[2]).toHaveTextContent("Withdrew gold");
});

it("a_stopped_bot_marks_the_data_with_its_time", () => {
  seed(filled(), { bot: { state: "stopped", since: "2026-12-05T11:00:00Z", ended: null } });
  expect(screen.getByRole("status")).toHaveTextContent(/Data as of/);
});

it("a_running_bot_says_when_the_data_was_read", () => {
  seed(filled());
  expect(screen.getByRole("status")).toHaveTextContent(/Updated /);
  expect(screen.getByRole("status")).not.toHaveClass("text-status-warning");
});

it("a_running_bot_warns_when_the_data_is_old", () => {
  seed(filled({ as_of: "2026-12-05T10:00:00Z" }));
  expect(screen.getByRole("status")).toHaveTextContent(/Market not read since/);
  expect(screen.getByRole("status")).toHaveClass("text-status-warning");
});

it("speaks_portuguese", () => {
  useSettings.setState({ language: "pt-BR" });
  seed(filled());
  expect(screen.getByRole("group", { name: "Ouro total" })).toBeInTheDocument();
  expect(screen.getByRole("list", { name: "Negócios" })).toBeInTheDocument();
});

const point = (at: string, total: number) => ({ at, total });

it("the_range_picks_its_series", () => {
  const e = filled({
    gold_day: [point("2026-12-05T11:00:00Z", 3)],
    gold_all: [point("2026-11-01T00:00:00Z", 1), point("2026-12-01T00:00:00Z", 2), point("2026-12-05T11:00:00Z", 3)],
  });
  expect(goldSeries(e, "day", NOW).map((p) => p.total)).toEqual([3]);
  expect(goldSeries(e, "week", NOW).map((p) => p.total)).toEqual([2, 3]);
  expect(goldSeries(e, "all", NOW).map((p) => p.total)).toEqual([1, 2, 3]);
});

it("only_sales_and_buys_inside_the_series_become_markers_on_the_line", () => {
  const series = goldSeries(filled({ gold_all: [point("2026-12-05T08:00:00Z", 100), point("2026-12-05T10:30:00Z", 200)] }), "all", NOW);
  const markers = goldMarkers(
    [
      trade({ at: "2026-12-05T11:00:00Z" }),
      trade({ at: "2026-12-05T09:00:00Z", kind: "bought" }),
      trade({ at: "2026-12-05T07:00:00Z" }),
      trade({ at: "2026-12-05T09:30:00Z", kind: "cancelled" }),
    ],
    series,
  );
  expect(markers.map((m) => [m.side, m.total])).toEqual([["in", 200], ["out", 100]]);
});

it("the_chart_says_recording_starts_now_and_switches_range", async () => {
  const user = userEvent.setup();
  seed(filled());
  expect(screen.getByText("Recording starts now. The line appears after a few market readings.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "7 days" })).toHaveAttribute("aria-pressed", "true");
  await user.click(screen.getByRole("button", { name: "24 hours" }));
  expect(screen.getByRole("button", { name: "24 hours" })).toHaveAttribute("aria-pressed", "true");
});

it("totals_by_item_show_in_out_and_average_price", () => {
  seed(filled({ items: [{ code: "copper_bar", sold_qty: 4, sold_gold: 100, bought_qty: 0, bought_gold: 0 }] }));
  const row = within(screen.getByRole("table", { name: "By item" })).getByRole("row", { name: /Copper bar/ });
  expect(row).toHaveTextContent("100");
  expect(row).toHaveTextContent("25");
  expect(within(row).getAllByText("—").length).toBeGreaterThan(0);
});

it("lists_rewards_and_merchants_here_now_and_hides_expired_ones", () => {
  seed(
    filled({
      pending: [{ id: "p1", source: "achievement", description: "Reward", gold: 0, items: [{ code: "golden_egg", quantity: 2 }] }],
      merchants: [
        { code: "herbal_merchant", expires_at: "2026-12-05T12:30:00Z" },
        { code: "gemstone_merchant", expires_at: "2026-12-05T11:00:00Z" },
      ],
    }),
  );
  expect(screen.getByText(/2× Golden egg/)).toBeInTheDocument();
  expect(screen.getByText("Herbal merchant")).toBeInTheDocument();
  expect(screen.getByText(/30m left/)).toBeInTheDocument();
  expect(screen.queryByText("Gemstone merchant")).not.toBeInTheDocument();
});

it("an_empty_item_cell_is_not_painted_as_money", () => {
  render(<ByItem items={[{ code: "egg", sold_qty: 0, sold_gold: 0, bought_qty: 1, bought_gold: 5 }]} />);
  const cells = screen.getAllByRole("cell");
  expect(cells[2]).toHaveTextContent("—");
  expect(cells[2]).not.toHaveClass("text-status-good");
  expect(cells[5]).toHaveClass("text-status-warning");
});


it("a_stopped_bot_draws_the_week_before_its_data_not_before_today", () => {
  const gold_all = [point("2026-11-19T00:00:00Z", 1), point("2026-11-20T00:00:00Z", 2)];
  seed(filled({ as_of: "2026-11-21T00:00:00Z", gold_all }), { bot: { state: "stopped", since: "2026-11-21T00:00:00Z", ended: null } });
  expect(screen.queryByText("Recording starts now. The line appears after a few market readings.")).not.toBeInTheDocument();
});
