import { closeModal, openModal } from "../ui/modal";

export interface ShortcutHandlers {
  onPlayPause: () => void;
  onNext: () => void;
  onPrev: () => void;
  onToggleMute: () => void;
  onVolumeDelta: (delta: number) => void;
  onToggleShuffle: () => void;
  onCycleRepeat: () => void;
  onToggleLyrics: () => void;
  onFocusSearch: () => void;
  onOpenQueue: () => void;
  onSeekRelative: (deltaSecs: number) => void;
  onCloseModals: () => void;
}

/** The parts of an event target the guards read. Duck-typed so the guards
 *  work on any element (and in tests without a DOM). */
export interface ShortcutTarget {
  tagName?: string;
  isContentEditable?: boolean;
  getAttribute?(name: string): string | null;
}

const TEXT_ENTRY_TAGS = new Set(["INPUT", "TEXTAREA", "SELECT"]);
const INTERACTIVE_TAGS = new Set(["A", "BUTTON", "SUMMARY", "OPTION", "AUDIO", "VIDEO"]);
const INTERACTIVE_ROLES = new Set([
  "button",
  "link",
  "checkbox",
  "switch",
  "radio",
  "slider",
  "spinbutton",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "tab",
  "textbox",
  "combobox",
  "listitem",
]);

function asTarget(target: EventTarget | ShortcutTarget | null): ShortcutTarget | null {
  if (!target || typeof (target as ShortcutTarget).tagName !== "string") return null;
  return target as ShortcutTarget;
}

/** Typing goes here: letter shortcuts must not fire. */
export function isTextEntryTarget(target: EventTarget | ShortcutTarget | null): boolean {
  const el = asTarget(target);
  if (!el) return false;
  return TEXT_ENTRY_TAGS.has(el.tagName!.toUpperCase()) || el.isContentEditable === true;
}

/** Space already means something here (press a button, toggle a checkbox,
 *  play a focused row), so the global play/pause must leave it alone. */
export function isInteractiveTarget(target: EventTarget | ShortcutTarget | null): boolean {
  const el = asTarget(target);
  if (!el) return false;
  if (isTextEntryTarget(el)) return true;
  if (INTERACTIVE_TAGS.has(el.tagName!.toUpperCase())) return true;
  const role = el.getAttribute?.("role");
  if (role && INTERACTIVE_ROLES.has(role)) return true;
  const tabindex = el.getAttribute?.("tabindex");
  return tabindex != null && tabindex !== "" && Number(tabindex) >= 0;
}

/** A dismissible layer, listed topmost first. */
/** What a Space press does: leave it to the focused control or an IME
 *  composition, swallow auto-repeat so holding Space does not flicker
 *  play/pause, or toggle playback. */
export function spaceAction(event: {
  target: EventTarget | ShortcutTarget | null;
  isComposing?: boolean;
  repeat?: boolean;
}): "ignore" | "swallow" | "toggle" {
  if (event.isComposing || isInteractiveTarget(event.target)) return "ignore";
  return event.repeat ? "swallow" : "toggle";
}

export interface EscapeLayer {
  isOpen(): boolean;
  close(): void;
}

/** The layer Escape should close: the first open one, or null. */
export function topmostOpenLayer<T extends Pick<EscapeLayer, "isOpen">>(
  layers: readonly T[],
): T | null {
  return layers.find((layer) => layer.isOpen()) ?? null;
}

function classLayer(id: string, activeClass = "active"): EscapeLayer {
  return {
    isOpen: () => Boolean(document.getElementById(id)?.classList.contains(activeClass)),
    close: () => {
      const el = document.getElementById(id);
      if (el) closeModal(el, activeClass);
    },
  };
}

/** Dialogs Escape can dismiss, topmost first. The create-playlist dialog
 *  opens from the picker, and both can open over the queue or fullscreen
 *  player, so they come before those. Fullscreen itself closes in
 *  `visualizer.ts` only once none of these is open. */
const ESCAPE_LAYERS: readonly EscapeLayer[] = [
  classLayer("playlist-modal"),
  classLayer("playlist-select-modal"),
  classLayer("smart-playlist-modal"),
  classLayer("shortcuts-modal"),
  classLayer("queue-modal-overlay", "open"),
];

/** True while any dialog that Escape closes is open. */
export function hasOpenModal(): boolean {
  return topmostOpenLayer(ESCAPE_LAYERS) !== null;
}

export function initKeyboardShortcuts(handlers: ShortcutHandlers): void {
  window.addEventListener("keydown", (event) => {
    if (event.defaultPrevented) return;
    if (event.metaKey || event.ctrlKey || event.altKey) return;

    // Escape works from inside a dialog's text field too.
    if (event.key === "Escape") {
      if (hasOpenModal()) {
        event.preventDefault();
        handlers.onCloseModals();
      }
      return;
    }

    if (isTextEntryTarget(event.target)) return;

    switch (event.key) {
      case " ": {
        const action = spaceAction(event);
        if (action === "ignore") return;
        event.preventDefault();
        if (action === "toggle") handlers.onPlayPause();
        break;
      }
      case "ArrowRight":
        if (event.shiftKey) handlers.onNext();
        else handlers.onSeekRelative(10);
        break;
      case "ArrowLeft":
        if (event.shiftKey) handlers.onPrev();
        else handlers.onSeekRelative(-10);
        break;
      case "ArrowUp":
        event.preventDefault();
        handlers.onVolumeDelta(0.05);
        break;
      case "ArrowDown":
        event.preventDefault();
        handlers.onVolumeDelta(-0.05);
        break;
      case "m":
      case "M":
        handlers.onToggleMute();
        break;
      case "s":
      case "S":
        handlers.onToggleShuffle();
        break;
      case "r":
      case "R":
        handlers.onCycleRepeat();
        break;
      case "l":
      case "L":
        handlers.onToggleLyrics();
        break;
      case "/":
        event.preventDefault();
        handlers.onFocusSearch();
        break;
      case "q":
      case "Q":
        handlers.onOpenQueue();
        break;
      default:
        break;
    }
  });

  const shortcutsModal = document.getElementById("shortcuts-modal");
  document.getElementById("customize-shortcuts-btn")?.addEventListener("click", () => {
    if (shortcutsModal) openModal(shortcutsModal);
  });

  const closeShortcuts = () => {
    if (shortcutsModal) closeModal(shortcutsModal);
  };
  document.querySelector(".close-shortcuts")?.addEventListener("click", closeShortcuts);
  shortcutsModal?.querySelector(".modal-overlay")?.addEventListener("click", closeShortcuts);
}

/** Close only the topmost open dialog, so Escape peels one layer at a time
 *  (the queue over the fullscreen player closes before the player does). */
export function closeTopmostModal(): void {
  topmostOpenLayer(ESCAPE_LAYERS)?.close();
}
