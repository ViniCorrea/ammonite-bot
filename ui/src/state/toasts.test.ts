import type { CommandApi } from "@/connection/commands";
import { CommandError } from "@/connection/commands";
import { snapshot } from "@/demo/fixtures";
import type { CommandResult } from "@/protocol/CommandResult";
import type { ControlState } from "@/protocol/ControlState";
import { resetStores } from "@/test/stores";
import { useSettings } from "./settings";
import { commandKey, inverseCommands, runSteeringCommand, setCommandApiFactory, useSteering } from "./steering";
import { useBot } from "./store";
import { ERROR_TOAST_MS, UNDO_TOAST_MS, useToasts } from "./toasts";

const NONE: ControlState = { pins: [], skips: [], paused: [] };
const ok = (control: Partial<ControlState> = {}): CommandResult => ({ ok: true, error: null, control: { ...NONE, ...control } });
const pin = { character: "Ayla", achievement: "a", objective: 0 };
const old = { character: "Ayla", achievement: "b", objective: 1 };
const skip = { character: "Ayla", achievement: "a", objective: 0, duration: "session" as const, expires_at: null };

function fakeApi() {
  const done = async () => ok();
  return {
    pin: vi.fn<CommandApi["pin"]>(done),
    unpin: vi.fn<CommandApi["unpin"]>(done),
    skip: vi.fn<CommandApi["skip"]>(done),
    unskip: vi.fn<CommandApi["unskip"]>(done),
    pause: vi.fn<CommandApi["pause"]>(async () => ok({ paused: ["Ayla"] })),
    resume: vi.fn<CommandApi["resume"]>(done),
    auto: vi.fn<CommandApi["auto"]>(done),
    replan: vi.fn<CommandApi["replan"]>(done),
    start: vi.fn<CommandApi["start"]>(done),
    stop: vi.fn<CommandApi["stop"]>(done),
  };
}

let api: ReturnType<typeof fakeApi>;
const toasts = () => useToasts.getState().toasts;
const control = () => useBot.getState().data?.control;

beforeEach(() => {
  vi.useFakeTimers();
  resetStores();
  api = fakeApi();
  setCommandApiFactory(() => api);
  useBot.getState().onSnapshot(snapshot(), Date.now());
  useBot.getState().onConn({ phase: "live" }, Date.now());
});
afterEach(() => {
  setCommandApiFactory(null);
  vi.useRealTimers();
});

it("success_applies_control_and_undo_invokes_the_inverse_and_clears", async () => {
  await expect(runSteeringCommand({ type: "pause", character: "Ayla" })).resolves.toBe(true);
  expect(control()?.paused).toEqual(["Ayla"]);
  expect(useBot.getState().data?.seq).toBe(1);
  expect(toasts()).toMatchObject([{ kind: "success", message: "Ayla paused" }]);

  await useToasts.getState().runUndo(toasts()[0].id);
  expect(api.resume).toHaveBeenCalledWith("Ayla");
  expect(control()?.paused).toEqual([]);
  // O desfazer não oferece desfazer.
  expect(toasts()).toHaveLength(1);
  expect(toasts()[0].undo).toBeUndefined();
});

it("refusal_shows_the_server_message", async () => {
  api.pin.mockResolvedValue({ ok: false, error: { code: "hard_blocked", message: "bloqueado para Ayla" }, control: NONE });
  await expect(runSteeringCommand({ type: "pin", ...pin })).resolves.toBe(false);
  expect(toasts()).toMatchObject([{ kind: "error" }]);
  expect(toasts()[0].message).toContain("bloqueado para Ayla");
  expect(toasts()[0].undo).toBeUndefined();
});

it("network_failure_shows_a_localized_error_and_releases_the_key", async () => {
  api.replan.mockRejectedValue(new CommandError("network"));
  useSettings.setState({ language: "pt-BR" });
  await runSteeringCommand({ type: "replan" });
  expect(toasts()[0].message).toContain("Sem resposta do bot");
  expect(useSteering.getState().pending).toEqual({});
});

it("a_pending_command_blocks_the_duplicate_click", async () => {
  let release!: (r: CommandResult) => void;
  api.pause.mockImplementation(() => new Promise((r) => (release = r)));
  const first = runSteeringCommand({ type: "pause", character: "Ayla" });
  expect(useSteering.getState().pending[commandKey({ type: "resume", character: "Ayla" })]).toBe(true);
  await expect(runSteeringCommand({ type: "pause", character: "Ayla" })).resolves.toBe(false);
  expect(api.pause).toHaveBeenCalledTimes(1);
  release(ok());
  await first;
  expect(useSteering.getState().pending).toEqual({});
});

it("does_not_send_when_not_live", async () => {
  useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now());
  await expect(runSteeringCommand({ type: "pause", character: "Ayla" })).resolves.toBe(false);
  expect(api.pause).not.toHaveBeenCalled();
  expect(toasts()[0].kind).toBe("error");
});

it("a_control_changed_that_arrived_meanwhile_wins_over_the_http_answer", async () => {
  api.pause.mockImplementation(async () => {
    useBot.getState().onEvent(
      { seq: 2, at: new Date().toISOString(), payload: { kind: "ControlChanged", control: { ...NONE, paused: ["Ayla", "Brom"] } } },
      Date.now(),
    );
    return ok({ paused: ["Ayla"] });
  });
  await runSteeringCommand({ type: "pause", character: "Ayla" });
  expect(control()?.paused).toEqual(["Ayla", "Brom"]);
});

it("never_applies_or_undoes_against_another_bot", async () => {
  await runSteeringCommand({ type: "pause", character: "Ayla" });
  const { id, undo } = toasts()[0];
  useSettings.getState().saveProfile({ id: "vm", name: "VM", url: "http://vm:7878", token: "" });
  useSettings.getState().setActive("vm");
  await undo?.();
  expect(api.resume).not.toHaveBeenCalled();
  expect(toasts().some((t) => t.id !== id && t.kind === "error")).toBe(true);
});

it("auto_dismisses_after_the_timeout_and_hover_holds_it", () => {
  const { push, hold, release } = useToasts.getState();
  push({ kind: "success", message: "a", undo: async () => {} });
  const id = push({ kind: "error", message: "b" });
  hold(id);
  vi.advanceTimersByTime(Math.max(UNDO_TOAST_MS, ERROR_TOAST_MS));
  expect(toasts().map((t) => t.message)).toEqual(["b"]);
  release(id);
  vi.advanceTimersByTime(ERROR_TOAST_MS);
  expect(toasts()).toEqual([]);
});

describe("inverseCommands", () => {
  const inv = (cmd: Parameters<typeof inverseCommands>[0], prev: Partial<ControlState>, next: Partial<ControlState> = {}) =>
    inverseCommands(cmd, { ...NONE, ...prev }, { ...NONE, ...next });

  it("pin", () => {
    expect(inv({ type: "pin", ...pin }, {}, { pins: [pin] })).toEqual([{ type: "unpin", character: "Ayla" }]);
    expect(inv({ type: "pin", ...pin }, { pins: [old] }, { pins: [pin] })).toEqual([{ type: "pin", ...old }]);
    expect(inv({ type: "pin", ...pin }, { pins: [pin] }, { pins: [pin] })).toEqual([]);
  });
  it("pin_with_unresolved_objective_restores_the_skip_it_removed", () => {
    const cmd = { type: "pin" as const, character: "Ayla", achievement: "a", objective: null };
    expect(inv(cmd, { skips: [skip] }, { pins: [pin] })).toEqual([
      { type: "unpin", character: "Ayla" },
      { type: "skip", ...pin, duration: "session" },
    ]);
  });
  it("pin_over_a_prior_pin_restores_the_skip_before_the_pin", () => {
    // Se o bot recusar restaurar o pin antigo, o pulo do alvo já voltou.
    expect(inv({ type: "pin", ...pin }, { pins: [old], skips: [skip] }, { pins: [pin] })).toEqual([
      { type: "skip", ...pin, duration: "session" },
      { type: "pin", ...old },
    ]);
  });
  it("unpin", () => {
    expect(inv({ type: "unpin", character: "Ayla" }, { pins: [old] })).toEqual([{ type: "pin", ...old }]);
    expect(inv({ type: "unpin", character: "Ayla" }, {})).toEqual([]);
  });
  it("skip_and_unskip", () => {
    const s = { type: "skip" as const, ...pin, duration: "one_hour" as const };
    expect(inv(s, {})).toEqual([{ type: "unskip", ...pin }]);
    expect(inv(s, { skips: [skip] })).toEqual([{ type: "skip", ...pin, duration: "session" }]);
    expect(inv(s, { pins: [pin] })).toEqual([{ type: "unskip", ...pin }, { type: "pin", ...pin }]);
    expect(inv({ type: "unskip", ...pin }, { skips: [skip] })).toEqual([{ type: "skip", ...pin, duration: "session" }]);
    expect(inv({ type: "unskip", ...pin }, {})).toEqual([]);
  });
  it("pause_resume_auto_replan", () => {
    const c = { character: "Ayla" };
    expect(inv({ type: "pause", ...c }, {})).toEqual([{ type: "resume", ...c }]);
    expect(inv({ type: "pause", ...c }, { paused: ["Ayla"] })).toEqual([]);
    expect(inv({ type: "resume", ...c }, { paused: ["Ayla"] })).toEqual([{ type: "pause", ...c }]);
    expect(inv({ type: "resume", ...c }, {})).toEqual([]);
    expect(inv({ type: "auto", ...c }, { pins: [old], skips: [skip, { ...skip, character: "Brom" }] })).toEqual([
      { type: "skip", ...pin, duration: "session" },
      { type: "pin", ...old },
    ]);
    expect(inv({ type: "replan" }, {})).toEqual([]);
  });
});

it("start_and_stop_share_one_pending_key_and_offer_no_undo", () => {
  const none = { pins: [], skips: [], paused: [] };
  expect([commandKey({ type: "start" }), commandKey({ type: "stop" })]).toEqual(["bot", "bot"]);
  expect(inverseCommands({ type: "start" }, none, none)).toEqual([]);
  expect(inverseCommands({ type: "stop" }, none, none)).toEqual([]);
});
