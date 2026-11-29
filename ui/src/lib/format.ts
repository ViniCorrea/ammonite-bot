// Formatação de textos e números para a tela. Funções puras; valor inválido vira "—", nunca
// NaN, undefined ou Infinity.

const DASH = "—";
const intFmt = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

/** Código do jogo em frase: "art_of_teleportation" → "Art of teleportation". */
export function humanize(code: string): string {
  const text = readable(code).trim();
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Troca sublinhados por espaços. Nunca use em nomes de personagem: o sublinhado faz parte deles. */
export function readable(text: string): string {
  return text.replaceAll("_", " ");
}

const escapeRe = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * O pré-requisito do bot em linguagem de tarefa. O bot escreve três formatos:
 * "{nome} to level {n}", "{nome} {skill} to level {n}" e "Gear for {nome} against {monstro}".
 */
// PERF: monta três regex por chamada (o nome muda); um cache por nome evitaria isso, mas são
// cinco cartões redesenhados poucas vezes por cooldown.
export function unblockHeadline(prerequisite: string, name: string): string {
  const n = escapeRe(name);
  const level = new RegExp(`^${n} to level (\\d+)$`).exec(prerequisite);
  if (level) return `Reach level ${level[1]}`;
  const skill = new RegExp(`^${n} (\\S+) to level (\\d+)$`).exec(prerequisite);
  if (skill) return `Train ${readable(skill[1])} to level ${skill[2]}`;
  const gear = new RegExp(`^Gear for ${n} against (\\S+)$`).exec(prerequisite);
  if (gear) return `Gear up to beat ${readable(gear[1])}`;
  return readable(prerequisite);
}

/** As duas maiores unidades, truncando: "45s" · "12m" · "19h 50m" · "7d 7h". */
export function duration(seconds: number): string {
  if (!Number.isFinite(seconds)) return DASH;
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${m % 60}m`;
  return `${Math.floor(h / 24)}d ${h % 24}h`;
}

/** Duas casas; uma taxa minúscula mas positiva não vira "0.00", que pareceria parada. */
export function pointsPerHour(v: number): string {
  if (!Number.isFinite(v)) return DASH;
  if (v <= 0) return "0";
  if (v < 0.01) return "<0.01";
  return v.toFixed(2);
}

export function integer(n: number): string {
  return Number.isFinite(n) ? intFmt.format(Math.round(n)) : DASH;
}
