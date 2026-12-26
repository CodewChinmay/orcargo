import {
  IconAlertTriangle,
  IconCheck,
  IconChevronLeft,
  IconCircleDashed,
  IconLoader2,
  IconMinus,
  IconPointFilled,
  IconQuestionMark,
  IconX,
} from "@tabler/icons-react";
import { type ReactNode, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { type DeskTone, ToneChip } from "@/components/desk/ToneChip";
import type { Stage, StageState } from "./flow";
import s from "./page.module.css";
import { OUTCOMES, type Outcome } from "./report";

const SHAPES = {
  good: IconCheck,
  warn: IconAlertTriangle,
  crit: IconX,
  neutral: IconCircleDashed,
  accent: IconLoader2,
};

/**
 * A state as a chip: a word, with a shape for its tone, so that it is told apart without its colour too.
 */
export function State({ tone = "neutral", children }: { tone?: DeskTone; children: ReactNode }) {
  const Shape = SHAPES[tone];
  return (
    <span className={s.state} data-tone={tone}>
      <ToneChip tone={tone}>
        <Shape size={12} stroke={2.4} aria-hidden />
        {children}
      </ToneChip>
    </span>
  );
}

export function Mark({ outcome }: { outcome: Outcome }) {
  const { word, tone } = OUTCOMES[outcome];
  return <State tone={tone}>{word}</State>;
}

/**
 * `main` is the one thing a screen is for; `risk` stops or takes something away and asks first; `danger` is the
 * button that then does it; `quiet` is one of many in a row.
 */
export function Button({
  tone = "plain",
  ...rest
}: {
  tone?: "plain" | "main" | "danger" | "risk" | "quiet";
  ref?: React.Ref<HTMLButtonElement>;
} & React.ButtonHTMLAttributes<HTMLButtonElement>) {
  return <button type="button" className={s.button} data-tone={tone} {...rest} />;
}

/** The heading of a screen: where the person is, how things stand in one sentence, and what can be done. */
export function PageHead({
  title,
  back,
  lead,
  actions,
  after,
}: {
  title: ReactNode;
  /** The screen above this one. */
  back?: { href: string; words: string };
  lead?: ReactNode;
  actions?: ReactNode;
  /** On a phone the actions come after what the screen shows, not before it. */
  after?: boolean;
}) {
  return (
    <header className={s.pageHead} data-after={after || undefined}>
      {back ? (
        <p>
          <a className={s.back} href={back.href}>
            <IconChevronLeft size={16} stroke={1.8} aria-hidden />
            {back.words}
          </a>
        </p>
      ) : null}
      <div className={s.bar}>
        <h1 className={s.title}>{title}</h1>
        {actions ? <div className={s.actions}>{actions}</div> : null}
      </div>
      {lead ? <div className={s.lead}>{lead}</div> : null}
    </header>
  );
}

const STAGES: Record<StageState, { word: string; Shape: typeof IconCheck }> = {
  done: { word: "Done", Shape: IconCheck },
  caution: { word: "Needs care", Shape: IconAlertTriangle },
  current: { word: "Running now", Shape: IconLoader2 },
  failed: { word: "Stopped here", Shape: IconX },
  waiting: { word: "Not reached", Shape: IconMinus },
  unknown: { word: "Not known", Shape: IconQuestionMark },
};

/**
 * A process as its stages, in their order: which are done, where it is, where it stopped. Every stage says its
 * state in words. `live` is for a process that runs now: only then the stage it is at moves.
 */
export function Flow({
  label,
  stages,
  live = false,
  upright = false,
}: {
  label: string;
  stages: Stage[];
  live?: boolean;
  /** One stage under the other, also on a wide screen. */
  upright?: boolean;
}) {
  return (
    <ol className={s.flow} aria-label={label} data-upright={upright || undefined}>
      {stages.map((one) => {
        const moves = live && one.state === "current";
        // Only what really runs turns: a stage that waits for somebody shows a still mark.
        const { word, Shape } =
          one.state === "current" && !moves
            ? { word: "Here now", Shape: IconPointFilled }
            : STAGES[one.state];
        return (
          <li
            key={one.name}
            className={s.stage}
            data-state={one.state}
            data-live={moves || undefined}
            aria-current={one.state === "current" ? "step" : undefined}
          >
            <span className={s.node} aria-hidden>
              <Shape size={14} stroke={2.4} />
            </span>
            <span className={s.stageText}>
              <span className={s.stageName}>{one.name}</span>
              <span className={s.stageWord}>{one.word ?? word}</span>
              {one.note ? <span className={s.stageNote}>{one.note}</span> : null}
              {one.detail ? <code className={s.stageDetail}>{one.detail}</code> : null}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

/** A window over the page. The browser keeps the keyboard inside it and closes it with Escape. */
export function Window({
  title,
  wide = false,
  onClose,
  children,
  footer,
}: {
  title: string;
  wide?: boolean;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
}) {
  const box = useRef<HTMLDialogElement>(null);
  const label = useId();
  useLayoutEffect(() => {
    const dialog = box.current;
    // The row that the window was opened from: its button may be another one when the window closes.
    const row = document.activeElement?.closest("li");
    if (dialog && !dialog.open) {
      dialog.showModal();
      dialog.querySelector<HTMLElement>("[data-first]")?.focus();
    }
    // Closing before it leaves the page puts the keyboard back where it was.
    return () => {
      dialog?.close?.();
      // What opened it may be gone or off by now; then the keyboard goes on from the screen, not from the top.
      queueMicrotask(() => {
        if (document.activeElement !== document.body) return;
        const near = row?.isConnected ? row.querySelector<HTMLElement>("button:enabled, a") : null;
        (near ?? document.querySelector("main"))?.focus();
      });
    };
  }, []);
  return (
    <dialog
      ref={box}
      className={s.window}
      data-wide={wide || undefined}
      aria-labelledby={label}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      <div className={s.windowHead}>
        <h2 id={label} className={s.windowTitle}>
          {title}
        </h2>
        <Button tone="quiet" onClick={onClose}>
          Close
        </Button>
      </div>
      <div className={s.windowBody}>{children}</div>
      {footer ? <div className={s.windowFoot}>{footer}</div> : null}
    </dialog>
  );
}

/**
 * For an act that takes away what the keyboard was on, once the list is read again: it goes on from the screen,
 * or from a control of it that is named.
 */
export function toScreen(at = "main"): void {
  // After the next picture: a window that closes first would give the keyboard back to what is going.
  requestAnimationFrame(() => setTimeout(() => document.querySelector<HTMLElement>(at)?.focus()));
}

/** Text that grows at its end. It stays at the end, unless the person scrolled up to read. */
export function Lines({ label, children }: { label: string; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  // After every render: new lines are the only reason this renders.
  useEffect(() => {
    if (box.current && atEnd.current) box.current.scrollTop = box.current.scrollHeight;
  });
  return (
    <section
      ref={box}
      className={s.lines}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the keyboard must be able to scroll it
      tabIndex={0}
      aria-label={label}
      onScroll={(event) => {
        const { scrollHeight, scrollTop, clientHeight } = event.currentTarget;
        atEnd.current = scrollHeight - scrollTop - clientHeight < 40;
      }}
    >
      {children}
    </section>
  );
}

/** A moment that the API gives in seconds since 1970. */
export const moment = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });

/** Something to take away from the page, with a button that copies it. */
export function Copy({ label, value, long }: { label: string; value: string; long?: boolean }) {
  const [done, setDone] = useState<string | null>(null);
  const box = useRef<HTMLInputElement & HTMLTextAreaElement>(null);
  const id = useId();
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setDone("Copied.");
    } catch {
      box.current?.select();
      setDone("The browser did not allow it. The text is selected: copy it yourself.");
    }
  };
  return (
    <div className={s.field}>
      <label className={s.field} htmlFor={id}>
        <span>{label}</span>
        {long ? (
          // Where the box does not grow with its text, three lines hold a record on a phone.
          <textarea
            id={id}
            ref={box}
            readOnly
            rows={3}
            value={value}
            onFocus={(event) => event.target.select()}
          />
        ) : (
          <input
            id={id}
            ref={box}
            readOnly
            value={value}
            onFocus={(event) => event.target.select()}
          />
        )}
      </label>
      <div className={s.actions}>
        <Button onClick={() => void copy()}>Copy</Button>
        <span className={s.quiet} role="status">
          {done}
        </span>
      </div>
    </div>
  );
}
