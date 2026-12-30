import { Check, ChevronDown } from "lucide-react";
import { createPortal, flushSync } from "react-dom";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactElement,
  type RefObject,
} from "react";
import { KeyCode } from "../../types/key-code";

export interface SettingsSelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

interface SettingsSelectProps {
  id: string;
  value: string;
  options: SettingsSelectOption[];
  placeholder?: string;
  disabled?: boolean;
  scrollportRef?: RefObject<HTMLDivElement | null>;
  ariaDescribedBy?: string;
  onChange: (value: string) => void;
}

const LISTBOX_GAP = 4;
const LISTBOX_MAX_HEIGHT = 240;
const VIEWPORT_PADDING = 8;
const FOCUS_CLEARANCE = 4; // Two pixels each for the outline and its offset.

export function revealSettingsFocus(scrollport: HTMLElement): void {
  const control = document.activeElement;
  if (!(control instanceof HTMLElement) || control === scrollport || !scrollport.contains(control)
    || control.matches(":disabled") || control.closest("[hidden], [inert]")) return;

  const bounds = scrollport.getBoundingClientRect();
  const rect = control.getBoundingClientRect();
  const clearance = control.matches(":focus-visible") ? FOCUS_CLEARANCE : 0;
  const above = rect.top - bounds.top - clearance;
  const below = rect.bottom - bounds.bottom + clearance;
  if (above < 0) scrollport.scrollTop += Math.floor(above);
  else if (below > 0) scrollport.scrollTop += Math.ceil(below);
}

export function SettingsSelect({
  id,
  value,
  options,
  placeholder,
  disabled = false,
  scrollportRef,
  ariaDescribedBy,
  onChange,
}: SettingsSelectProps): ReactElement {
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listboxRef = useRef<HTMLDivElement>(null);
  const revealAfterClose = useRef(false);
  const [isOpen, setIsOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [listboxStyle, setListboxStyle] = useState<CSSProperties>({
    position: "fixed",
    visibility: "hidden",
  });
  const listboxId = `${id}-listbox`;
  const enabledIndices = options.reduce<number[]>((indices, option, index) => {
    if (!option.disabled) {
      indices.push(index);
    }
    return indices;
  }, []);
  const selectedIndex = options.findIndex((option) => option.value === value);
  const selectedOption = options[selectedIndex];
  const displayLabel = selectedOption?.label ?? placeholder ?? "Select an option";

  useLayoutEffect(() => {
    if (disabled && isOpen) {
      setIsOpen(false);
    }
  }, [disabled, isOpen]);

  useEffect(() => {
    if (!isOpen) {
      return;
    }

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (
        !containerRef.current?.contains(target) &&
        !listboxRef.current?.contains(target)
      ) {
        setIsOpen(false);
      }
    };

    document.addEventListener("pointerdown", handlePointerDown);
    return () => document.removeEventListener("pointerdown", handlePointerDown);
  }, [isOpen]);

  const updateListboxPosition = useCallback((): boolean => {
    const trigger = triggerRef.current;
    const listbox = listboxRef.current;
    if (!trigger || !listbox) {
      return false;
    }

    const scrollport = scrollportRef?.current;
    if (scrollport) {
      const bounds = scrollport.getBoundingClientRect();
      const rect = trigger.getBoundingClientRect();
      // Test the anchor before any corrective scroll can hide the crossing.
      if (rect.top < bounds.top || rect.bottom > bounds.bottom
        || rect.left < bounds.left || rect.right > bounds.right) {
        revealAfterClose.current = trigger === document.activeElement;
        setIsOpen(false);
        return false;
      }
      if (trigger === document.activeElement) revealSettingsFocus(scrollport);
    }
    const triggerRect = trigger.getBoundingClientRect();
    const listboxHeight = Math.min(listbox.scrollHeight, LISTBOX_MAX_HEIGHT);
    const spaceBelow = window.innerHeight - triggerRect.bottom - LISTBOX_GAP - VIEWPORT_PADDING;
    const spaceAbove = triggerRect.top - LISTBOX_GAP - VIEWPORT_PADDING;
    const openAbove = spaceBelow < listboxHeight && spaceAbove > spaceBelow;
    const availableHeight = Math.max(0, openAbove ? spaceAbove : spaceBelow);
    const left = Math.min(
      Math.max(VIEWPORT_PADDING, triggerRect.left),
      Math.max(VIEWPORT_PADDING, window.innerWidth - triggerRect.width - VIEWPORT_PADDING),
    );

    setListboxStyle({
      position: "fixed",
      left,
      width: triggerRect.width,
      maxHeight: Math.min(LISTBOX_MAX_HEIGHT, availableHeight),
      ...(openAbove
        ? { bottom: window.innerHeight - triggerRect.top + LISTBOX_GAP }
        : { top: triggerRect.bottom + LISTBOX_GAP }),
    });
    return true;
  }, [scrollportRef]);

  useLayoutEffect(() => {
    if (isOpen && !disabled) updateListboxPosition();
    if (!isOpen && revealAfterClose.current) {
      revealAfterClose.current = false;
      if (!disabled && scrollportRef?.current && triggerRef.current === document.activeElement) {
        revealSettingsFocus(scrollportRef.current);
      }
    }
  }, [isOpen, disabled, options, scrollportRef, updateListboxPosition]);

  useLayoutEffect(() => {
    if (!isOpen || disabled) return;

    const scrollport = scrollportRef?.current;
    const updateBeforePaint = () => {
      if (!triggerRef.current?.disabled) flushSync(updateListboxPosition);
    };
    const handleViewportChange = (event: Event) => {
      if (event.target instanceof Node && listboxRef.current?.contains(event.target)) return;
      if (scrollport) updateBeforePaint();
      else updateListboxPosition();
    };
    // The trigger can move without resizing when diagnostics replace a short row.
    const observer = scrollport && new window.ResizeObserver(updateBeforePaint);
    if (scrollport?.firstElementChild) {
      observer?.observe(scrollport.firstElementChild);
      observer?.observe(scrollport);
    }
    window.addEventListener("resize", handleViewportChange);
    window.addEventListener("scroll", handleViewportChange, true);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", handleViewportChange);
      window.removeEventListener("scroll", handleViewportChange, true);
    };
  }, [isOpen, disabled, scrollportRef, updateListboxPosition]);

  useEffect(() => {
    if (!isOpen) {
      setActiveIndex(selectedIndex >= 0 && !options[selectedIndex]?.disabled ? selectedIndex : enabledIndices[0] ?? -1);
      return;
    }

    if (activeIndex < 0 || options[activeIndex]?.disabled) {
      setActiveIndex(selectedIndex >= 0 && !options[selectedIndex]?.disabled ? selectedIndex : enabledIndices[0] ?? -1);
    }
  }, [activeIndex, enabledIndices, isOpen, options, selectedIndex]);

  useEffect(() => {
    if (isOpen && activeIndex >= 0) {
      document.getElementById(`${id}-option-${activeIndex}`)?.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex, id, isOpen]);

  const openListbox = () => {
    if (disabled || enabledIndices.length === 0) {
      return;
    }

    setActiveIndex(selectedIndex >= 0 && !options[selectedIndex]?.disabled ? selectedIndex : enabledIndices[0]);
    setIsOpen(true);
  };

  const selectOption = (index: number) => {
    const option = options[index];
    if (disabled || triggerRef.current?.disabled || !listboxRef.current || !option || option.disabled) {
      return;
    }

    onChange(option.value);
    setIsOpen(false);
  };

  const moveActiveOption = (direction: 1 | -1) => {
    const currentPosition = enabledIndices.indexOf(activeIndex);
    const nextPosition = currentPosition < 0
      ? direction === 1 ? 0 : enabledIndices.length - 1
      : (currentPosition + direction + enabledIndices.length) % enabledIndices.length;
    setActiveIndex(enabledIndices[nextPosition]);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (disabled) {
      return;
    }

    if (event.key === KeyCode.Tab) {
      setIsOpen(false);
      return;
    }

    // A pointer-open trigger can gain a visible outline without a focus or layout event.
    if (isOpen && !updateListboxPosition()) {
      event.preventDefault();
      return;
    }

    if (event.key === KeyCode.Escape) {
      if (isOpen) {
        event.preventDefault();
        setIsOpen(false);
      }
      return;
    }

    if (event.key === KeyCode.Enter || event.key === KeyCode.Space) {
      event.preventDefault();
      if (isOpen) {
        selectOption(activeIndex);
      } else {
        openListbox();
      }
      return;
    }

    if (event.key === KeyCode.ArrowDown || event.key === KeyCode.ArrowUp) {
      event.preventDefault();
      if (!isOpen) {
        openListbox();
      } else {
        moveActiveOption(event.key === KeyCode.ArrowDown ? 1 : -1);
      }
      return;
    }

    if (event.key === KeyCode.Home || event.key === KeyCode.End) {
      event.preventDefault();
      if (!isOpen) {
        openListbox();
      } else {
        setActiveIndex(event.key === KeyCode.Home ? enabledIndices[0] : enabledIndices[enabledIndices.length - 1]);
      }
    }
  };

  return (
    <div ref={containerRef} className="relative">
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={isOpen}
        aria-controls={listboxId}
        aria-describedby={ariaDescribedBy}
        aria-activedescendant={isOpen && activeIndex >= 0 ? `${id}-option-${activeIndex}` : undefined}
        disabled={disabled || enabledIndices.length === 0}
        onClick={() => (isOpen ? setIsOpen(false) : openListbox())}
        onKeyDown={handleKeyDown}
        className="flex w-full items-center justify-between gap-3 rounded-sm border border-white/20 bg-black/20 px-3 py-2 text-left text-sm text-neutral-100 transition-colors hover:border-white/35 hover:bg-white/6 focus:border-white/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--color-emerald-300)/60 disabled:cursor-not-allowed disabled:border-white/10 disabled:bg-black/10 disabled:text-neutral-500"
      >
        <span className={!selectedOption && placeholder ? "text-neutral-400" : "truncate"}>{displayLabel}</span>
        <ChevronDown className={`h-4 w-4 shrink-0 text-neutral-400 transition-transform ${isOpen ? "rotate-180" : ""}`} aria-hidden="true" />
      </button>

      {isOpen && createPortal(
        <div
          ref={listboxRef}
          id={listboxId}
          role="listbox"
          aria-label={displayLabel}
          className="z-[200] overflow-y-auto rounded-sm border border-white/15 bg-(--surface-2) p-1 shadow-(--surface-glow)"
          style={listboxStyle}
        >
          {options.map((option, index) => {
            const isSelected = option.value === value;
            const isActive = index === activeIndex;

            return (
              <div
                key={option.value}
                id={`${id}-option-${index}`}
                role="option"
                aria-selected={isSelected}
                aria-disabled={option.disabled || undefined}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => selectOption(index)}
                className={`flex items-center justify-between gap-3 rounded-sm px-3 py-2 text-sm transition-colors ${
                  option.disabled
                    ? "cursor-not-allowed text-neutral-500"
                    : isActive
                      ? "cursor-pointer bg-emerald-500/15 text-emerald-100"
                      : "cursor-pointer text-neutral-200 hover:bg-white/8 hover:text-neutral-100"
                }`}
              >
                <span className="min-w-0 truncate">{option.label}</span>
                {isSelected && <Check className="h-4 w-4 shrink-0 text-emerald-300" aria-hidden="true" />}
              </div>
            );
          })}
        </div>,
        document.body,
      )}
    </div>
  );
}
