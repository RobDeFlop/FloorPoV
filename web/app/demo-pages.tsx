"use client";

import {
  AppWindow,
  CheckCircle2,
  ChevronDown,
  Clapperboard,
  Clock3,
  FileText,
  Film,
  Folder,
  HardDrive,
  Keyboard,
  LoaderCircle,
  Monitor,
  Moon,
  Play,
  RefreshCw,
  Settings2,
  Shield,
  ShieldCheck,
  Sun,
  Swords,
  Terminal,
  Trash2,
  Trophy,
  UploadCloud,
  type LucideIcon,
} from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";

// Mockups of the desktop app's Home, game mode, Settings, and Upload pages. Class names and
// copy follow those components. The sessions and the account are sample data.

export type GameModeView = "Mythic+" | "Raid" | "PvP";

interface Session {
  id: string;
  mode: GameModeView;
  zone: string;
  encounter: string;
  date: string;
  daysAgo: number;
  size: string;
}

const FOOTAGE_SESSION_ID = "raid-1";

const SESSIONS: Session[] = [
  { id: "raid-1", mode: "Raid", zone: "The Venomous Abyss", encounter: "The Coiled Altar", date: "Today, 23:01", daysAgo: 0, size: "586 MB" },
  { id: "mplus-1", mode: "Mythic+", zone: "The Dawnbreaker", encounter: "+12", date: "Today, 20:14", daysAgo: 0, size: "2.9 GB" },
  { id: "raid-2", mode: "Raid", zone: "The Venomous Abyss", encounter: "The Coiled Altar", date: "Yesterday, 22:47", daysAgo: 1, size: "412 MB" },
  { id: "pvp-1", mode: "PvP", zone: "Nagrand Arena", encounter: "Match", date: "Yesterday, 19:30", daysAgo: 1, size: "318 MB" },
  { id: "mplus-2", mode: "Mythic+", zone: "Ara-Kara, City of Echoes", encounter: "+11", date: "3 days ago", daysAgo: 3, size: "2.4 GB" },
  { id: "pvp-2", mode: "PvP", zone: "Warsong Gulch", encounter: "Match", date: "5 days ago", daysAgo: 5, size: "1.1 GB" },
  { id: "mplus-3", mode: "Mythic+", zone: "Priory of the Sacred Flame", encounter: "+10", date: "2 weeks ago", daysAgo: 14, size: "2.7 GB" },
];

const MODE_PAGES: Record<GameModeView, { icon: LucideIcon; description: string; zone: string; encounter: string }> = {
  "Mythic+": { icon: Swords, description: "Browse sessions and inspect pulls, events, and pace.", zone: "Dungeon", encounter: "Encounter" },
  Raid: { icon: Shield, description: "Browse sessions and review timelines and key events.", zone: "Raid", encounter: "Boss" },
  PvP: { icon: Trophy, description: "Browse sessions and analyze footage and combat metadata.", zone: "Map", encounter: "Match" },
};

const CARD = "rounded-sm border border-white/10 bg-[rgba(14,14,16,0.8)]";
const FIELD =
  "w-full rounded-sm border border-white/20 bg-black/20 px-3 py-2 text-sm text-neutral-200 " +
  "placeholder:text-neutral-500 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/45";
const BUTTON =
  "inline-flex items-center justify-center gap-2 rounded-sm border px-4 py-2 text-sm transition-colors " +
  "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/45 " +
  "disabled:cursor-not-allowed disabled:opacity-50";
const BUTTON_PRIMARY = `${BUTTON} border-emerald-300/35 bg-emerald-500/12 text-emerald-100 enabled:hover:bg-emerald-500/20`;
const BUTTON_SECONDARY = `${BUTTON} border-white/20 bg-white/6 text-neutral-100 enabled:hover:bg-white/12`;
const BUTTON_DANGER = `${BUTTON} border-rose-300/35 bg-rose-500/14 text-rose-100 enabled:hover:bg-rose-500/22`;
const SMALL_BUTTON =
  "inline-flex h-7 items-center gap-1 rounded-sm border border-white/20 bg-black/20 px-2 text-xs " +
  "text-neutral-200 transition-colors hover:bg-white/10";

function PageTitle({ icon: Icon, title, description, action }: {
  icon: LucideIcon;
  title: string;
  description: string;
  action?: ReactNode;
}) {
  return (
    <header className="flex shrink-0 items-center gap-3 border-b border-white/10 px-6 py-4">
      <Icon className="h-4 w-4 shrink-0 text-neutral-300" aria-hidden="true" />
      <div>
        <p className="text-lg font-semibold text-neutral-100">{title}</p>
        <p className="mt-1 text-sm text-neutral-400">{description}</p>
      </div>
      {action && <div className="ml-auto">{action}</div>}
    </header>
  );
}

function Select({ label, options, value, onChange, help }: {
  label: string;
  options: string[];
  value?: string;
  onChange?: (value: string) => void;
  help?: string;
}) {
  const id = useId();
  return (
    <div className="min-w-0">
      <label htmlFor={id} className="mb-2 block text-sm text-neutral-300">{label}</label>
      <select
        id={id}
        className={`${FIELD} bg-neutral-900`}
        {...(onChange
          ? { value, onChange: (event) => onChange(event.target.value) }
          : { defaultValue: value })}
      >
        {options.map((option) => (
          <option key={option}>{option}</option>
        ))}
      </select>
      {help && <p className="mt-1 text-xs text-neutral-400">{help}</p>}
    </div>
  );
}

function TextField({ label, help, ...inputProps }: {
  label: string;
  help?: string;
  type?: string;
  value?: string;
  defaultValue?: string;
  placeholder?: string;
  readOnly?: boolean;
  onChange?: (event: React.ChangeEvent<HTMLInputElement>) => void;
}) {
  const id = useId();
  return (
    <div className="min-w-0">
      <label htmlFor={id} className="mb-2 block text-sm text-neutral-300">{label}</label>
      <input id={id} type="text" className={FIELD} {...inputProps} />
      {help && <p className="mt-1 text-xs text-neutral-400">{help}</p>}
    </div>
  );
}

function Toggle({ label, description, checked, defaultChecked, onChange }: {
  label: string;
  description?: string;
  checked?: boolean;
  defaultChecked?: boolean;
  onChange?: (checked: boolean) => void;
}) {
  return (
    <label className="flex items-start gap-3 rounded-sm border border-white/20 bg-black/20 px-3 py-2.5 text-neutral-200">
      <input
        type="checkbox"
        className="mt-0.5 h-4 w-4 shrink-0 accent-emerald-500"
        checked={checked}
        defaultChecked={defaultChecked}
        onChange={onChange && ((event) => onChange(event.target.checked))}
      />
      <span>
        <span className="block text-sm">{label}</span>
        {description && <span className="mt-1 block text-xs text-neutral-400">{description}</span>}
      </span>
    </label>
  );
}

function sessionTitle(session: Session): string {
  return `${session.zone} · ${session.encounter}`;
}

function SessionRow({ session, onOpen, onDelete, showMode = false }: {
  session: Session;
  onOpen: () => void;
  onDelete?: () => void;
  showMode?: boolean;
}) {
  return (
    <div className="flex items-center gap-2 rounded-sm border border-white/15 bg-black/25 p-3 transition-colors hover:border-emerald-300/45 hover:bg-emerald-500/10">
      <button type="button" onClick={onOpen} className="min-w-0 flex-1 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-emerald-300/60">
        <span className="flex items-center gap-2">
          <span className="truncate text-sm font-medium text-neutral-100">{sessionTitle(session)}</span>
          {showMode && (
            <span className="shrink-0 rounded-full border border-emerald-300/25 bg-emerald-500/10 px-1.5 py-0.5 text-[10px] uppercase tracking-wide text-emerald-200">
              {session.mode}
            </span>
          )}
        </span>
        <span className="mt-1 inline-flex items-center gap-1.5 text-xs text-neutral-400">
          <Clock3 className="h-3 w-3" aria-hidden="true" />
          {session.date} · {session.size}
        </span>
      </button>
      {onDelete && (
        <button
          type="button"
          onClick={onDelete}
          aria-label={`Delete recording ${sessionTitle(session)}`}
          title="Delete recording"
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-sm border border-white/10 bg-black/20 text-neutral-400 transition-colors hover:border-rose-300/35 hover:bg-rose-500/15 hover:text-rose-200"
        >
          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

// Only one session has footage, so the others say so instead of opening an empty player.
function useOpenSession(onOpenFootage: () => void) {
  const [notice, setNotice] = useState<string | null>(null);
  function open(session: Session) {
    if (session.id === FOOTAGE_SESSION_ID) {
      setNotice(null);
      onOpenFootage();
      return;
    }
    setNotice(`This demo has footage for The Coiled Altar only. In the app, ${sessionTitle(session)} opens the same way.`);
  }
  return { notice, open };
}

function Notice({ text }: { text: string | null }) {
  return (
    <p role="status" className={text ? "mb-3 rounded-sm border border-amber-300/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-200" : "sr-only"}>
      {text}
    </p>
  );
}

export function HomeView({ onOpenFootage }: { onOpenFootage: () => void }) {
  const [query, setQuery] = useState("");
  const { notice, open } = useOpenSession(onOpenFootage);
  const matches = SESSIONS.filter((session) =>
    `${sessionTitle(session)} ${session.mode}`.toLowerCase().includes(query.trim().toLowerCase()),
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageTitle icon={Clapperboard} title="Home" description="Review recent recordings and continue where you left off." />
      <button
        type="button"
        onClick={onOpenFootage}
        aria-label="Open the latest recording"
        className="group relative h-[360px] shrink-0 overflow-hidden bg-neutral-950"
      >
        <span className="absolute inset-y-0 left-1/2 aspect-video -translate-x-1/2 bg-[url(/screenshots/video-analysis.webp)] bg-[length:152.4%_auto] bg-[position:45.3%_70.7%] opacity-70 transition-opacity group-hover:opacity-100" />
        <span className="absolute left-1/2 top-1/2 flex size-16 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-white/25 bg-black/70 transition-transform group-hover:scale-110 motion-reduce:transition-none">
          <Play className="size-6 translate-x-0.5 text-white" />
        </span>
      </button>
      <div className="min-h-0 flex-1 overflow-y-auto border-t border-white/10 px-4 py-3">
        <p className="inline-flex items-center gap-2 text-sm font-medium text-neutral-100">
          <Film className="h-4 w-4 text-neutral-300" />
          Recent recordings
        </p>
        <p className="mb-2 mt-1 text-xs text-neutral-400">Your latest sessions across Mythic+, raid, and PvP.</p>
        <input
          type="search"
          aria-label="Search recordings"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search by title, zone, encounter, or file name"
          className={`${FIELD} mb-2`}
        />
        <Notice text={notice} />
        {matches.length === 0 ? (
          <p className="py-4 text-sm text-neutral-300">No recordings match your search</p>
        ) : (
          <ul className="space-y-1.5">
            {matches.map((session) => (
              <li key={session.id}>
                <SessionRow session={session} onOpen={() => open(session)} showMode />
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

const DATE_RANGES: Record<string, number> = {
  "All time": Number.POSITIVE_INFINITY,
  "Last 24h": 0,
  "Last 7 days": 7,
  "Last 30 days": 30,
};

export function SessionsView({ mode, onOpenFootage }: {
  mode: GameModeView;
  onOpenFootage: () => void;
}) {
  const page = MODE_PAGES[mode];
  const [query, setQuery] = useState("");
  const [zone, setZone] = useState("All");
  const [encounter, setEncounter] = useState("All");
  const [dateRange, setDateRange] = useState("All time");
  const [deletedIds, setDeletedIds] = useState<string[]>([]);
  const [pendingDelete, setPendingDelete] = useState<Session | null>(null);
  const { notice, open } = useOpenSession(onOpenFootage);
  const refreshRef = useRef<HTMLButtonElement>(null);
  const deleteTriggerRef = useRef<HTMLElement | null>(null);

  function requestDelete(session: Session) {
    deleteTriggerRef.current = document.activeElement as HTMLElement | null;
    setPendingDelete(session);
  }

  function cancelDelete() {
    setPendingDelete(null);
    deleteTriggerRef.current?.focus();
  }

  // The deleted row takes its button with it, so focus moves to Refresh, which brings it back.
  function confirmDelete(session: Session) {
    setDeletedIds((ids) => [...ids, session.id]);
    setPendingDelete(null);
    refreshRef.current?.focus();
  }

  function handleDialogKeyDown(keyEvent: React.KeyboardEvent<HTMLDivElement>) {
    if (keyEvent.key === "Escape") cancelDelete();
    if (keyEvent.key !== "Tab") return;
    keyEvent.preventDefault();
    const buttons = [...keyEvent.currentTarget.querySelectorAll("button")];
    const step = keyEvent.shiftKey ? -1 : 1;
    const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
    buttons[(current + step + buttons.length) % buttons.length]?.focus();
  }

  const modeSessions = SESSIONS.filter((session) => session.mode === mode && !deletedIds.includes(session.id));
  const matches = modeSessions.filter(
    (session) =>
      (zone === "All" || session.zone === zone) &&
      (encounter === "All" || session.encounter === encounter) &&
      session.daysAgo <= DATE_RANGES[dateRange] &&
      sessionTitle(session).toLowerCase().includes(query.trim().toLowerCase()),
  );
  const unique = (values: string[]) => ["All", ...new Set(values)];

  return (
    <div className="relative flex h-full min-h-0 flex-col">
      <PageTitle icon={page.icon} title={`${mode} sessions`} description={page.description} />
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
        <div className="mb-3 rounded-sm border border-white/10 bg-black/20 p-2.5">
          <div className="mb-2 flex items-center justify-between">
            <p className="inline-flex items-center gap-2 text-xs font-medium uppercase tracking-[0.09em] text-neutral-300">
              <Film className="h-3.5 w-3.5 text-neutral-400" aria-hidden="true" />
              Session filters
            </p>
            {/* Refresh also brings deleted samples back, so the demo can be replayed. */}
            <button ref={refreshRef} type="button" onClick={() => setDeletedIds([])} className={SMALL_BUTTON}>
              <RefreshCw className="h-3.5 w-3.5" />
              Refresh
            </button>
          </div>
          <div className="grid grid-cols-[2fr_1fr_1fr_1fr] gap-2">
            <TextField
              label="Search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={`Search by title, ${page.zone.toLowerCase()}, or ${page.encounter.toLowerCase()}`}
            />
            <Select label={page.zone} value={zone} onChange={setZone} options={unique(modeSessions.map((s) => s.zone))} />
            <Select label={page.encounter} value={encounter} onChange={setEncounter} options={unique(modeSessions.map((s) => s.encounter))} />
            <Select label="Date" value={dateRange} onChange={setDateRange} options={Object.keys(DATE_RANGES)} />
          </div>
        </div>
        <Notice text={notice} />
        {matches.length === 0 ? (
          <p className="text-xs text-neutral-400">
            {modeSessions.length === 0 ? `No ${mode} sessions found yet.` : "No sessions match the current filters."}
          </p>
        ) : (
          <ul className="space-y-2">
            <AnimatePresence initial={false}>
              {matches.map((session) => (
                <motion.li key={session.id} exit={{ opacity: 0, x: -24 }}>
                  <SessionRow session={session} onOpen={() => open(session)} onDelete={() => requestDelete(session)} />
                </motion.li>
              ))}
            </AnimatePresence>
          </ul>
        )}
      </div>
      {pendingDelete && (
        <div
          className="absolute inset-0 z-10 flex items-center justify-center bg-black/70"
          onKeyDown={handleDialogKeyDown}
          // A click on the backdrop would otherwise take focus, and the keys, out of the dialog.
          onMouseDown={(mouseEvent) => {
            if (mouseEvent.target === mouseEvent.currentTarget) mouseEvent.preventDefault();
          }}
        >
          <div role="alertdialog" aria-modal="true" aria-label="Delete recording?" className="w-[26rem] rounded-sm border border-white/15 bg-neutral-900 p-4">
            <p className="text-sm font-semibold text-neutral-100">Delete recording?</p>
            <p className="mt-2 text-sm text-neutral-400">
              This will permanently delete <span className="font-medium text-neutral-100">{sessionTitle(pendingDelete)}</span>. This action cannot be undone.
            </p>
            <div className="mt-4 flex justify-end gap-2">
              <button type="button" autoFocus onClick={cancelDelete} className={BUTTON_SECONDARY}>Cancel</button>
              <button
                type="button"
                onClick={() => confirmDelete(pendingDelete)}
                className={BUTTON_DANGER}
              >
                Delete
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function SettingsGroup({ title, description, icon: Icon, defaultOpen = false, children }: {
  title: string;
  description: string;
  icon: LucideIcon;
  defaultOpen?: boolean;
  children: ReactNode;
}) {
  const [isOpen, setIsOpen] = useState(defaultOpen);
  return (
    <section className={`overflow-hidden rounded-sm border bg-[rgba(14,14,16,0.8)] ${isOpen ? "border-emerald-300/25" : "border-white/10"}`}>
      <button
        type="button"
        aria-expanded={isOpen}
        onClick={() => setIsOpen((open) => !open)}
        className="flex min-h-16 w-full items-center gap-3 px-4 py-3 text-left hover:bg-white/5"
      >
        <span className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-sm ${isOpen ? "bg-emerald-300/10 text-emerald-200" : "bg-white/5 text-neutral-300"}`}>
          <Icon className="h-4 w-4" aria-hidden="true" />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-semibold text-neutral-100">{title}</span>
          <span className="mt-0.5 block text-xs text-neutral-500">{description}</span>
        </span>
        <ChevronDown className={`h-4 w-4 text-neutral-400 transition-transform ${isOpen ? "rotate-180" : ""}`} aria-hidden="true" />
      </button>
      <div hidden={!isOpen} className="space-y-4 border-t border-white/10 p-4">{children}</div>
    </section>
  );
}

function PathField({ label, path }: { label: string; path: string }) {
  const [value, setValue] = useState("");
  return (
    <div className="flex items-end gap-2">
      <div className="flex-1">
        <TextField label={label} value={value} readOnly placeholder="No folder selected" />
      </div>
      <button type="button" onClick={() => setValue(path)} className={BUTTON_SECONDARY}>
        <Folder className="h-4 w-4" />
        Browse
      </button>
    </div>
  );
}

const USED_STORAGE_GB = 12.4;

export function SettingsView({ isRecording }: { isRecording: boolean }) {
  const [captureSource, setCaptureSource] = useState("Primary monitor");
  const [hasSystemAudio, setHasSystemAudio] = useState(false);
  const [maxStorage, setMaxStorage] = useState("30");
  const [hasChanges, setHasChanges] = useState(false);
  // Remounting the fields restores their defaults when the visitor cancels.
  const [formVersion, setFormVersion] = useState(0);
  const usage = Math.min(100, (USED_STORAGE_GB / Math.max(5, Number(maxStorage) || 5)) * 100);

  function cancel() {
    setCaptureSource("Primary monitor");
    setHasSystemAudio(false);
    setMaxStorage("30");
    setFormVersion((version) => version + 1);
    setHasChanges(false);
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageTitle
        icon={Settings2}
        title="Settings"
        description="Choose your recording settings."
        action={
          (isRecording || hasChanges) && (
            <p className="rounded-sm border border-amber-300/30 bg-amber-500/10 px-2.5 py-1.5 text-xs text-amber-200">
              {isRecording ? "Settings locked while recording" : "Unsaved changes"}
            </p>
          )
        }
      />
      <fieldset
        key={formVersion}
        disabled={isRecording}
        onChange={() => setHasChanges(true)}
        className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-5 disabled:opacity-50"
      >
        <SettingsGroup title="Recording" description="What FloorPoV captures and how it sounds" icon={Monitor} defaultOpen>
          <Select
            label="Capture source"
            value={captureSource}
            onChange={setCaptureSource}
            options={["Primary monitor", "Specific window"]}
            help="Record your primary monitor or a specific window."
          />
          {captureSource === "Specific window" && (
            <Select label="Window" options={["World of Warcraft", "Discord"]} help="Choose a visible application window. Minimized windows may produce black frames." />
          )}
          <div className="grid grid-cols-2 gap-4">
            <Select label="Quality preset" value="High (12 Mbps)" options={["Low (2 Mbps)", "Medium (5 Mbps)", "High (12 Mbps)", "Ultra (20 Mbps)"]} help="Higher presets improve clarity but increase file size." />
            <Select label="Frame rate" options={["30 FPS", "60 FPS"]} help="Sets your target capture FPS." />
          </div>
          <Toggle label="Enable system audio" checked={hasSystemAudio} onChange={setHasSystemAudio} />
          {hasSystemAudio && <Select label="Audio capture source" options={["WoW only", "Entire desktop"]} help="WoW only keeps Discord and the browser out of the VOD." />}
        </SettingsGroup>
        <SettingsGroup title="Storage" description="Where recordings are saved and when they are deleted" icon={HardDrive}>
          <PathField label="Output folder" path="D:\Videos\FloorPoV" />
          <div className="rounded-sm border border-white/10 bg-black/20 p-3">
            <div className="mb-2 flex justify-between text-xs text-neutral-300">
              <span>Current usage</span>
              <span className="font-mono">{USED_STORAGE_GB} GB / {maxStorage || 0} GB ({usage.toFixed(0)}%)</span>
            </div>
            <div className="h-2 overflow-hidden rounded-full bg-neutral-800">
              <div className="h-full rounded-full bg-emerald-400/80 transition-all" style={{ width: `${usage}%` }} />
            </div>
          </div>
          <TextField label="Maximum storage (GB)" type="number" value={maxStorage} onChange={(event) => setMaxStorage(event.target.value)} help="Oldest recordings are removed when this limit is reached (minimum 5 GB)" />
        </SettingsGroup>
        <SettingsGroup title="WoW integration" description="WoW combat detection and automatic recording" icon={Swords}>
          <Toggle label="Enable auto recording" description="Start recordings automatically when M+, raid, or PvP combat begins." />
          <TextField label="Minimum auto raid recording length (seconds)" type="number" defaultValue="25" help="Auto raid recordings shorter than this are treated as likely resets and deleted. Set 0 to disable this filter." />
          <PathField label="WoW folder" path="C:\Program Files (x86)\World of Warcraft\_retail_" />
        </SettingsGroup>
        <SettingsGroup title="Controls" description="Keyboard controls used during recording" icon={Keyboard}>
          <Select label="Manual marker hotkey" options={["F9", "F10", "F11", "F12", "None (disabled)"]} help="Press this key during recording to add a marker." />
        </SettingsGroup>
        <SettingsGroup title="App" description="Appearance, window behavior, and updates" icon={AppWindow}>
          <div className="inline-flex rounded-sm border border-white/20 bg-black/20 p-0.5" role="radiogroup" aria-label="Theme">
            {[{ label: "Dark", icon: Moon }, { label: "Light", icon: Sun }].map(({ label, icon: Icon }) => (
              <label key={label}>
                <input type="radio" name="demo-theme" className="peer sr-only" defaultChecked={label === "Dark"} />
                <span className="inline-flex items-center gap-1.5 rounded-sm px-3 py-1.5 text-sm text-neutral-400 peer-checked:bg-white/12 peer-checked:text-neutral-100 peer-focus-visible:ring-2 peer-focus-visible:ring-white/45">
                  <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                  {label}
                </span>
              </label>
            ))}
          </div>
          <Toggle label="Close to tray" description="Hide FloorPoV in the system tray instead of quitting when you close the window." />
          <Toggle label="Show Events in Fullscreen" description="Keep a retractable Events tab in fullscreen playback." defaultChecked />
          <Toggle label="Enable auto updates" description="Check for beta updates on launch and install them automatically." defaultChecked />
        </SettingsGroup>
      </fieldset>
      <div className="flex shrink-0 items-center justify-between gap-3 border-t border-white/10 px-6 py-3">
        <span className={`text-xs ${hasChanges ? "text-amber-200" : "text-neutral-500"}`}>
          {hasChanges ? "Changes are not saved" : "All changes saved"}
        </span>
        <div className="flex gap-3">
          <button type="button" onClick={cancel} disabled={!hasChanges} className={BUTTON_SECONDARY}>Cancel</button>
          <button type="button" onClick={() => setHasChanges(false)} disabled={!hasChanges} className={BUTTON_PRIMARY}>Save changes</button>
        </div>
      </div>
    </div>
  );
}

function Card({ title, icon: Icon, children }: { title: string; icon: LucideIcon; children: ReactNode }) {
  return (
    <section className={`${CARD} p-3.5`}>
      <p className="mb-3 inline-flex items-center gap-2 text-sm font-semibold text-neutral-200">
        <Icon className="h-4 w-4" aria-hidden="true" />
        {title}
      </p>
      {children}
    </section>
  );
}

const UPLOAD_STEP = 4;
const UPLOAD_TICK_MS = 120;

export function UploadView({ isLive, onLiveChange }: {
  isLive: boolean;
  onLiveChange: (isLive: boolean) => void;
}) {
  const [isLoggedIn, setIsLoggedIn] = useState(false);
  const [logFile, setLogFile] = useState("");
  const [progress, setProgress] = useState(0);
  const [isUploading, setIsUploading] = useState(false);

  useEffect(() => {
    if (!isUploading) return;
    const intervalId = window.setInterval(() => {
      setProgress((value) => Math.min(100, value + UPLOAD_STEP));
    }, UPLOAD_TICK_MS);
    return () => window.clearInterval(intervalId);
  }, [isUploading]);

  const isDone = progress === 100;
  const isBusy = isUploading && !isDone;
  const status = isDone ? "Upload complete" : isBusy ? "Uploading combat log" : isLive ? "Waiting for new log entries" : "Idle";

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageTitle icon={UploadCloud} title="WarcraftLogs upload" description="Upload combat logs to WarcraftLogs or upload live as you play." />
      <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 py-5">
        <Card title="Account" icon={ShieldCheck}>
          {/* Read-only sample values: the website must never collect a real login. */}
          <div className="grid grid-cols-[1fr_1fr_auto] items-end gap-4">
            <TextField label="WarcraftLogs email" value="demo@example.com" readOnly />
            <TextField label="WarcraftLogs password" type="password" value="demo-only" readOnly />
            <button type="button" onClick={() => setIsLoggedIn((value) => !value)} className={isLoggedIn ? BUTTON_SECONDARY : BUTTON_PRIMARY}>
              {isLoggedIn ? "Sign out" : "Log in"}
            </button>
          </div>
          <p className="mt-2 text-xs text-neutral-400">Demo account. Nothing is sent anywhere.</p>
          {isLoggedIn && (
            <p className="mt-2 inline-flex items-center gap-1.5 rounded-sm border border-emerald-300/30 bg-emerald-500/12 px-2 py-1 text-xs text-emerald-100">
              <CheckCircle2 className="h-3.5 w-3.5 text-emerald-300" />
              Connected as DemoPlayer
            </p>
          )}
        </Card>
        <Card title="Upload setup" icon={FileText}>
          <div className="grid grid-cols-3 gap-4">
            <Select label="Region" value="EU" options={["US", "EU", "KR", "TW", "CN"]} />
            <Select label="Visibility" options={["Public", "Private", "Unlisted"]} />
            <Select label="Guild" options={["No guild (personal upload)"]} />
          </div>
        </Card>
        <Card title="Combat log" icon={UploadCloud}>
          <TextField label="Log file" value={logFile} readOnly placeholder="No file selected" help="Choose a WoWCombatLog*.txt file or use the latest log from your WoW folder." />
          <button type="button" onClick={() => setLogFile("Logs\\WoWCombatLog-021726_124240.txt")} className={`${BUTTON_SECONDARY} mt-3`}>
            Use latest WoW log
          </button>
        </Card>
        <Card title="Upload control" icon={LoaderCircle}>
          {(!isLoggedIn || !logFile) && <p className="mb-3 text-xs text-neutral-400">Log in and pick a log file to start an upload.</p>}
          <div className="flex gap-2">
            <button
              type="button"
              disabled={!isLoggedIn || !logFile || isBusy || isLive}
              onClick={() => {
                setProgress(0);
                setIsUploading(true);
              }}
              className={BUTTON_PRIMARY}
            >
              {isBusy ? "Uploading..." : "Start upload"}
            </button>
            <button type="button" disabled={!isLoggedIn || isBusy || isLive} onClick={() => onLiveChange(true)} className={BUTTON_SECONDARY}>
              {isLive ? "Live upload active" : "Start live upload"}
            </button>
            <button type="button" disabled={!isLive} onClick={() => onLiveChange(false)} className={BUTTON_DANGER}>
              Stop live upload
            </button>
          </div>
          <div className="mt-4 rounded-sm border border-white/10 bg-black/20 p-3">
            <p className="mb-3 text-xs font-semibold uppercase tracking-[0.12em] text-neutral-400">Upload status</p>
            <div className="h-2 overflow-hidden rounded-full bg-neutral-800">
              <div className="h-full rounded-full bg-emerald-400/85 transition-all" style={{ width: `${progress}%` }} />
            </div>
            <div className="mt-3 flex justify-between text-xs">
              <span role="status" className="text-neutral-300">{status}</span>
              <span className="font-mono text-neutral-400">{progress}%</span>
            </div>
          </div>
        </Card>
        <Card title="Activity console" icon={Terminal}>
          <div className="rounded-sm border border-white/10 bg-black/20 p-3 font-mono text-xs leading-relaxed text-neutral-300">
            {!isUploading && !isLive && <p className="text-neutral-500">Upload activity logs will appear here.</p>}
            {isUploading && <p>Reading {logFile}</p>}
            {isUploading && progress > 40 && <p>Sending combat log segments</p>}
            {isDone && <p>Upload complete</p>}
            {isLive && <p>Live upload started</p>}
          </div>
        </Card>
      </div>
    </div>
  );
}
