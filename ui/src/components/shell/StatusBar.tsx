import { FlaskConical } from "lucide-react";
import { useNow } from "@/hooks/useNow";
import { useI18n } from "@/i18n";
import { integer } from "@/lib/format";
import { connLabel, rateLeftPct, uptime } from "@/lib/status";
import { cn } from "@/lib/utils";
import { activeProfile, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { ConnDot } from "./bits";

/** Barra de status. Valor desconhecido some em vez de virar zero. */
export function StatusBar({ demo = false }: { demo?: boolean }) {
  const conn = useBot((s) => s.conn);
  const data = useBot((s) => s.data);
  const offset = useBot((s) => s.clockOffsetMs);
  const profile = useSettings(activeProfile);
  const { lang, t } = useI18n();
  const live = conn.phase === "live";
  // "No ar" conta desde o Start e só com a frota rodando. Em minutos: bater a cada 15 s basta, e
  // só ao vivo (fora do ar ele é omitido: contar sem notícias do bot seria inventar).
  const running = data?.bot.state === "running";
  const now = useNow(15_000, live && running);

  const label = connLabel(conn, data !== null, lang);
  const left = data && rateLeftPct(data.health.rate);
  const latency = data?.health.latency_ms;
  const started = running ? Date.parse(data.bot.since) : NaN;

  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t border-border bg-chrome px-3 text-[11.5px] text-muted-foreground">
      <span className="flex items-center gap-1.5">
        <ConnDot phase={conn.phase} />
        <span className={cn(live ? "text-foreground/85" : "text-foreground")}>{label}</span>
        <span className="text-white/15">·</span>
        <span className="max-w-48 truncate">{profile.name}</span>
      </span>
      {demo && (
        <span className="flex items-center gap-1 rounded-[5px] bg-accent-track px-1.5 py-px text-[10.5px] font-medium text-primary">
          <FlaskConical className="size-3" />
          {t.statusBar.demoData}
        </span>
      )}
      <div className="flex-1" />
      {/* Fora do ar, os números são os últimos conhecidos: apagados e com a dica dizendo isso. */}
      <span
        title={live ? undefined : t.statusBar.lastKnownValues}
        className={cn("flex items-center gap-4 tabular-nums transition-opacity", !live && "opacity-50")}
      >
        {data && <span>{t.statusBar.tick(integer(data.account.tick, lang))}</span>}
        {left !== null && left !== undefined && (
          <span className={cn(left < 10 && "text-status-serious")}>{t.statusBar.hourlyBudget(Math.floor(left))}</span>
        )}
        {latency !== null && latency !== undefined && Number.isFinite(latency) && (
          <span>{t.statusBar.latencyMs(integer(latency, lang))}</span>
        )}
        {live && !Number.isNaN(started) && <span>{t.statusBar.botUp(uptime(now + offset - started, lang))}</span>}
      </span>
    </footer>
  );
}
