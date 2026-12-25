/** Keyboard steps for a slider. */
export interface SliderKeySteps {
  /** Arrow keys. */
  step: number;
  /** PageUp / PageDown. Defaults to 10 steps. */
  bigStep?: number;
}

/** The value a key moves a slider to, clamped to [0, max], or null when the
 *  key is not a slider key. Left/Down lower it; Right/Up raise it. */
export function sliderKeyValue(
  key: string,
  value: number,
  max: number,
  { step, bigStep = step * 10 }: SliderKeySteps,
): number | null {
  const clamp = (next: number) => Math.max(0, Math.min(max, next));
  switch (key) {
    case "ArrowLeft":
    case "ArrowDown":
      return clamp(value - step);
    case "ArrowRight":
    case "ArrowUp":
      return clamp(value + step);
    case "PageDown":
      return clamp(value - bigStep);
    case "PageUp":
      return clamp(value + bigStep);
    case "Home":
      return 0;
    case "End":
      return clamp(max);
    default:
      return null;
  }
}

/** Mirror a slider's value into its ARIA attributes. */
export function setSliderAria(bar: HTMLElement, value: number, max: number, valueText: string): void {
  bar.setAttribute("aria-valuemin", "0");
  bar.setAttribute("aria-valuemax", String(Math.round(max * 100) / 100));
  bar.setAttribute("aria-valuenow", String(Math.round(value * 100) / 100));
  bar.setAttribute("aria-valuetext", valueText);
}

/** Pointer drag + click for horizontal sliders (seek, volume). Pass
 *  `keyboard` to also make it a focusable ARIA slider. */
export function bindDragSlider(
  bar: HTMLElement,
  {
    getMax,
    onSeek,
    onPreview,
    canInteract,
    seekOnMove = false,
    onDragStart,
    onDragEnd,
    keyboard,
  }: {
    getMax: () => number;
    onSeek: (value: number) => void;
    onPreview?: (value: number) => void;
    canInteract?: () => boolean;
    seekOnMove?: boolean;
    onDragStart?: () => void;
    onDragEnd?: () => void;
    keyboard?: SliderKeySteps & {
      label: string;
      getValue: () => number;
    };
  },
): void {
  let dragging = false;

  if (keyboard) {
    bar.setAttribute("role", "slider");
    bar.setAttribute("aria-label", keyboard.label);
    bar.setAttribute("aria-orientation", "horizontal");
    bar.tabIndex = 0;
    bar.addEventListener("keydown", (event) => {
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      if (canInteract?.() === false) return;
      const next = sliderKeyValue(event.key, keyboard.getValue(), getMax(), keyboard);
      if (next === null) return;
      // Claim the key so the global seek/volume shortcuts skip it.
      event.preventDefault();
      onPreview?.(next);
      onSeek(next);
    });
  }

  const valueFromEvent = (event: PointerEvent) => {
    const rect = bar.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    return ratio * getMax();
  };

  const apply = (value: number, commit: boolean) => {
    onPreview?.(value);
    if (commit) onSeek(value);
  };

  const finish = (event: PointerEvent) => {
    if (!dragging) return;
    dragging = false;
    bar.releasePointerCapture(event.pointerId);
    apply(valueFromEvent(event), true);
    onDragEnd?.();
  };

  bar.addEventListener("pointerdown", (event) => {
    if (canInteract?.() === false) return;
    dragging = true;
    onDragStart?.();
    bar.setPointerCapture(event.pointerId);
    apply(valueFromEvent(event), true);
  });

  bar.addEventListener("pointermove", (event) => {
    if (!dragging) return;
    apply(valueFromEvent(event), seekOnMove);
  });

  bar.addEventListener("pointerup", finish);
  bar.addEventListener("pointercancel", finish);
}
