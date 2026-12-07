"use client";

import { MotionConfig, motion } from "motion/react";
import { useEffect, useState, type ReactNode } from "react";

interface NavLink {
  label: string;
  href: string;
}

export function SectionNav({ links }: { links: NavLink[] }) {
  const [activeHref, setActiveHref] = useState<string | null>(null);

  useEffect(() => {
    const sections = links
      .map((link) => document.querySelector<HTMLElement>(link.href))
      .filter((section): section is HTMLElement => section !== null);
    // A thin band near the top of the viewport decides which section counts as current.
    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries.find((entry) => entry.isIntersecting);
        if (visible) setActiveHref(`#${visible.target.id}`);
      },
      { rootMargin: "-30% 0px -65% 0px" },
    );
    sections.forEach((section) => observer.observe(section));
    return () => observer.disconnect();
  }, [links]);

  return (
    <>
      {links.map((link) => {
        const isActive = link.href === activeHref;
        return (
          <a
            key={link.href}
            href={link.href}
            aria-current={isActive ? "true" : undefined}
            className={`relative hidden rounded-sm px-3 py-1.5 text-xs uppercase tracking-[0.14em] transition-colors hover:bg-white/5 hover:text-neutral-100 sm:block ${
              isActive ? "text-emerald-100" : "text-neutral-400"
            }`}
          >
            {link.label}
            {isActive && (
              <motion.span
                layoutId="section-nav-indicator"
                className="absolute inset-x-3 -bottom-[11px] h-px bg-emerald-300/80"
                transition={{ type: "spring", stiffness: 500, damping: 40 }}
              />
            )}
          </a>
        );
      })}
    </>
  );
}

export const EASE_OUT: [number, number, number, number] = [0.22, 1, 0.36, 1];

export function MotionRoot({ children }: { children: ReactNode }) {
  // "user" drops transform animations when the visitor prefers reduced motion.
  return <MotionConfig reducedMotion="user">{children}</MotionConfig>;
}
