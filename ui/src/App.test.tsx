import { emptyEconomy } from "@/lib/economy";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { SILENCE_MS } from "@/connection/client";
import { setPlatformForTest, type PlatformAdapter } from "@/platform";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { demoSnapshot } from "@/demo/fixtures";
import { FakeSocket, hello, stubNetwork } from "@/test/fakeSocket";
import { resetStores } from "@/test/stores";
import { App } from "./App";

const RESYNC = JSON.stringify({ type: "Resync" });
const vm = { id: "vm", name: "VM", url: "http://vm:7878", token: "" };

beforeEach(() => {
  resetStores();
  stubNetwork();
});
afterEach(() => {
  setPlatformForTest(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const renderApp = () =>
  render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
const socket = () => {
  const open = FakeSocket.open();
  expect(open).toHaveLength(1);
  return open[0];
};

it("shows_the_app_name", () => {
  renderApp();
  expect(screen.getByRole("img", { name: "AMMOnite" })).toBeInTheDocument();
});

it("title_bar_logo_cannot_be_dragged_as_an_image", () => {
  const { container } = renderApp();
  expect(container.querySelector("header img")).toHaveAttribute("draggable", "false");
});

it("strict_mode_leaves_exactly_one_socket_open", () => {
  renderApp();
  expect(FakeSocket.open()).toHaveLength(1);
});

it("switching_profile_closes_the_socket_and_opens_one_new", () => {
  renderApp();
  const first = socket();
  act(() => first.goLive());
  expect(useBot.getState().data).not.toBeNull();
  const before = FakeSocket.instances.length;
  act(() => {
    useSettings.getState().saveProfile(vm);
    useSettings.getState().setActive("vm");
  });
  expect(first.closed).toBe(true);
  expect(FakeSocket.instances.length).toBe(before + 1);
  expect(socket().url).toBe("ws://vm:7878/api/ws");
  // Os dados do bot antigo não podem aparecer sob o perfil novo.
  expect(useBot.getState().data).toBeNull();
  expect(useBot.getState().hello).toBeNull();
});

it("waking_the_tab_after_silence_resyncs_at_once", () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  renderApp();
  const s = socket();
  act(() => s.goLive());
  vi.setSystemTime(Date.now() + SILENCE_MS + 1_000);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(s.sent).toContain(RESYNC);
});

it("down_with_data_greys_the_workspace_and_offers_reconnect", async () => {
  const user = userEvent.setup();
  renderApp();
  const s = socket();
  act(() => s.goLive());
  expect(document.querySelector("[data-stale]")).toBeNull();
  act(() => s.drop());
  expect(document.querySelector("[data-stale]")).not.toBeNull();
  const banner = screen.getByRole("status", { name: "Connection" });
  expect(within(banner).getByText(/Stale since \d\d:\d\d:\d\d/)).toBeInTheDocument();
  expect(within(banner).getByText("Connection lost.")).toBeInTheDocument();
  const before = FakeSocket.instances.length;
  await user.click(within(banner).getByRole("button", { name: "Reconnect now" }));
  expect(FakeSocket.instances.length).toBe(before + 1);
  expect(FakeSocket.open()).toHaveLength(1);
});

it("connecting_with_data_is_stale_too", () => {
  renderApp();
  const s = socket();
  act(() => s.goLive());
  // O que o cliente emite quando o resync de silêncio fica sem resposta: "connecting", dados mantidos.
  act(() => useBot.getState().onConn({ phase: "connecting" }, Date.now()));
  expect(document.querySelector("[data-stale]")).not.toBeNull();
  expect(screen.getByText("Waiting for the bot to answer…")).toBeInTheDocument();
  expect(screen.getByText("Reconnecting")).toBeInTheDocument();
  // Tentativa pendurada (socket meio aberto ao acordar): é quando o botão mais importa.
  expect(screen.getByRole("button", { name: "Reconnect now" })).toBeEnabled();
});

it("the_banner_leaves_without_flashing_a_placeholder", () => {
  renderApp();
  const s = socket();
  act(() => s.goLive());
  act(() => s.drop());
  expect(screen.getByText("Connection lost.")).toBeInTheDocument();
  act(() => useBot.getState().onConn({ phase: "live" }, Date.now()));
  // Enquanto sai animando, o aviso mantém o texto de antes.
  expect(screen.getByRole("status", { name: "Connection" })).toBeInTheDocument();
  expect(screen.getByText("Connection lost.")).toBeInTheDocument();
  expect(screen.queryByText(/Stale data|Waiting for the bot/)).not.toBeInTheDocument();
  expect(document.querySelector("[data-stale]")).toBeNull();
});

it("down_without_data_shows_the_offline_screen", async () => {
  renderApp();
  act(() => socket().drop());
  expect(await screen.findByText("Bot not reachable at http://localhost:7878. Is it running with --ui?")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Retry now" })).toBeInTheDocument();
  expect(document.querySelector("[data-stale]")).toBeNull();
});

it("connecting_without_data_is_quiet", () => {
  renderApp();
  expect(screen.getByText(/Connecting to WSL/)).toBeInTheDocument();
  expect(screen.queryByText(/not reachable/)).not.toBeInTheDocument();
});

it("an_incompatible_bot_blocks_the_app", () => {
  renderApp();
  act(() => socket().receive(hello(1)));
  expect(
    screen.getByText(
      "The bot speaks protocol v1, this app speaks v9. Restart the bot with the current build, or reload this page.",
    ),
  ).toBeInTheDocument();
});

it("settings_stay_reachable_while_offline", async () => {
  const user = userEvent.setup();
  renderApp();
  act(() => socket().drop());
  await user.click(await screen.findByRole("button", { name: "Connection settings" }));
  expect(useSettings.getState().workspace).toBe("settings");
  expect(screen.getByRole("button", { name: "Add connection" })).toBeInTheDocument();
});

it("rail_opens_every_workspace", async () => {
  const user = userEvent.setup();
  renderApp();
  act(() => socket().goLive());
  await user.click(screen.getByRole("button", { name: "Planner" }));
  expect(screen.getByRole("button", { name: "Re-plan now" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Activity" }));
  expect(screen.getByRole("searchbox", { name: "Search feed…" })).toBeInTheDocument();
  expect(screen.queryByText("Coming later")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Health" }));
  expect(await screen.findByRole("table", { name: "Supervisor stability" })).toBeInTheDocument();
  expect(screen.queryByText("Coming later")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Economy" }));
  expect(screen.getByText("Nothing read yet. Start the bot to collect economy data.")).toBeInTheDocument();
});

it("the_profile_menu_switches_connection", async () => {
  const user = userEvent.setup();
  act(() => useSettings.getState().saveProfile(vm));
  renderApp();
  await user.click(screen.getByRole("button", { name: /Connection: WSL/ }));
  await user.click(await screen.findByRole("menuitemradio", { name: /VM/ }));
  expect(useSettings.getState().activeId).toBe("vm");
});

it("the_reconnect_button_is_debounced", async () => {
  const user = userEvent.setup();
  renderApp();
  const s = socket();
  act(() => s.goLive());
  act(() => s.drop());
  const before = FakeSocket.instances.length;
  const button = screen.getByRole("button", { name: "Reconnect now" });
  await user.click(button);
  await user.click(button);
  await user.click(button);
  await waitFor(() => expect(FakeSocket.instances.length).toBe(before + 1));
});

it("titlebar_window_controls_hidden_in_browser_and_wired_in_desktop", async () => {
  // No navegador padrão, botões de janela ficam ocultos.
  const { unmount } = renderApp();
  expect(screen.queryByRole("button", { name: "Minimize" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Maximize" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Close" })).not.toBeInTheDocument();
  unmount();

  const minimizeWindow = vi.fn(async () => {});
  const toggleMaximizeWindow = vi.fn(async () => {});
  const closeWindow = vi.fn(async () => {});
  let onMaxCb: ((maximized: boolean) => void) | null = null;
  const desktop: PlatformAdapter = {
    isDesktop: true,
    hasWindowControls: true,
    supportsAutostart: true,
    minimizeWindow,
    toggleMaximizeWindow,
    isWindowMaximized: async () => false,
    onWindowMaximizedChange: async (cb) => {
      onMaxCb = cb;
      return () => {
        if (onMaxCb === cb) onMaxCb = null;
      };
    },
    closeWindow,
    notificationPermission: async () => "granted",
    requestNotificationPermission: async () => "granted",
    notify: async () => {},
    isAutostartEnabled: async () => false,
    setAutostartEnabled: async () => {},
    setTrayStatus: async () => {},
    supportsUpdates: false,
    appVersion: async () => null,
    checkUpdate: async () => null,
  };
  setPlatformForTest(desktop);

  const user = userEvent.setup();
  renderApp();

  await user.click(screen.getByRole("button", { name: "Minimize" }));
  expect(minimizeWindow).toHaveBeenCalledTimes(1);

  await user.click(screen.getByRole("button", { name: "Maximize" }));
  expect(toggleMaximizeWindow).toHaveBeenCalledTimes(1);

  act(() => onMaxCb?.(true));
  expect(await screen.findByRole("button", { name: "Restore" })).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Close" }));
  expect(closeWindow).toHaveBeenCalledTimes(1);
});

it("demo_mode_never_emits_notifications", () => {
  const notify = vi.fn(async () => {});
  setPlatformForTest({
    isDesktop: false,
    hasWindowControls: false,
    supportsAutostart: false,
    minimizeWindow: async () => {},
    toggleMaximizeWindow: async () => {},
    isWindowMaximized: async () => false,
    onWindowMaximizedChange: async () => () => {},
    closeWindow: async () => {},
    notificationPermission: async () => "granted",
    requestNotificationPermission: async () => "granted",
    notify,
    isAutostartEnabled: async () => false,
    setAutostartEnabled: async () => {},
    setTrayStatus: async () => {},
    supportsUpdates: false,
    appVersion: async () => null,
    checkUpdate: async () => null,
  });

  render(<App demo />);
  act(() => {
    useBot.getState().onSnapshot(
      {
        seq: 1,
        account: {
          account: "demo",
          points_earned: 0,
          points_total: 0,
          points_today: 0,
          bank_gold: 0,
          spent_today: 0,
          daily_cap: 0,
          tick: 1,
        },
        characters: [],
        planner: { ranked: [], plan_ms: 0, generation: 1, next_refresh_tick: 10, planned_points_per_hour: 0, trend: [] },
        health: {
          errors_by_code: [],
          rate: [],
          latency_ms: null,
          samples: [],
          circuit_breaker_trips: [],
          circuit_breaker_total: 0,
        },
        control: { pins: [], skips: [], paused: [] },
        bot: { state: "running", since: "2026-11-29T12:00:00Z", ended: null },
        economy: emptyEconomy(),
        history: null,
        recent_events: [],
      },
      Date.now(),
    );
    useBot.getState().onEvent(
      { seq: 2, at: new Date().toISOString(), payload: { kind: "AchievementEarned", code: "demo_ach", points: 5 } },
      Date.now(),
    );
  });
  expect(notify).not.toHaveBeenCalled();
});

it("stop_bot_from_the_palette_asks_the_same_question", async () => {
  const user = userEvent.setup();
  act(() => {
    useBot.getState().onSnapshot(demoSnapshot(Date.now()), Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  render(<App demo />);
  act(() => useSettings.getState().setPaletteOpen(true));
  await user.click(await screen.findByRole("option", { name: /Stop bot/ }));
  expect(await screen.findByRole("dialog", { name: "Stop the bot?" })).toBeInTheDocument();
});
