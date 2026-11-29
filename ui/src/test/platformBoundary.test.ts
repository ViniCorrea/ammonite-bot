// Garante que apenas `src/platform/` importe `@tauri-apps/*`: a UI continua web-ready.
import { getPlatform } from "@/platform";

const sources = import.meta.glob(["/src/**/*.{ts,tsx}", "!/src/platform/**", "!/src/test/platformBoundary.test.ts"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

const TAURI_IMPORT = /(?:from\s+|import\s*\(\s*)["']@tauri-apps\//;

it("only_platform_directory_imports_tauri_packages", () => {
  expect(Object.keys(sources).length).toBeGreaterThan(20);
  const offenders = Object.entries(sources)
    .filter(([, text]) => TAURI_IMPORT.test(text))
    .map(([file]) => file);
  expect(offenders).toEqual([]);
});

it("defaults_to_browser_adapter_outside_tauri", () => {
  const platform = getPlatform();
  expect(platform.isDesktop).toBe(false);
  expect(platform.hasWindowControls).toBe(false);
  expect(platform.supportsAutostart).toBe(false);
});
