import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { App } from "@/App";
import { CommandPalette } from "@/components/shell/CommandPalette";
import { demoSnapshot } from "@/demo/fixtures";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { stubNetwork } from "@/test/fakeSocket";
import { resetStores } from "@/test/stores";

const vm = { id: "vm", name: "VM", url: "http://vm:7878", token: "" };

beforeEach(() => resetStores());
afterEach(() => vi.unstubAllGlobals());

const snapshot = demoSnapshot(Date.now());
const names = snapshot.characters.map((c) => c.name);

function renderLive() {
  act(() => {
    useBot.getState().onSnapshot(snapshot, Date.now());
    useBot.getState().onConn({ phase: "live" }, Date.now());
  });
  render(
    <StrictMode>
      <App demo />
    </StrictMode>,
  );
  return userEvent.setup();
}

const palette = () => screen.queryByRole("dialog", { name: "Command palette" });
const workspace = () => useSettings.getState().workspace;
const options = () => within(palette()!).getAllByRole("option").map((o) => o.textContent);

it("ctrl_k_opens_and_closes_the_palette", async () => {
  const user = renderLive();
  expect(palette()).toBeNull();
  await user.keyboard("{Control>}k{/Control}");
  expect(palette()).not.toBeNull();
  expect(screen.getByRole("combobox")).toHaveFocus();
  await user.keyboard("{Control>}k{/Control}");
  await waitFor(() => expect(palette()).toBeNull());
});

it("cmd_k_works_too_and_the_browser_default_is_prevented", () => {
  renderLive();
  // `fireEvent` devolve false quando alguém chamou `preventDefault`.
  expect(fireEvent.keyDown(document.body, { key: "k", metaKey: true })).toBe(false);
  expect(useSettings.getState().paletteOpen).toBe(true);
});

it("ctrl_k_works_from_inside_a_field", async () => {
  const user = renderLive();
  act(() => useSettings.getState().go("settings"));
  await user.click(await screen.findByRole("button", { name: "Add connection" }));
  await user.click(screen.getByLabelText("Name"));
  await user.keyboard("{Control>}k{/Control}");
  expect(palette()).not.toBeNull();
});

it("typing_heal_and_enter_goes_to_health_and_closes", async () => {
  const user = renderLive();
  await user.keyboard("{Control>}k{/Control}");
  await user.keyboard("heal{Enter}");
  expect(workspace()).toBe("health");
  await waitFor(() => expect(palette()).toBeNull());
});

it("number_keys_and_comma_switch_workspace", async () => {
  const user = renderLive();
  await user.keyboard("2");
  expect(workspace()).toBe("planner");
  await user.keyboard("3");
  expect(workspace()).toBe("activity");
  await user.keyboard("4");
  expect(workspace()).toBe("health");
  await user.keyboard(",");
  expect(workspace()).toBe("settings");
  await user.keyboard("1");
  expect(workspace()).toBe("fleet");
});

it("number_keys_are_ignored_with_any_modifier", () => {
  renderLive();
  for (const mod of ["ctrlKey", "metaKey", "altKey", "shiftKey"]) {
    fireEvent.keyDown(document.body, { key: "2", [mod]: true });
  }
  expect(workspace()).toBe("fleet");
});

it("typing_a_digit_in_a_field_does_not_navigate", async () => {
  const user = renderLive();
  await user.keyboard(",");
  await user.click(await screen.findByRole("button", { name: "Add connection" }));
  const name = screen.getByLabelText("Name");
  await user.type(name, "2,");
  expect(name).toHaveValue("2,");
  expect(workspace()).toBe("settings");
});

it("number_keys_are_ignored_while_the_palette_or_a_menu_is_open", async () => {
  const user = renderLive();
  await user.click(screen.getByRole("button", { name: /Connection: WSL/ }));
  await user.keyboard("2");
  expect(workspace()).toBe("fleet");
  await user.keyboard("{Escape}");
  await user.keyboard("{Control>}k{/Control}");
  await user.keyboard("2");
  expect(workspace()).toBe("fleet");
  expect(screen.getByRole("combobox")).toHaveValue("2");
});

it("a_character_command_shows_it_in_the_fleet", async () => {
  const user = renderLive();
  await user.keyboard("2");
  await user.keyboard("{Control>}k{/Control}");
  await user.click(screen.getByRole("option", { name: new RegExp(`Show ${names[1]}`) }));
  expect(workspace()).toBe("fleet");
  expect(useSettings.getState().focusedCharacter).toBe(names[1]);
  await waitFor(() => expect(palette()).toBeNull());
});

it("only_inactive_profiles_are_offered", async () => {
  const user = renderLive();
  act(() => useSettings.getState().saveProfile(vm));
  await user.keyboard("{Control>}k{/Control}");
  expect(options().filter((t) => t?.startsWith("Switch to"))).toEqual(["Switch to VM"]);
});

it("the_reconnect_command_calls_the_function_from_the_app", async () => {
  const user = userEvent.setup();
  const reconnect = vi.fn();
  render(<CommandPalette reconnect={reconnect} />);
  act(() => useSettings.getState().setPaletteOpen(true));
  await user.click(screen.getByRole("option", { name: /Reconnect now/ }));
  expect(reconnect).toHaveBeenCalledOnce();
});

it("works_offline_with_no_characters", async () => {
  stubNetwork();
  const user = userEvent.setup();
  render(<App />);
  await user.keyboard("{Control>}k{/Control}");
  expect(options().some((t) => t?.startsWith("Show "))).toBe(false);
  await user.keyboard("reconn");
  // A busca é aproximada: pode sobrar um acerto fraco, mas o melhor vem primeiro (e o Enter o roda).
  expect(options()[0]).toBe("Reconnect now");
});

it("the_title_bar_button_opens_it_and_escape_returns_focus", async () => {
  const user = renderLive();
  const button = screen.getByRole("button", { name: "Search or run a command" });
  await user.click(button);
  expect(palette()).not.toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(palette()).toBeNull());
  await waitFor(() => expect(button).toHaveFocus());
});

it("reopening_starts_with_an_empty_search", async () => {
  const user = renderLive();
  await user.keyboard("{Control>}k{/Control}");
  await user.keyboard("zzzz");
  expect(screen.getByText("No matching commands")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(palette()).toBeNull());
  await user.keyboard("{Control>}k{/Control}");
  expect(screen.getByRole("combobox")).toHaveValue("");
});

it("toggles_reduced_motion_from_the_palette", async () => {
  const user = renderLive();
  await user.keyboard("{Control>}k{/Control}");
  await user.click(screen.getByRole("option", { name: /Turn reduced motion on/ }));
  expect(useSettings.getState().reducedMotion).toBe("on");
});
