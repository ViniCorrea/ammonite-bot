// Tela de Histórico: o que o bot gravou (XP, níveis, erros, drops) mais o ouro do registro de
// economia, por período e personagem.
import { AlertTriangle } from "lucide-react";
import { type JSX, useState } from "react";
import type { HistoryRange } from "@/connection/history";
import { useHistory } from "@/hooks/useHistory";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { useI18n } from "@/i18n";
import { integer } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { HistoryDetails } from "@/protocol/HistoryDetails";
import type { HistoryView } from "@/protocol/HistoryView";
import { useBot } from "@/state/store";
import { Empty } from "./economy/parts";
import { DropsPanel } from "./history/DropsPanel";
import { ErrorsPanel } from "./history/ErrorsPanel";
import { GoldPanel } from "./history/GoldPanel";
import { LevelsPanel } from "./history/LevelsPanel";
import { SELECT } from "./history/select";
import { XpPanel } from "./history/XpPanel";

const RANGES: HistoryRange[] = ["24h", "7d", "season"];

export function History(): JSX.Element | null {
  const data = useBot((s) => s.data);
  const live = useBot((s) => s.conn.phase === "live");
  const offset = useBot((s) => s.clockOffsetMs);
  const { t } = useI18n();
  const reduced = useReducedMotionPref();
  const [range, setRange] = useState<HistoryRange>("24h");
  const [character, setCharacter] = useState<string | null>(null);
  const history = useHistory(range, character);
  const now = useNow(30_000, live);

  if (!data) return null;
  const view = history.data;

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-[1440px] flex-col gap-4 p-4">
        <header className="flex flex-wrap items-center gap-3">
          <h1 className="mr-auto text-[15px] font-semibold text-foreground">{t.workspaces.history}</h1>
          <div role="group" aria-label={t.history.rangeAria} className="flex rounded-lg border border-border p-0.5 text-[12px]">
            {RANGES.map((r) => (
              <button
                key={r}
                type="button"
                aria-pressed={range === r}
                onClick={() => setRange(r)}
                className={cn(
                  "rounded-md px-2.5 py-1 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring",
                  range === r ? "bg-white/[0.07] text-foreground" : "text-muted-foreground hover:text-foreground",
                )}
              >
                {t.history.range[r]}
              </button>
            ))}
          </div>
          <select
            aria-label={t.history.characterAria}
            value={character ?? ""}
            onChange={(e) => setCharacter(e.target.value === "" ? null : e.target.value)}
            className={SELECT}
          >
            <option value="">{t.history.allCharacters}</option>
            {data.characters.map((c) => (
              <option key={c.name} value={c.name}>
                {c.name}
              </option>
            ))}
          </select>
        </header>

        {view && <Warning details={view.details} />}
        {history.error && (
          <p role="status" className="text-[12.5px] text-status-warning">
            {t.history.refreshFailed}
          </p>
        )}

        {view === null ? (
          history.loading && <Empty text={t.history.loading} />
        ) : view.details.status === "unavailable" ? null : isEmpty(view) ? (
          <Empty text={t.history.empty} />
        ) : (
          <>
            <XpPanel view={view} animate={!reduced} />
            <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-2">
              <GoldPanel economy={data.economy} range={range} now={now + offset} filtered={character !== null} />
              <LevelsPanel view={view} />
            </div>
            <ErrorsPanel view={view} animate={!reduced} />
            <DropsPanel view={view} />
          </>
        )}
      </div>
    </div>
  );
}

const isEmpty = (v: HistoryView) => [v.xp, v.errors, v.levels, v.events, v.drops].every((s) => s.length === 0);

// Banco que não abriu ou perdeu registros: o que está na tela não é a história toda.
function Warning({ details }: { details: HistoryDetails }) {
  const { lang, t } = useI18n();
  if (details.status === "ok" && details.dropped === 0) return null;
  const title =
    details.status === "unavailable"
      ? t.history.unavailable
      : details.dropped > 0
        ? t.history.incomplete(integer(details.dropped, lang))
        : t.history.writeFailing;
  return (
    <div className="flex items-start gap-2.5 rounded-xl border border-status-warning/40 bg-status-warning/10 px-4 py-3 text-[12.5px]">
      <AlertTriangle aria-hidden className="mt-0.5 size-4 shrink-0 text-status-warning" />
      <div className="min-w-0">
        <p className="font-medium text-foreground">{title}</p>
        {details.last_error !== null && (
          <p data-selectable className="break-words text-muted-foreground">
            {details.last_error}
          </p>
        )}
      </div>
    </div>
  );
}
