import { type ReactNode } from "react";

interface SettingsSectionProps {
  title: string;
  icon: ReactNode;
  children: ReactNode;
  embedded?: boolean;
}

const BASE_SECTION_CLASS_NAME =
  "rounded-sm border border-white/10 bg-(--surface-1)/80 p-3.5";
const EMBEDDED_SECTION_CLASS_NAME =
  "border-t border-white/10 pt-5 first:border-t-0 first:pt-0";
const HEADING_CLASS_NAME =
  "mb-3 inline-flex items-center gap-2 text-sm font-semibold text-neutral-100";

export function SettingsSection({ title, icon, children, embedded = false }: SettingsSectionProps) {
  // Embedded sections sit inside a settings group, whose title is the h2.
  const Heading = embedded ? "h3" : "h2";

  return (
    <section className={embedded ? EMBEDDED_SECTION_CLASS_NAME : BASE_SECTION_CLASS_NAME}>
      <Heading className={HEADING_CLASS_NAME}>
        {icon}
        {title}
      </Heading>
      {children}
    </section>
  );
}
