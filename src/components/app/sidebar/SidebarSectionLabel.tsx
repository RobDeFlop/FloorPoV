interface SidebarSectionLabelProps {
  label: string;
}

export function SidebarSectionLabel({ label }: SidebarSectionLabelProps) {
  return (
    <div className="mb-2 flex items-center gap-2 text-xs font-semibold uppercase tracking-caps text-neutral-300">
      {label}
    </div>
  );
}
