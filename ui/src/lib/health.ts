// Transformações puras dos dados de telemetria de Saúde: cota de taxa, latência, erros por código
// na última hora e resumo de disparos do circuit-breaker por personagem.
import { clockTime } from "@/lib/status";
import type { CircuitBreakerTrip } from "@/protocol/CircuitBreakerTrip";
import type { HealthSample } from "@/protocol/HealthSample";
import type { RateView } from "@/protocol/RateView";
import type { FeedEvent } from "@/state/types";

export type RatePoint = {
  ts: number;
  label: string;
  actionLeftPct: number | null;
  dataLeftPct: number | null;
  actionUsed: number | null;
  actionLimit: number | null;
  dataUsed: number | null;
  dataLimit: number | null;
};

export type LatencyPoint = { ts: number; label: string; latencyMs: number };

export type LatencyStats = {
  current: number | null;
  avg: number | null;
  p95: number | null;
  max: number | null;
};

export type ErrorBucketPoint = { ts: number; label: string; total: number; [code: string]: number | string };

export type CharTripSummary = { count: number; lastAt: string; lastReason: string };

const DEFAULT_BUCKET_MS = 5 * 60_000;
const DEFAULT_WINDOW_MS = 60 * 60_000;

function readBucket(
  rate: RateView[],
  name: string,
): { leftPct: number | null; used: number | null; limit: number | null } {
  const entry = rate.find((r) => r.bucket === name);
  if (!entry || !(entry.limit > 0) || !Number.isFinite(entry.used) || !Number.isFinite(entry.limit)) {
    return { leftPct: null, used: null, limit: null };
  }
  const leftPct = Math.min(100, Math.max(0, (1 - entry.used / entry.limit) * 100));
  return { leftPct, used: entry.used, limit: entry.limit };
}

/** Converte as amostras periódicas em série de sobra percentual dos baldes `"action"` e `"data"`. */
// PERF: no máximo algumas centenas de amostras na janela retida pelo bot; varredura linear simples.
export function rateSeries(samples: HealthSample[]): RatePoint[] {
  const points: RatePoint[] = [];
  for (const sample of samples) {
    const ts = Date.parse(sample.at);
    if (!Number.isFinite(ts)) continue;
    const action = readBucket(sample.rate, "action");
    const data = readBucket(sample.rate, "data");
    points.push({
      ts,
      label: clockTime(ts),
      actionLeftPct: action.leftPct,
      dataLeftPct: data.leftPct,
      actionUsed: action.used,
      actionLimit: action.limit,
      dataUsed: data.used,
      dataLimit: data.limit,
    });
  }
  return points;
}

/** Extrai pontos finitos de latência e calcula estatísticas (`current`, `avg`, `p95`, `max`). */
// PERF: ordena uma cópia numérica apenas para o p95/máximo; amostra pequena (~120–360 pontos).
export function latencySeries(samples: HealthSample[]): { points: LatencyPoint[]; stats: LatencyStats } {
  const points: LatencyPoint[] = [];
  const values: number[] = [];
  let sum = 0;

  for (const sample of samples) {
    const ts = Date.parse(sample.at);
    const ms = sample.latency_ms;
    if (!Number.isFinite(ts) || ms === null || !Number.isFinite(ms) || ms < 0) continue;
    points.push({ ts, label: clockTime(ts), latencyMs: ms });
    values.push(ms);
    sum += ms;
  }

  if (points.length === 0) {
    return {
      points: [],
      stats: { current: null, avg: null, p95: null, max: null },
    };
  }

  const sorted = values.slice().sort((a, b) => a - b);
  const p95Idx = Math.min(sorted.length - 1, Math.ceil(0.95 * sorted.length) - 1);

  return {
    points,
    stats: {
      current: points[points.length - 1].latencyMs,
      avg: sum / points.length,
      p95: sorted[p95Idx],
      max: sorted[sorted.length - 1],
    },
  };
}

/**
 * Agrupa falhas de `StepFinished` com `error_code` em intervalos fixos (padrão: 12 baldes de 5 min
 * cobrindo a última hora até `nowBotMs`).
 */
// PERF: varre o feed inteiro uma vez (até 20 mil eventos); memoizar no componente por `feed` e balde.
export function errorSeries(
  feed: FeedEvent[],
  nowBotMs: number,
  bucketMs = DEFAULT_BUCKET_MS,
  windowMs = DEFAULT_WINDOW_MS,
): { points: ErrorBucketPoint[]; codes: number[] } {
  if (!Number.isFinite(nowBotMs) || !(bucketMs > 0) || !(windowMs > 0)) {
    return { points: [], codes: [] };
  }

  const bucketCount = Math.max(1, Math.ceil(windowMs / bucketMs));
  const windowStart = nowBotMs - bucketCount * bucketMs;
  const countsPerBucket: Map<number, number>[] = Array.from({ length: bucketCount }, () => new Map());
  const totals = new Array<number>(bucketCount).fill(0);
  const codeSet = new Set<number>();

  for (const ev of feed) {
    const p = ev.payload;
    if (p.kind !== "StepFinished" || p.ok || p.error_code === null || !Number.isFinite(p.error_code)) continue;
    const ts = Date.parse(ev.at);
    if (!Number.isFinite(ts) || ts < windowStart || ts > nowBotMs) continue;
    const rawIdx = Math.floor((ts - windowStart) / bucketMs);
    // Evento exatamente em `nowBotMs` cai no último balde em vez de ficar de fora.
    const idx = Math.min(bucketCount - 1, Math.max(0, rawIdx));
    const code = p.error_code;
    codeSet.add(code);
    totals[idx] += 1;
    countsPerBucket[idx].set(code, (countsPerBucket[idx].get(code) ?? 0) + 1);
  }

  const codes = [...codeSet].sort((a, b) => a - b);
  const points: ErrorBucketPoint[] = [];

  for (let i = 0; i < bucketCount; i++) {
    const ts = windowStart + i * bucketMs;
    const label = bucketMs < 60_000 ? clockTime(ts) : clockTime(ts).slice(0, 5);
    const point: ErrorBucketPoint = { ts, label, total: totals[i] };
    for (const code of codes) {
      point[String(code)] = countsPerBucket[i].get(code) ?? 0;
    }
    points.push(point);
  }

  return { points, codes };
}

/** Agrega a contagem e o disparo mais recente do circuit-breaker para cada personagem. */
export function tripsByCharacter(trips: CircuitBreakerTrip[]): Record<string, CharTripSummary> {
  const out: Record<string, CharTripSummary> = {};
  for (const trip of trips) {
    const existing = out[trip.character];
    if (!existing) {
      out[trip.character] = { count: 1, lastAt: trip.at, lastReason: trip.reason };
      continue;
    }
    existing.count += 1;
    const prevTs = Date.parse(existing.lastAt);
    const curTs = Date.parse(trip.at);
    if (Number.isNaN(prevTs) || (!Number.isNaN(curTs) && curTs >= prevTs)) {
      existing.lastAt = trip.at;
      existing.lastReason = trip.reason;
    }
  }
  return out;
}
