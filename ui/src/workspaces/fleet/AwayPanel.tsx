// "Enquanto você esteve fora": o que mudou desde a última vez que alguém olhou, até ser dispensado.
import { History } from "lucide-react";
import { useId } from "react";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { awaySummary } from "@/lib/away";
import { humanize, integer, readable } from "@/lib/format";
import { useAway } from "@/state/away";
import { useBot } from "@/state/store";
import { shortTime } from "../economy/parts";

export function AwayPanel() {
  const from = useAway((s) => s.from);
  const dismiss = useAway((s) => s.dismiss);
  const data = useBot((s) => s.data);
  const { lang, t } = useI18n();
  const id = useId();
  const summary = from && data ? awaySummary(from, data) : null;
  if (!summary) return null;

  const a = t.away;
  const signed = (n: number) => `${n > 0 ? "+" : "−"}${integer(Math.abs(n), lang)}`;
  const lines = [
    summary.points > 0 && a.points(signed(summary.points)),
    summary.achievements.length > 0 && a.achievements(summary.achievements.map(humanize).join(", ")),
    summary.gold !== null && summary.gold !== 0 && a.gold(signed(summary.gold)),
    summary.sales.count > 0 && a.sales(summary.sales.count, integer(summary.sales.total, lang)),
    ...summary.levels.map((l) =>
      l.skill === null ? a.level(l.name, l.from, l.to) : a.skill(l.name, readable(l.skill), l.from, l.to),
    ),
    summary.trips > 0 && a.trips(summary.trips),
  ].filter((line): line is string => typeof line === "string");

  return (
    <section aria-labelledby={id} className="rounded-xl border border-primary/30 bg-primary/[0.06] px-4 py-3">
      <header className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <History aria-hidden className="size-4 text-primary" />
        <h2 id={id} className="text-[13px] font-medium">
          {a.title}
        </h2>
        <span className="text-[12px] text-muted-foreground tabular-nums">
          {a.since(shortTime(new Date(summary.since).toISOString(), lang))}
        </span>
        <Button size="sm" variant="ghost" className="ml-auto h-7 px-2 text-[12px]" onClick={dismiss}>
          {a.dismiss}
        </Button>
      </header>
      {lines.length === 0 ? (
        <p className="mt-1.5 text-[12.5px] text-muted-foreground">{a.nothing}</p>
      ) : (
        <ul className="mt-1.5 grid grid-cols-[repeat(auto-fill,minmax(240px,1fr))] gap-x-4 gap-y-0.5 text-[12.5px] tabular-nums">
          {lines.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      )}
    </section>
  );
}
