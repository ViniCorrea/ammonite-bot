import type { CircuitBreakerTrip } from "@/protocol/CircuitBreakerTrip";
import type { HealthSample } from "@/protocol/HealthSample";
import type { StepInfo } from "@/protocol/StepInfo";
import type { FeedEvent } from "@/state/types";
import { errorSeries, latencySeries, rateSeries, tripsByCharacter } from "./health";

const BASE = Date.parse("2026-11-29T12:00:00.000Z");
const iso = (ms: number) => new Date(ms).toISOString();

const STEP: StepInfo = { tick: 1, kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null };

function stepEvent(
  seq: number,
  atMs: number,
  ok: boolean,
  error_code: number | null = null,
  character = "Ayla",
): FeedEvent {
  return {
    seq,
    at: iso(atMs),
    payload: {
      kind: "StepFinished",
      character,
      step: STEP,
      ok,
      error_code,
      message: ok ? null : "failed",
    },
  };
}

it("rateSeries_handles_empty_zero_limit_and_computes_remaining_pct", () => {
  expect(rateSeries([])).toEqual([]);

  const samples: HealthSample[] = [
    // Limite zero não pode gerar NaN/Infinity; vira null.
    {
      at: iso(BASE - 120_000),
      rate: [
        { bucket: "action", used: 10, limit: 0 },
        { bucket: "data", used: 0, limit: 0 },
      ],
      latency_ms: 100,
    },
    // Valores normais e acima do limite (deve limitar entre 0 e 100).
    {
      at: iso(BASE - 60_000),
      rate: [
        { bucket: "action", used: 100, limit: 400 },
        { bucket: "data", used: 250, limit: 200 },
      ],
      latency_ms: 110,
    },
    // Uso negativo também é limitado a 100%; balde ausente vira null.
    {
      at: iso(BASE),
      rate: [{ bucket: "action", used: -5, limit: 100 }],
      latency_ms: 120,
    },
    // Timestamp inválido é ignorado.
    {
      at: "not-a-date",
      rate: [{ bucket: "action", used: 10, limit: 100 }],
      latency_ms: 90,
    },
  ];

  const points = rateSeries(samples);
  expect(points).toHaveLength(3);

  expect(points[0]).toMatchObject({
    ts: BASE - 120_000,
    actionLeftPct: null,
    dataLeftPct: null,
    actionUsed: null,
    actionLimit: null,
    dataUsed: null,
    dataLimit: null,
  });

  expect(points[1]).toMatchObject({
    ts: BASE - 60_000,
    actionLeftPct: 75,
    dataLeftPct: 0,
    actionUsed: 100,
    actionLimit: 400,
    dataUsed: 250,
    dataLimit: 200,
  });

  expect(points[2]).toMatchObject({
    ts: BASE,
    actionLeftPct: 100,
    dataLeftPct: null,
    actionUsed: -5,
    actionLimit: 100,
    dataUsed: null,
    dataLimit: null,
  });

  for (const p of points) {
    if (p.actionLeftPct !== null) expect(Number.isFinite(p.actionLeftPct)).toBe(true);
    if (p.dataLeftPct !== null) expect(Number.isFinite(p.dataLeftPct)).toBe(true);
  }
});

it("latencySeries_ignores_nulls_and_computes_p95_avg_max", () => {
  expect(latencySeries([])).toEqual({
    points: [],
    stats: { current: null, avg: null, p95: null, max: null },
  });

  const allNull: HealthSample[] = [
    { at: iso(BASE - 60_000), rate: [], latency_ms: null },
    { at: iso(BASE), rate: [], latency_ms: null },
  ];
  expect(latencySeries(allNull)).toEqual({
    points: [],
    stats: { current: null, avg: null, p95: null, max: null },
  });

  // 20 amostras válidas [10, 20, ..., 200] intercaladas com null e timestamp inválido.
  const samples: HealthSample[] = [];
  for (let i = 1; i <= 20; i++) {
    samples.push({
      at: iso(BASE - (20 - i) * 30_000),
      rate: [],
      latency_ms: i * 10,
    });
    if (i === 5) {
      samples.push({ at: iso(BASE - 400_000), rate: [], latency_ms: null });
      samples.push({ at: "invalid", rate: [], latency_ms: 999 });
    }
  }

  const { points, stats } = latencySeries(samples);
  expect(points).toHaveLength(20);
  expect(points[0].latencyMs).toBe(10);
  expect(points[19].latencyMs).toBe(200);
  expect(stats).toEqual({
    current: 200,
    avg: 105,
    p95: 190,
    max: 200,
  });
});

it("errorSeries_buckets_failed_steps_by_code_over_last_hour", () => {
  const min = 60_000;
  const feed: FeedEvent[] = [
    // Erro de 2 horas atrás: fora da janela de 1 hora, deve ser excluído.
    stepEvent(1, BASE - 120 * min, false, 500),
    // Passo bem-sucedido dentro da janela: deve ser excluído.
    stepEvent(2, BASE - 10 * min, true, null),
    // Log comum: deve ser excluído.
    { seq: 3, at: iso(BASE - 8 * min), payload: { kind: "Log", character: "Ayla", line: "erro 499" } },
    // Balde 0 (55–60 min atrás): 1× 499.
    stepEvent(4, BASE - 58 * min, false, 499),
    // Balde 6 (25–30 min atrás): 2× 497 + 1× 500.
    stepEvent(5, BASE - 29 * min, false, 497),
    stepEvent(6, BASE - 27 * min, false, 497),
    stepEvent(7, BASE - 26 * min, false, 500),
    // Balde 11 (0–5 min atrás): 1× 499 + 1× 500 exatamente em BASE.
    stepEvent(8, BASE - 2 * min, false, 499),
    stepEvent(9, BASE, false, 500),
  ];

  const { points, codes } = errorSeries(feed, BASE);
  expect(points).toHaveLength(12);
  expect(codes).toEqual([497, 499, 500]);

  expect(points[0]).toMatchObject({ total: 1, "497": 0, "499": 1, "500": 0 });
  expect(points[6]).toMatchObject({ total: 3, "497": 2, "499": 0, "500": 1 });
  expect(points[11]).toMatchObject({ total: 2, "497": 0, "499": 1, "500": 1 });

  // Todos os outros baldes ficam zerados.
  const emptyIndices = [1, 2, 3, 4, 5, 7, 8, 9, 10];
  for (const idx of emptyIndices) {
    expect(points[idx].total).toBe(0);
    expect(points[idx]["497"]).toBe(0);
    expect(points[idx]["499"]).toBe(0);
    expect(points[idx]["500"]).toBe(0);
  }
});

it("tripsByCharacter_aggregates_counts_and_latest_trip", () => {
  expect(tripsByCharacter([])).toEqual({});

  const trips: CircuitBreakerTrip[] = [
    { at: iso(BASE - 30 * 60_000), character: "Ayla", reason: "5 consecutive 500 errors" },
    { at: iso(BASE - 10 * 60_000), character: "Brom", reason: "rate limit exhausted" },
    { at: iso(BASE - 5 * 60_000), character: "Ayla", reason: "stuck on inventory full" },
    // Entrada fora de ordem mais antiga não pode sobrescrever a mais nova.
    { at: iso(BASE - 40 * 60_000), character: "Ayla", reason: "old transient failure" },
  ];

  expect(tripsByCharacter(trips)).toEqual({
    Ayla: {
      count: 3,
      lastAt: iso(BASE - 5 * 60_000),
      lastReason: "stuck on inventory full",
    },
    Brom: {
      count: 1,
      lastAt: iso(BASE - 10 * 60_000),
      lastReason: "rate limit exhausted",
    },
  });
});
