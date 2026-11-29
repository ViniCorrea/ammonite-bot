import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { useToasts } from "@/state/toasts";
import { resetStores } from "@/test/stores";
import { ToastStack } from "./ToastStack";

beforeEach(() => {
  resetStores();
  useBot.getState().onConn({ phase: "live" }, Date.now());
});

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

it("undo_is_disabled_while_not_live_so_it_is_not_lost", async () => {
  const undo = vi.fn(async () => {});
  render(<ToastStack />);
  act(() => void useToasts.getState().push({ kind: "success", message: "m", undo }));
  act(() => useBot.getState().onConn({ phase: "down", reason: "lost" }, Date.now()));
  const button = screen.getByRole("button", { name: "Undo" });
  expect(button).toBeDisabled();
  await userEvent.click(button);
  expect(undo).not.toHaveBeenCalled();
  expect(useToasts.getState().toasts).toHaveLength(1);
  act(() => useBot.getState().onConn({ phase: "live" }, Date.now()));
  expect(button).toBeEnabled();
});
