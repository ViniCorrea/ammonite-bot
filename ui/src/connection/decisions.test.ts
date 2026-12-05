import { fetchDecisions } from "./decisions";

const profile = { id: "p", name: "p", url: "http://bot:7878", token: "s3cret" };
const reply = (status: number, body: unknown) =>
  vi.fn(async () => new Response(JSON.stringify(body), { status })) as unknown as typeof fetch;

it("fetch_sends_the_token_in_the_header_and_parses", async () => {
  const impl = reply(200, [{ id: 1 }]);
  await expect(fetchDecisions(profile, "Ana Bo", impl)).resolves.toEqual([{ id: 1 }]);
  const [url, init] = vi.mocked(impl).mock.calls[0];
  expect(url).toBe("http://bot:7878/api/decisions?character=Ana%20Bo");
  expect((init?.headers as Record<string, string>).Authorization).toBe("Bearer s3cret");
});

it("fetch_fails_on_an_http_error_or_a_strange_body", async () => {
  await expect(fetchDecisions(profile, "A", reply(404, null))).rejects.toThrow("404");
  await expect(fetchDecisions(profile, "A", reply(200, { nope: 1 }))).rejects.toThrow();
});
