import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createSettings, useSettings } from "@/state/settings";
import { resetStores } from "@/test/stores";
import { Settings } from "./Settings";

beforeEach(resetStores);

const renderSettings = () =>
  render(
    <TooltipProvider>
      <Settings />
    </TooltipProvider>,
  );

async function addConnection(url: string) {
  const user = userEvent.setup();
  renderSettings();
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
  renderSettings();
  await user.click(screen.getByRole("button", { name: "Add connection" }));
  expect(screen.getByLabelText("Token")).toHaveAttribute("type", "password");
  expect(screen.getByText(/stored in this browser/i)).toBeInTheDocument();
});

it("the_last_profile_cannot_be_deleted", () => {
  renderSettings();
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
  renderSettings();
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
