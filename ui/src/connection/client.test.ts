import { event, snapshot } from "@/demo/fixtures";
import type { Snapshot } from "@/protocol/Snapshot";
import type { ConnState } from "@/state/types";
import { connect, INCOMPATIBLE_RETRY_MS, RESYNC_GRACE_MS, SILENCE_MS, SNAPSHOT_TIMEOUT_MS, type ConnectionDeps } from "./client";
import type { Profile } from "./profiles";
import { PROTOCOL_VERSION } from "./version";

type Handler = ((ev: unknown) => void) | null;

// Socket falso: registra instâncias e quadros enviados; os métodos sem `close` fazem o papel do servidor.
class FakeSocket {
  static instances: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  closed = false;
  onopen: Handler = null;
  onmessage: Handler = null;
  onclose: Handler = null;
  onerror: Handler = null;
  constructor(public url: string) {
    FakeSocket.instances.push(this);
  }
  send(data: string) {
    this.sent.push(data);
  }
  close() {
    this.closed = true;
    this.readyState = 3;
  }
  open() {
    this.readyState = 1;
    this.onopen?.({});
  }
  receive(msg: unknown) {
    this.onmessage?.({ data: typeof msg === "string" ? msg : JSON.stringify(msg) });
  }
  drop() {
    this.readyState = 3;
    this.onclose?.({ code: 1006 });
  }
}

const NOW = Date.parse("2026-11-29T12:00:00Z");
const RESYNC = JSON.stringify({ type: "Resync" });
const profile: Profile = { id: "wsl", name: "WSL", url: "http://localhost:7878", token: "" };
const hello = (protocol_version = PROTOCOL_VERSION) => ({
  type: "Hello",
  protocol_version,
  bot_version: "0.1.0",
  started_at: "2026-11-29T09:00:00+00:00",
  server_time: "2026-11-29T12:00:00+00:00",
});
const snap = (seq: number, over: Partial<Snapshot> = {}) => ({ type: "Snapshot", ...snapshot({ seq, ...over }) });
const ev = (seq: number) => ({ type: "Event", ...event(seq, { kind: "Log", character: null, line: `l${seq}` }) });

type Call = [string, unknown];

function setup(fetchImpl: typeof fetch = (async () => {
  throw new TypeError("Failed to fetch");
}) as typeof fetch) {
  const calls: Call[] = [];
  const deps: Partial<ConnectionDeps> = {
    WebSocket: FakeSocket as unknown as typeof WebSocket,
    fetch: fetchImpl,
    random: () => 0.5,
  };
  const conn = connect(
    profile,
    {
      onHello: (h) => calls.push(["hello", h]),
      onSnapshot: (s) => calls.push(["snapshot", s.seq]),
      onEvent: (e) => calls.push(["event", e.seq]),
      onState: (c) => calls.push(["state", c]),
    },
    deps,
  );
  const states = () => calls.filter((c) => c[0] === "state").map((c) => c[1] as ConnState);
  const events = () => calls.filter((c) => c[0] === "event").map((c) => c[1]);
  return { conn, calls, states, events, last: () => FakeSocket.instances.at(-1)! };
}

function goLive(s: FakeSocket, seq = 5) {
  s.open();
  s.receive(hello());
  s.receive(snap(seq));
}

// Esvazia a fila de microtarefas (o diagnóstico encadeia alguns `await`).
const flush = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

beforeEach(() => {
  FakeSocket.instances = [];
  vi.useFakeTimers({ now: NOW });
});
afterEach(() => vi.useRealTimers());

it("goes_live_after_hello_and_snapshot", () => {
  const t = setup();
  expect(t.last().url).toBe("ws://localhost:7878/api/ws");
  goLive(t.last());
  expect(t.calls.map((c) => c[0])).toEqual(["state", "hello", "snapshot", "state"]);
  expect(t.states()).toEqual([{ phase: "connecting" }, { phase: "live" }]);
  // Outro snapshot ao vivo não repete o estado.
  t.last().receive(snap(9));
  expect(t.states()).toHaveLength(2);
});

it("other_protocol_version_is_incompatible_and_retries_in_30s", () => {
  const t = setup();
  const s = t.last();
  s.open();
  s.receive(hello(PROTOCOL_VERSION + 1));
  expect(s.closed).toBe(true);
  expect(t.calls.some((c) => c[0] === "hello")).toBe(false);
  expect(t.states().at(-1)).toEqual({
    phase: "incompatible",
    botVersion: PROTOCOL_VERSION + 1,
    retryAt: NOW + INCOMPATIBLE_RETRY_MS,
  });
  // Um snapshot depois do Hello errado não passa.
  s.receive(snap(1));
  expect(t.calls.some((c) => c[0] === "snapshot")).toBe(false);
  vi.advanceTimersByTime(INCOMPATIBLE_RETRY_MS - 1);
  expect(FakeSocket.instances).toHaveLength(1);
  vi.advanceTimersByTime(1);
  expect(FakeSocket.instances).toHaveLength(2);
});

it("duplicate_seq_is_ignored", () => {
  const t = setup();
  goLive(t.last(), 5);
  for (const seq of [6, 6, 5, 4]) t.last().receive(ev(seq));
  expect(t.events()).toEqual([6]);
  expect(t.last().sent).toEqual([]);
});

it("gap_sends_one_resync_and_ignores_events_until_the_snapshot", () => {
  const t = setup();
  const s = t.last();
  goLive(s, 5);
  s.receive(ev(7));
  s.receive(ev(8));
  s.receive(ev(9));
  expect(s.sent).toEqual([RESYNC]);
  expect(t.events()).toEqual([]);
  s.receive(snap(9));
  s.receive(ev(10));
  expect(t.events()).toEqual([10]);
  expect(s.sent).toEqual([RESYNC]);
});

it("gappy_snapshot_history_does_not_trigger_resync", () => {
  const t = setup();
  const s = t.last();
  s.open();
  s.receive(hello());
  s.receive(snap(10, { recent_events: [event(2, { kind: "Log", character: null, line: "a" }), event(9, { kind: "Log", character: null, line: "b" })] }));
  s.receive(ev(11));
  expect(t.events()).toEqual([11]);
  expect(s.sent).toEqual([]);
});

it("a_new_snapshot_with_a_lower_seq_restarts_the_count", () => {
  const t = setup();
  const s = t.last();
  goLive(s, 50);
  s.receive(snap(0));
  s.receive(ev(1));
  expect(t.events()).toEqual([1]);
});

it("silence_resyncs_then_reconnects_when_nothing_answers", () => {
  const t = setup();
  const s = t.last();
  goLive(s);
  vi.advanceTimersByTime(SILENCE_MS - 1);
  expect(s.sent).toEqual([]);
  vi.advanceTimersByTime(1);
  expect(s.sent).toEqual([RESYNC]);
  vi.advanceTimersByTime(SNAPSHOT_TIMEOUT_MS - 1);
  expect(s.closed).toBe(false);
  vi.advanceTimersByTime(1);
  expect(s.closed).toBe(true);
  expect(t.states().at(-1)).toEqual({
    phase: "down",
    reason: "timeout",
    retryAt: Date.now() + 1000,
  });
  vi.advanceTimersByTime(1000);
  expect(FakeSocket.instances).toHaveLength(2);
  expect(t.states().at(-1)).toEqual({ phase: "connecting", reason: "timeout" });
});

it("a_handshake_that_never_finishes_times_out_and_reports_the_diagnosis", async () => {
  const t = setup();
  vi.advanceTimersByTime(SNAPSHOT_TIMEOUT_MS);
  expect(t.last().closed).toBe(true);
  expect(t.states()).toEqual([{ phase: "connecting" }]);
  await flush();
  expect(t.states().at(-1)).toEqual({ phase: "down", reason: "unreachable", retryAt: Date.now() + 1000 });
});

it("open_socket_that_never_says_hello_reports_the_diagnosis", async () => {
  const t = setup();
  t.last().open();
  vi.advanceTimersByTime(SNAPSHOT_TIMEOUT_MS);
  await flush();
  expect(t.states().at(-1)).toMatchObject({ phase: "down", reason: "unreachable" });
});

it("silence_resync_unanswered_past_the_grace_stops_claiming_live", () => {
  const t = setup();
  const s = t.last();
  goLive(s);
  // Notebook acordando: o relógio pulou, nenhum timer rodou.
  vi.setSystemTime(Date.now() + 3 * 3600_000);
  t.conn.check();
  expect(s.sent).toEqual([RESYNC]);
  vi.advanceTimersByTime(RESYNC_GRACE_MS - 1);
  expect(t.states().at(-1)).toEqual({ phase: "live" });
  vi.advanceTimersByTime(1);
  expect(t.states().at(-1)).toEqual({ phase: "connecting" });
  expect(s.closed).toBe(false);
  // A resposta atrasada volta ao vivo, com os dados antes do estado.
  s.receive(snap(9));
  expect(t.calls.slice(-2).map((c) => c[0])).toEqual(["snapshot", "state"]);
  expect(t.states().at(-1)).toEqual({ phase: "live" });
});

it("silence_resync_answered_within_the_grace_never_leaves_live", () => {
  const t = setup();
  const s = t.last();
  goLive(s);
  vi.advanceTimersByTime(SILENCE_MS);
  expect(s.sent).toEqual([RESYNC]);
  vi.advanceTimersByTime(RESYNC_GRACE_MS - 1);
  s.receive(snap(5));
  vi.advanceTimersByTime(SNAPSHOT_TIMEOUT_MS);
  expect(t.states()).toEqual([{ phase: "connecting" }, { phase: "live" }]);
});

it("unanswered_silence_resync_still_reconnects_after_the_timeout", () => {
  const t = setup();
  const s = t.last();
  goLive(s);
  vi.advanceTimersByTime(SILENCE_MS + SNAPSHOT_TIMEOUT_MS);
  expect(s.closed).toBe(true);
  expect(t.states().slice(-2)).toEqual([
    { phase: "connecting" },
    { phase: "down", reason: "timeout", retryAt: Date.now() + 1000 },
  ]);
});

it("check_runs_the_watchdog_at_once_after_a_throttled_tab", () => {
  const t = setup();
  const s = t.last();
  goLive(s);
  // Aba escondida: o relógio andou mas nenhum timer rodou.
  vi.setSystemTime(Date.now() + SILENCE_MS + 1);
  t.conn.check();
  expect(s.sent).toEqual([RESYNC]);
});

it("check_fires_an_overdue_retry", () => {
  const t = setup();
  goLive(t.last());
  t.last().drop();
  vi.setSystemTime(Date.now() + 5000);
  t.conn.check();
  expect(FakeSocket.instances).toHaveLength(2);
});

it("close_before_hello_reports_the_diagnosis", async () => {
  const t = setup();
  t.last().drop();
  // Enquanto diagnostica, ainda não há veredito.
  expect(t.states()).toEqual([{ phase: "connecting" }]);
  await flush();
  expect(t.states().at(-1)).toEqual({ phase: "down", reason: "unreachable", retryAt: Date.now() + 1000 });
  vi.advanceTimersByTime(1000);
  expect(FakeSocket.instances).toHaveLength(2);
});

it("socket_constructor_failure_is_diagnosed_too", async () => {
  class Throwing {
    constructor() {
      throw new SyntaxError("bad url");
    }
  }
  const calls: ConnState[] = [];
  connect(
    profile,
    { onHello() {}, onSnapshot() {}, onEvent() {}, onState: (c) => calls.push(c) },
    { WebSocket: Throwing as unknown as typeof WebSocket, fetch: (async () => new Response(null, { status: 401 })) as typeof fetch, random: () => 0.5 },
  );
  await flush();
  expect(calls.at(-1)).toMatchObject({ phase: "down", reason: "unauthorized" });
});

it("lost_connection_backs_off_and_resets_after_a_snapshot", async () => {
  const t = setup();
  goLive(t.last());
  t.last().drop();
  expect(t.states().at(-1)).toEqual({ phase: "down", reason: "lost", retryAt: Date.now() + 1000 });
  vi.advanceTimersByTime(1000);
  expect(FakeSocket.instances).toHaveLength(2);
  t.last().drop();
  await flush();
  expect(t.states().at(-1)).toMatchObject({ phase: "down", reason: "unreachable", retryAt: Date.now() + 2000 });
  vi.advanceTimersByTime(2000);
  expect(FakeSocket.instances).toHaveLength(3);
  goLive(t.last());
  t.last().drop();
  expect(t.states().at(-1)).toEqual({ phase: "down", reason: "lost", retryAt: Date.now() + 1000 });
});

it("non_json_messages_are_ignored", () => {
  const t = setup();
  const s = t.last();
  s.open();
  s.receive("not json");
  s.receive("42");
  s.receive("null");
  s.receive(hello());
  s.receive(snap(1));
  expect(t.calls.map((c) => c[0])).toEqual(["state", "hello", "snapshot", "state"]);
});

it("reconnect_now_while_connecting_never_leaves_two_sockets", () => {
  const t = setup();
  const first = t.last();
  const late = first.onmessage!;
  const lateClose = first.onclose!;
  t.conn.reconnectNow();
  t.conn.reconnectNow();
  expect(FakeSocket.instances).toHaveLength(3);
  expect(FakeSocket.instances.filter((s) => !s.closed)).toEqual([t.last()]);
  // O socket substituído não fala mais nada.
  const before = t.calls.length;
  late({ data: JSON.stringify(hello()) });
  lateClose({ code: 1006 });
  expect(t.calls).toHaveLength(before);
  goLive(t.last());
  expect(t.states().at(-1)).toEqual({ phase: "live" });
});

it("reconnect_now_cancels_a_pending_retry_and_diagnosis", async () => {
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  const t = setup((async () => {
    await gate;
    throw new TypeError("Failed to fetch");
  }) as typeof fetch);
  t.last().drop();
  t.conn.reconnectNow();
  release();
  await flush();
  expect(t.states().at(-1)).toEqual({ phase: "connecting" });
  // O diagnóstico velho teria agendado nova tentativa em 1 s; nada além do socket novo.
  vi.advanceTimersByTime(SNAPSHOT_TIMEOUT_MS - 1);
  expect(FakeSocket.instances).toHaveLength(2);
  expect(FakeSocket.instances[1].closed).toBe(false);
});

it("dispose_closes_and_silences_everything", async () => {
  // Ao vivo, com um resync pendente.
  const t = setup();
  const s = t.last();
  goLive(s);
  s.receive(ev(9));
  const late = s.onmessage!;
  const lateClose = s.onclose!;
  t.conn.dispose();
  expect(s.closed).toBe(true);
  const before = t.calls.length;
  late({ data: JSON.stringify(snap(9)) });
  lateClose({ code: 1006 });
  t.conn.check();
  t.conn.reconnectNow();
  vi.advanceTimersByTime(10 * 60_000);
  expect(t.calls).toHaveLength(before);
  expect(FakeSocket.instances).toHaveLength(1);

  // Com o diagnóstico ainda em andamento.
  FakeSocket.instances = [];
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  const u = setup((async () => {
    await gate;
    throw new TypeError("Failed to fetch");
  }) as typeof fetch);
  u.last().drop();
  u.conn.dispose();
  const mark = u.calls.length;
  release();
  await flush();
  vi.advanceTimersByTime(10 * 60_000);
  expect(u.calls).toHaveLength(mark);
  expect(FakeSocket.instances).toHaveLength(1);
});
