// Peças pequenas repetidas na casca: tecla de atalho e ponto de estado da conexão.
import { cn } from "@/lib/utils";
import type { ConnState } from "@/state/types";

export function Kbd({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <kbd
      className={cn(
        "inline-flex h-[18px] min-w-[18px] items-center justify-center gap-0.5 rounded-[5px] border border-white/10 bg-white/[0.04] px-1 font-sans text-[10.5px] leading-none font-medium text-muted-foreground",
        className,
      )}
    >
      {children}
    </kbd>
  );
}

const DOT: Record<ConnState["phase"], string> = {
  live: "bg-status-good",
  connecting: "bg-status-warning",
  down: "bg-status-critical",
  incompatible: "bg-status-serious",
};

/** Só cor: quem usa sempre põe o texto do estado ao lado ou no rótulo acessível. */
export function ConnDot({ phase, className }: { phase: ConnState["phase"]; className?: string }) {
  return (
    <span aria-hidden className={cn("relative inline-flex size-2 shrink-0", className)}>
      {phase === "connecting" && (
        <span className={cn("absolute inset-0 animate-ping rounded-full opacity-60", DOT[phase])} />
      )}
      <span
        className={cn(
          "relative inline-flex size-2 rounded-full",
          DOT[phase],
          phase === "live" && "shadow-[0_0_0_3px_color-mix(in_oklch,var(--color-status-good)_18%,transparent)]",
        )}
      />
    </span>
  );
}
