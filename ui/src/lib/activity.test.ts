import type { FeedEvent } from "@/state/types";
import type { StepInfo } from "@/protocol/StepInfo";
import {
  SYSTEM_CHARACTER,
  enteringSeqs,
  feedCharacter,
  filterFeed,
  isFeedError,
  type ActivityFilters,
} from "./activity";

const ALL: ActivityFilters = { character: "", kind: "all", errorsOnly: false, search: "" };

const step = (over: Partial<StepInfo> = {}): StepInfo => ({
  tick: 1,
  kind: "gather",
  label: "Gather",
  decision: "Gather",
  item: null,
  flow: null,
  ...over,
});

const stepFinished = (
  seq: number,
  character: string,
  over: {
    step?: Partial<StepInfo>;
    ok?: boolean;
    error_code?: number | null;
    message?: string | null;
  } = {},
): FeedEvent => ({
  seq,
  at: "2026-11-29T12:00:00Z",
  payload: {
    kind: "StepFinished",
    character,
    step: step(over.step),
    ok: over.ok ?? true,
    error_code: over.error_code ?? null,
    message: over.message ?? null,
  },
});

const logEvent = (seq: number, character: string | null, line: string): FeedEvent => ({
  seq,
  at: "2026-11-29T12:00:00Z",
  payload: { kind: "Log", character, line },
});

const achievement = (seq: number, code: string, points = 1): FeedEvent => ({
  seq,
  at: "2026-11-29T12:00:00Z",
  payload: { kind: "AchievementEarned", code, points },
});

it("filterFeed_filters_by_character_system_kind_and_errors_only", () => {
  const okStep = stepFinished(1, "Ayla", { ok: true });
  const errStep = stepFinished(2, "Brom", { ok: false, error_code: 497, message: "inventory full" });
  const routineLog = logEvent(3, "Ayla", "tick 12 concluído");
  const sysLog = logEvent(4, null, "plano atualizado");
  const cbLog = logEvent(5, null, "circuit-breaker aberto por 30s");
  const errLog = logEvent(6, "Ayla", "ERRO ao ler resposta");
  const failLog = logEvent(7, "Brom", "requisição falhou");
  const panicLog = logEvent(8, "Ayla", "worker entrou em pânico");
  const rateLog = logEvent(9, null, "HTTP 429 recebido");
  const crossLog = logEvent(10, "Ayla", "✗ passo cancelado");
  const earned = achievement(11, "first_blood", 1);

  const feed = [okStep, errStep, routineLog, sysLog, cbLog, errLog, failLog, panicLog, rateLog, crossLog, earned];

  // Personagem dono de cada tipo de evento.
  expect(feedCharacter(okStep)).toBe("Ayla");
  expect(feedCharacter(sysLog)).toBeNull();
  expect(feedCharacter(earned)).toBeNull();

  // Filtro por personagem exato.
  expect(filterFeed(feed, { ...ALL, character: "Brom" }).map((e) => e.seq)).toEqual([2, 7]);

  // Sistema seleciona logs sem personagem e conquistas.
  expect(filterFeed(feed, { ...ALL, character: SYSTEM_CHARACTER }).map((e) => e.seq)).toEqual([4, 5, 9, 11]);

  // Filtro por tipo de evento.
  expect(filterFeed(feed, { ...ALL, kind: "step" }).map((e) => e.seq)).toEqual([1, 2]);
  expect(filterFeed(feed, { ...ALL, kind: "log" }).map((e) => e.seq)).toEqual([3, 4, 5, 6, 7, 8, 9, 10]);
  expect(filterFeed(feed, { ...ALL, kind: "achievement" }).map((e) => e.seq)).toEqual([11]);

  // Somente erros: mantém StepFinished com ok=false e linhas de erro, descarta ok=true, rotina e conquistas.
  expect(isFeedError(okStep)).toBe(false);
  expect(isFeedError(errStep)).toBe(true);
  expect(isFeedError(routineLog)).toBe(false);
  expect(isFeedError(earned)).toBe(false);
  expect(filterFeed(feed, { ...ALL, errorsOnly: true }).map((e) => e.seq)).toEqual([2, 5, 6, 7, 8, 9, 10]);

  // Combinação de personagem + tipo + somente erros.
  expect(filterFeed(feed, { character: "Ayla", kind: "log", errorsOnly: true, search: "" }).map((e) => e.seq)).toEqual([
    6, 8, 10,
  ]);
});

it("filterFeed_matches_accent_insensitive_search_across_pt_br_and_en", () => {
  const miningStep = stepFinished(1, "Cleo", {
    step: { kind: "gather", label: "Mineração", decision: "Gather copper_ore", item: null, flow: null },
  });
  const levelStep = stepFinished(2, "Ayla", {
    step: { kind: "fight", label: "Level up", decision: "Fight", item: null, flow: null },
  });
  const craftStep = stepFinished(3, "Brom", {
    step: { kind: "craft", label: "Craft copper_bar", decision: "Train", item: null, flow: null },
  });
  const panicLog = logEvent(4, "Ayla", "worker entrou em pânico no tick 9");
  const code499 = stepFinished(5, "Edric", {
    ok: false,
    error_code: 499,
    message: "character in cooldown",
  });
  const earned = achievement(6, "first_blood", 1);

  const feed = [miningStep, levelStep, craftStep, panicLog, code499, earned];

  // Busca sem acento encontra "Mineração" em qualquer idioma.
  expect(filterFeed(feed, { ...ALL, search: "mineracao" }, "pt-BR").map((e) => e.seq)).toEqual([1]);
  expect(filterFeed(feed, { ...ALL, search: "MINERACAO" }, "en").map((e) => e.seq)).toEqual([1]);

  // Rótulo traduzido pelo idioma ativo ("Level up" -> "Subir de nível" em pt-BR; "Craft copper_bar" -> "Fabricar copper bar").
  expect(filterFeed(feed, { ...ALL, search: "nivel" }, "pt-BR").map((e) => e.seq)).toEqual([2]);
  expect(filterFeed(feed, { ...ALL, search: "fabricar" }, "pt-BR").map((e) => e.seq)).toEqual([3]);
  expect(filterFeed(feed, { ...ALL, search: "copper bar" }, "en").map((e) => e.seq)).toEqual([3]);

  // Busca sem acento em logs em português ("panico" encontra "pânico").
  expect(filterFeed(feed, { ...ALL, search: "panico" }, "pt-BR").map((e) => e.seq)).toEqual([4]);
  expect(filterFeed(feed, { ...ALL, search: "panico" }, "en").map((e) => e.seq)).toEqual([4]);

  // Código de erro numérico ("499" encontra error_code: 499).
  expect(filterFeed(feed, { ...ALL, search: "499" }, "en").map((e) => e.seq)).toEqual([5]);

  // Nome humanizado da conquista ("first blood" encontra code: "first_blood").
  expect(filterFeed(feed, { ...ALL, search: "first blood" }, "en").map((e) => e.seq)).toEqual([6]);
  expect(filterFeed(feed, { ...ALL, search: "first blood" }, "pt-BR").map((e) => e.seq)).toEqual([6]);
});

it("enteringSeqs_returns_empty_on_initial_load_and_caps_bursts", () => {
  const items = Array.from({ length: 40 }, (_, i) => logEvent(i + 1, null, `e${i + 1}`));

  // Carga inicial (prevLastSeq === null): nenhuma linha anima.
  expect(enteringSeqs(null, items)).toEqual(new Set());

  // Rajada de 30 novos eventos após seq 10: devolve apenas os 6 últimos.
  expect(enteringSeqs(10, items)).toEqual(new Set([35, 36, 37, 38, 39, 40]));

  // Quando há menos que o teto, devolve todos os novos; sem novos, conjunto vazio.
  expect(enteringSeqs(38, items)).toEqual(new Set([39, 40]));
  expect(enteringSeqs(40, items)).toEqual(new Set());

  // Teto customizado respeitado.
  expect(enteringSeqs(10, items, 3)).toEqual(new Set([38, 39, 40]));
});

it("enteringSeqs_stops_scanning_once_seq_reaches_prevLastSeq", () => {
  const items = Array.from({ length: 1_000 }, (_, i) => logEvent(i + 1, null, `e${i + 1}`));
  let reads = 0;
  const tracked = new Proxy(items, {
    get(target, prop, receiver) {
      if (typeof prop === "string" && /^\d+$/.test(prop)) reads++;
      return Reflect.get(target, prop, receiver);
    },
  });

  // Apenas 2 eventos novos (999 e 1000) com teto 6: deve ler 1000, 999 e parar ao ver 998.
  expect(enteringSeqs(998, tracked, 6)).toEqual(new Set([999, 1000]));
  expect(reads).toBe(3);
});
