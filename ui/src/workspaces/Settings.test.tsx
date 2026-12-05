import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TooltipProvider } from "@/components/ui/tooltip";
import { setPlatformForTest, type PlatformAdapter } from "@/platform";
import { createSettings, useSettings } from "@/state/settings";
import { resetStores } from "@/test/stores";
import { Settings } from "./Settings";

beforeEach(resetStores);
afterEach(() => setPlatformForTest(null));

const renderSettings = async () => {
  const view = render(
    <TooltipProvider>
      <Settings />
    </TooltipProvider>,
  );
  // Assenta os efeitos assíncronos de montagem (`notificationPermission` / `isAutostartEnabled`) dentro de `act`.
  await act(async () => {});
  return view;
};

async function addConnection(url: string) {
  const user = userEvent.setup();
  await renderSettings();
  await user.click(screen.getByRole("button", { name: "Add connection" }));
  await user.type(screen.getByLabelText("Name"), "VM");
  await user.type(screen.getByLabelText("Address"), url);
  await user.click(screen.getByRole("button", { name: "Save" }));
  return user;
}

it("saving_a_bare_host_stores_an_http_url", async () => {
  await addConnection("vm:7878");
  expect(useSettings.getState().profiles.map((p) => p.url)).toEqual(["http://localhost:7878", "http://vm:7878"]);
});

it("saving_a_bad_url_shows_an_error_and_stores_nothing", async () => {
  await addConnection("ftp://x");
  expect(screen.getByText(/Enter an http:\/\/ or https:\/\/ address/)).toBeInTheDocument();
  expect(screen.getByLabelText("Address")).toHaveAttribute("aria-invalid", "true");
  expect(useSettings.getState().profiles).toHaveLength(1);
});

it("saved_profiles_survive_a_store_reload", async () => {
  await addConnection("vm:7878");
  const reloaded = createSettings(localStorage).getState();
  expect(reloaded.profiles.map((p) => p.url)).toContain("http://vm:7878");
});

it("the_token_is_a_password_field_kept_in_this_browser", async () => {
  const user = userEvent.setup();
  await renderSettings();
  await user.click(screen.getByRole("button", { name: "Add connection" }));
  expect(screen.getByLabelText("Token")).toHaveAttribute("type", "password");
  expect(screen.getByText(/stored in this browser/i)).toBeInTheDocument();
});

it("the_last_profile_cannot_be_deleted", async () => {
  await renderSettings();
  expect(screen.getByRole("button", { name: "Delete WSL" })).toBeDisabled();
});

it("a_profile_can_be_made_active_and_deleted", async () => {
  const user = await addConnection("vm:7878");
  await user.click(screen.getByRole("button", { name: "Use VM" }));
  expect(useSettings.getState().activeId).not.toBe("wsl");
  await user.click(screen.getByRole("button", { name: "Delete VM" }));
  // O primeiro clique só arma; nada sai da lista ainda.
  expect(useSettings.getState().profiles).toHaveLength(2);
  await user.click(screen.getByRole("button", { name: "Confirm delete VM" }));
  expect(useSettings.getState().profiles.map((p) => p.id)).toEqual(["wsl"]);
  expect(useSettings.getState().activeId).toBe("wsl");
});

it("reduced_motion_has_three_choices", async () => {
  const user = userEvent.setup();
  await renderSettings();
  await user.click(screen.getByRole("radio", { name: "On" }));
  expect(useSettings.getState().reducedMotion).toBe("on");
  expect(screen.getByRole("radio", { name: "On" })).toHaveAttribute("aria-checked", "true");
});

it("an_armed_delete_disarms_when_focus_leaves", async () => {
  const user = await addConnection("vm:7878");
  await user.click(screen.getByRole("button", { name: "Delete VM" }));
  await user.click(screen.getByRole("button", { name: "Add connection" }));
  expect(screen.queryByRole("button", { name: "Confirm delete VM" })).not.toBeInTheDocument();
  expect(useSettings.getState().profiles).toHaveLength(2);
});

function desktopAdapter(over: Partial<PlatformAdapter> = {}): PlatformAdapter {
  return {
    isDesktop: true,
    hasWindowControls: true,
    supportsAutostart: true,
    minimizeWindow: async () => {},
    toggleMaximizeWindow: async () => {},
    isWindowMaximized: async () => false,
    onWindowMaximizedChange: async () => () => {},
    closeWindow: async () => {},
    notificationPermission: async () => "granted",
    requestNotificationPermission: async () => "granted",
    notify: async () => {},
    isAutostartEnabled: async () => false,
    setAutostartEnabled: async () => {},
    setTrayStatus: async () => {},
    supportsUpdates: false,
    appVersion: async () => null,
    checkUpdate: async () => null,
    ...over,
  };
}

it("notifications_section_renders_toggles_permission_and_test_button", async () => {
  const notify = vi.fn(async () => {});
  setPlatformForTest(desktopAdapter({ supportsAutostart: false, notify }));
  const user = userEvent.setup();
  await renderSettings();

  // Status de permissão (badge usando token status-good) e botão de teste aparecem.
  const badge = await screen.findByText("Allowed");
  expect(badge).toBeInTheDocument();
  expect(badge).toHaveClass("bg-status-good/15", "text-status-good");
  const testBtn = screen.getByRole("button", { name: "Send test" });
  await user.click(testBtn);
  expect(notify).toHaveBeenCalledWith("AMMOnite", "Notifications are working.");

  // Chave geral + 5 gatilhos.
  const master = screen.getByRole("switch", { name: "Enable notifications" });
  const stopped = screen.getByRole("switch", { name: "Character stopped" });
  const burst = screen.getByRole("switch", { name: "Restart burst" });
  const ach = screen.getByRole("switch", { name: "Achievement earned" });
  const stuck = screen.getByRole("switch", { name: "Pinned goal stuck" });
  const lost = screen.getByRole("switch", { name: "Connection lost" });

  expect(master).toHaveAttribute("aria-checked", "true");
  expect(stopped).toHaveAttribute("aria-checked", "true");
  expect(burst).toHaveAttribute("aria-checked", "true");
  expect(ach).toHaveAttribute("aria-checked", "true");
  expect(stuck).toHaveAttribute("aria-checked", "true");
  expect(lost).toHaveAttribute("aria-checked", "true");

  await user.click(burst);
  expect(useSettings.getState().notifications.restartBurst).toBe(false);
  expect(createSettings(localStorage).getState().notifications.restartBurst).toBe(false);

  await user.click(master);
  expect(useSettings.getState().notifications.enabled).toBe(false);
  expect(stopped).toBeDisabled();
});

it("autostart_section_is_hidden_in_browser_and_interactive_in_desktop", async () => {
  // No navegador padrão, a seção não aparece.
  const { unmount } = await renderSettings();
  expect(screen.queryByRole("switch", { name: "Launch on system startup" })).not.toBeInTheDocument();
  unmount();

  // No adaptador desktop, aparece e chama setAutostartEnabled.
  const setAutostartEnabled = vi.fn(async () => {});
  setPlatformForTest(
    desktopAdapter({
      isAutostartEnabled: async () => true,
      setAutostartEnabled,
    }),
  );
  const user = userEvent.setup();
  await renderSettings();

  const toggle = screen.getByRole("switch", { name: "Launch on system startup" });
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  await user.click(toggle);
  expect(setAutostartEnabled).toHaveBeenCalledWith(false);
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
});

it("failed_autostart_toggle_keeps_state_intact_without_unhandled_rejection", async () => {
  const rejections: unknown[] = [];
  const onRejection = (reason: unknown) => {
    rejections.push(reason);
  };
  process.on("unhandledRejection", onRejection);

  try {
    const setAutostartEnabled = vi.fn(async () => {
      throw new Error("registry permission denied");
    });
    setPlatformForTest(
      desktopAdapter({
        isAutostartEnabled: async () => false,
        setAutostartEnabled,
      }),
    );
    const user = userEvent.setup();
    await renderSettings();

    const toggle = screen.getByRole("switch", { name: "Launch on system startup" });
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
    await user.click(toggle);

    await waitFor(() => expect(setAutostartEnabled).toHaveBeenCalledWith(true));
    await waitFor(() => expect(toggle).not.toBeDisabled());
    expect(toggle).toHaveAttribute("aria-checked", "false");
    expect(rejections).toEqual([]);
  } finally {
    process.off("unhandledRejection", onRejection);
  }
});

it("send_test_disables_buttons_while_requesting_permission_and_notifies_when_granted", async () => {
  let resolvePermission!: (value: "granted" | "denied") => void;
  const requestNotificationPermission = vi.fn(
    () =>
      new Promise<"granted" | "denied">((resolve) => {
        resolvePermission = resolve;
      }),
  );
  const notify = vi.fn(async () => {});
  setPlatformForTest(
    desktopAdapter({
      supportsAutostart: false,
      notificationPermission: async () => "default",
      requestNotificationPermission,
      notify,
    }),
  );
  const user = userEvent.setup();
  await renderSettings();

  const allowBtn = await screen.findByRole("button", { name: "Allow notifications" });
  const testBtn = screen.getByRole("button", { name: "Send test" });
  expect(allowBtn).toBeEnabled();
  expect(testBtn).toBeEnabled();

  await user.click(testBtn);
  expect(requestNotificationPermission).toHaveBeenCalledTimes(1);
  // Enquanto a permissão está pendente, ambos os botões ficam desabilitados.
  expect(allowBtn).toBeDisabled();
  expect(testBtn).toBeDisabled();

  await act(async () => {
    resolvePermission("granted");
  });
  await waitFor(() => expect(notify).toHaveBeenCalledWith("AMMOnite", "Notifications are working."));
  expect(await screen.findByText("Allowed")).toBeInTheDocument();
  expect(testBtn).toBeEnabled();
});
