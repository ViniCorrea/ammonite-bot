import { anchorCooldown, clockOffset, remaining } from "./time";

const NOW = Date.parse("2026-11-29T12:00:00Z");
const cd = (aheadSeconds: number, total = 30) => ({
  expires_at: new Date(NOW + aheadSeconds * 1000).toISOString(),
  total_seconds: total,
  reason: "fight",
});

describe("anchorCooldown", () => {
  it("ao vivo dura o total a partir de agora", () => {
    expect(anchorCooldown(undefined, cd(-999), NOW, true)?.endsAt).toBe(NOW + 30_000);
  });

  it("de um snapshot usa o que falta até a expiração", () => {
    const a = anchorCooldown(undefined, cd(10), NOW, false);
    expect(remaining(a, NOW).ms).toBe(10_000);
    expect(remaining(a, NOW).fraction).toBeCloseTo(1 / 3);
  });

  it("navegador 5 min atrasado nunca passa do total", () => {
    const a = anchorCooldown(undefined, cd(310), NOW, false);
    expect(remaining(a, NOW).ms).toBe(30_000);
    expect(remaining(a, NOW).fraction).toBe(1);
  });

  it("já expirado fica em zero", () => {
    const a = anchorCooldown(undefined, cd(-5), NOW, false);
    expect(remaining(a, NOW)).toEqual({ ms: 0, fraction: 0 });
  });

  it("expiração ilegível conta como expirada, sem NaN", () => {
    const a = anchorCooldown(undefined, { ...cd(0), expires_at: "??" }, NOW, false);
    expect(remaining(a, NOW)).toEqual({ ms: 0, fraction: 0 });
  });

  it("null não tem âncora", () => {
    expect(anchorCooldown(undefined, null, NOW, true)).toBeUndefined();
  });

  it("mesma expiração mantém a âncora anterior", () => {
    const first = anchorCooldown(undefined, cd(10), NOW, true);
    expect(anchorCooldown(first, cd(10), NOW + 5_000, true)).toBe(first);
  });
});

describe("remaining", () => {
  it("sem âncora é zero", () => {
    expect(remaining(undefined, NOW)).toEqual({ ms: 0, fraction: 0 });
  });

  it("relógio local que volta não passa do total", () => {
    const a = anchorCooldown(undefined, cd(30), NOW, true);
    expect(remaining(a, NOW - 60_000)).toEqual({ ms: 30_000, fraction: 1 });
  });

  it("total zero não divide por zero", () => {
    const a = anchorCooldown(undefined, cd(0, 0), NOW, true);
    expect(remaining(a, NOW)).toEqual({ ms: 0, fraction: 0 });
  });
});

describe("clockOffset", () => {
  it("é bot menos local", () => {
    expect(clockOffset("2026-11-29T12:03:00+00:00", NOW)).toBe(180_000);
  });

  it("aceita o formato do chrono, com nanossegundos", () => {
    expect(clockOffset("2026-11-29T12:00:01.123456789+00:00", NOW)).toBe(1_123);
  });

  it("ilegível vira 0", () => {
    expect(clockOffset("", NOW)).toBe(0);
  });
});
