// Perfis de conexão (endereço + token do bot), guardados no armazenamento do navegador.

export type Profile = { id: string; name: string; url: string; token: string };
export type ProfileState = { profiles: Profile[]; activeId: string };

export const DEFAULT_PROFILE: Profile = { id: "wsl", name: "WSL", url: "http://localhost:7878", token: "" };

const STORAGE_KEY = "artifacts-control.profiles";

const isProfile = (p: unknown): p is Profile => {
  if (typeof p !== "object" || p === null) return false;
  const r = p as Record<string, unknown>;
  return [r.id, r.name, r.url, r.token].every((v) => typeof v === "string") && r.id !== "";
};

const onlyDefault = (): ProfileState => ({ profiles: [{ ...DEFAULT_PROFILE }], activeId: DEFAULT_PROFILE.id });

/** Ausente, corrompido ou ilegível → só o perfil padrão. Entradas inválidas são descartadas. */
export function loadProfiles(storage: Pick<Storage, "getItem">): ProfileState {
  try {
    const raw = storage.getItem(STORAGE_KEY);
    if (raw === null) return onlyDefault();
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return onlyDefault();
    const { profiles, activeId } = parsed as Record<string, unknown>;
    if (!Array.isArray(profiles)) return onlyDefault();
    // PERF: `filter` + `map` copiam a lista (e cada perfil, para largar campos estranhos) uma
    // vez na carga; são poucos perfis e roda só ao abrir o app, então não compensa evitar.
    const valid = profiles.filter(isProfile).map(({ id, name, url, token }) => ({ id, name, url, token }));
    if (valid.length === 0) return onlyDefault();
    // Ativo que não existe mais (perfil apagado em outra aba, edição manual) cai no primeiro.
    const active = valid.some((p) => p.id === activeId) ? (activeId as string) : valid[0].id;
    return { profiles: valid, activeId: active };
  } catch {
    // JSON quebrado ou `getItem` lançando (armazenamento bloqueado pelo navegador).
    return onlyDefault();
  }
}

/** Erro de armazenamento (cota, modo privado) é engolido: perder o perfil salvo não derruba a UI. */
export function saveProfiles(storage: Pick<Storage, "setItem">, s: ProfileState): void {
  try {
    storage.setItem(STORAGE_KEY, JSON.stringify(s));
  } catch {
    // Sem onde guardar; o estado em memória continua valendo nesta sessão.
  }
}

/** Sem esquema → `http://`; só http/https; sem `/` no fim. `null` se não der uma URL utilizável. */
export function normalizeUrl(input: string): string | null {
  const text = input.trim();
  if (text === "") return null;
  // "localhost:7878" seria lido como esquema "localhost:"; só `://` marca um esquema de verdade.
  const withScheme = text.includes("://") ? text : `http://${text}`;
  let url: URL;
  try {
    url = new URL(withScheme);
  } catch {
    return null;
  }
  if ((url.protocol !== "http:" && url.protocol !== "https:") || url.hostname === "") return null;
  // `origin` já vem com o host em minúsculas e sem usuário/senha; o caminho fica (proxy com prefixo).
  return url.origin + url.pathname.replace(/\/+$/, "");
}

/** `?token=` codificado, ou nada sem token. Também usado pela sonda do diagnóstico. */
export function tokenQuery(token: string): string {
  return token === "" ? "" : `?token=${encodeURIComponent(token)}`;
}

/** `http(s)://…` → `ws(s)://…/api/ws`, com o token na query (o WebSocket do navegador não manda cabeçalho). */
export function wsUrl(baseUrl: string, token: string): string {
  return `${baseUrl.replace(/^http/, "ws")}/api/ws${tokenQuery(token)}`;
}
