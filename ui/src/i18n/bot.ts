// Tradução das frases que chegam prontas do bot (`src/telemetry/convert.rs`) e dos papéis de
// personagem (`src/brain/profile.rs`). Nomes do jogo (itens, monstros, recursos, slots) ficam em
// inglês — só trocamos sublinhados por espaços via `readable`.
import { humanize, readable } from "@/lib/format";
import type { Language } from "./types";

const EXACT_PT: Record<string, string> = {
  Gather: "Coletar",
  Rest: "Descansar",
  Fight: "Lutar",
  "Deposit all": "Depositar tudo",
  "Accept task": "Aceitar tarefa",
  "Cancel task": "Cancelar tarefa",
  "Complete task": "Concluir tarefa",
  "Do tasks": "Fazer tarefas",
  "Level up": "Subir de nível",
  Done: "Concluído",
  Unblock: "Destravar",
};

type Rule = [RegExp, (...groups: string[]) => string];

// Ordem importa: formatos específicos (ex.: "Withdraw 500 gold", "Craft and recycle X",
// "Buy 2× X from NPC") precisam vir antes dos genéricos correspondentes.
// PERF: regras compiladas uma vez na carga do módulo; no máximo ~24 testes por frase curta.
const RULES_PT: readonly Rule[] = [
  [/^Move to \((.+)\)$/, (coords) => `Ir para (${coords})`],
  [/^Deposit all but (.+)$/, (items) => `Depositar tudo menos ${readable(items)}`],
  [/^Withdraw (\d+) gold$/, (qty) => `Sacar ${qty} de ouro`],
  [/^Withdraw (.+)$/, (items) => `Sacar ${readable(items)}`],
  [/^Equip (\d+×) (\S+) \(([^)]+)\)$/, (qty, code, slot) => `Equipar ${qty} ${readable(code)} (${slot})`],
  [/^Equip (\S+) \(([^)]+)\)$/, (code, slot) => `Equipar ${readable(code)} (${slot})`],
  [/^Unequip (\S+)$/, (slot) => `Desequipar ${slot}`],
  [/^Trade (\d+×) (.+)$/, (qty, code) => `Entregar ${qty} ${readable(code)}`],
  [/^Buy (\d+×) from GE order (\S+)$/, (qty, id) => `Comprar ${qty} da ordem ${id} do GE`],
  [/^Sell (\d+×) (\S+) on GE at (\d+)$/, (qty, code, price) => `Vender ${qty} ${readable(code)} no GE por ${price}`],
  [/^Cancel GE order (\S+)$/, (id) => `Cancelar ordem ${id} do GE`],
  [/^Buy (\d+×) (.+) from NPC$/, (qty, code) => `Comprar ${qty} ${readable(code)} do NPC`],
  [/^Sell (\d+×) (.+) to NPC$/, (qty, code) => `Vender ${qty} ${readable(code)} ao NPC`],
  [/^Buy (.+) from (.+)$/, (item, npc) => `Comprar ${readable(item)} de ${readable(npc)}`],
  [/^Sell (.+) to (.+)$/, (item, npc) => `Vender ${readable(item)} para ${readable(npc)}`],
  [/^Use (\d+×) (.+)$/, (qty, code) => `Usar ${qty} ${readable(code)}`],
  [/^Use (.+)$/, (item) => `Usar ${readable(item)}`],
  [/^Recycle (\d+×) (.+)$/, (qty, code) => `Reciclar ${qty} ${readable(code)}`],
  [/^Craft and recycle (.+)$/, (item) => `Fabricar e reciclar ${readable(item)}`],
  [/^Craft (.+)$/, (code) => `Fabricar ${readable(code)}`],
  [/^Kill (.+)$/, (monster) => `Derrotar ${readable(monster)}`],
  [/^Farm (.+) from (.+)$/, (item, monster) => `Farmar ${readable(item)} de ${readable(monster)}`],
  [/^Gather (.+) at (.+)$/, (item, resource) => `Coletar ${readable(item)} em ${readable(resource)}`],
  [/^Gather (.+)$/, (item) => `Coletar ${readable(item)}`],
];

function translatePart(part: string, lang: Language): string {
  if (part === "") return "";
  if (lang === "en") return readable(part);
  const exact = EXACT_PT[part];
  if (exact !== undefined) return exact;
  for (const [pattern, format] of RULES_PT) {
    const match = pattern.exec(part);
    if (match) return format(...match.slice(1));
  }
  return readable(part);
}

const TRAILING_MORE = /^(.+)(\s+\+\d+)$/;

/**
 * Traduz uma frase de passo ou trabalho vinda do bot. Aceita também rótulos agrupados da linha do
 * tempo ("Gather · Craft copper_bar · Deposit all +2"), traduzindo cada parte separadamente.
 */
export function translateBot(raw: string, lang: Language): string {
  if (raw === "") return "";
  if (!raw.includes(" · ")) return translatePart(raw, lang);
  const parts = raw.split(" · ");
  return parts
    .map((part, i) => {
      if (i === parts.length - 1) {
        const more = TRAILING_MORE.exec(part);
        if (more) return `${translatePart(more[1], lang)}${more[2]}`;
      }
      return translatePart(part, lang);
    })
    .join(" · ");
}

const ROLES: Record<string, Record<Language, string>> = {
  fighter: { en: "Fighter", "pt-BR": "Lutador" },
  miner: { en: "Miner", "pt-BR": "Minerador" },
  woodcutter: { en: "Woodcutter", "pt-BR": "Lenhador" },
  crafter: { en: "Crafter", "pt-BR": "Artesão" },
  generalist: { en: "Generalist", "pt-BR": "Generalista" },
  gatherer: { en: "Gatherer", "pt-BR": "Coletor" },
};

/** Traduz o papel do personagem; papéis desconhecidos passam humanizados. */
export function translateRole(role: string, lang: Language): string {
  const known = ROLES[role.trim().toLowerCase()];
  return known ? known[lang] : humanize(role);
}
