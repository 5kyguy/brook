export const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";

type MotionWindow = { matchMedia?: (query: string) => { matches: boolean } };

function motionWindow(): MotionWindow | undefined {
  return typeof window === "undefined" ? undefined : (window as unknown as MotionWindow);
}

/** True when the desktop asks for reduced motion. */
export function prefersReducedMotion(): boolean {
  const win = motionWindow();
  if (typeof win?.matchMedia !== "function") return false;
  return win.matchMedia(REDUCED_MOTION_QUERY).matches;
}

/** Call `onChange` when the reduced-motion preference flips at runtime. */
export function onReducedMotionChange(onChange: (reduced: boolean) => void): void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
  const query = window.matchMedia(REDUCED_MOTION_QUERY);
  query.addEventListener?.("change", (event) => onChange(event.matches));
}
