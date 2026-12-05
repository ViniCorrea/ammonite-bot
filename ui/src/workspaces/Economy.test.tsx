import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TooltipProvider } from "@/components/ui/tooltip";
import { snapshot } from "@/demo/fixtures";
import { emptyEconomy } from "@/lib/economy";
import type { EconomyView } from "@/protocol/EconomyView";
import type { OrderView } from "@/protocol/OrderView";
import type { TradeView } from "@/protocol/TradeView";
import type { Snapshot } from "@/protocol/Snapshot";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { Economy } from "./Economy";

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

it("speaks_portuguese", () => {
  useSettings.setState({ language: "pt-BR" });
  seed(filled());
  expect(screen.getByRole("group", { name: "Ouro total" })).toBeInTheDocument();
  expect(screen.getByRole("list", { name: "Negócios" })).toBeInTheDocument();
});
