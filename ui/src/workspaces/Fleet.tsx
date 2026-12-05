// Tela inicial: os indicadores da conta, um cartão por personagem e a última hora. A Fleet só monta com dados
// (a casca mostra "conectando" antes), mas tolera `data` nulo para não quebrar num reset.
import { LoaderCircle, Play } from "lucide-react";
import { motion } from "motion/react";
import { useCallback, useEffect, useRef } from "react";
import { Kbd } from "@/components/shell/bits";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import type { BotEndReason } from "@/protocol/BotEndReason";
import { runSteeringCommand, useSteering } from "@/state/steering";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { AttentionPanel } from "./fleet/AttentionPanel";
import { AwayPanel } from "./fleet/AwayPanel";
import { CharacterCard } from "./fleet/CharacterCard";
import { KpiTiles } from "./fleet/KpiTiles";
import { TimelinePanel } from "./fleet/TimelinePanel";

const GRID = { shown: { transition: { staggerChildren: 0.045, delayChildren: 0.04 } } };

export function Fleet() {
  const data = useBot((s) => s.data);
  const live = useBot((s) => s.conn.phase === "live");
  const clockOffsetMs = useBot((s) => s.clockOffsetMs);
  const focused = useSettings((s) => s.focusedCharacter);
  const focusCharacter = useSettings((s) => s.focusCharacter);
  const focusRequest = useSettings((s) => s.focusRequest);
  const openCharacter = useSettings((s) => s.openCharacter);
  const { t } = useI18n();
  const cards = useRef(new Map<string, HTMLElement>());
  const grid = useRef<HTMLDivElement>(null);

  const characters = data?.characters ?? [];
  const names = characters.map((c) => c.name);
  const nameKey = names.join("\n");
  // Roving tabindex: um só cartão entra na ordem do Tab, o em foco ou o primeiro.
  const tabbable = focused !== null && names.includes(focused) ? focused : names[0];

  // O personagem em foco na loja (paleta, outra tela) recebe o foco do teclado. Também ao montar:
  // a paleta pode trocar de tela e escolher o personagem no mesmo gesto.
  useEffect(() => {
    if (focused === null) return;
    const el = cards.current.get(focused);
    if (el && document.activeElement !== el) el.focus();
    // `focusRequest` refaz o efeito num pedido repetido para o mesmo personagem.
  }, [focused, focusRequest, nameKey]);

  // PERF: callbacks estáveis, senão o `memo` dos cartões não segura nada.
  const onFocus = useCallback((name: string) => focusCharacter(name), [focusCharacter]);
  const register = useCallback((name: string, el: HTMLElement | null) => {
    if (el) cards.current.set(name, el);
    else cards.current.delete(name);
  }, []);

  const onKeyDown = (e: React.KeyboardEvent) => {
    const at = names.indexOf((e.target as HTMLElement).dataset?.characterCard ?? "");
    if (at === -1 || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "Enter") {
      e.preventDefault();
      openCharacter(names[at]);
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      focusCharacter(null);
      (e.target as HTMLElement).blur();
      return;
    }
    // Colunas reais da grade (muda com a largura); sem CSS aplicado (testes), uma por linha.
    const template = grid.current ? getComputedStyle(grid.current).gridTemplateColumns : "";
    const cols = Math.max(1, template.split(" ").filter(Boolean).length);
    const next: Record<string, number> = {
      ArrowLeft: at - 1,
      ArrowRight: at + 1,
      ArrowUp: at - cols,
      ArrowDown: at + cols,
      Home: 0,
      End: names.length - 1,
    };
    if (!(e.key in next)) return;
    e.preventDefault();
    const to = next[e.key];
    if (to < 0 || to >= names.length) return;
    cards.current.get(names[to])?.focus();
  };

  if (!data) return null;

  return (
    <div className="h-full overflow-y-auto">
      <div className="flex min-h-full flex-col gap-6 px-6 pt-5 pb-6">
        {data.bot.state === "stopped" && <StoppedBanner ended={data.bot.ended} />}
        <AttentionPanel />
        <AwayPanel />
        <KpiTiles data={data} />

        <section aria-labelledby="fleet-characters" className="flex flex-col gap-3">
          <div className="flex items-baseline justify-between gap-4">
            <h2 id="fleet-characters" className="flex items-baseline gap-2 text-[13px] font-medium text-foreground">
              {t.fleet.characters}
              <span className="text-[12px] font-normal text-muted-foreground tabular-nums">{characters.length}</span>
            </h2>
            <span aria-hidden className="hidden items-center gap-1.5 text-[11px] text-muted-foreground min-[900px]:flex">
              <Kbd>←</Kbd>
              <Kbd>→</Kbd>
              <span className="mr-2">{t.fleet.hintMove}</span>
              <Kbd>Esc</Kbd>
              <span>{t.fleet.hintClear}</span>
            </span>
          </div>
          <motion.div
            ref={grid}
            role="group"
            aria-label={t.fleet.characters}
            onKeyDown={onKeyDown}
            initial="hidden"
            animate="shown"
            variants={GRID}
            className="grid grid-cols-[repeat(auto-fit,minmax(190px,1fr))] gap-3"
          >
            {characters.map((c) => (
              <CharacterCard
                key={c.name}
                c={c}
                anchor={data.cooldowns[c.name]}
                live={live}
                clockOffsetMs={clockOffsetMs}
                focused={focused === c.name}
                tabbable={tabbable === c.name}
                register={register}
                onFocus={onFocus}
                onOpen={openCharacter}
              />
            ))}
          </motion.div>
        </section>

        {/* Ocupa a altura que sobra; numa janela baixa tem altura mínima e o painel rola. */}
        <TimelinePanel />
      </div>
    </div>
  );
}

/** Frota parada: o que houve (se acabou sozinha) e o botão para partir. */
function StoppedBanner({ ended }: { ended: BotEndReason | null }) {
  const live = useBot((s) => s.conn.phase === "live");
  const pending = useSteering((s) => s.pending.bot === true);
  const { t } = useI18n();
  return (
    <section className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-3">
      <div>
        <p className="text-[14px] font-medium text-foreground">{t.bot.stoppedHeadline}</p>
        {ended && <p className="mt-0.5 text-[12px] text-status-warning">{t.bot.ended[ended]}</p>}
      </div>
      <Button
        disabled={!live || pending}
        aria-busy={pending || undefined}
        onClick={() => void runSteeringCommand({ type: "start" })}
      >
        {pending ? <LoaderCircle aria-hidden className="animate-spin" /> : <Play aria-hidden />}
        {t.bot.startBot}
      </Button>
    </section>
  );
}
