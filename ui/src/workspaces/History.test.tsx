import { act, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { setHistoryFetcher, type HistoryQuery } from "@/connection/history";
import { character, snapshot } from "@/demo/fixtures";
import { useShortcuts } from "@/hooks/useShortcuts";
import { buildCommands } from "@/lib/commands";
import type { HistoryDetails } from "@/protocol/HistoryDetails";
import type { HistoryView } from "@/protocol/HistoryView";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { History } from "./History";

const NOW = Date.parse("2026-12-05T12:00:00.000Z");
const H = 3_600_000;
const details: HistoryDetails = { status: "ok", last_error: null, last_write_at: NOW, dropped: 0, size_bytes: 4096 };
const empty: HistoryView = {
  from: NOW - 2 * H,
  to: NOW,
  bucket_ms: H,
  tz_offset_ms: 0,
  details,
  xp: [],
  errors: [],
  levels: [],
  events: [],
  drops: [],
};
const full: HistoryView = {
  ...empty,
  xp: [
    { t: NOW - H, character: "Ayla", xp: 1200 },
    { t: NOW, character: "Brom", xp: 40 },
  ],
  errors: [{ t: NOW - H, code: 499, count: 3 }],
  levels: [
    { t: NOW - 2 * H, character: "Ayla", skill: "", level: 9 },
    { t: NOW - H, character: "Ayla", skill: "mining", level: 4 },
  ],
  events: [{ t: NOW - H, character: "Brom", kind: "restart", detail: "panic" }],
  drops: [{ code: "feather", kind: "fight", source: "chicken", quantity: 5, actions: 10 }],
};

const queries: HistoryQuery[] = [];
let answer: () => Promise<HistoryView>;

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.setSystemTime(NOW);
  resetStores();
  queries.length = 0;
  answer = async () => full;
  setHistoryFetcher((_, q) => {
    queries.push(q);
    return answer();
  });
  act(() => {
    useBot.getState().onSnapshot(snapshot({ characters: [character({ name: "Ayla" }), character({ name: "Brom" })] }), NOW);
    useBot.getState().onConn({ phase: "live" }, NOW);
  });
  useSettings.setState({ reducedMotion: "on", workspace: "history" });
});
afterEach(() => {
  setHistoryFetcher(null);
  vi.useRealTimers();
});

const user = () => userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
const pt = () => useSettings.setState({ language: "pt-BR" });

it("tecla_6_abre_o_historico_e_a_paleta_lista_a_tela", () => {
  useSettings.setState({ workspace: "fleet" });
  renderHook(() => useShortcuts());
  fireEvent.keyDown(window, { key: "6" });
  expect(useSettings.getState().workspace).toBe("history");
  const noop = () => {};
  const commands = buildCommands({
    characters: [], profiles: [], activeId: "", reducedMotion: "off", language: "pt-BR",
    go: noop, focusCharacter: noop, setActive: noop, reconnect: noop, setReducedMotion: noop,
  });
  expect(commands.find((c) => c.id === "go:history")).toMatchObject({ shortcut: "6", label: expect.stringContaining("Histórico") });
});

it("empty_history_says_when_it_starts_in_both_languages", async () => {
  answer = async () => empty;
  pt();
  render(<History />);
  expect(await screen.findByText("O histórico começa quando o bot jogar com esta versão")).toBeInTheDocument();
  act(() => useSettings.setState({ language: "en" }));
  expect(screen.getByText("History starts when the bot plays with this version")).toBeInTheDocument();
});

it("unavailable_history_says_it_is_not_recorded_and_why", async () => {
  answer = async () => ({ ...empty, details: { ...details, status: "unavailable", last_error: "file is not a database" } });
  pt();
  render(<History />);
  expect(await screen.findByText("O histórico não está sendo gravado")).toBeInTheDocument();
  expect(screen.getByText("file is not a database")).toBeInTheDocument();
  expect(screen.queryByText("O histórico começa quando o bot jogar com esta versão")).not.toBeInTheDocument();
});

it("dropped_records_are_warned_with_the_count", async () => {
  answer = async () => ({ ...full, details: { ...details, status: "degraded", dropped: 37 } });
  pt();
  render(<History />);
  expect(await screen.findByText(/O histórico está incompleto.*37/)).toBeInTheDocument();
});

it("shows_one_xp_title_per_character_the_events_the_drops_and_gold", async () => {
  render(<History />);
  expect(await screen.findByRole("heading", { name: /^Ayla · 1,200 XP$/ })).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: /^Brom · 40 XP$/ })).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "XP per hour" })).toBeInTheDocument();
  const row = within(screen.getByRole("table", { name: "Drops" })).getByRole("row", { name: /feather/i });
  expect(within(row).getAllByRole("cell").map((c) => c.textContent?.toLowerCase())).toEqual(["feather", "5", "chicken", "50%"]);
  const errors = screen.getByRole("table", { name: "Errors by code" });
  expect(within(errors).getByRole("row", { name: /499 3/ })).toBeInTheDocument();
  expect(screen.getByText(/restart · Brom/)).toBeInTheDocument();
  expect(screen.queryByText("not filtered by character")).not.toBeInTheDocument();
});

it("period_and_character_go_to_the_fetcher_and_gold_says_it_is_not_filtered", async () => {
  render(<History />);
  await screen.findByRole("table", { name: "Drops" });
  expect(screen.getByRole("button", { name: "24 h" })).toHaveAttribute("aria-pressed", "true");
  await user().click(screen.getByRole("button", { name: "Season" }));
  expect(screen.getByRole("button", { name: "Season" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "24 h" })).toHaveAttribute("aria-pressed", "false");
  await user().selectOptions(screen.getByRole("combobox", { name: "Character" }), "Brom");
  expect(queries.at(-1)).toMatchObject({ range: "season", character: "Brom" });
  expect(await screen.findByText("not filtered by character")).toBeInTheDocument();
});

it("the_skill_selector_changes_the_levels_shown", async () => {
  render(<History />);
  const skill = await screen.findByRole("combobox", { name: "Skill" });
  expect(screen.getByRole("heading", { name: "Ayla · level 9" })).toBeInTheDocument();
  await user().selectOptions(skill, "mining");
  expect(screen.getByRole("heading", { name: "Ayla · level 4" })).toBeInTheDocument();
});

it("a_failed_refresh_keeps_the_data_and_says_so", async () => {
  pt();
  render(<History />);
  await screen.findByRole("table", { name: "Drops" });
  answer = async () => Promise.reject(new Error("HTTP 500"));
  await act(async () => void vi.advanceTimersByTime(60_000));
  expect(await screen.findByText(/não foi possível atualizar/)).toBeInTheDocument();
  expect(screen.getByRole("table", { name: "Drops" })).toBeInTheDocument();
});
