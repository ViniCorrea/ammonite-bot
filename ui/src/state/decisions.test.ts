import { event, snapshot } from "@/demo/fixtures";
import type { DecisionView } from "@/protocol/DecisionView";
import { DECISION_CAP, selectDecision } from "./decisions";
import { useBot } from "./store";

const NOW = Date.parse("2026-12-04T12:00:00Z");
const AT = new Date(NOW).toISOString();
const decision = (id: number, over: Partial<DecisionView> = {}): DecisionView => ({
  id,
  tick: id,
  at: AT,
  label: `passo ${id}`,
  source: "contest",
  options: [],
  chain: [],
  hp: 10,
  max_hp: 10,
  bag_used: 0,
  bag_max: 100,
  x: 0,
  y: 0,
  outcome: null,
  ...over,
});

const store = () => useBot.getState();
const made = (seq: number, id: number, character = "Ayla") =>
  store().onEvent(event(seq, { kind: "DecisionMade", character, decision: decision(id) }, AT), NOW);
const ids = (name = "Ayla") => store().data?.decisions[name]?.map((d) => d.id);

beforeEach(() => {
  store().reset();
  store().onSnapshot(snapshot({ seq: 1 }), NOW);
});

it("events_extend_only_watched_histories", () => {
  made(2, 1);
  expect(store().data?.decisions).toEqual({});
  store().watchDecisions("Ayla");
  made(3, 2);
  made(4, 3, "Outro");
  expect(ids()).toEqual([2]);
  expect(store().data?.decisions.Outro).toBeUndefined();
  expect(store().data?.activity).toEqual([]);
});

it("the_history_is_capped_at_100", () => {
  store().watchDecisions("Ayla");
  for (let i = 1; i <= DECISION_CAP + 5; i++) made(i + 1, i);
  expect(ids()).toHaveLength(100);
  expect(ids()?.[0]).toBe(6);
});

it("finished_updates_by_id", () => {
  store().watchDecisions("Ayla");
  made(2, 1);
  made(3, 2);
  const outcome = { ok: false, message: "497" };
  store().onEvent(event(4, { kind: "DecisionFinished", character: "Ayla", id: 1, outcome }, AT), NOW);
  expect(store().data?.decisions.Ayla.map((d) => d.outcome)).toEqual([outcome, null]);
});

it("events_between_request_and_response_are_not_lost", () => {
  store().watchDecisions("Ayla");
  made(2, 3);
  made(3, 4);
  // A resposta foi montada antes do 4 existir e antes do 3 terminar.
  store().setDecisions("Ayla", [decision(1), decision(2), decision(3, { label: "da resposta" })]);
  expect(ids()).toEqual([1, 2, 3, 4]);
  // Um resultado já recebido não é apagado por uma resposta mais antiga.
  const outcome = { ok: true, message: null };
  store().onEvent(event(4, { kind: "DecisionFinished", character: "Ayla", id: 4, outcome }, AT), NOW);
  store().setDecisions("Ayla", [decision(4)]);
  expect(store().data?.decisions.Ayla[3].outcome).toEqual(outcome);
});

it("a_new_snapshot_clears_the_histories", () => {
  store().watchDecisions("Ayla");
  made(2, 1);
  store().onSnapshot(snapshot({ seq: 1 }), NOW);
  expect(store().data?.decisions).toEqual({});
});

it("an_inspected_decision_that_left_the_history_stays_on_screen", () => {
  const list = [decision(5), decision(6), decision(7)];
  expect(selectDecision(list, null)?.id).toBe(7);
  // Ainda no histórico: vale a cópia atual (com o resultado).
  expect(selectDecision(list, decision(6, { label: "velha" }))?.label).toBe("passo 6");
  expect(selectDecision(list, decision(2))?.id).toBe(2);
  expect(selectDecision([], null)).toBeNull();
});
