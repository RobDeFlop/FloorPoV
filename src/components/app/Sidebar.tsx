import { getVersion } from "@tauri-apps/api/app";
import {
  AlertTriangle,
  Bug,
  Circle,
  ExternalLink,
  GitBranch,
  LoaderCircle,
  Radar,
  Shield,
  SlidersHorizontal,
  Swords,
  Trophy,
  UploadCloud,
} from "lucide-react";
import { AnimatePresence, motion, press } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useRecording } from "../../contexts/RecordingContext";
import { useWclUpload } from "../../contexts/WclUploadContext";
import { MOTION_EASE, contentTransition, pressFeedback, recordingPulse } from "../../lib/motion";
import { KeyCode } from "../../types/key-code";
import { type AppView } from "../../types/ui";
import { formatTime } from "../../utils/format";
import { SaveNotice } from "./sidebar/SaveNotice";
import { SidebarDividerBlock } from "./sidebar/SidebarDividerBlock";
import { SidebarNavButton } from "./sidebar/SidebarNavButton";
import { SidebarSectionLabel } from "./sidebar/SidebarSectionLabel";

const gameModes = [
  { label: "Mythic+", view: "mythic-plus", icon: Swords },
  { label: "Raid", view: "raid", icon: Shield },
  { label: "PvP", view: "pvp", icon: Trophy },
] as const;
const REPOSITORY_URL = "https://github.com/RobDeFlop/FloorPoV";

interface SidebarProps {
  onNavigate: (view: AppView) => void;
  currentView: AppView;
  isDebugMode: boolean;
}

export function Sidebar({ onNavigate, currentView, isDebugMode }: SidebarProps) {
  const [appVersion, setAppVersion] = useState<string>("...");
  // Motion's useReducedMotion snapshots the preference at mount, even during a held press.
  const [motionPreference] = useState(() => window.matchMedia("(prefers-reduced-motion: reduce)"));
  const [reduceMotion, setReduceMotion] = useState(motionPreference.matches);
  useEffect(() => {
    const update = () => setReduceMotion(motionPreference.matches);
    motionPreference.addEventListener("change", update);
    return () => motionPreference.removeEventListener("change", update);
  }, [motionPreference]);

  const {
    isRecording,
    isStarting,
    stopAction,
    recordingWarning,
    recordingDuration,
    appStatusDetail,
    lastError,
    isSelectedWindowAlive,
    startRecording,
    stopRecording,
  } = useRecording();
  const { isLiveUploading, stopLiveUpload } = useWclUpload();
  const isMain = currentView === "main";
  const isSettings = currentView === "settings";
  const isWarcraftLogs = currentView === "warcraftlogs";
  const isDebug = currentView === "debug";
  // When idle and the selected window is gone, shift the status box to amber.
  const idleTheme = isSelectedWindowAlive ? "emerald" : "amber";
  const isStopping = stopAction !== null;
  const showLiveRecording = isRecording && stopAction !== "cancelStart";
  const isStoppingBeforeMedia = isStopping && !showLiveRecording;
  const recordingAction = isStopping || isStarting;
  const recordingDisabled = isStopping || (!isStarting && !isRecording && !isSelectedWindowAlive);

  const feedbackEnabled = !recordingDisabled && !reduceMotion;
  const [recordingPressed, setRecordingPressed] = useState(false);
  const github = useRef<HTMLAnchorElement>(null);
  const recordingButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const button = recordingButton.current;
    if (!button) return;
    // Motion's whileTap ignores a release if the button became disabled during the press.
    return press(button, () => {
      if (button.disabled) return;
      setRecordingPressed(true);
      return () => setRecordingPressed(false);
    });
  }, []);

  // A committed start must be cancellable before its request settles.
  const pendingToggle = useRef<symbol | null>(null);
  useLayoutEffect(() => {
    pendingToggle.current = null;
  }, [isRecording, isStarting, stopAction]);

  const handleRecordingToggle = async () => {
    if (recordingDisabled || pendingToggle.current) return;
    const request = Symbol();
    pendingToggle.current = request;
    try {
      if (isRecording || isStarting) {
        await stopRecording();
      } else {
        await startRecording();
      }
    } catch (error) {
      console.error("Recording toggle failed:", error);
    } finally {
      // An ignored request can settle without a render. Only release its own guard.
      if (pendingToggle.current === request) pendingToggle.current = null;
    }
  };

  const getRecordingIcon = () => {
    const iconClass = recordingAction 
      ? "text-amber-300" 
      : isRecording 
        ? "text-rose-300" 
        : idleTheme === "amber" ? "text-amber-300" : "text-emerald-300";
    
    if (recordingAction) {
      return <LoaderCircle className={`h-3 w-3 motion-safe:animate-spin ${iconClass}`} />;
    }
    
    if (isRecording) {
      return (
        <motion.span
          className="inline-flex h-3 w-3 rounded-full bg-rose-300"
          animate={reduceMotion ? undefined : recordingPulse.animate}
          transition={recordingPulse.transition}
        />
      );
    }
    
    return <Circle className={`h-3 w-3 ${iconClass}`} fill="currentColor" />;
  };

  const getRecordingTooltip = () => {
    if (recordingAction) {
      return isStopping ? "Stopping recording" : "Cancel recording start";
    }

    if (!isRecording && !isSelectedWindowAlive) {
      return 'Selected window is not running';
    }

    if (isRecording) {
      return `Stop recording (${formatTime(recordingDuration)})`;
    }

    return 'Start recording';
  };

  useEffect(() => {
    let isMounted = true;

    const loadAppVersion = async () => {
      try {
        const version = await getVersion();
        if (isMounted) {
          setAppVersion(version);
        }
      } catch (error) {
        console.error("Failed to load app version:", error);
        if (isMounted) {
          setAppVersion("unknown");
        }
      }
    };

    loadAppVersion();

    return () => {
      isMounted = false;
    };
  }, []);

  return (
    <aside className="flex max-h-[45vh] min-h-0 w-full shrink-0 flex-col overflow-y-auto border-b border-white/10 bg-(--surface-1) backdrop-blur-md md:h-full md:max-h-none md:w-56 md:min-w-56 md:border-b-0 md:border-r">
      <div className="px-3 py-3">
        <SidebarSectionLabel label="Navigation" />
        <nav className="grid gap-1.5 sm:grid-cols-2 md:grid-cols-1" aria-label="Primary">
          <SidebarNavButton
            label="Home"
            icon={Radar}
            isActive={isMain}
            onClick={() => onNavigate("main")}
          />
          <SidebarNavButton
            label="Settings"
            icon={SlidersHorizontal}
            isActive={isSettings}
            onClick={() => onNavigate("settings")}
          />
        </nav>
      </div>

      <nav className="flex-1 px-3 pb-3" aria-label="Game modes">
        <SidebarDividerBlock>
          <SidebarSectionLabel label="Game modes" />
          <div className="grid gap-1.5 sm:grid-cols-2 md:grid-cols-1">
            {gameModes.map(({ label, view, icon: Icon }) => (
              <SidebarNavButton
                key={view}
                label={label}
                icon={Icon}
                isActive={currentView === view}
                onClick={() => onNavigate(view)}
              />
            ))}
          </div>
        </SidebarDividerBlock>

        <SidebarDividerBlock>
          <SidebarSectionLabel label="Integrations" />
          <div className="grid gap-1.5 sm:grid-cols-2 md:grid-cols-1">
            <SidebarNavButton
              label="Upload"
              icon={UploadCloud}
              isActive={isWarcraftLogs}
              onClick={() => onNavigate("warcraftlogs")}
            />
            {isLiveUploading && (
              <button
                type="button"
                className="inline-flex items-center justify-between rounded-sm border border-emerald-300/35 bg-emerald-500/12 px-3 py-2 text-xs text-emerald-100 transition-colors hover:bg-emerald-500/20"
                onClick={() => {
                  void stopLiveUpload();
                }}
              >
                <span className="inline-flex items-center gap-1.5">
                  <span className="h-1.5 w-1.5 rounded-full bg-emerald-300 animate-pulse" />
                  Live log active
                </span>
                <span className="font-medium text-emerald-50">Stop</span>
              </button>
            )}
          </div>
        </SidebarDividerBlock>
      </nav>

      <div className="p-3">
        {isDebugMode && (
          <SidebarDividerBlock>
            <SidebarSectionLabel label="Developer" />
            <SidebarNavButton
              label="Debug"
              icon={Bug}
              isActive={isDebug}
              tone="muted"
              onClick={() => onNavigate("debug")}
            />
          </SidebarDividerBlock>
        )}

        <motion.button
          ref={recordingButton}
          type="button"
          onClick={handleRecordingToggle}
          onKeyDown={(event) => {
            if (event.repeat && (event.key === KeyCode.Enter || event.key === KeyCode.Space)) {
              event.preventDefault();
            }
          }}
          disabled={recordingDisabled}
          className={`relative rounded-sm px-4 py-2.5 transition-colors cursor-pointer w-full text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/45 ${
            showLiveRecording
              ? "border border-rose-300/40 bg-rose-500/15 shadow-[0_0_0_1px_rgba(251,113,133,0.22)] hover:bg-rose-500/20"
              : idleTheme === "amber"
                ? "border border-amber-300/40 bg-amber-500/15 shadow-[0_0_0_1px_rgba(251,191,36,0.22)] hover:bg-amber-500/20"
                : "border border-emerald-300/20 bg-emerald-500/12 shadow-[0_0_0_1px_rgba(16,185,129,0.14)] hover:bg-emerald-500/18"
          } disabled:opacity-50 disabled:cursor-not-allowed`}
          whileHover={feedbackEnabled ? pressFeedback.whileHover : { y: 0 }}
          animate={feedbackEnabled && recordingPressed ? pressFeedback.whileTap : { scale: 1 }}
          transition={feedbackEnabled ? undefined : { duration: 0 }}
          title={getRecordingTooltip()}
          aria-label={getRecordingTooltip()}
          aria-pressed={isRecording}
        >
          <AnimatePresence>
            {showLiveRecording && (
              <motion.div
                key="recording-border-burst"
                className="pointer-events-none absolute inset-0 rounded-sm border border-rose-200/55"
                initial={{ scale: 0.72, opacity: 0 }}
                animate={{
                  scale: [0.72, 1.03, 1.06],
                  opacity: [0, 0.45, 0],
                }}
                exit={{ opacity: 0 }}
                transition={{ duration: 0.55, ease: MOTION_EASE }}
              />
            )}
          </AnimatePresence>

          <div className="flex items-start gap-2">
            <span className="inline-flex h-5 w-4 shrink-0 items-center justify-center">
              {getRecordingIcon()}
            </span>
            <div className="min-w-0 flex-1">
              <div className="h-5 overflow-hidden">
                {/* An in-progress exit must not keep an old action visible during recovery. */}
                <AnimatePresence key={isStoppingBeforeMedia ? "cancel" : "normal"} mode="wait" initial={false}>
                  {showLiveRecording ? (
                    <motion.div
                      key="recording-status"
                      className="flex h-5 items-center whitespace-nowrap text-sm font-medium text-rose-100"
                      initial={{ opacity: 0 }}
                      animate={{ opacity: 1 }}
                      exit={{ opacity: 0 }}
                      transition={contentTransition}
                    >
                      <span>
                        Recording {formatTime(recordingDuration)}
                      </span>
                    </motion.div>
                  ) : (
                    <motion.div
                      key="idle-status"
                      className={`flex h-5 items-center whitespace-nowrap text-sm font-medium ${idleTheme === "amber" ? "text-amber-200" : "text-emerald-200"}`}
                      initial={{ opacity: 0 }}
                      animate={{ opacity: 1 }}
                      exit={{ opacity: 0 }}
                      transition={contentTransition}
                    >
                      {isStoppingBeforeMedia ? "Stopping…"
                        : isStarting ? "Starting… Cancel"
                        : idleTheme === "amber" ? "Window unavailable"
                        : "Ready to record."}
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
              {appStatusDetail && (
                <p className="mt-1 line-clamp-2 text-xs text-neutral-400" title={appStatusDetail}>
                  {appStatusDetail}
                </p>
              )}
            </div>
          </div>
        </motion.button>

        <SaveNotice nextFocus={github} />

        {(lastError || (!isRecording && recordingWarning)) && (
          <p
            className="mt-2 rounded-sm border border-rose-300/30 bg-rose-500/10 px-2.5 py-2 text-xs leading-5 text-rose-200"
            role="alert"
          >
            <span className="inline-flex items-start gap-1.5">
              <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-rose-300" aria-hidden="true" />
              <span className="wrap-anywhere">
                {lastError ?? recordingWarning}
              </span>
            </span>
          </p>
        )}

        <footer className="mt-3 border-t border-white/5 pt-3" aria-label="About">
          <a
            ref={github}
            onKeyDown={(event) => {
              if (event.repeat && event.key === KeyCode.Enter) event.preventDefault();
            }}
            href={REPOSITORY_URL}
            target="_blank"
            rel="noreferrer noopener"
            className="inline-flex w-full items-center justify-between rounded-sm border border-transparent px-2.5 py-2 text-xs text-neutral-400 transition-colors hover:border-white/15 hover:bg-white/5 hover:text-neutral-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/45 focus-visible:ring-offset-2 focus-visible:ring-offset-(--surface-1)"
          >
            <span className="inline-flex items-center gap-1.5">
              <GitBranch className="h-3.5 w-3.5" aria-hidden="true" />
              GitHub
            </span>
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
          </a>
          <p className="mt-2 text-center text-xs text-neutral-400">{appVersion}</p>
        </footer>
      </div>
    </aside>
  );
}
