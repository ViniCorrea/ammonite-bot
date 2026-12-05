import { tauriAdapter } from "./tauri";

const downloadAndInstall = vi.fn(async () => {});
vi.mock("@tauri-apps/plugin-updater", () => ({
  check: async () => ({ version: "0.2.1", rawJson: { protocol: 9 }, downloadAndInstall, close: async () => {} }),
}));

// Sem prazo, uma queda de rede no meio do download deixaria o app "instalando" para sempre.
it("the_download_has_a_deadline", async () => {
  const update = await tauriAdapter.checkUpdate();
  await update!.install(() => {});
  expect(downloadAndInstall).toHaveBeenCalledWith(expect.any(Function), { timeout: 600_000 });
});
