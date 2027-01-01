import { useEffect, useRef, type RefObject } from "react";
import { KeyCode } from "../types/key-code";

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const initialTargets = new Map<HTMLElement, () => HTMLElement | null>();

function available(element: HTMLElement): boolean {
  return element.isConnected && !element.matches(":disabled, [aria-disabled=true]") &&
    !element.closest("[hidden], [inert]") &&
    element.checkVisibility?.({ checkVisibilityCSS: true, checkOpacity: true }) !== false;
}

/** A top-layer dialog can outlive the invoking control, for example during a scan. */
export function restoreModalFocus(owner: Element | null): void {
  const dialog = Array.from(initialTargets.keys()).find(available);
  if (owner instanceof HTMLElement && (!dialog || dialog.contains(owner)) && available(owner)) {
    if (document.activeElement !== owner) owner.focus();
    if (document.activeElement === owner) return;
  }
  if (!dialog) return;
  const initial = initialTargets.get(dialog)?.();
  if (initial && available(initial)) initial.focus();
  else dialog.focus();
}

interface UseModalFocusOptions {
  isOpen: boolean;
  dialogRef: RefObject<HTMLElement | null>;
  initialFocusRef?: RefObject<HTMLElement | null>;
  fallbackFocusRef?: RefObject<HTMLElement | null>;
  onEscape: () => void;
}

export function useModalFocus({
  isOpen,
  dialogRef,
  initialFocusRef,
  fallbackFocusRef,
  onEscape,
}: UseModalFocusOptions): void {
  const onEscapeRef = useRef(onEscape);
  onEscapeRef.current = onEscape;

  useEffect(() => {
    if (!isOpen || !dialogRef.current) {
      return;
    }

    const previouslyFocusedElement =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const modalRoot = dialogRef.current.closest<HTMLElement>("[data-modal-root]");
    const backgroundElements = Array.from(document.body.children).filter(
      // A native modal in the top layer already owns focus, even if a background
      // confirmation mounts after it. Explicit inert would disable its buttons.
      (element): element is HTMLElement =>
        element !== modalRoot && !element.matches("dialog[data-modal-root]"),
    );
    const previousInertState = backgroundElements.map((element) => ({
      element,
      wasInert: element.hasAttribute("inert"),
    }));

    backgroundElements.forEach((element) => element.setAttribute("inert", ""));

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === KeyCode.Escape) {
        event.preventDefault();
        onEscapeRef.current();
        return;
      }

      if (event.key !== KeyCode.Tab || !dialogRef.current) {
        return;
      }

      const focusableElements = Array.from(
        dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
      );

      if (focusableElements.length === 0) {
        event.preventDefault();
        dialogRef.current.focus();
        return;
      }

      const firstElement = focusableElements[0];
      const lastElement = focusableElements[focusableElements.length - 1];
      const activeElement = document.activeElement;

      if (event.shiftKey && activeElement === firstElement) {
        event.preventDefault();
        lastElement.focus();
      } else if (!event.shiftKey && activeElement === lastElement) {
        event.preventDefault();
        firstElement.focus();
      }
    };

    window.addEventListener("keydown", handleKeyDown);

    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      previousInertState.forEach(({ element, wasInert }) => {
        if (!wasInert) {
          element.removeAttribute("inert");
        }
      });
      if (document.querySelector("dialog[data-modal-root][open]")) return;
      if (previouslyFocusedElement?.isConnected) {
        previouslyFocusedElement.focus();
      } else if (fallbackFocusRef?.current?.isConnected) {
        fallbackFocusRef.current.focus();
      }
    };
  }, [dialogRef, fallbackFocusRef, isOpen]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!isOpen || !dialog) return;
    const initial = () => initialFocusRef?.current ?? dialog.querySelector<HTMLElement>(FOCUSABLE_SELECTOR);
    initialTargets.set(dialog, initial);
    if (!document.querySelector("dialog[data-modal-root][open]")) initial()?.focus();
    return () => { initialTargets.delete(dialog); };
  }, [dialogRef, initialFocusRef, isOpen]);
}
