import type { TrackFilter } from "../types";
import { errorMessage } from "./dom";

/** What a list shows when it has no rows. Keeping empty, no-match, and error
 *  apart lets each say what happened and what to do next. */
export type ListState =
  | { kind: "empty"; message: string }
  | { kind: "no-match"; message: string }
  | { kind: "error"; error: unknown; fallback: string };

export interface ListStateView {
  text: string;
  /** `alert` for failures, `status` for calm empty states. */
  role: "alert" | "status";
  className: string;
  retry: boolean;
}

export function describeListState(state: ListState, canRetry: boolean): ListStateView {
  switch (state.kind) {
    case "error":
      return {
        text: errorMessage(state.error, state.fallback),
        role: "alert",
        className: "placeholder-text list-state list-state--error",
        retry: canRetry,
      };
    case "no-match":
      return {
        text: state.message,
        role: "status",
        className: "placeholder-text list-state list-state--no-match",
        retry: false,
      };
    case "empty":
      return {
        text: state.message,
        role: "status",
        className: "placeholder-text list-state list-state--empty",
        retry: false,
      };
  }
}

/** Replace `container` with a state message, plus a Retry button for errors
 *  when `onRetry` is given. Text goes in through `textContent`. */
export function renderListState(
  container: HTMLElement,
  state: ListState,
  onRetry?: () => void,
): void {
  const view = describeListState(state, Boolean(onRetry));
  const box = document.createElement("div");
  box.className = view.className;
  box.setAttribute("role", view.role);
  const text = document.createElement("p");
  text.className = "list-state-text";
  text.textContent = view.text;
  box.appendChild(text);
  if (view.retry && onRetry) {
    const retry = document.createElement("button");
    retry.type = "button";
    retry.className = "btn-secondary list-state-retry";
    retry.textContent = "Retry";
    retry.addEventListener("click", () => onRetry());
    box.appendChild(retry);
  }
  container.replaceChildren(box);
}

/** True when a filter narrows the result set (sorting and paging do not), so
 *  zero rows means "nothing matches" rather than "library is empty". */
export function hasActiveFilter(filter: TrackFilter | undefined): boolean {
  if (!filter) return false;
  return Boolean(filter.query?.trim() || filter.artist || filter.album || filter.year != null);
}
