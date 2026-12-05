// A faixa do histórico: uma barra por decisão. Tab entra uma vez só (a barra escolhida); as setas
// ←/→ são da tela de Decisões.
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useEffect, useRef } from "react";
import { Button } from "@/components/ui/button";
import { translateBot, useI18n } from "@/i18n";
import { clockTime } from "@/lib/status";
import type { DecisionView } from "@/protocol/DecisionView";
import { decisionLabel } from "./labels";

// Altura além da cor: falha e espera se distinguem sem depender de ver vermelho.
const look = (d: DecisionView) =>
  d.source === "wait"
    ? "h-2 bg-muted-foreground/50"
    : d.outcome === null
      ? "h-5 bg-primary"
      : d.outcome.ok
        ? "h-4 bg-status-good/70"
        : "h-6 bg-status-critical";

type Props = {
  list: DecisionView[];
  shown: DecisionView;
  following: boolean;
  onSelect(id: number): void;
  onStep(by: -1 | 1): void;
  onLive(): void;
};

// PERF: até 100 botões refeitos a cada decisão nova (uma por cooldown).
export function HistoryStrip({ list, shown, following, onSelect, onStep, onLive }: Props) {
  const { lang, t } = useI18n();
  const strip = useRef<HTMLDivElement>(null);
  // Com o foco dentro da faixa, ele acompanha a barra escolhida.
  useEffect(() => {
    if (strip.current?.contains(document.activeElement)) {
      strip.current.querySelector<HTMLButtonElement>('[aria-current="true"]')?.focus();
    }
  }, [shown.id]);

  return (
    <div className="flex items-center gap-2">
      <Button size="sm" variant="ghost" aria-label={t.decisions.older} onClick={() => onStep(-1)}>
        <ChevronLeft />
      </Button>
      <div ref={strip} role="group" aria-label={t.decisions.historyAria} className="flex h-7 min-w-0 flex-1 items-end gap-px">
        {list.map((d, i) => {
          const current = d.id === shown.id;
          const result = d.outcome === null ? t.decisions.running : d.outcome.ok ? t.detail.ok : t.detail.failed;
          const name = `${clockTime(Date.parse(d.at))} · ${decisionLabel(d, t, (l) => translateBot(l, lang))} · ${result}`;
          return (
            <button
              key={d.id}
              type="button"
              aria-label={name}
              title={name}
              aria-current={current ? "true" : undefined}
              // A inspecionada pode ter saído do histórico: aí o Tab entra pela mais antiga.
              tabIndex={current || (i === 0 && !list.some((x) => x.id === shown.id)) ? 0 : -1}
              onClick={() => onSelect(d.id)}
              className="flex h-full max-w-3 min-w-0 flex-1 items-end rounded-[2px] focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring"
            >
              <span className={`w-full rounded-[1px] ${look(d)} ${current ? "ring-2 ring-foreground" : ""}`} />
            </button>
          );
        })}
      </div>
      <Button size="sm" variant="ghost" aria-label={t.decisions.newer} onClick={() => onStep(1)}>
        <ChevronRight />
      </Button>
      <Button size="sm" variant={following ? "default" : "outline"} aria-pressed={following} onClick={onLive}>
        {t.decisions.live}
      </Button>
    </div>
  );
}
