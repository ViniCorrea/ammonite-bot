// A tela de Decisões de um personagem: histórico, resumo, cadeia e disputa. Montada com `key`
// por personagem e por snapshot, então a escolha e o pedido recomeçam sozinhos.
import { useEffect, useId, useState } from "react";
import { SplitPane } from "@/components/shell/SplitPane";
import { Button } from "@/components/ui/button";
import { decisionsFetcher } from "@/connection/decisions";
import { translateBot, useI18n } from "@/i18n";
import { clockTime } from "@/lib/status";
import type { DecisionView } from "@/protocol/DecisionView";
import { selectDecision } from "@/state/decisions";
import { activeProfile, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { ChainTree } from "./ChainTree";
import { Contest } from "./Contest";
import { HistoryStrip } from "./HistoryStrip";
import { decisionLabel } from "./labels";

/** Onde as setas ← → já têm dono. */
const OWNS_KEYS = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="menu"], [role="dialog"], [role="radiogroup"]';

const NONE: DecisionView[] = [];

export function DecisionsView({ name }: { name: string }) {
  const { t } = useI18n();
  const profile = useSettings(activeProfile);
  const list = useBot((s) => s.data?.decisions[name]) ?? NONE;
  const [loading, setLoading] = useState<"loading" | "done" | "failed">("loading");
  const [attempt, setAttempt] = useState(0);
  const [held, setHeld] = useState<DecisionView | null>(null);
  const shown = selectDecision(list, held);

  useEffect(() => {
    let cancelled = false;
    const bot = useBot.getState();
    // Antes do pedido: o que chegar por evento enquanto a resposta vem não se perde.
    bot.watchDecisions(name);
    decisionsFetcher()(profile, name).then(
      (fetched) => {
        if (cancelled) return;
        useBot.getState().setDecisions(name, fetched);
        setLoading("done");
      },
      () => {
        if (!cancelled) setLoading("failed");
      },
    );
    return () => {
      cancelled = true;
    };
  }, [name, profile, attempt]);

  const at = shown ? list.findIndex((d) => d.id === shown.id) : -1;
  const step = (by: -1 | 1) => {
    // Em "ao vivo" não há para onde avançar; avançar até a última não religa o "ao vivo".
    if (by === 1 && held === null) return;
    const next = list[at + by];
    if (next) setHeld(next);
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      if (useSettings.getState().paletteOpen) return;
      if (e.target instanceof Element && e.target.closest(OWNS_KEYS)) return;
      e.preventDefault();
      step(e.key === "ArrowLeft" ? -1 : 1);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const retry = () => {
    setLoading("loading");
    setAttempt((a) => a + 1);
  };

  if (!shown) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-4 text-center">
        <p className="text-muted-foreground">
          {loading === "failed" ? t.decisions.failed : loading === "loading" ? t.decisions.loading : t.decisions.empty}
        </p>
        {loading === "failed" && (
          <Button size="sm" variant="outline" onClick={retry}>
            {t.decisions.retry}
          </Button>
        )}
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-col gap-1.5 border-b border-border px-4 py-2">
        <HistoryStrip
          list={list}
          shown={shown}
          following={held === null}
          onSelect={(id) => setHeld(list.find((d) => d.id === id) ?? null)}
          onStep={step}
          onLive={() => setHeld(null)}
        />
        <Summary d={shown} dropped={at === -1} />
        {loading === "failed" && (
          <p role="status" className="flex items-center gap-2 text-[12px] text-status-warning">
            {t.decisions.failed}
            <Button size="sm" variant="outline" onClick={retry}>
              {t.decisions.retry}
            </Button>
          </p>
        )}
      </div>
      <div className="min-h-0 flex-1">
        <SplitPane
          id="decisions"
          label={t.detail.resizeAria}
          defaultPct={50}
          left={
            <Panel title={t.decisions.chain}>
              {shown.chain.length > 0 ? (
                <ChainTree nodes={shown.chain} />
              ) : (
                <p className="text-muted-foreground">
                  {shown.source === "proof" ? t.decisions.noContest : t.decisions.noGoal}
                </p>
              )}
            </Panel>
          }
          right={
            <Panel title={t.decisions.contest}>
              {shown.options.length > 0 ? (
                <Contest options={shown.options} />
              ) : (
                <p className="text-muted-foreground">{t.decisions.noContest}</p>
              )}
            </Panel>
          }
        />
      </div>
    </div>
  );
}

function Summary({ d, dropped }: { d: DecisionView; dropped: boolean }) {
  const { lang, t } = useI18n();
  const pct = (a: number, b: number) => (b > 0 ? `${Math.round((a / b) * 100)}%` : "—");
  const time = Date.parse(d.at);
  const result = d.outcome === null ? t.decisions.running : d.outcome.ok ? `✓ ${t.detail.ok}` : `✗ ${t.detail.failed}`;
  return (
    <div data-testid="decision-summary" className="flex flex-wrap items-baseline gap-x-3 text-[12px]">
      <time className="tabular-nums text-muted-foreground">{Number.isNaN(time) ? "—" : clockTime(time)}</time>
      <span className="font-medium">{decisionLabel(d, t, (l) => translateBot(l, lang))}</span>
      {d.source !== "wait" && (
        <span className={d.outcome && !d.outcome.ok ? "text-status-critical" : "text-muted-foreground"}>{result}</span>
      )}
      {d.outcome?.message && (
        <span data-selectable className="min-w-0 break-words text-status-critical">
          {d.outcome.message}
        </span>
      )}
      {dropped && <span className="text-muted-foreground">({t.decisions.dropped})</span>}
      <span className="ml-auto tabular-nums text-muted-foreground">
        {t.detail.hp} {pct(d.hp, d.max_hp)} · {t.decisions.bag} {pct(d.bag_used, d.bag_max)} · {t.detail.position(d.x, d.y)}
      </span>
    </div>
  );
}

function Panel({ title, children }: { title: string; children: React.ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="p-4">
      <h3 id={id} className="mb-2 text-[12px] font-medium text-muted-foreground">
        {title}
      </h3>
      {children}
    </section>
  );
}
