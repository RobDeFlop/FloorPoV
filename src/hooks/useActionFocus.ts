import { useLayoutEffect, useRef, type FocusEvent, type RefObject } from "react";

/** Keep focus with a disabled or replaced action, unless the user moved elsewhere. */
export function useActionFocus(pending: boolean, fallback?: RefObject<HTMLElement | null>) {
  const ref = useRef<HTMLButtonElement>(null);
  const owned = useRef(false);
  useLayoutEffect(() => {
    if (!owned.current) return;
    if (pending) {
      const moved = () => { owned.current = false; };
      document.addEventListener("focusin", moved);
      return () => document.removeEventListener("focusin", moved);
    }
    if (document.activeElement === ref.current) return;
    owned.current = false;
    if (document.activeElement === document.body) (ref.current ?? fallback?.current)?.focus();
  });

  return {
    ref,
    onFocus: () => { owned.current = true; },
    onBlur: (event: FocusEvent<HTMLButtonElement>) => {
      // React detaches the ref before removing a keyed button. A normal blur relinquishes focus.
      if (ref.current === event.currentTarget && !event.currentTarget.disabled) owned.current = false;
    },
  };
}
