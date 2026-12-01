import { CommandError, createCommandApi } from "./commands";
import type { Profile } from "./profiles";

const profile: Profile = { id: "p", name: "P", url: "http://bot:7878", token: "s3cret" };
const empty = { pins: [], skips: [], paused: [] };
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
const fake = (res: () => Response | Promise<Response>) => vi.fn<typeof fetch>(async () => res());

it("posts_json_with_bearer_when_a_token_is_set", async () => {
  const f = fake(() => json({ ok: true, error: null, control: empty }));
  const res = await createCommandApi(profile, f).pause("Ayla");
  expect(res.ok).toBe(true);
  const [url, init] = f.mock.calls[0];
  expect(url).toBe("http://bot:7878/api/control/pause");
  expect(init?.method).toBe("POST");
  expect(init?.headers).toEqual({ "Content-Type": "application/json", Authorization: "Bearer s3cret" });
  expect(JSON.parse(init?.body as string)).toEqual({ character: "Ayla" });
});

it("omits_authorization_without_a_token_and_never_puts_it_in_the_url", async () => {
  const f = fake(() => json({ ok: true, error: null, control: empty }));
  await createCommandApi({ ...profile, token: "" }, f).replan();
  expect(f.mock.calls[0][0]).toBe("http://bot:7878/api/control/replan");
  expect(f.mock.calls[0][1]?.headers).toEqual({ "Content-Type": "application/json" });
});

it("each_method_hits_its_route", async () => {
  const f = fake(() => json({ ok: true, error: null, control: empty }));
  const api = createCommandApi(profile, f);
  const target = { character: "A", achievement: "x", objective: 0 };
  await api.pin(target);
  await api.unpin({ character: "A" });
  await api.skip({ ...target, duration: "session" });
  await api.unskip(target);
  await api.resume("A");
  await api.auto("A");
  expect(f.mock.calls.map((c) => String(c[0]).split("/").pop())).toEqual(["pin", "unpin", "skip", "unskip", "resume", "auto"]);
});

it("returns_a_rule_refusal_as_a_result", async () => {
  const body = { ok: false, error: { code: "hard_blocked", message: "bloqueado" }, control: empty };
  const res = await createCommandApi(profile, fake(() => json(body))).pin({ character: "A", achievement: "x", objective: null });
  expect(res).toEqual(body);
});

it.each([
  [401, "unauthorized"],
  [403, "forbidden"],
  [503, "unavailable"],
  [400, "invalid"],
  [413, "invalid"],
  [415, "invalid"],
  [422, "invalid"],
  [404, "unsupported"],
  [500, "server"],
] as const)("maps_http_%i_without_reading_json", async (status, kind) => {
  const api = createCommandApi(profile, fake(() => new Response("texto puro", { status })));
  await expect(api.replan()).rejects.toMatchObject({ kind, status });
});

it("rejects_a_200_that_is_not_a_command_result", async () => {
  for (const res of [() => new Response("<html>"), () => json({ ok: true }), () => json(null)]) {
    await expect(createCommandApi(profile, fake(res)).replan()).rejects.toMatchObject({ kind: "bad_response" });
  }
});

it("network_failure_and_timeout_become_command_errors", async () => {
  const down = fake(() => Promise.reject(new TypeError("Failed to fetch")));
  const err = await createCommandApi(profile, down).replan().catch((e: unknown) => e);
  expect(err).toBeInstanceOf(CommandError);
  expect(err).toMatchObject({ kind: "network" });
  const slow = fake(() => Promise.reject(new DOMException("t", "TimeoutError")));
  await expect(createCommandApi(profile, slow).replan()).rejects.toMatchObject({ kind: "timeout" });
});

it("start_and_stop_post_an_empty_body_to_their_routes", async () => {
  const f = fake(() => json({ ok: true, error: null, control: empty }));
  const api = createCommandApi(profile, f);
  await api.start();
  await api.stop();
  expect(f.mock.calls.map((c) => c[0])).toEqual(["http://bot:7878/api/control/start", "http://bot:7878/api/control/stop"]);
  expect(f.mock.calls.map((c) => c[1]?.body)).toEqual(["{}", "{}"]);
});
