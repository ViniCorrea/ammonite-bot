import { PROTOCOL_VERSION } from "@/connection/version";
import { character, event, snapshot } from "@/demo/fixtures";
import { useBot } from "./store";

const NOW = Date.parse("2026-11-29T12:00:00Z");
const hello = {
  protocol_version: PROTOCOL_VERSION,
  bot_version: "0.1.0",
  started_at: "2026-11-29T09:00:00+00:00",
  server_time: "2026-11-29T12:03:00+00:00",
};
const bot = () => useBot.getState();

beforeEach(() => bot().reset());

it("stale_since_is_set_on_leaving_live_and_cleared_on_return", () => {
  bot().onConn({ phase: "down", reason: "unreachable" }, NOW);
  expect(bot().staleSince).toBeNull();
  bot().onConn({ phase: "live" }, NOW + 1);
  bot().onConn({ phase: "down", reason: "lost" }, NOW + 2);
  expect(bot().staleSince).toBe(NOW + 2);
  bot().onConn({ phase: "connecting" }, NOW + 3);
  expect(bot().staleSince).toBe(NOW + 2);
  bot().onConn({ phase: "live" }, NOW + 4);
  expect(bot().staleSince).toBeNull();
});

it("data_survives_a_disconnect", () => {
  bot().onSnapshot(snapshot(), NOW);
  bot().onConn({ phase: "live" }, NOW);
  const data = bot().data;
  bot().onConn({ phase: "down", reason: "lost" }, NOW + 1);
  expect(bot().data).toBe(data);
  expect(bot().conn).toEqual({ phase: "down", reason: "lost" });
});

it("clock_offset_follows_hello_and_live_events", () => {
  bot().onHello(hello, NOW);
  expect(bot().hello).toEqual(hello);
  expect(bot().clockOffsetMs).toBe(180_000);
  bot().onSnapshot(snapshot(), NOW);
  bot().onEvent(event(2, { kind: "Log", character: null, line: "x" }, "2026-11-29T12:01:00Z"), NOW);
  expect(bot().clockOffsetMs).toBe(60_000);
  bot().onEvent(event(3, { kind: "Log", character: null, line: "x" }, "??"), NOW);
  expect(bot().clockOffsetMs).toBe(60_000);
});

it("snapshot_history_is_pruned_on_bot_time", () => {
  bot().onHello({ ...hello, server_time: "2026-11-29T14:00:00Z" }, NOW);
  const step = { tick: 1, kind: "rest" as const, label: "Rest", decision: "Rest", item: null, flow: null };
  const old = event(1, { kind: "StepStarted", character: "Ayla", step }, "2026-11-29T12:00:00Z");
  bot().onSnapshot(snapshot({ recent_events: [old] }), NOW);
  expect(bot().data?.activity).toEqual([]);
});

it("events_before_a_snapshot_are_ignored", () => {
  bot().onEvent(event(2, { kind: "Log", character: null, line: "x" }), NOW);
  expect(bot().data).toBeNull();
});

it("live_event_updates_the_data_and_reset_clears_it", () => {
  bot().onSnapshot(snapshot({ characters: [character({ name: "Ayla" })] }), NOW);
  const next = character({ name: "Ayla", level: 42 });
  bot().onEvent(event(2, { kind: "CharacterUpdated", character: next }, new Date(NOW).toISOString()), NOW);
  expect(bot().data?.characters[0].level).toBe(42);
  bot().reset();
  expect(bot()).toMatchObject({
    hello: null,
    data: null,
    conn: { phase: "connecting" },
    staleSince: null,
    clockOffsetMs: 0,
  });
});

it("incompatible_holds_through_its_own_retry_until_live_or_another_failure", () => {
  bot().onConn({ phase: "incompatible", botVersion: 1, retryAt: NOW + 30_000 }, NOW);
  bot().onConn({ phase: "connecting" }, NOW + 30_000);
  expect(bot().conn).toEqual({ phase: "incompatible", botVersion: 1, retryAt: NOW + 30_000 });
  bot().onConn({ phase: "down", reason: "unreachable", retryAt: NOW + 31_000 }, NOW + 30_500);
  expect(bot().conn.phase).toBe("down");
  bot().onConn({ phase: "incompatible", botVersion: 1 }, NOW + 32_000);
  bot().onConn({ phase: "live" }, NOW + 33_000);
  expect(bot().conn.phase).toBe("live");
});
