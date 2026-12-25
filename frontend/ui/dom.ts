/** Escape text for HTML element content and quoted attribute values. The one
 *  shared copy: every `innerHTML` template in the UI goes through this. */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

export function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return "0:00";
  const total = Math.floor(secs);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  }
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

export function trackLabel(track: { title: string | null; artist: string | null; id: string }): string {
  return track.title?.trim() || track.artist?.trim() || track.id;
}

export function trackArtist(track: { artist: string | null }): string {
  return track.artist?.trim() || "Unknown artist";
}

export function trackSubtitle(track: { artist: string | null; album: string | null }): string {
  const parts = [track.artist, track.album].filter(Boolean);
  return parts.join(" · ") || "Unknown artist";
}

export type ToastTone = "info" | "error";

export function showToast(message: string, durationMs = 3200, tone: ToastTone = "info"): void {
  let toast = document.getElementById("brook-toast");
  if (!toast) {
    toast = document.createElement("div");
    toast.id = "brook-toast";
    toast.setAttribute("aria-atomic", "true");
    document.body.appendChild(toast);
  }
  // Errors interrupt (alert); everything else waits its turn (status).
  toast.setAttribute("role", tone === "error" ? "alert" : "status");
  toast.classList.toggle("is-error", tone === "error");
  toast.textContent = message;
  toast.classList.add("visible");
  window.clearTimeout((showToast as { timer?: number }).timer);
  (showToast as { timer?: number }).timer = window.setTimeout(() => {
    toast?.classList.remove("visible");
  }, durationMs);
}

/** A readable message for a failed action. Tauri rejects `invoke` with a
 *  plain string, so accept that as well as `Error`. */
export function errorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return fallback;
}

/** Run a mutation and show its failure as an error toast instead of dropping
 *  it. Resolves to `undefined` when the action threw. */
export async function runWithErrorToast<T>(
  action: () => Promise<T>,
  fallback: string,
): Promise<T | undefined> {
  try {
    return await action();
  } catch (error) {
    console.error(error);
    showToast(errorMessage(error, fallback), 5000, "error");
    return undefined;
  }
}

/** Enter and Space activate buttons, rows, and cards. */
export function isActivationKey(event: Pick<KeyboardEvent, "key">): boolean {
  return event.key === "Enter" || event.key === " " || event.key === "Spacebar";
}

/** Make a non-button element reachable and operable from the keyboard: it
 *  joins the tab order and Enter/Space on the element itself activate it.
 *  Keys pressed on a nested control (like a heart button) are left alone. */
export function makeActivatable(
  el: HTMLElement,
  onActivate: () => void,
  options: { role?: string; label?: string } = {},
): void {
  el.tabIndex = 0;
  if (options.role) el.setAttribute("role", options.role);
  if (options.label) el.setAttribute("aria-label", options.label);
  el.addEventListener("keydown", (event) => {
    if (event.target !== el || !isActivationKey(event)) return;
    event.preventDefault();
    onActivate();
  });
}
