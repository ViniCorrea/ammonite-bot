import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useSettings } from "@/state/settings";
import { useToasts } from "@/state/toasts";
import { resetStores } from "@/test/stores";
import { ToastStack } from "./ToastStack";

beforeEach(resetStores);

it("shows_undo_in_portuguese_runs_it_once_and_leaves", async () => {
  useSettings.setState({ language: "pt-BR", reducedMotion: "on" });
  const undo = vi.fn(async () => {});
  render(<ToastStack />);
  act(() => void useToasts.getState().push({ kind: "success", message: "Ayla em pausa", undo }));
  await userEvent.click(screen.getByRole("button", { name: "Desfazer" }));
  expect(undo).toHaveBeenCalledTimes(1);
  expect(useToasts.getState().toasts).toEqual([]);
});

it("announces_errors_and_can_be_dismissed", async () => {
  render(<ToastStack />);
  act(() => void useToasts.getState().push({ kind: "error", message: "boom" }));
  expect(screen.getByRole("alert")).toHaveTextContent("boom");
  await userEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(useToasts.getState().toasts).toEqual([]);
});
