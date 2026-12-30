import { invoke } from "@tauri-apps/api/core";
import { useIsPresent } from "motion/react";
import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from "react";
import { KeyCode } from "../../types/key-code";
import type { FrameRate, RecordingSettings } from "../../types/settings";

interface Props extends Pick<RecordingSettings, "videoEncoderPreference" | "videoQuality" | "frameRate"> {
  expanded: boolean;
  saving: boolean;
  recordingBusy: boolean;
  modalOpen: boolean;
}

enum TestStatus {
  Report = "report",
  Canceled = "canceled",
}

enum CapturePath {
  Direct = "direct",
  Standard = "standard",
  None = "none",
  Unknown = "unknown",
}

enum Encoder {
  Nvenc = "h264_nvenc",
  Amf = "h264_amf",
  QuickSync = "h264_qsv",
  Software = "libx264",
  None = "none",
  Unknown = "unknown",
}

enum Reason {
  Passed = "passed",
  Unavailable = "unavailable",
  Encoder = "encoder",
  Unknown = "unknown",
  Timeout = "timeout",
  Capture = "capture",
  Playback = "playback",
  Color = "color",
  Motion = "motion",
  Restore = "restore",
  Sync = "sync",
  SyncAfterRestore = "syncAfterRestore",
}

enum ExportResult {
  Saved = "saved",
  Canceled = "canceled",
  Failed = "failed",
}

interface Report {
  status: TestStatus.Report;
  reportId: string;
  path: CapturePath;
  encoder: Encoder;
  frameRate: FrameRate | null;
  reason: Reason;
}

type Terminal = Report | { status: TestStatus.Canceled };
type Phase = "ready" | "running" | "canceling" | "canceled" | "rejected";

const ENCODERS = {
  [Encoder.Nvenc]: "NVIDIA NVENC",
  [Encoder.Amf]: "AMD AMF",
  [Encoder.QuickSync]: "Intel Quick Sync",
  [Encoder.Software]: "Software (libx264)",
  [Encoder.None]: "None",
  [Encoder.Unknown]: "Unknown",
};
const EXPORT_NOTICE = {
  idle: "The anonymous report stays on this device.",
  pending: "Exporting the anonymous report…",
  [ExportResult.Saved]: "Report saved.",
  [ExportResult.Canceled]: "Export canceled.",
  [ExportResult.Failed]: "Could not save the report. Try another location.",
};
const PHASE_HELP = {
  ready: "Opens a test window with generated video and audio. Nothing is uploaded.",
  running: "Testing capture and playback…",
  canceling: "Closing the test window…",
  canceled: "Test canceled.",
  rejected: "Could not start the test. Try again.",
};
const ACTION = "min-h-10 w-[148px] shrink-0 scroll-my-1 rounded-sm border border-white/20 text-sm";
const BUTTON = `${ACTION} bg-white/6 text-neutral-100 enabled:hover:bg-white/12 enabled:active:bg-white/18 disabled:opacity-50`;
const PENDING = `${ACTION} bg-black/20 text-neutral-400`;
const WARNING = "text-amber-200";
const FAILURE = "text-rose-300 [.theme-light_&]:text-rose-200";

function confirmedEncoder(encoder: Encoder): boolean {
  return Object.prototype.hasOwnProperty.call(ENCODERS, encoder)
    && encoder !== Encoder.Unknown && encoder !== Encoder.None;
}

function verdict({ reason, path, encoder }: Report) {
  const unknown = "Could not verify capture";
  if (reason === Reason.Timeout) {
    return { title: unknown, detail: "The test timed out. Try again.", color: WARNING };
  }
  if (reason === Reason.Unavailable) {
    return {
      title: "Direct capture unavailable",
      detail: "Use one NVIDIA GPU with NVENC or one AMD GPU with AMF. Auto can select either encoder. Only SDR is supported.",
      color: WARNING,
    };
  }
  const direct = path === CapturePath.Direct;
  if (reason === Reason.Unknown || path === CapturePath.Unknown
    || (path !== CapturePath.None && !confirmedEncoder(encoder))
    || (direct && encoder !== Encoder.Nvenc && encoder !== Encoder.Amf)
    || (reason === Reason.Passed && !direct && path !== CapturePath.Standard)) {
    return {
      title: unknown,
      detail: "The test did not confirm the capture path and encoder. Try again.",
      color: WARNING,
    };
  }
  if (reason === Reason.Passed) {
    return direct ? {
      title: "Direct capture passed",
      detail: "Playback, colors, distinct frames, audio sync and restore passed.",
      color: "text-emerald-300",
    } : {
      title: "Standard capture passed instead",
      detail: "Direct capture could not start. Only standard capture passed the playback, color, frame, audio sync and restore checks.",
      color: WARNING,
    };
  }
  let detail = "The test recording did not pass all checks. Try again.";
  if (reason === Reason.Encoder && path === CapturePath.None) {
    detail = "The selected encoder could not start. Check Video encoder and try again.";
  } else if (reason === Reason.SyncAfterRestore && direct) {
    detail = "Audio did not match the video after restore. Try the test again.";
  } else if (reason === Reason.Playback && path === CapturePath.Standard) {
    detail = "Direct capture could not start. The standard recording did not play back. Try the test again.";
  }
  return {
    title: direct ? "Direct capture failed" : path === CapturePath.Standard ? "Standard capture failed" : "Capture failed",
    detail,
    color: FAILURE,
  };
}

async function release(reportId: string) {
  try {
    await invoke("release_gpu_capture_report", { reportId });
  } catch {
    console.warn("Could not release the GPU test report.");
  }
}

function preventRepeat(event: KeyboardEvent<HTMLButtonElement>) {
  if (event.repeat && (event.key === KeyCode.Enter || event.key === KeyCode.Space)) event.preventDefault();
}

// Native admission stays occupied until the original invocation settles, even
// across a remount. Only an opaque owner token survives, never the visit's data.
let operationOwner: symbol | null = null;
const admissionListeners = new Set<() => void>();

function subscribeToAdmission(listener: () => void): () => void {
  admissionListeners.add(listener);
  return () => { admissionListeners.delete(listener); };
}

function setOperationOwner(owner: symbol | null): void {
  operationOwner = owner;
  for (const listener of admissionListeners) listener();
}

export function GpuCaptureDiagnostics({
  expanded, saving, recordingBusy, modalOpen, videoEncoderPreference, videoQuality, frameRate,
}: Props) {
  // AnimatePresence can reuse Settings during its exit. End this visit before
  // the next paint, even if the outer Settings component never unmounts.
  if (!useIsPresent()) return null;
  return (
    <DiagnosticVisit
      expanded={expanded}
      saving={saving}
      recordingBusy={recordingBusy}
      modalOpen={modalOpen}
      videoEncoderPreference={videoEncoderPreference}
      videoQuality={videoQuality}
      frameRate={frameRate}
    />
  );
}

function DiagnosticVisit({
  expanded, saving, recordingBusy, modalOpen, videoEncoderPreference, videoQuality, frameRate,
}: Props) {
  const [cleaning, setCleaning] = useState(false);
  const [phase, setPhase] = useState<Phase>("ready");
  const [report, setReport] = useState<Report | null>(null);
  const [feedback, setFeedback] = useState<ExportResult | "idle" | "pending">("idle");
  const active = useRef<{ runId: string; canceling: boolean } | null>(null);
  const latest = useRef<string | null>(null);
  const [visit] = useState(() => Symbol());
  const previousVisitBusy = useSyncExternalStore(
    subscribeToAdmission, () => operationOwner !== null && operationOwner !== visit,
  );
  const primary = useRef<HTMLButtonElement>(null);
  const exportButton = useRef<HTMLButtonElement>(null);
  const status = useRef<HTMLParagraphElement>(null);
  const restore = useRef<"primary" | "export" | null>(null);
  const blocked = !expanded || saving || recordingBusy || modalOpen || previousVisitBusy;
  const pending = feedback === "pending";
  const running = phase === "running";
  const canceling = phase === "canceling";
  const waiting = canceling || cleaning;

  useLayoutEffect(() => {
    let obsolete = false;
    let retry: number | undefined;
    async function reconcile() {
      let delay = running || waiting ? 500 : 2000;
      try {
        const pending = await invoke<boolean>("gpu_capture_cleanup_pending");
        if (obsolete) return;
        if (pending && primary.current === document.activeElement) restore.current = "primary";
        if (typeof pending === "boolean") setCleaning(pending);
      } catch {
        // A failed read cannot clear a known failure. Native admission fails closed.
        delay = 500;
      }
      if (!obsolete) retry = window.setTimeout(reconcile, delay);
    }
    void reconcile();
    return () => {
      obsolete = true;
      window.clearTimeout(retry);
    };
  }, [expanded, phase, running, waiting]);

  const cancel = useCallback(async () => {
    const run = active.current;
    if (!run || run.canceling) return;
    run.canceling = true;
    if (primary.current === document.activeElement) restore.current = "primary";
    setPhase("canceling");
    try {
      await invoke("cancel_gpu_capture_test", { runId: run.runId });
    } catch {
      // Only the worker's terminal response establishes that cleanup is complete.
      console.warn("Could not request cancellation of the GPU test.");
    }
  }, []);

  useLayoutEffect(() => {
    if (!expanded || recordingBusy) void cancel();
  }, [expanded, recordingBusy, cancel]);

  useLayoutEffect(() => () => {
    void cancel();
    active.current = null;
    if (latest.current) void release(latest.current);
    latest.current = null;
    restore.current = null;
  }, [cancel]);

  useLayoutEffect(() => {
    if (blocked) {
      restore.current = null;
      return;
    }
    const focused = document.activeElement;
    if (restore.current && focused !== document.body && focused !== status.current
      && focused !== primary.current && focused !== exportButton.current) restore.current = null;
    if (restore.current === "primary" && waiting) {
      status.current?.focus({ preventScroll: true });
      status.current?.scrollIntoView({ block: "nearest" });
    } else if (restore.current && !pending) {
      (restore.current === "primary" ? primary : exportButton).current?.focus();
      restore.current = null;
    }
    if (primary.current === document.activeElement) primary.current?.scrollIntoView({ block: "nearest" });
  }, [blocked, waiting, pending, report]);

  async function runTest() {
    if (blocked || cleaning || operationOwner) return;
    const run = { runId: crypto.randomUUID(), canceling: false };
    setOperationOwner(visit);
    active.current = run;
    if (latest.current) void release(latest.current);
    latest.current = null;
    setFeedback("idle");
    setReport(null);
    setPhase("running");
    try {
      const terminal = await invoke<Terminal>("run_gpu_capture_test", {
        runId: run.runId, videoEncoderPreference, videoQuality, frameRate,
      });
      if (active.current !== run) {
        if (terminal.status === TestStatus.Report) void release(terminal.reportId);
        return;
      }
      if (terminal.status === TestStatus.Report) {
        latest.current = terminal.reportId;
        setReport(terminal);
        setPhase("ready");
      } else {
        setPhase("canceled");
      }
    } catch {
      if (active.current === run) setPhase("rejected");
    } finally {
      if (active.current === run) active.current = null;
      if (operationOwner === visit) setOperationOwner(null);
    }
  }

  async function exportReport() {
    if (blocked || cleaning || !report || operationOwner) return;
    setOperationOwner(visit);
    if (document.activeElement === exportButton.current) restore.current = "export";
    setFeedback("pending");
    try {
      const result = await invoke<ExportResult>("export_gpu_capture_report", { reportId: report.reportId });
      if (latest.current === report.reportId) setFeedback(result);
    } catch {
      if (latest.current === report.reportId) setFeedback(ExportResult.Failed);
    } finally {
      if (operationOwner === visit) setOperationOwner(null);
    }
  }

  const result = cleaning || !report ? null : verdict(report);
  const rate = report && confirmedEncoder(report.encoder) ? report.frameRate : null;
  const encoder = report && `Encoder used: ${ENCODERS[report.encoder] ?? "Unknown"}${rate === 30 || rate === 60 ? ` · ${rate} FPS` : ""}`;
  const help = cleaning ? "Could not remove test files. FloorPoV will try again."
    : recordingBusy ? "Wait for recording to finish." : saving ? "Saving changes…" : PHASE_HELP[phase];
  const label = cleaning ? "Cleaning up…" : report ? "Test again" : running ? "Cancel test"
    : canceling ? "Canceling…" : phase === "rejected" ? "Retry test" : "Test GPU capture";
  const notice = EXPORT_NOTICE[feedback];
  const message = result ? `${result.title}. ${encoder}. ${result.detail}` : help;
  const announcement = feedback === "idle" || cleaning ? message : notice;
  const rejected = phase === "rejected" && !saving && !recordingBusy;
  const alert = cleaning || feedback === ExportResult.Failed
    || (feedback === "idle" && (result?.color === FAILURE || rejected));
  const helpColor = cleaning || rejected ? FAILURE
    : running && !saving && !recordingBusy ? "text-neutral-200" : "";
  const noticeColor = feedback === ExportResult.Failed ? FAILURE
    : feedback === ExportResult.Saved ? "text-emerald-300" : "";

  return (
    <div className="text-xs text-neutral-400">
      {result && (
        <div className="mb-2 space-y-1">
          <p className={`text-sm font-semibold ${result.color}`}>{result.title}</p>
          <p className="text-neutral-200">{encoder}</p>
          <p id="gpu-test-help">{result.detail}</p>
        </div>
      )}
      <div className={`flex flex-wrap items-center ${result ? "gap-2" : "gap-3"}`}>
        <button
          type="button"
          ref={primary}
          className={waiting ? PENDING : BUTTON}
          disabled={blocked || waiting || pending}
          aria-describedby="gpu-test-help"
          onKeyDown={preventRepeat}
          onClick={(event) => {
            if (event.detail < 2) void (running ? cancel() : runTest());
          }}
        >{label}</button>
        {result ? (
          <button
            type="button"
            ref={exportButton}
            className={pending ? PENDING : BUTTON}
            disabled={blocked || pending}
            aria-describedby="gpu-report-notice"
            onKeyDown={preventRepeat}
            onClick={() => void exportReport()}
          >{pending ? "Exporting…" : "Export report"}</button>
        ) : (
          <p
            ref={status}
            id="gpu-test-help"
            tabIndex={-1}
            onBlur={() => { restore.current = null; }}
            className={`min-w-0 flex-1 basis-44 focus-visible:scroll-my-1 ${helpColor}`}
          >{help}</p>
        )}
      </div>
      {result && <p id="gpu-report-notice" className={`mt-1 ${noticeColor}`}>{notice}</p>}
      <div className="sr-only" role="status" aria-atomic="true">
        {!alert && announcement}
      </div>
      <div className="sr-only" role="alert">
        {alert && announcement}
      </div>
    </div>
  );
}
