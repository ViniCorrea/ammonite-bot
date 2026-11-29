// Garante que apenas `src/platform/` importe `@tauri-apps/*`: a UI continua web-ready.
import { getPlatform } from "@/platform";

const sources = import.meta.glob(["/src/**/*.{ts,tsx}", "!/src/platform/**", "!/src/test/platformBoundary.test.ts"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

const TAURI_IMPORT = /(?:from\s+|import(?:\s*\(|\s+)|require\s*\(\s*)["']@tauri-apps\//;

it("only_platform_directory_imports_tauri_packages", () => {
  expect(Object.keys(sources).length).toBeGreaterThan(20);
  const offenders = Object.entries(sources)
    .filter(([, text]) => TAURI_IMPORT.test(text))
    .map(([file]) => file);
  expect(offenders).toEqual([]);
});

it("tauri_import_guard_catches_static_dynamic_bare_and_require_forms", () => {
  expect(TAURI_IMPORT.test('import { invoke } from "@tauri-apps/api/core";')).toBe(true);
  expect(TAURI_IMPORT.test('const m = await import("@tauri-apps/plugin-notification");')).toBe(true);
  expect(TAURI_IMPORT.test('import "@tauri-apps/plugin-autostart";')).toBe(true);
  expect(TAURI_IMPORT.test("const x = require('@tauri-apps/api/window');")).toBe(true);
  expect(TAURI_IMPORT.test('import { getPlatform } from "@/platform";')).toBe(false);
});

it("defaults_to_browser_adapter_outside_tauri", () => {
  const platform = getPlatform();
  expect(platform.isDesktop).toBe(false);
  expect(platform.hasWindowControls).toBe(false);
  expect(platform.supportsAutostart).toBe(false);
});
