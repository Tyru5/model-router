import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { Check, ChevronsUpDown } from "lucide-react";

export interface PickerOption {
  value: string;
  label: string;
  description?: string;
  /** The value as written in `.model-router.toml`, shown muted in mono. */
  sub?: string;
  swatch?: string;
}

/**
 * Places a fixed popover under its trigger, or above it when there is more room
 * there, and calls `close` on a press outside both.
 */
export function usePopover(
  open: boolean,
  close: () => void,
  trigger: RefObject<HTMLElement | null>,
  pop: RefObject<HTMLElement | null>,
  size: { width: number; height?: number },
): CSSProperties {
  const [style, setStyle] = useState<CSSProperties>({ visibility: "hidden" });
  const closeRef = useRef(close);
  closeRef.current = close;

  useLayoutEffect(() => {
    if (!open) return;
    const place = (e?: Event) => {
      if (e?.target instanceof Node && pop.current?.contains(e.target)) return;
      const t = trigger.current?.getBoundingClientRect();
      const p = pop.current;
      if (!t || !p) return;
      const margin = 8;
      const gap = 6;
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const width = Math.min(Math.max(size.width, t.width), vw - margin * 2);
      const natural = size.height ?? p.scrollHeight;
      const below = vh - t.bottom - gap - margin;
      const above = t.top - gap - margin;
      const up = natural > below && above > below;
      const maxHeight = Math.max(140, up ? above : below);
      const height = size.height ? Math.min(size.height, maxHeight) : undefined;
      // Grows away from the nearer window edge, and never off screen.
      const endAlign = t.left + width > vw - margin || t.left + t.width / 2 > vw / 2;
      const left = Math.max(margin, endAlign ? Math.min(t.right, vw - margin) - width : t.left);
      setStyle(
        up
          ? { left, width, height, maxHeight, bottom: vh - t.top + gap }
          : { left, width, height, maxHeight, top: t.bottom + gap },
      );
    };
    place();
    const down = (e: PointerEvent) => {
      const n = e.target as Node;
      if (!pop.current?.contains(n) && !trigger.current?.contains(n)) closeRef.current();
    };
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    document.addEventListener("pointerdown", down);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
      document.removeEventListener("pointerdown", down);
      setStyle({ visibility: "hidden" });
    };
  }, [open, size.width, size.height]); // eslint-disable-line react-hooks/exhaustive-deps

  return style;
}

/** Closes when focus leaves both the popover and its trigger (Tab, or a click elsewhere). */
export function closeOnFocusOut(e: FocusEvent, trigger: RefObject<HTMLElement | null>, close: () => void) {
  const next = e.relatedTarget as Node | null;
  if (next && (e.currentTarget.contains(next) || trigger.current?.contains(next))) return;
  if (next) close();
}

interface TriggerProps extends ComponentProps<"button"> {
  swatch?: string;
  /** Shown before the label instead of the swatch, such as a provider logo. */
  icon?: ReactNode;
  label: ReactNode;
  sub?: ReactNode;
}

/** The button every stage picker opens from. */
export function PickerTrigger({ swatch, icon, label, sub, className, ...rest }: TriggerProps) {
  return (
    <button type="button" className={`mr-trigger ${className ?? ""}`} {...rest}>
      {icon ?? (swatch && <span className="mr-swatch" style={{ background: swatch }} aria-hidden />)}
      <span className="mr-trigger-label">{label}</span>
      {sub && <span className="mr-trigger-sub">{sub}</span>}
      <ChevronsUpDown size={14} aria-hidden />
    </button>
  );
}

interface PickerProps {
  /** Names the choice for assistive tech, e.g. "Sandbox". */
  label: string;
  value: string;
  options: PickerOption[];
  onChange: (value: string) => void;
}

export function Picker({ label, value, options, onChange }: PickerProps) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const selected = options.findIndex((o) => o.value === value);
  const current = options[selected];
  const style = usePopover(open, () => setOpen(false), trigger, list, { width: 380 });

  // A hidden (not yet placed) popover can't take focus.
  const placed = open && style.visibility !== "hidden";
  useEffect(() => {
    if (placed) list.current?.focus({ preventScroll: true });
  }, [placed]);
  useEffect(() => {
    if (open) document.getElementById(`${id}-${active}`)?.scrollIntoView({ block: "nearest" });
  }, [open, active, id]);

  const show = () => {
    setActive(Math.max(0, selected));
    setOpen(true);
  };
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };
  const pick = (i: number) => {
    const option = options[i];
    if (option && option.value !== value) onChange(option.value);
    close();
  };

  const onListKey = (e: KeyboardEvent) => {
    const last = options.length - 1;
    const move: Record<string, () => number> = {
      ArrowDown: () => Math.min(last, active + 1),
      ArrowUp: () => Math.max(0, active - 1),
      Home: () => 0,
      End: () => last,
    };
    if (move[e.key]) {
      e.preventDefault();
      setActive(move[e.key]());
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      pick(active);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === "Tab") {
      setOpen(false);
    }
  };

  return (
    <div className="mr-picker">
      <PickerTrigger
        ref={trigger}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}-list` : undefined}
        aria-label={`${label}: ${current?.label ?? value}`}
        swatch={current?.swatch}
        label={current?.label ?? value}
        sub={current?.sub}
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            show();
          } else if (e.key === "Escape" && open) {
            e.preventDefault();
            setOpen(false);
          }
        }}
      />
      {open && (
        <ul
          ref={list}
          id={`${id}-list`}
          role="listbox"
          tabIndex={-1}
          aria-label={label}
          aria-activedescendant={`${id}-${active}`}
          className="mr-pop mr-picker-pop"
          style={style}
          onKeyDown={onListKey}
          onBlur={(e) => closeOnFocusOut(e, trigger, () => setOpen(false))}
        >
          {options.map((o, i) => (
            <li
              key={o.value}
              id={`${id}-${i}`}
              role="option"
              aria-selected={i === selected}
              className={`mr-opt${i === active ? " is-active" : ""}`}
              onMouseMove={() => setActive(i)}
              onClick={() => pick(i)}
            >
              <span className="mr-opt-body">
                <span className="mr-opt-label">
                  {o.label}
                  {o.sub && <code>{o.sub}</code>}
                </span>
                {o.description && <span className="mr-opt-desc">{o.description}</span>}
              </span>
              <span className="mr-opt-check">{i === selected && <Check size={14} aria-hidden />}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
