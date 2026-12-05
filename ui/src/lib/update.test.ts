import type { Hello } from "@/protocol/Hello";
import { botProtocol, compatibility, readProtocol, shouldAutoInstall } from "./update";

it("readProtocol_accepts_only_positive_integers", () => {
  expect(readProtocol({ protocol: 9 })).toBe(9);
  for (const raw of [null, {}, { protocol: "9" }, { protocol: 9.5 }, { protocol: 0 }]) expect(readProtocol(raw)).toBeNull();
});

it("compatibility_is_unknown_when_either_side_is_missing", () => {
  expect(compatibility(9, 9)).toBe("match");
  expect(compatibility(10, 9)).toBe("differs");
  expect(compatibility(null, 9)).toBe("unknown");
  expect(compatibility(9, null)).toBe("unknown");
});

it("botProtocol_trusts_hello_only_while_live", () => {
  const hello = { protocol_version: 9 } as Hello;
  expect(botProtocol({ phase: "live" }, hello)).toBe(9);
  expect(botProtocol({ phase: "incompatible", botVersion: 10 }, hello)).toBe(10);
  expect(botProtocol({ phase: "down" }, hello)).toBeNull();
});

it("auto_install_needs_startup_switch_match_and_a_new_version", () => {
  const ok = { origin: "startup", auto: true, compat: "match", version: "0.2.1", attempted: null } as const;
  expect(shouldAutoInstall(ok)).toBe(true);
  for (const change of [
    { origin: "periodic" },
    { origin: "manual" },
    { auto: false },
    { compat: "differs" },
    { compat: "unknown" },
    { attempted: "0.2.1" },
  ] as const)
    expect(shouldAutoInstall({ ...ok, ...change })).toBe(false);
});
