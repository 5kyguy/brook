/**
 * Shared dialog behaviour: remember what had focus, move focus into the
 * dialog, keep Tab inside it while it is open, and give focus back on close.
 * Visibility stays class-driven (`.active` / `.open`) so existing CSS works.
 */

const FOCUSABLE = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

const returnFocus = new WeakMap<HTMLElement, HTMLElement>();
const trapped = new WeakSet<HTMLElement>();

function focusableIn(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    (el) => !el.hidden && el.getClientRects().length > 0,
  );
}

/** Keep Tab and Shift+Tab inside `root` while `isOpen()` is true. Safe to
 *  call more than once per element. */
export function trapTab(root: HTMLElement, isOpen: () => boolean): void {
  if (trapped.has(root)) return;
  trapped.add(root);
  root.addEventListener("keydown", (event) => {
    if (event.key !== "Tab" || !isOpen()) return;
    const items = focusableIn(root);
    if (items.length === 0) {
      event.preventDefault();
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === first || !root.contains(active))) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && (active === last || !root.contains(active))) {
      event.preventDefault();
      first.focus();
    }
  });
}

export interface OpenModalOptions {
  /** Class that shows the dialog. Defaults to `active`. */
  activeClass?: string;
  /** Element to focus first. Defaults to the first focusable child. */
  initialFocus?: HTMLElement | null;
}

export function isModalOpen(modal: HTMLElement | null, activeClass = "active"): boolean {
  return Boolean(modal?.classList.contains(activeClass));
}

export function openModal(modal: HTMLElement, options: OpenModalOptions = {}): void {
  const activeClass = options.activeClass ?? "active";
  if (!modal.classList.contains(activeClass)) {
    const previous = document.activeElement;
    if (previous instanceof HTMLElement && !modal.contains(previous)) {
      returnFocus.set(modal, previous);
    }
  }
  modal.classList.add(activeClass);
  trapTab(modal, () => modal.classList.contains(activeClass));
  const target = options.initialFocus ?? focusableIn(modal)[0];
  target?.focus();
}

export function closeModal(modal: HTMLElement, activeClass = "active"): void {
  if (!modal.classList.contains(activeClass)) return;
  modal.classList.remove(activeClass);
  const previous = returnFocus.get(modal);
  returnFocus.delete(modal);
  if (previous?.isConnected) previous.focus();
}
