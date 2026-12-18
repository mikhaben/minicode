import {
  accountDestinations, accountPlaceAction, canUseReset, heldResetReason, harnessTitle, loginDisplayName, placesBehindToken, refreshUnresolved, usageTone,
  type LoginView, type PlaceAction, type ProviderLogins,
} from "@minicode/core";
import type { AccountsSnapshot } from "@minicode/protocol";

export type AccountPrimaryAction =
  | { kind: "retry" | "signin" | "activate" | "move"; label: string }
  | { kind: "use"; label: string; placeId: string }
  | { kind: "switch"; label: string; loginId: string };

export const forgetIssue = (login: LoginView) => login.placeIds.length ? "Park it first" : null;

export function accountPlaces(view: ProviderLogins, login: LoginView) {
  const behind = login.kind === "oauth" ? placesBehindToken(login, view.places) : [];
  return view.places.filter(place => login.placeIds.includes(place.id)).map(place => ({ place, behindToken: behind.includes(place.id) }));
}


export function accountPrimaryAction(view: ProviderLogins, login: LoginView, failed = false, snapshot?: AccountsSnapshot): AccountPrimaryAction | null {
  if (failed) return { kind: "retry", label: "Try again" };
  if (refreshUnresolved(login) && login.kind === "oauth" && view.provider !== "opencode") return { kind: "signin", label: "Sign in again" };
  if (login.kind === "oauth" && placesBehindToken(login, view.places).length) {
    const own = accountPlaces(view, login).find(item => item.behindToken && !snapshot?.places.find(place => place.id === item.place.id)?.unavailable);
    return own ? { kind: "use", label: `Use in ${harnessTitle(own.place.harness)}`, placeId: own.place.id } : null;
  }
  const stuck = login.usage.kind === "blocked" || (login.usage.kind === "windows" && login.usage.windows.some(window => window.usedPercent >= 100));
  if (login.placeIds.length && stuck && login.kind === "oauth") {
    const next = view.logins.find(other => other.id !== login.id && !other.placeIds.length && other.kind === "oauth" && other.status === "ok"
      && other.usage.kind === "windows" && !other.usage.failedRead && other.usage.windows.length > 0 && other.usage.windows.every(window => usageTone(window.usedPercent) !== "danger")
      && accountDestinations(view, other, snapshot).some(row => row.place.id === login.placeIds[0]));
    if (next) return { kind: "switch", label: `Switch to ${loginDisplayName(next, view.provider)}`, loginId: next.id };
  }
  const action = accountPlaceAction(view, login, snapshot);
  return action ? { kind: action, label: action === "activate" ? "Activate" : "Move to…" } : null;
}


export function accountUseConfirmation(view: ProviderLogins, login: LoginView, placeId: string) {
  const place = view.places.find(item => item.id === placeId)!;
  const count = Math.max(1, place.liveSessions), where = harnessTitle(place.harness), sessions = `${count} running ${count === 1 ? "session" : "sessions"}`;
  return {
    title: `Activate ${loginDisplayName(login, view.provider)} in ${where}?`,
    body: `${where} has ${sessions}. Kept running, they stay on the login they started with until their Claude process restarts. Stopped, each continues with its next message on the new login, and queued messages wait.`,
  };
}

export type AccountMenuAction = "activate" | "move" | "park" | "use" | "reset" | "rename" | "signin" | "reveal" | "replace" | "forget";
export function accountMenuActions(view: ProviderLogins, login: LoginView, failed = false, snapshot?: AccountsSnapshot) {
  const primary = accountPrimaryAction(view, login, failed, snapshot), place = accountPlaceAction(view, login, snapshot);
  return {
    primary,
    place: place && primary?.kind !== place ? place : undefined,
    park: accountPlaces(view, login).some(item => !item.behindToken),
    reset: canUseReset(login, view.places),
    heldReset: heldResetReason(login, view.places),
    signIn: login.kind === "oauth" && view.provider !== "opencode" && primary?.kind !== "signin",
    token: login.kind === "token" || login.kind === "apiKey",
    forgetIssue: forgetIssue(login),
  };
}

export type AccountPickerProps = { view: ProviderLogins; login: LoginView; snapshot?: AccountsSnapshot; action: PlaceAction; useOwnLogin?: boolean };
export type AccountPickerResult = { placeId: string; keepRunning: boolean };
