import { memo, useLayoutEffect, useRef, type RefObject } from "react";
import { useSaveNotices, type AttemptAnchor } from "../../../contexts/SaveNoticeContext";
import { useActionFocus } from "../../../hooks/useActionFocus";
import { useScrollTabIndex } from "../../../hooks/useScrollTabIndex";
import { KeyCode } from "../../../types/key-code";
import type { MissingVideo } from "../../../types/recording";

const DATE = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });
const TIME = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hour12: false });
const REASONS = {
  DiskFull: "Disk full.",
  AccessDenied: "Access denied.",
  DriveDisconnected: "Drive disconnected.",
  AlreadyExists: "File already exists.",
};

function FailedAttempt({ details }: { details: MissingVideo["details"] }) {
  const { time_unix_ms, activity, reason } = details;
  const time = time_unix_ms == null ? null : new Date(time_unix_ms);
  const hasTime = time && Number.isFinite(time.getTime());
  const explanation = reason && REASONS[reason];
  return (
    <li className="min-w-0 py-1.5 first:pt-0 last:pb-0">
      {hasTime && (
        <p className="text-neutral-400">
          {DATE.format(time)} · {TIME.format(time)}
        </p>
      )}
      {activity && <p className="font-semibold">{activity}</p>}
      {explanation && <p>{explanation}</p>}
      {!hasTime && !activity && !explanation && <p className="font-semibold">Unknown attempt</p>}
    </li>
  );
}

function nearestAttempt(anchor: AttemptAnchor, attempts: MissingVideo[]): number {
  const positions = new Map(attempts.map(({ id }, index) => [id, index]));
  // Use the previous reading order, not the distance between native revisions.
  for (let distance = 0; distance < anchor.attempts.length; distance++) {
    for (const index of [anchor.index + distance, anchor.index - distance]) {
      const previous = anchor.attempts[index];
      if (!previous) continue;
      const position = positions.get(previous.id);
      if (position !== undefined) return position;
    }
  }
  return -1;
}

interface AttemptsProps {
  attempts: MissingVideo[];
  anchor: RefObject<AttemptAnchor | null>;
}

const Attempts = memo(function Attempts({ attempts, anchor }: AttemptsProps) {
  const region = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const tabIndex = useScrollTabIndex(region);
  useLayoutEffect(() => {
    const viewport = region.current!;
    const items = list.current!;
    const rows = items.children as HTMLCollectionOf<HTMLLIElement>;
    // Measure text rather than the separator padding, which changes on prepend.
    const textTop = (row: HTMLLIElement) => (row.firstElementChild as HTMLElement).offsetTop;
    const remember = () => {
      const top = viewport.scrollTop;
      if (top <= 0) {
        anchor.current = null;
        return;
      }
      let index = 0;
      while (index + 1 < rows.length && rows[index + 1].offsetTop <= top) index++;
      anchor.current = { attempts, index, offset: top - textTop(rows[index]) };
    };
    const restore = () => {
      const saved = anchor.current;
      if (!saved) return;
      const row = rows[nearestAttempt(saved, attempts)];
      const target = row ? Math.max(row.offsetTop, Math.min(
        textTop(row) + saved.offset, row.offsetTop + row.offsetHeight - 1,
      )) : 0;
      viewport.scrollTop = Math.min(target, viewport.scrollHeight - viewport.clientHeight);
      remember();
    };
    restore();
    viewport.addEventListener("scroll", remember);
    const observer = new window.ResizeObserver(restore);
    observer.observe(viewport);
    observer.observe(items);
    return () => {
      viewport.removeEventListener("scroll", remember);
      observer.disconnect();
    };
  }, [attempts, anchor]);
  return (
    <div
      ref={region}
      role="region"
      aria-label="Attempts without video"
      tabIndex={tabIndex}
      className="relative max-h-30 min-w-0 overflow-y-auto text-neutral-200 [overflow-anchor:none]"
    >
      <ol ref={list} className="divide-y divide-white/15">
        {attempts.map(({ id, details }) => <FailedAttempt key={id} details={details} />)}
      </ol>
    </div>
  );
});

const WELL = "bg-black/20 [.theme-light_&]:bg-black/8";

interface NoticeGesture {
  button: HTMLButtonElement;
  ids: number[];
}

export function SaveNotice({ nextFocus }: { nextFocus: RefObject<HTMLAnchorElement | null> }) {
  const notices = useSaveNotices();
  const pending = notices?.pending;
  const action = useActionFocus(Boolean(pending), nextFocus);
  const keyDown = useRef<NoticeGesture | null>(null);
  const pointerDown = useRef<NoticeGesture | null>(null);

  useLayoutEffect(() => {
    keyDown.current = null;
    pointerDown.current = null;
  }, [pending, notices?.readFailed, Boolean(notices?.snapshot?.attempts.length)]);

  if (!notices) return null;
  const { snapshot, readFailed, dismissFailed } = notices;
  const attempts = snapshot?.attempts ?? [];
  const capture = (button: HTMLButtonElement): NoticeGesture => ({
    button, ids: attempts.map(({ id }) => id),
  });
  const count = attempts.length;
  const heading = count > 1 ? `No video saved (${count})` : "No video saved";
  const error = readFailed ? "Could not load save notices."
    : dismissFailed && count ? "Could not dismiss notices." : null;
  const label = pending === "dismiss" ? "Dismissing…" : pending === "retry" ? "Checking…"
    : readFailed ? "Retry" : "Dismiss all";

  return (
    <>
      <span className="sr-only" role="status" aria-atomic="true">
        {count > 0 && heading} {!pending && error}
      </span>
      {!snapshot && !readFailed ? (
        <p className={`mt-2 rounded-sm border border-white/15 px-2.5 py-2 text-xs leading-4 text-neutral-200 ${WELL}`}>
          Checking save notices…
        </p>
      ) : (count > 0 || readFailed) && (
        <div className="mt-2 flex min-w-0 flex-col gap-2 rounded-sm border border-rose-300/30 bg-rose-500/10 px-2.5 py-2 text-xs leading-4 wrap-anywhere text-rose-200">
          {count > 0 && <h2 className="font-semibold">{heading}</h2>}
          {count > 0 && <Attempts attempts={attempts} anchor={notices.anchor} />}
          {error && <p>{error}</p>}
          <button
            key={readFailed ? "retry" : "dismiss"}
            {...action}
            type="button"
            disabled={Boolean(pending)}
            className={`h-10 w-full rounded-sm border border-white/15 font-medium ${
              pending ? "text-neutral-400" : `${WELL} text-neutral-200 hover:bg-white/10! active:bg-white/20!`
            }`}
            onBlur={(event) => {
              action.onBlur(event);
              keyDown.current = null;
              pointerDown.current = null;
            }}
            onPointerDown={(event) => {
              if (event.button === 0 && event.isPrimary) pointerDown.current = capture(event.currentTarget);
            }}
            onPointerCancel={() => { pointerDown.current = null; }}
            onKeyDown={(event) => {
              if (event.key !== KeyCode.Enter && event.key !== KeyCode.Space) return;
              if (event.repeat) event.preventDefault();
              else keyDown.current = capture(event.currentTarget);
            }}
            onKeyUp={(event) => {
              if (event.key === KeyCode.Enter) keyDown.current = null;
              if (event.key === KeyCode.Space && keyDown.current?.button !== event.currentTarget) {
                event.preventDefault();
              }
            }}
            onClick={(event) => {
              // Native keyboard clicks have zero detail, as do direct accessible activations.
              const gesture = event.detail > 0 ? pointerDown.current : keyDown.current ?? capture(event.currentTarget);
              pointerDown.current = null;
              keyDown.current = null;
              if (gesture?.button !== event.currentTarget) return;
              if (readFailed) notices.retry();
              else notices.dismiss(gesture.ids);
            }}
          >
            {label}
          </button>
        </div>
      )}
    </>
  );
}
