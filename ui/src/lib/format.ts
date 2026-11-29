// Formatação de textos e números para a tela. Funções puras; valor inválido vira "—", nunca
// NaN, undefined ou Infinity.
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";

const DASH = "—";

// PERF: formatadores criados uma vez por idioma na carga do módulo; `Intl.NumberFormat` é caro
// para instanciar por chamada.
const INT_FMT: Record<Language, Intl.NumberFormat> = {
  en: new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 }),
  "pt-BR": new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 0 }),
};

const DEC2_FMT: Record<Language, Intl.NumberFormat> = {
  en: new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }),
  "pt-BR": new Intl.NumberFormat("pt-BR", { minimumFractionDigits: 2, maximumFractionDigits: 2 }),
};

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
export function unblockHeadline(prerequisite: string, name: string, lang: Language = "en"): string {
  const g = messages(lang).fleet.goal;
  const n = escapeRe(name);
  const level = new RegExp(`^${n} to level (\\d+)$`).exec(prerequisite);
  if (level) return g.reachLevel(level[1]);
  const skill = new RegExp(`^${n} (\\S+) to level (\\d+)$`).exec(prerequisite);
  if (skill) return g.trainSkill(readable(skill[1]), skill[2]);
  const gear = new RegExp(`^Gear for ${n} against (\\S+)$`).exec(prerequisite);
  if (gear) return g.gearAgainst(readable(gear[1]));
  return readable(prerequisite);
}

/** As duas maiores unidades, truncando: "45s" / "45 s" · "12m" / "12 min" · "19h 50m" / "19 h 50 min". */
export function duration(seconds: number, lang: Language = "en"): string {
  if (!Number.isFinite(seconds)) return DASH;
  const s = Math.max(0, Math.floor(seconds));
  const pt = lang === "pt-BR";
  if (s < 60) return pt ? `${s} s` : `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return pt ? `${m} min` : `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return pt ? `${h} h ${m % 60} min` : `${h}h ${m % 60}m`;
  return pt ? `${Math.floor(h / 24)} d ${h % 24} h` : `${Math.floor(h / 24)}d ${h % 24}h`;
}

/** Duas casas; uma taxa minúscula mas positiva não vira "0.00", que pareceria parada. */
export function pointsPerHour(v: number, lang: Language = "en"): string {
  if (!Number.isFinite(v)) return DASH;
  if (v <= 0) return "0";
  if (v < 0.01) return lang === "pt-BR" ? "<0,01" : "<0.01";
  return DEC2_FMT[lang].format(v);
}

export function integer(n: number, lang: Language = "en"): string {
  return Number.isFinite(n) ? INT_FMT[lang].format(Math.round(n)) : DASH;
}
