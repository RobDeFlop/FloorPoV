import { AlertTriangle, X } from "lucide-react";
import { useId, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { restoreModalFocus } from "../../hooks/useModalFocus";
import { QuitChoice, useQuitNotice } from "../../hooks/useQuitNotice";
import { KeyCode } from "../../types/key-code";

const NEUTRAL = "rounded-sm hover:bg-white/5 active:bg-white/15 focus:outline-2! " +
  "focus:outline-offset-0! focus:outline-(--text-body)!";

const DISMISS_KEYS = new Set<string>([KeyCode.Enter, KeyCode.Space, KeyCode.Escape, KeyCode.F4]);

export function QuitUnsavedNoticesDialog() {
  const notice = useQuitNotice();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const stayRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const descriptionId = useId();

  useLayoutEffect(() => {
    // TaskDialogIndirect can receive the first Enter and return focus to Delete
    // before keyup. Only continue a dismissal key pressed in this same context.
    const pressedIn = new Map<string, HTMLDialogElement | null>();
    const reset = () => pressedIn.clear();
    const containGesture = (event: KeyboardEvent) => {
      const key = event.code || event.key;
      const dialog = dialogRef.current;
      if (event.type === "keydown" && !event.repeat) {
        pressedIn.set(key, dialog);
        return;
      }
      const origin = pressedIn.get(key);
      if (event.type === "keyup") pressedIn.delete(key);
      if (origin === dialog || (origin === undefined && !DISMISS_KEYS.has(event.key))) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    window.addEventListener("blur", reset);
    window.addEventListener("focus", reset);
    window.addEventListener("keydown", containGesture, true);
    window.addEventListener("keyup", containGesture, true);
    return () => {
      window.removeEventListener("blur", reset);
      window.removeEventListener("focus", reset);
      window.removeEventListener("keydown", containGesture, true);
      window.removeEventListener("keyup", containGesture, true);
    };
  }, []);

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    const safeAction = stayRef.current;
    if (!notice || !dialog || !safeAction) return;
    const owner = document.activeElement;
    try {
      safeAction.autofocus = true;
      dialog.showModal();
      safeAction.focus();
    } catch (error) {
      console.warn("Could not open the quit notice:", error);
      notice.reply(QuitChoice.StayOpen);
      return;
    }

    // The top layer makes the page inert, but other dialogs and playback also
    // listen on window. Keep native button activation and contain Tab in the WebView.
    const handleKey = (event: KeyboardEvent) => {
      event.stopImmediatePropagation();
      if (event.type !== "keydown") return;
      if (event.key === KeyCode.Escape || (event.altKey && event.key === KeyCode.F4)) {
        event.preventDefault();
        notice.reply(QuitChoice.StayOpen);
      } else if (event.key === KeyCode.Tab) {
        event.preventDefault();
        const buttons = Array.from(dialog.querySelectorAll("button"));
        const current = buttons.findIndex((button) => button === document.activeElement);
        const next = (current + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length;
        (current === -1 ? safeAction : buttons[next]).focus();
      }
    };
    window.addEventListener("keydown", handleKey, true);
    window.addEventListener("keyup", handleKey, true);
    notice.presented();
    return () => {
      window.removeEventListener("keydown", handleKey, true);
      window.removeEventListener("keyup", handleKey, true);
      dialog.close();
      restoreModalFocus(owner);
    };
  }, [notice]);

  if (!notice) return null;
  const stay = () => notice.reply(QuitChoice.StayOpen);
  return createPortal(
    <dialog
      key={notice.attemptId}
      ref={dialogRef}
      data-modal-root
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      onCancel={(event) => { event.preventDefault(); stay(); }}
      onClose={(event) => { if (!event.currentTarget.open) stay(); }}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) event.preventDefault();
      }}
      onPointerDown={(event) => event.stopPropagation()}
      onPointerMove={(event) => event.stopPropagation()}
      className="fixed inset-0 m-0 h-full max-h-none w-full max-w-none items-center justify-center overflow-hidden overscroll-contain bg-black/70 p-4 text-(--text-body) backdrop-blur-sm open:flex backdrop:overflow-hidden backdrop:overscroll-contain backdrop:bg-transparent"
    >
      <div className="max-h-full w-full max-w-md overflow-y-auto overscroll-contain rounded-sm border border-white/15 bg-(--surface-2) p-4 shadow-(--surface-glow)">
        <div className="mb-3 flex items-center justify-between">
          <div className="flex size-8 items-center justify-center rounded-sm border border-rose-300/35 bg-rose-500/14">
            <AlertTriangle aria-hidden="true" className="size-4 text-rose-100" />
          </div>
          <button
            type="button"
            aria-label="Close"
            className={`flex size-8 items-center justify-center text-neutral-300 hover:text-(--text-body) focus:text-(--text-body) ${NEUTRAL}`}
            onClick={stay}
          >
            <X aria-hidden="true" className="size-4" />
          </button>
        </div>
        <h1 id={titleId} className="text-base font-semibold">Save notices not saved</h1>
        <p id={descriptionId} className="mt-2 text-sm text-neutral-300">
          FloorPoV could not save all recording notices. If you quit now, unsaved notices will be lost.
        </p>
        <div className="mt-4 flex flex-wrap items-center justify-end gap-2">
          <button
            ref={stayRef}
            type="button"
            className={`h-8 border border-white/20 bg-black/20 px-3 text-xs ${NEUTRAL}`}
            onClick={stay}
          >
            Stay open
          </button>
          <button
            type="button"
            onClick={() => notice.reply(QuitChoice.QuitAnyway)}
            className="h-8 rounded-sm border border-rose-300/35 bg-rose-500/14 px-3 text-xs font-semibold text-rose-100 hover:bg-rose-500/22 active:bg-rose-500/30 focus:outline-2! focus:outline-offset-0! focus:outline-rose-300!"
          >
            Quit anyway
          </button>
        </div>
      </div>
    </dialog>,
    document.body,
  );
}
