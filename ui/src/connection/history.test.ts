import { fetchHistory } from "./history";

const profile = { id: "p", name: "p", url: "http://bot:7878", token: "s3cret" };
const reply = (status: number, body: unknown) =>
  vi.fn(async () => new Response(JSON.stringify(body), { status })) as unknown as typeof fetch;

it("fetch_sends_the_range_the_character_the_zone_and_the_token", async () => {
  const impl = reply(200, { xp: [] });
  await expect(fetchHistory(profile, { range: "7d", character: "Ana Bo", tz: -180 }, impl)).resolves.toEqual({ xp: [] });
  const [url, init] = vi.mocked(impl).mock.calls[0];
  expect(url).toBe("http://bot:7878/api/history?range=7d&tz=-180&character=Ana%20Bo");
  expect((init?.headers as Record<string, string>).Authorization).toBe("Bearer s3cret");
});

it("fetch_leaves_the_character_out_when_it_is_all_of_them", async () => {
  const impl = reply(200, { xp: [] });
  await fetchHistory({ ...profile, token: "" }, { range: "24h", character: null, tz: 0 }, impl);
  const [url, init] = vi.mocked(impl).mock.calls[0];
  expect(url).toBe("http://bot:7878/api/history?range=24h&tz=0");
  expect((init?.headers as Record<string, string>).Authorization).toBeUndefined();
});

it("fetch_fails_on_an_http_error_or_a_strange_body", async () => {
  const q = { range: "24h", character: null, tz: 0 } as const;
  await expect(fetchHistory(profile, q, reply(503, null))).rejects.toThrow("503");
  await expect(fetchHistory(profile, q, reply(200, [1]))).rejects.toThrow();
});
