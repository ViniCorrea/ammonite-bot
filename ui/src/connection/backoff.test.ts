import { backoffMs } from "./backoff";

it("doubles_from_one_second", () => {
  const mid = () => 0.5;
  expect([0, 1, 2].map((a) => backoffMs(a, mid))).toEqual([1000, 2000, 4000]);
});

it("is_capped_with_twenty_percent_jitter", () => {
  for (const r of [0, 0.25, 0.5, 0.999]) {
    const ms = backoffMs(10, () => r);
    expect(ms).toBeLessThanOrEqual(36_000);
    expect(ms).toBeGreaterThanOrEqual(24_000);
  }
  expect(backoffMs(5000, () => 0.5)).toBe(30_000);
});
