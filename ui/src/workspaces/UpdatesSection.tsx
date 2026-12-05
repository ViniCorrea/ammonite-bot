// Ajustes → Atualizações. Só existe no app desktop.
import { RefreshCw } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useI18n } from "@/i18n";
import { botProtocol, compatibility } from "@/lib/update";
import { getPlatform } from "@/platform";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { useUpdate } from "@/state/update";
import { Section } from "./Section";

export function UpdatesSection() {
  const id = useId();
  const { t, lang } = useI18n();
  const m = t.updates;
  const { status, available, lastCheck, progress, error, check, install } = useUpdate();
  const auto = useSettings((s) => s.autoUpdate);
  const setAuto = useSettings((s) => s.setAutoUpdate);
  const bot = useBot((s) => s.hello?.bot_version);
  const protocol = useBot((s) => botProtocol(s.conn, s.hello));
  const [version, setVersion] = useState<string | null>(null);
  // Guarda a versão confirmada: se outra aparecer, o aviso não fica aberto para ela.
  const [confirming, setConfirming] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void getPlatform()
      .appVersion()
      .then((v) => {
        if (!cancelled) setVersion(v);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const installing = status === "installing";
  const compat = available ? compatibility(available.protocol, protocol) : "match";
  const asking = available !== null && confirming === available.version && compat !== "match" && !installing;

  return (
    <Section
      title={m.title}
      description={m.desc}
      action={
        <Button variant="outline" disabled={installing || status === "checking"} onClick={() => void check()}>
          <RefreshCw />
          {m.checkNow}
        </Button>
      }
    >
      <div className="flex flex-col gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <dl className="grid w-fit grid-cols-[auto_auto] gap-x-6 gap-y-1 text-[12px]">
          <dt className="text-muted-foreground">{m.appVersion}</dt>
          <dd className="font-mono text-foreground/85">{version ?? "—"}</dd>
          <dt className="text-muted-foreground">{m.botVersion}</dt>
          <dd className="font-mono text-foreground/85">{bot ?? "—"}</dd>
          <dt className="text-muted-foreground">{m.lastCheck}</dt>
          <dd className="font-mono text-foreground/85">
            {lastCheck === null ? m.never : new Date(lastCheck).toLocaleString(lang)}
          </dd>
        </dl>

        <div className="flex items-center justify-between gap-4">
          <label htmlFor={id} className="min-w-0 flex-1 cursor-pointer font-medium text-foreground">
            {m.auto}
          </label>
          <Switch id={id} checked={auto} onCheckedChange={setAuto} />
        </div>

        <div role="status" className="flex flex-col gap-2">
          {status === "checking" && <p className="text-muted-foreground">{m.checking}</p>}
          {status === "current" && <p className="text-muted-foreground">{m.upToDate}</p>}
          {error && (
            <p className="text-status-serious">
              {error.stage === "check" ? m.checkFailed(error.message) : m.installFailed(error.message)}
            </p>
          )}
          {available && (
            <div className="flex items-center justify-between gap-4">
              <span className="text-foreground">{m.available(available.version)}</span>
              {installing && progress !== null && (
                <span className="font-mono text-muted-foreground">{Math.round(progress * 100)}%</span>
              )}
              <Button
                disabled={installing || asking}
                onClick={() => (compat === "match" ? void install() : setConfirming(available.version))}
              >
                {m.install}
              </Button>
            </div>
          )}
          {asking && (
            <div className="flex flex-col gap-2">
              <p className="text-status-serious">
                {compat === "differs" ? m.differs(available.protocol!, protocol!) : m.unknown}
              </p>
              <div className="flex gap-2">
                <Button
                  variant="outline"
                  onClick={() => {
                    setConfirming(null);
                    void install();
                  }}
                >
                  {m.installAnyway}
                </Button>
                <Button variant="ghost" onClick={() => setConfirming(null)}>
                  {m.cancel}
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>
    </Section>
  );
}
