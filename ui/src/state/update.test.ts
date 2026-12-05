import { setPlatformForTest, type AvailableUpdate } from "@/platform";
import { browserAdapter } from "@/platform/browser";
import { resetStores } from "@/test/stores";
import { useUpdate } from "./update";

beforeEach(resetStores);
afterEach(() => setPlatformForTest(null));

const release = (install: AvailableUpdate["install"] = async () => {}): AvailableUpdate => ({
  version: "0.2.1",
  protocol: 9,
  install,
});
const platform = (checkUpdate: () => Promise<AvailableUpdate | null>) =>
  setPlatformForTest({ ...browserAdapter, supportsUpdates: true, checkUpdate });

it("failed_check_sets_error_and_does_not_throw", async () => {
  platform(async () => {
    throw new Error("offline");
  });
  await expect(useUpdate.getState().check()).resolves.toBeNull();
  expect(useUpdate.getState()).toMatchObject({ status: "error", error: { stage: "check", message: "offline" } });
});

it("second_install_while_installing_is_ignored", async () => {
  let finish = () => {};
  const install = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
  platform(async () => release(install));
  await useUpdate.getState().check();

  const first = useUpdate.getState().install();
  await useUpdate.getState().install();
  expect(install).toHaveBeenCalledTimes(1);
  finish();
  await first;
});

it("check_during_install_is_ignored", async () => {
  let finish = () => {};
  const checkUpdate = vi.fn(async () => release(() => new Promise<void>((resolve) => (finish = resolve))));
  platform(checkUpdate);
  await useUpdate.getState().check();

  const installing = useUpdate.getState().install();
  await useUpdate.getState().check();
  expect(checkUpdate).toHaveBeenCalledTimes(1);
  expect(useUpdate.getState().status).toBe("installing");
  finish();
  await installing;
});

it("failed_install_keeps_the_update_available_for_retry", async () => {
  const update = release(async () => {
    throw new Error("bad signature");
  });
  platform(async () => update);
  await useUpdate.getState().check();
  await useUpdate.getState().install();
  expect(useUpdate.getState()).toMatchObject({ status: "error", error: { stage: "install" }, available: update });
});
