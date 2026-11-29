import { RotateCw, Settings2, Unplug } from "lucide-react";
import { motion } from "motion/react";
import { Button } from "@/components/ui/button";
import { useNow } from "@/hooks/useNow";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { failMessage, secondsUntil } from "@/lib/status";
import { activeProfile, useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { CenterCard } from "./CenterCard";

/** Sem dados e sem conexão: o que deu errado e o que fazer. */
export function OfflineScreen({ reconnectNow }: { reconnectNow(): void }) {
  const conn = useBot((s) => s.conn);
  const profile = useSettings(activeProfile);
  const go = useSettings((s) => s.go);
  const now = useNow(1_000);
  const reduced = useReducedMotionPref();

  const retryIn = conn.phase === "down" ? secondsUntil(conn.retryAt, now) : null;
  const retrying = conn.phase === "connecting";

  return (
    <CenterCard
      icon={<Unplug className="size-5 text-status-critical" />}
      title="Not connected"
      body={conn.reason ? failMessage(conn.reason, profile.url) : "The bot is not answering."}
    >
      <p className="mt-1 flex items-center gap-1.5 text-[12px] text-muted-foreground tabular-nums">
        <span className="max-w-40 truncate text-foreground/80">{profile.name}</span>
        <span className="text-white/20">·</span>
        {retrying ? (
          reduced ? (
            <span>trying again…</span>
          ) : (
            // Opacidade não é desligada pelo `MotionConfig` reduzido; por isso a troca explícita.
            <motion.span
              data-pulse
              animate={{ opacity: [0.5, 1, 0.5] }}
              transition={{ duration: 1.4, repeat: Infinity }}
            >
              trying again…
            </motion.span>
          )
        ) : retryIn === null ? null : retryIn === 0 ? (
          "retrying now"
        ) : (
          `retrying in ${retryIn}s`
        )}
      </p>
      <div className="mt-5 flex gap-2">
        {/* Habilitado mesmo tentando: uma tentativa pode ficar pendurada; o hook segura repetições. */}
        <Button onClick={reconnectNow}>
          <RotateCw />
          Retry now
        </Button>
        <Button variant="outline" onClick={() => go("settings")}>
          <Settings2 />
          Connection settings
        </Button>
      </div>
    </CenterCard>
  );
}
