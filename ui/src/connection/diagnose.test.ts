import { diagnose } from "./diagnose";
import type { Profile } from "./profiles";

const profile: Profile = { id: "vm", name: "VM", url: "http://vm:7878", token: "a b" };

type Rule = (url: string, init?: RequestInit) => Response | "reject";

// fetch falso: cada chamada fica registrada; a regra decide resposta ou falha de rede.
function fakeFetch(rule: Rule) {
  const calls: { url: string; init?: RequestInit }[] = [];
  const impl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init });
    const out = rule(url, init);
    if (out === "reject") throw new TypeError("Failed to fetch");
    return out;
  }) as typeof fetch;
  return { impl, calls };
}

const health = (url: string, init?: RequestInit) => url.endsWith("/api/health") && init?.mode !== "no-cors";

it("health_ok_and_ws_probe_401_is_unauthorized", async () => {
  const f = fakeFetch((url, init) => new Response(null, { status: health(url, init) ? 200 : 401 }));
  expect(await diagnose(profile, f.impl)).toBe("unauthorized");
  expect(f.calls.map((c) => c.url)).toEqual(["http://vm:7878/api/health", "http://vm:7878/api/ws?token=a%20b"]);
  expect(f.calls.every((c) => c.init?.signal instanceof AbortSignal)).toBe(true);
});

it("health_ok_and_ws_probe_anything_else_is_ws_refused", async () => {
  const f = fakeFetch((url, init) => new Response(null, { status: health(url, init) ? 200 : 503 }));
  expect(await diagnose(profile, f.impl)).toBe("ws_refused");
  const g = fakeFetch((url, init) => (health(url, init) ? new Response("{}") : "reject"));
  expect(await diagnose(profile, g.impl)).toBe("ws_refused");
});

it("health_refused_but_no_cors_answers_is_origin_refused", async () => {
  const f = fakeFetch((_url, init) => (init?.mode === "no-cors" ? new Response(null) : "reject"));
  expect(await diagnose(profile, f.impl)).toBe("origin_refused");
  expect(f.calls.map((c) => [c.url, c.init?.mode])).toEqual([
    ["http://vm:7878/api/health", undefined],
    ["http://vm:7878/api/health", "no-cors"],
  ]);
});

it("nothing_answers_is_unreachable", async () => {
  const f = fakeFetch(() => "reject");
  expect(await diagnose(profile, f.impl)).toBe("unreachable");
});
