// Prepara a resposta de `/api/history` para os gráficos. Funções puras.
import type { DropRow } from "@/protocol/DropRow";
import type { HistoryView } from "@/protocol/HistoryView";

const TOP_CODES = 4;

/** Início de cada intervalo entre `from` e `to`, alinhado no fuso pedido (como o bot soma). */
export function buckets(v: HistoryView): number[] {
  const { from, to, bucket_ms: width, tz_offset_ms: tz } = v;
  const out: number[] = [];
  for (let t = Math.floor((from + tz) / width) * width - tz; t <= to; t += width) out.push(t);
  return out;
}

const byName = <T extends { character: string }>(a: T, b: T) => a.character.localeCompare(b.character);

/** XP por personagem; o intervalo sem XP vale 0, para a linha não atravessar o vazio. */
export function xpByCharacter(v: HistoryView): { character: string; total: number; points: { t: number; xp: number }[] }[] {
  const times = buckets(v);
  const all = new Map<string, Map<number, number>>();
  for (const { t, character, xp } of v.xp) {
    const mine = all.get(character) ?? new Map<number, number>();
    all.set(character, mine.set(t, (mine.get(t) ?? 0) + xp));
  }
  return [...all]
    .map(([character, mine]) => ({
      character,
      total: [...mine.values()].reduce((a, b) => a + b, 0),
      points: times.map((t) => ({ t, xp: mine.get(t) ?? 0 })),
    }))
    .sort(byName);
}

/** Teto "redondo" de um eixo, para as marcas não saírem quebradas. */
export function niceCeil(value: number): number {
  if (value <= 1) return 1;
  const unit = 10 ** Math.floor(Math.log10(value));
  return Math.ceil([1, 1.5, 2, 2.5, 5, 7.5, 10].map((m) => m * unit).find((n) => n >= value)!);
}

const codeKey = (code: number | null) => (code === null ? "?" : String(code));

/** Erros por intervalo: os 4 códigos de maior total (em ordem numérica) e o resto em "other". */
export function errorStack(v: HistoryView): { keys: string[]; points: Array<{ t: number } & Record<string, number>> } {
  const totals = new Map<string, number>();
  for (const e of v.errors) totals.set(codeKey(e.code), (totals.get(codeKey(e.code)) ?? 0) + e.count);
  const ranked = [...totals].sort((a, b) => b[1] - a[1]).map(([key]) => key);
  // "?" não é número: vai depois dos códigos.
  const top = ranked.slice(0, TOP_CODES).sort((a, b) => (Number(a) || Infinity) - (Number(b) || Infinity));
  const keys = ranked.length > TOP_CODES ? [...top, "other"] : top;
  const points = buckets(v).map((t) => {
    const point = { t } as { t: number } & Record<string, number>;
    for (const key of keys) point[key] = 0;
    return point;
  });
  const at = new Map(points.map((p) => [p.t, p]));
  for (const e of v.errors) {
    const point = at.get(e.t);
    const key = codeKey(e.code);
    if (point) point[top.includes(key) ? key : "other"] += e.count;
  }
  return { keys, points };
}

/** Degraus de nível de uma skill ("" = personagem), estendidos até o fim do período. */
export function levelSteps(v: HistoryView, skill: string): { character: string; points: { t: number; level: number }[] }[] {
  const all = new Map<string, { t: number; level: number }[]>();
  // A ordem é a de gravação, como o bot mandou: o relógio pode ter voltado no meio.
  for (const p of v.levels) {
    if (p.skill !== skill) continue;
    const mine = all.get(p.character) ?? [];
    mine.push({ t: p.t, level: p.level });
    all.set(p.character, mine);
  }
  return [...all]
    .map(([character, points]) => {
      const last = points[points.length - 1];
      return { character, points: last.t < v.to ? [...points, { t: v.to, level: last.level }] : points };
    })
    .sort(byName);
}

/** Drops com a taxa por ação (`null` sem ações contadas), do mais frequente ao menos. */
export function dropRows(v: HistoryView): Array<DropRow & { rate: number | null }> {
  return v.drops
    .map((d) => ({ ...d, rate: d.actions > 0 ? d.quantity / d.actions : null }))
    .sort((a, b) => b.quantity - a.quantity || a.code.localeCompare(b.code));
}
