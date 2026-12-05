import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { setDecisionsFetcher } from "@/connection/decisions";
import { character, event, snapshot } from "@/demo/fixtures";
import type { DecisionView } from "@/protocol/DecisionView";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { CharacterDetail } from "../CharacterDetail";
import { CANDIDATE_KINDS } from "./Contest";

const NOW = Date.now();
const AT = new Date(NOW).toISOString();

const decision = (id: number, over: Partial<DecisionView> = {}): DecisionView => ({
  id,
  tick: id,
  at: AT,
  label: "Rest",
  source: "contest",
  options: [{ kind: "Rest", target: "", score: 0.8, chosen: true }],
  chain: [],
  hp: 50,
  max_hp: 200,
  bag_used: 40,
  bag_max: 100,
  x: 3,
  y: -2,
  outcome: { ok: true, message: null },
  ...over,
});

const node = (depth: number, kind: string, label: string, over = {}) => ({
  depth,
  kind,
  label,
  have: null,
  need: null,
  active: false,
  rate: null,
  ...over,
});

const hunt = decision(3, {
  label: "Kill chicken",
  options: [
    { kind: "GearHunt", target: "feather (chicken)", score: 0.59, chosen: true },
    { kind: "Gather", target: "copper_rocks", score: 0.5, chosen: false },
    { kind: "Deposit", target: "", score: 0, chosen: false },
  ],
  chain: [
    node(0, "achievement", "highway_patrol", { rate: 0.09 }),
    node(1, "prereq_gear", "highwayman"),
    node(2, "gear", "iron_sword", { have: 0, need: 1 }),
    node(3, "hunt", "feather (chicken)", { have: 1, need: 2, active: true }),
  ],
});

const history = () => [
  decision(1, { label: "Gather", outcome: { ok: false, message: "inventário cheio" } }),
  decision(2),
  hunt,
];

const made = (seq: number, d: DecisionView) =>
  act(() => useBot.getState().onEvent(event(seq, { kind: "DecisionMade", character: "Ayla", decision: d }, AT), NOW));

async function open(list: DecisionView[] = history()) {
  const fetcher = vi.fn(async () => list);
  setDecisionsFetcher(fetcher);
  useBot.getState().onSnapshot(snapshot({ seq: 1, characters: [character({ name: "Ayla" })] }), NOW);
  useBot.getState().onConn({ phase: "live" }, NOW);
  useSettings.getState().openCharacter("Ayla");
  useSettings.getState().setDetailTab("decisions");
  render(<CharacterDetail name="Ayla" />);
  return fetcher;
}

const chain = () => screen.getByRole("region", { name: /^(Chain|Cadeia)$/ });
const contest = () => screen.getByRole("region", { name: /^(Contest|Disputa)$/ });
const shown = () => screen.getByTestId("decision-summary");

beforeEach(resetStores);
afterEach(() => setDecisionsFetcher(null));

it("renders_chain_and_contest_with_the_winner", async () => {
  await open();
  await waitFor(() => expect(within(chain()).getByText("highway_patrol")).toBeInTheDocument());
  const nodes = within(chain()).getAllByRole("listitem");
  expect(nodes).toHaveLength(4);
  expect(nodes[0]).toHaveTextContent("0.09 pts/h");
  expect(nodes[3]).toHaveTextContent("1/2");
  expect(nodes[3]).toHaveAttribute("aria-current", "step");
  const options = within(contest()).getAllByRole("listitem");
  expect(options).toHaveLength(3);
  expect(options[0]).toHaveAttribute("aria-current", "true");
  expect(options[0]).toHaveTextContent("feather (chicken)");
  expect(options[0]).toHaveTextContent("0.59");
  expect(options[2]).toHaveTextContent("—");
  expect(shown()).toHaveTextContent("Kill chicken");
  expect(shown()).toHaveTextContent("HP 25%");
  expect(shown()).toHaveTextContent("40%");
  expect(shown()).toHaveTextContent("(3, -2)");
});

it("an_action_serving_no_goal_says_so", async () => {
  await open([decision(1)]);
  await waitFor(() => expect(within(chain()).getByText("No goal chain for this action.")).toBeInTheDocument());
});

it("arrows_and_click_inspect_older_and_live_returns", async () => {
  const user = userEvent.setup();
  await open();
  await waitFor(() => expect(shown()).toHaveTextContent("Kill chicken"));
  const live = screen.getByRole("button", { name: "Live" });
  expect(live).toHaveAttribute("aria-pressed", "true");
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  expect(shown()).toHaveTextContent("inventário cheio");
  expect(live).toHaveAttribute("aria-pressed", "false");
  await user.keyboard("{ArrowRight}");
  expect(shown()).toHaveTextContent("Rest");
  const strip = screen.getByRole("group", { name: "Decision history" });
  await user.click(within(strip).getAllByRole("button")[0]);
  expect(shown()).toHaveTextContent("Gather");
  await user.click(live);
  expect(shown()).toHaveTextContent("Kill chicken");
});

it("live_follows_new_decisions_but_inspection_stays", async () => {
  const user = userEvent.setup();
  await open();
  await waitFor(() => expect(shown()).toHaveTextContent("Kill chicken"));
  made(2, decision(4, { label: "Deposit all", outcome: null }));
  expect(shown()).toHaveTextContent("Deposit all");
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  expect(shown()).toHaveTextContent("Rest");
  made(3, decision(5, { label: "Fight" }));
  expect(shown()).toHaveTextContent("Rest");
});

it("an_inspected_entry_does_not_move_when_it_leaves_the_history", async () => {
  const user = userEvent.setup();
  await open(Array.from({ length: 100 }, (_, i) => decision(i + 1, { label: i === 0 ? "Fight" : "Rest" })));
  await waitFor(() => expect(shown()).toHaveTextContent("Rest"));
  const strip = screen.getByRole("group", { name: "Decision history" });
  await user.click(within(strip).getAllByRole("button")[0]);
  made(2, decision(101));
  made(3, decision(102));
  expect(shown()).toHaveTextContent("Fight");
  expect(shown()).toHaveTextContent("no longer in the history");
  expect(within(strip).getAllByRole("button")[0]).toHaveAttribute("tabindex", "0");
  await user.keyboard("{ArrowRight}");
  expect(shown()).toHaveTextContent("Rest");
  expect(shown()).not.toHaveTextContent("no longer in the history");
});

it("a_wait_after_a_contest_shows_what_was_scored", async () => {
  await open([
    decision(1, {
      source: "wait",
      label: "spend_refused",
      options: [{ kind: "BuyItem", target: "3× feather", score: 0.59, chosen: true }],
      chain: [node(0, "gear", "iron_sword", { have: 0, need: 1 })],
      outcome: { ok: false, message: null },
    }),
  ]);
  await waitFor(() => expect(within(contest()).getByRole("listitem")).toHaveTextContent("3× feather"));
  expect(within(chain()).getByRole("listitem")).toHaveTextContent("iron_sword");
  expect(contest()).not.toHaveTextContent("No contest");
});

it("a_craft_goal_shows_how_many_are_left", async () => {
  await open([decision(1, { chain: [node(0, "item", "copper_bar", { need: 10 })] })]);
  await waitFor(() => expect(within(chain()).getByRole("listitem")).toHaveTextContent("×10"));
});

it("wait_and_proof_entries_show_a_label_without_contest", async () => {
  const user = userEvent.setup();
  await open([
    decision(1, { source: "proof", label: "Fight", options: [] }),
    decision(2, { source: "wait", label: "claim_taken", options: [], outcome: { ok: false, message: null } }),
  ]);
  await waitFor(() => expect(shown()).toHaveTextContent("another character took the request first"));
  expect(within(contest()).queryByRole("listitem")).toBeNull();
  expect(contest()).toHaveTextContent("No contest");
  await user.keyboard("{ArrowLeft}");
  expect(shown()).toHaveTextContent("Effect test fight");
});

it("portuguese_by_default_and_english", async () => {
  useSettings.setState({ language: "pt-BR" });
  await open();
  await waitFor(() => expect(shown()).toHaveTextContent("Derrotar chicken"));
  expect(screen.getByRole("button", { name: "Ao vivo" })).toBeInTheDocument();
  expect(chain()).toHaveTextContent("Conquista");
  expect(chain()).toHaveTextContent("0,09 pts/h");
  expect(contest()).toHaveTextContent("Caçar material");
  act(() => useSettings.getState().setLanguage("en"));
  expect(contest()).toHaveTextContent("Hunt material");
});

it("every_candidate_kind_has_an_explanation_in_both_languages", async () => {
  expect(CANDIDATE_KINDS).toEqual([
    "Gather", "Rest", "Deposit", "Fight", "Craft", "Withdraw", "AcceptTask", "CompleteTask", "EquipLoadout",
    "TaskGather", "TaskCraft", "TradeTask", "CancelTask", "GearCraft", "GearGather", "GearHunt", "GearWithdraw",
    "Train", "GearStage", "BuyItem", "SellSurplus", "CancelStaleOrder", "RoleTrain", "FulfillRequest", "Achieve",
  ]);
  const options = [...CANDIDATE_KINDS, "NovaCoisa"].map((kind, i) => ({ kind, target: "", score: 0.5, chosen: i === 0 }));
  await open([decision(1, { options })]);
  await waitFor(() => expect(within(contest()).getAllByRole("listitem")).toHaveLength(26));
  for (const lang of ["en", "pt-BR"] as const) {
    act(() => useSettings.getState().setLanguage(lang));
    for (const li of within(contest()).getAllByRole("listitem")) {
      expect(within(li).getByTestId("why").textContent?.length).toBeGreaterThan(15);
    }
  }
});

it("a_failed_fetch_offers_retry", async () => {
  const user = userEvent.setup();
  const fetcher = vi.fn().mockRejectedValueOnce(new Error("HTTP 503")).mockResolvedValue(history());
  await open();
  setDecisionsFetcher(fetcher);
  act(() => useBot.getState().onSnapshot(snapshot({ seq: 2, characters: [character({ name: "Ayla" })] }), NOW));
  await user.click(await screen.findByRole("button", { name: "Try again" }));
  await waitFor(() => expect(shown()).toHaveTextContent("Kill chicken"));
});

it("an_empty_history_says_there_are_no_decisions_yet", async () => {
  await open([]);
  expect(await screen.findByText("No decisions yet. They appear while the bot is running.")).toBeInTheDocument();
});

it("a_new_snapshot_refetches_and_returns_to_live", async () => {
  const user = userEvent.setup();
  const fetcher = await open();
  await waitFor(() => expect(shown()).toHaveTextContent("Kill chicken"));
  await user.keyboard("{ArrowLeft}");
  fetcher.mockResolvedValue([decision(1, { label: "Fight" })]);
  act(() => useBot.getState().onSnapshot(snapshot({ seq: 2, characters: [character({ name: "Ayla" })] }), NOW));
  await waitFor(() => expect(shown()).toHaveTextContent("Fight"));
  expect(fetcher).toHaveBeenCalledTimes(2);
});

it("the_tabs_switch_between_overview_and_decisions", async () => {
  const user = userEvent.setup();
  await open();
  await user.click(screen.getByRole("button", { name: "Overview" }));
  expect(screen.queryByRole("region", { name: "Contest" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Decisions" }));
  expect(await screen.findByRole("region", { name: "Contest" })).toBeInTheDocument();
});
