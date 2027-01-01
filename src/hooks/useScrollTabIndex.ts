import { useLayoutEffect, useState, type RefObject } from "react";

/** A named scroll region joins the Tab order only when the keyboard can scroll it. */
export function useScrollTabIndex(
  ref: RefObject<HTMLElement | null>,
  content?: RefObject<HTMLElement | null>,
): 0 | -1 {
  const [overflowing, setOverflowing] = useState(false);
  useLayoutEffect(() => {
    const region = ref.current;
    if (!region) return;
    const measure = () => {
      // Row entrance transforms change scrollHeight without resizing the list's layout box.
      const height = content?.current?.offsetHeight ?? region.scrollHeight;
      setOverflowing(height > region.clientHeight);
    };
    measure();
    const observer = new window.ResizeObserver(measure);
    observer.observe(region);
    for (const child of region.children) observer.observe(child);
    return () => observer.disconnect();
  });
  return overflowing ? 0 : -1;
}
