// O que os gráficos do Histórico têm em comum: eixos, instantes e o balão.
import type { ReactNode } from "react";
import type { Language } from "@/i18n";
import { shortTime } from "../economy/parts";

export const AXIS_TICK = { fontSize: 11, fill: "var(--muted-foreground)" };
export const SERIES = "#338ced";
const DAY_MS = 24 * 3_600_000;

// PERF: um formatador por idioma, criado uma vez (`Intl.DateTimeFormat` é caro de instanciar).
const DAY: Record<Language, Intl.DateTimeFormat> = {
  en: new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric" }),
  "pt-BR": new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "2-digit" }),
};

/** Instante no fuso do navegador (o mesmo enviado ao bot). Intervalos de um dia só têm a data. */
export function timeLabel(t: number, bucketMs: number, lang: Language): string {
  return bucketMs >= DAY_MS ? DAY[lang].format(t) : shortTime(new Date(t).toISOString(), lang);
}

export function TooltipBox({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="rounded-lg border border-border bg-popover px-3 py-2 text-[12px] text-popover-foreground shadow-md tabular-nums">
      <div className="mb-1 font-medium text-muted-foreground">{title}</div>
      {children}
    </div>
  );
}
