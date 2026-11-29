import { render, screen } from "@testing-library/react";
import { CooldownRing } from "./CooldownRing";

it("shows_the_seconds_left_on_the_anchor", () => {
  const anchor = { expiresAt: "x", endsAt: Date.now() + 12_000, totalMs: 40_000 };
  render(<CooldownRing anchor={anchor} frozen={false} size={40} />);
  expect(screen.getByText("12s")).toBeInTheDocument();
});

it("frozen_shows_a_dash", () => {
  const anchor = { expiresAt: "x", endsAt: Date.now() + 12_000, totalMs: 40_000 };
  render(<CooldownRing anchor={anchor} frozen size={40} />);
  expect(screen.getByText("—")).toBeInTheDocument();
  expect(screen.queryByText("12s")).not.toBeInTheDocument();
});

it("expired_reads_ready", () => {
  const anchor = { expiresAt: "x", endsAt: Date.now() - 1_000, totalMs: 40_000 };
  render(<CooldownRing anchor={anchor} frozen={false} size={40} />);
  expect(screen.getByText("ready")).toBeInTheDocument();
});

it("long_cooldowns_show_minutes_and_seconds", () => {
  const anchor = { expiresAt: "x", endsAt: Date.now() + 125_000, totalMs: 200_000 };
  render(<CooldownRing anchor={anchor} frozen={false} size={40} />);
  expect(screen.getByText("2:05")).toBeInTheDocument();
});
