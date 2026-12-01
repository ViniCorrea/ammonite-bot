import type { BotRunState } from "@/protocol/BotRunState";
import type { BotView } from "@/protocol/BotView";
import { botAction, canSteer } from "./botState";

const bot = (state: BotRunState): BotView => ({ state, since: "2026-12-01T00:00:00Z", ended: null });

it.each([
  ["stopped", "start", false],
  ["starting", "stop", false],
  ["running", "stop", false],
  ["stopping", null, true],
] as const)("offers_the_action_that_fits_%s", (state, action, disabled) => {
  expect(botAction(bot(state), true)).toEqual({ action, disabled });
  // Sem conexão ao vivo nada se comanda.
  expect(botAction(bot(state), false)).toEqual({ action, disabled: true });
});

it("offers_nothing_without_bot_data", () => {
  expect(botAction(undefined, true)).toEqual({ action: null, disabled: true });
});

it("steering_needs_a_live_connection_and_a_running_bot", () => {
  expect(canSteer(bot("running"), true)).toBe(true);
  expect(canSteer(bot("running"), false)).toBe(false);
  for (const state of ["stopped", "starting", "stopping"] as const) expect(canSteer(bot(state), true)).toBe(false);
  expect(canSteer(undefined, true)).toBe(false);
});
