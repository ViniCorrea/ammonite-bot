import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { CommandApi } from "@/connection/commands";
import { snapshot } from "@/demo/fixtures";
import type { BotRunState } from "@/protocol/BotRunState";
import { useSettings } from "@/state/settings";
import { setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { resetStores } from "@/test/stores";
import { BotSwitch } from "./BotSwitch";

const done = async () => ({ ok: true, error: null, control: { pins: [], skips: [], paused: [] } });
let api: { start: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn> };

beforeEach(() => {
  resetStores();
  api = { start: vi.fn(done), stop: vi.fn(done) };
  setCommandApiFactory(() => api as unknown as CommandApi);
});
afterEach(() => setCommandApiFactory(null));

function load(state: BotRunState, live = true) {
  const now = Date.now();
  act(() => {
    useBot.getState().onSnapshot(snapshot({ bot: { state, since: new Date(now).toISOString(), ended: null } }), now);
    useBot.getState().onConn(live ? { phase: "live" } : { phase: "down", reason: "lost", retryAt: now + 5_000 }, now);
  });
}

it("renders_nothing_before_the_bot_says_anything", () => {
  const { container } = render(<BotSwitch />);
  expect(container).toBeEmptyDOMElement();
});

it.each([
  ["stopped", "Stopped", "Start", true],
  ["starting", "Starting", "Stop", true],
  ["running", "Running", "Stop", true],
  ["stopping", "Stopping…", "Stop", false],
] as const)("shows_state_and_button_while_%s", (state, label, button, enabled) => {
  load(state);
  render(<BotSwitch />);
  expect(screen.getByRole("status", { name: `Bot: ${label}` })).toBeInTheDocument();
  const found = screen.getByRole("button", { name: button });
  if (enabled) expect(found).toBeEnabled();
  else expect(found).toBeDisabled();
});

it("start_is_sent_at_once", async () => {
  load("stopped");
  render(<BotSwitch />);
  await userEvent.click(screen.getByRole("button", { name: "Start" }));
  await waitFor(() => expect(api.start).toHaveBeenCalledTimes(1));
});

it("stop_asks_first_and_sends_only_on_confirm", async () => {
  load("running");
  render(<BotSwitch />);
  await userEvent.click(screen.getByRole("button", { name: "Stop" }));
  const dialog = screen.getByRole("dialog", { name: "Stop the bot?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(api.stop).not.toHaveBeenCalled();

  await userEvent.click(screen.getByRole("button", { name: "Stop" }));
  await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Stop bot" }));
  await waitFor(() => expect(api.stop).toHaveBeenCalledTimes(1));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("the_question_goes_away_if_the_bot_stops_meanwhile", async () => {
  load("running");
  render(<BotSwitch />);
  await userEvent.click(screen.getByRole("button", { name: "Stop" }));
  load("stopped");
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  // E não reaparece sozinha quando o bot voltar a rodar.
  load("running");
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("is_disabled_without_a_live_connection", () => {
  load("stopped", false);
  render(<BotSwitch />);
  expect(screen.getByRole("button", { name: "Start" })).toBeDisabled();
});

it("speaks_portuguese", () => {
  useSettings.getState().setLanguage("pt-BR");
  load("stopped");
  render(<BotSwitch />);
  expect(screen.getByRole("status", { name: "Bot: Parado" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Iniciar" })).toBeEnabled();
});
