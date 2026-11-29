import { AlertCircle, KeyRound, Pencil, Plus, Trash2 } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { normalizeUrl, type Profile } from "@/connection/profiles";
import { PROTOCOL_VERSION } from "@/connection/version";
import { LANGUAGE_NAME, LANGUAGES, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { useSettings, type ReducedMotion } from "@/state/settings";
import { useBot } from "@/state/store";

const EXPAND = {
  initial: { height: 0, opacity: 0 },
  animate: { height: "auto", opacity: 1 },
  exit: { height: 0, opacity: 0 },
  transition: { duration: 0.2, ease: [0.2, 0, 0, 1] as const },
};

function newId(): string {
  // `randomUUID` só existe em contexto seguro; http://<ip-da-vm> não é.
  return globalThis.crypto?.randomUUID?.() ?? `p-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export function Settings() {
  const { t } = useI18n();
  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-[680px] flex-col gap-8 px-8 pt-8 pb-12">
        <h1 className="text-[17px] font-semibold tracking-[-0.015em] text-foreground">{t.settings.heading}</h1>
        <Connections />
        <LanguageSection />
        <Motion />
        <About />
      </div>
    </div>
  );
}

function Section({
  title,
  description,
  action,
  children,
}: {
  title: string;
  description: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-end justify-between gap-4">
        <div>
          <h2 className="font-medium text-foreground">{title}</h2>
          <p className="mt-0.5 text-muted-foreground">{description}</p>
        </div>
        {action}
      </div>
      {children}
    </section>
  );
}

function Connections() {
  const profiles = useSettings((s) => s.profiles);
  const { t } = useI18n();
  const [editing, setEditing] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);

  return (
    <Section
      title={t.settings.connectionsTitle}
      description={t.settings.connectionsDesc}
      action={
        <Button
          size="sm"
          variant="outline"
          onClick={() => {
            setEditing(null);
            setAdding(true);
          }}
          disabled={adding}
        >
          <Plus />
          {t.settings.addConnection}
        </Button>
      }
    >
      <div className="overflow-hidden rounded-xl border border-border bg-card">
        <ul className="divide-y divide-border">
          {profiles.map((p) => (
            <li key={p.id}>
              <ProfileRow
                profile={p}
                onlyOne={profiles.length === 1}
                editing={editing === p.id}
                onEdit={() => {
                  setAdding(false);
                  setEditing(p.id);
                }}
                onDone={() => setEditing(null)}
              />
            </li>
          ))}
        </ul>
        <AnimatePresence initial={false}>
          {adding && (
            <motion.div key="add" {...EXPAND} className="overflow-hidden border-t border-border">
              <ProfileForm initial={{ id: "", name: "", url: "", token: "" }} onDone={() => setAdding(false)} />
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </Section>
  );
}

function ProfileRow({
  profile,
  onlyOne,
  editing,
  onEdit,
  onDone,
}: {
  profile: Profile;
  onlyOne: boolean;
  editing: boolean;
  onEdit(): void;
  onDone(): void;
}) {
  const active = useSettings((s) => s.activeId === profile.id);
  const setActive = useSettings((s) => s.setActive);
  const remove = useSettings((s) => s.removeProfile);
  const { t } = useI18n();

  return (
    <>
      <div className="flex items-center gap-3 px-4 py-3">
        <span
          aria-hidden
          className={cn(
            "grid size-4 shrink-0 place-items-center rounded-full border transition-colors",
            active ? "border-primary" : "border-white/15",
          )}
        >
          <AnimatePresence initial={false}>
            {active && (
              <motion.span
                initial={{ scale: 0 }}
                animate={{ scale: 1 }}
                exit={{ scale: 0 }}
                transition={{ type: "spring", stiffness: 600, damping: 30 }}
                className="size-2 rounded-full bg-primary"
              />
            )}
          </AnimatePresence>
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate font-medium text-foreground">{profile.name}</span>
            {active && (
              <span className="rounded-full bg-accent-track px-1.5 py-px text-[10.5px] font-medium text-primary">
                {t.settings.active}
              </span>
            )}
          </div>
          <div className="mt-0.5 flex items-center gap-2 text-[12px] text-muted-foreground">
            <span className="truncate font-mono">{profile.url}</span>
            <span className="flex shrink-0 items-center gap-1">
              <KeyRound className="size-3" />
              {profile.token === "" ? t.settings.noToken : t.settings.tokenSet}
            </span>
          </div>
        </div>
        {!active && (
          <Button size="xs" variant="outline" onClick={() => setActive(profile.id)} aria-label={t.settings.useAria(profile.name)}>
            {t.settings.use}
          </Button>
        )}
        <Button size="icon-xs" variant="ghost" onClick={editing ? onDone : onEdit} aria-label={t.settings.editAria(profile.name)}>
          <Pencil />
        </Button>
        <DeleteButton name={profile.name} disabled={onlyOne} onConfirm={() => remove(profile.id)} />
      </div>
      <AnimatePresence initial={false}>
        {editing && (
          <motion.div key="edit" {...EXPAND} className="overflow-hidden border-t border-border">
            <ProfileForm initial={profile} onDone={onDone} />
          </motion.div>
        )}
      </AnimatePresence>
    </>
  );
}

// Apagar pede um segundo clique: o primeiro só arma o botão por alguns segundos.
const CONFIRM_MS = 3_000;

function DeleteButton({ name, disabled, onConfirm }: { name: string; disabled: boolean; onConfirm(): void }) {
  const [armed, setArmed] = useState(false);
  const { t } = useI18n();
  useEffect(() => {
    if (!armed) return;
    const tId = setTimeout(() => setArmed(false), CONFIRM_MS);
    return () => clearTimeout(tId);
  }, [armed]);

  if (armed) {
    return (
      <motion.span initial={{ opacity: 0, scale: 0.9 }} animate={{ opacity: 1, scale: 1 }} transition={{ duration: 0.14 }}>
        <Button
          size="xs"
          variant="destructive"
          autoFocus
          onBlur={() => setArmed(false)}
          onClick={onConfirm}
          aria-label={t.settings.confirmDeleteAria(name)}
        >
          <Trash2 />
          {t.settings.deleteConfirm}
        </Button>
      </motion.span>
    );
  }
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        {/* Botão desabilitado não recebe ponteiro; o span segura a dica. */}
        <span>
          <Button
            size="icon-xs"
            variant="ghost"
            disabled={disabled}
            onClick={() => setArmed(true)}
            aria-label={t.settings.deleteAria(name)}
            className="hover:text-status-critical"
          >
            <Trash2 />
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent>{disabled ? t.settings.keepAtLeastOne : t.settings.delete}</TooltipContent>
    </Tooltip>
  );
}

function ProfileForm({ initial, onDone }: { initial: Profile; onDone(): void }) {
  const save = useSettings((s) => s.saveProfile);
  const { t } = useI18n();
  const [name, setName] = useState(initial.name);
  const [url, setUrl] = useState(initial.url);
  const [token, setToken] = useState(initial.token);
  const [urlError, setUrlError] = useState(false);
  const ids = useId();

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const normal = normalizeUrl(url);
    if (normal === null) {
      setUrlError(true);
      return;
    }
    save({ id: initial.id || newId(), name, url: normal, token });
    onDone();
  };

  return (
    <form
      onSubmit={submit}
      onKeyDown={(e) => e.key === "Escape" && onDone()}
      className="grid grid-cols-[88px_1fr] items-start gap-x-4 gap-y-3 bg-white/[0.015] px-4 py-4"
    >
      <Label htmlFor={`${ids}-name`}>{t.settings.nameLabel}</Label>
      <Input id={`${ids}-name`} value={name} onChange={(e) => setName(e.target.value)} placeholder="VM" autoFocus />

      <Label htmlFor={`${ids}-url`}>{t.settings.addressLabel}</Label>
      <div>
        <Input
          id={`${ids}-url`}
          value={url}
          onChange={(e) => {
            setUrl(e.target.value);
            setUrlError(false);
          }}
          placeholder="localhost:7878"
          aria-invalid={urlError}
          aria-describedby={urlError ? `${ids}-url-error` : undefined}
          spellCheck={false}
          className="font-mono"
        />
        <AnimatePresence initial={false}>
          {urlError && (
            <motion.p
              id={`${ids}-url-error`}
              initial={{ opacity: 0, y: -4 }}
              animate={{ opacity: 1, y: 0, x: [0, -4, 4, -2, 0] }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.25 }}
              className="mt-1.5 flex items-center gap-1.5 text-[12px] text-status-critical"
            >
              <AlertCircle className="size-3.5 shrink-0" />
              {t.settings.addressError}
            </motion.p>
          )}
        </AnimatePresence>
      </div>

      <Label htmlFor={`${ids}-token`}>{t.settings.tokenLabel}</Label>
      <div>
        <Input
          id={`${ids}-token`}
          type="password"
          value={token}
          onChange={(e) => setToken(e.target.value)}
          placeholder={t.settings.tokenPlaceholder}
          autoComplete="off"
          className="font-mono"
        />
        <p className="mt-1.5 text-[12px] text-muted-foreground">{t.settings.tokenHelp}</p>
      </div>

      <div className="col-span-2 flex justify-end gap-2 pt-1">
        <Button type="button" size="sm" variant="ghost" onClick={onDone}>
          {t.settings.cancel}
        </Button>
        <Button type="submit" size="sm">
          {t.settings.save}
        </Button>
      </div>
    </form>
  );
}

const Label = ({ htmlFor, children }: { htmlFor: string; children: React.ReactNode }) => (
  <label htmlFor={htmlFor} className="pt-1.5 text-muted-foreground">
    {children}
  </label>
);

function LanguageSection() {
  const value = useSettings((s) => s.language);
  const set = useSettings((s) => s.setLanguage);
  const { t } = useI18n();

  return (
    <Section title={t.settings.languageTitle} description={t.settings.languageDesc}>
      <div
        role="radiogroup"
        aria-label={t.settings.languageTitle}
        className="inline-flex w-fit gap-0.5 rounded-lg border border-border bg-card p-0.5"
      >
        {LANGUAGES.map((code) => (
          <button
            key={code}
            type="button"
            role="radio"
            aria-checked={value === code}
            onClick={() => set(code)}
            className={cn(
              "relative h-7 rounded-md px-3.5 transition-colors focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring",
              value === code ? "text-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {value === code && (
              <motion.span
                layoutId="language-choice"
                transition={{ type: "spring", stiffness: 520, damping: 38 }}
                className="absolute inset-0 rounded-md bg-white/[0.07] shadow-[inset_0_0_0_1px_rgb(255_255_255/0.06)]"
              />
            )}
            <span className="relative">{LANGUAGE_NAME[code]}</span>
          </button>
        ))}
      </div>
    </Section>
  );
}

function Motion() {
  const value = useSettings((s) => s.reducedMotion);
  const set = useSettings((s) => s.setReducedMotion);
  const { t } = useI18n();
  const choices: { value: ReducedMotion; label: string }[] = [
    { value: "system", label: t.settings.motionSystem },
    { value: "on", label: t.settings.motionOn },
    { value: "off", label: t.settings.motionOff },
  ];

  return (
    <Section title={t.settings.motionTitle} description={t.settings.motionDesc}>
      <div
        role="radiogroup"
        aria-label={t.settings.motionTitle}
        className="inline-flex w-fit gap-0.5 rounded-lg border border-border bg-card p-0.5"
      >
        {choices.map((c) => (
          <button
            key={c.value}
            type="button"
            role="radio"
            aria-checked={value === c.value}
            onClick={() => set(c.value)}
            className={cn(
              "relative h-7 rounded-md px-3.5 transition-colors focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring",
              value === c.value ? "text-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {value === c.value && (
              <motion.span
                layoutId="motion-choice"
                transition={{ type: "spring", stiffness: 520, damping: 38 }}
                className="absolute inset-0 rounded-md bg-white/[0.07] shadow-[inset_0_0_0_1px_rgb(255_255_255/0.06)]"
              />
            )}
            <span className="relative">{c.label}</span>
          </button>
        ))}
      </div>
    </Section>
  );
}

function About() {
  const bot = useBot((s) => s.hello?.bot_version);
  const { t } = useI18n();
  return (
    <Section title={t.settings.aboutTitle} description={t.settings.aboutDesc}>
      <dl className="grid w-fit grid-cols-[auto_auto] gap-x-6 gap-y-1 text-[12px]">
        <dt className="text-muted-foreground">{t.settings.appProtocol}</dt>
        <dd className="font-mono text-foreground/85">v{PROTOCOL_VERSION}</dd>
        {bot !== undefined && (
          <>
            <dt className="text-muted-foreground">{t.settings.bot}</dt>
            <dd className="font-mono text-foreground/85">{bot}</dd>
          </>
        )}
      </dl>
    </Section>
  );
}
