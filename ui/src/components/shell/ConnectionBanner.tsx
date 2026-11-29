import { CloudOff, LoaderCircle, RotateCw } from "lucide-react";
import { motion } from "motion/react";
import { Button } from "@/components/ui/button";
import { useNow } from "@/hooks/useNow";
import { clockTime, failMessage, secondsUntil } from "@/lib/status";
import { activeProfile, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

/** Aviso sobre a tela com dados velhos: desde quando, por quê e quando tenta de novo. */
export function ConnectionBanner({ reconnectNow }: { reconnectNow(): void }) {
  const conn = useBot((s) => s.conn);
  const staleSince = useBot((s) => s.staleSince);
  const url = useSettings((s) => activeProfile(s).url);
  const now = useNow(1_000);

  const retryIn = conn.phase === "down" ? secondsUntil(conn.retryAt, now) : null;
  const connecting = conn.phase === "connecting";
  const message = conn.reason ? failMessage(conn.reason, url) : "Waiting for the bot to answer…";

  return (
    <motion.div
      role="status"
      aria-label="Connection"
      initial={{ height: 0, opacity: 0 }}
      animate={{ height: "auto", opacity: 1 }}
      exit={{ height: 0, opacity: 0 }}
      transition={{ duration: 0.22, ease: [0.2, 0, 0, 1] }}
      className="shrink-0 overflow-hidden border-b border-status-warning/20 bg-[color-mix(in_oklch,var(--color-status-warning)_7%,var(--background))]"
    >
      <div className="flex min-h-9 items-center gap-2.5 px-4 py-1.5">
        <CloudOff className="size-4 shrink-0 text-status-warning" />
        <p className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-1.5 text-foreground/90">
          <span className="font-medium text-foreground">
            {staleSince === null ? "Stale data" : `Stale since ${clockTime(staleSince)}`}
          </span>
          <Dot />
          <span className="text-muted-foreground">{message}</span>
          {retryIn !== null && (
            <>
              <Dot />
              <span className="text-muted-foreground tabular-nums">
                {retryIn === 0 ? "retrying now" : `retrying in ${retryIn}s`}
              </span>
            </>
          )}
        </p>
        <Button
          size="xs"
          variant="outline"
          disabled={connecting}
          onClick={reconnectNow}
          className="shrink-0"
          aria-label="Reconnect now"
        >
          {connecting ? <LoaderCircle className="animate-spin" /> : <RotateCw />}
          {connecting ? "Reconnecting…" : "Reconnect now"}
        </Button>
      </div>
    </motion.div>
  );
}

const Dot = () => (
  <span aria-hidden className="text-white/20">
    ·
  </span>
);
