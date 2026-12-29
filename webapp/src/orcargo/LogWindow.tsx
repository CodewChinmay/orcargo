import { IconPlayerPause } from "@tabler/icons-react";
import { useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { api, type LogLine } from "./api";
import { AROUND, nearby } from "./nearby";
import s from "./page.module.css";
import { Button, Lines, State, When, Window } from "./parts";
import { useLook } from "./useLook";

/** How many lines are read at first, and how many more each time they are asked for. */
const STEP = 500;
/** The most the server gives. */
const MOST = 2000;

/** The last lines a container wrote, followed while the window is open. */
export function LogWindow({
  stack,
  name,
  onClose,
}: {
  stack: number;
  name: string;
  onClose: () => void;
}) {
  const [wanted, setWanted] = useState(STEP);
  // What the next look asks for: it is set before the page is drawn again.
  const asking = useRef(STEP);
  const [paused, setPaused] = useState(false);
  const { seen, problem, again } = useLook(
    async () => {
      const asked = asking.current;
      return { asked, lines: await api.logs(stack, name, asked) };
    },
    2_000,
    paused,
  );
  const [words, setWords] = useState("");
  const [wrap, setWrap] = useState(true);
  const [around, setAround] = useState(false);
  const [copied, setCopied] = useState("");
  const look = seen?.value;
  const sought = words.trim().toLowerCase();
  const shown = nearby(
    keyed(look?.lines ?? []),
    ([, line]) => line.text.toLowerCase().includes(sought),
    sought && around ? AROUND : 0,
  );

  const more = () => {
    asking.current = wanted + STEP;
    setWanted(asking.current);
    again();
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(
        shown
          .map(({ line: [, line], apart }) => `${apart ? "--\n" : ""}${line.time} ${line.text}`)
          .join("\n"),
      );
      setCopied(`Copied ${shown.length} ${shown.length === 1 ? "line" : "lines"}.`);
    } catch {
      setCopied("The browser did not allow it. Select the lines and copy them yourself.");
    }
  };

  return (
    <Window title={`Log of ${name}`} wide onClose={onClose}>
      <label className={s.field}>
        <span>Only lines with</span>
        <input
          value={words}
          onChange={(event) => {
            setWords(event.target.value);
            setCopied("");
          }}
          type="search"
        />
      </label>
      <div className={s.actions}>
        <Button disabled={!look} onClick={() => setPaused(!paused)}>
          {paused ? "Go on" : "Pause"}
        </Button>
        <Button disabled={shown.length === 0} onClick={() => void copy()}>
          Copy what is shown
        </Button>
        <label className={s.check}>
          <input type="checkbox" checked={wrap} onChange={() => setWrap(!wrap)} />
          Wrap long lines
        </label>
        {sought ? (
          <label className={s.check}>
            <input
              type="checkbox"
              checked={around}
              onChange={() => {
                setAround(!around);
                setCopied("");
              }}
            />
            With {AROUND} lines around each
          </label>
        ) : null}
        <span className={s.actions} role="status">
          {paused ? (
            <>
              <State tone="warn" shape={IconPlayerPause}>
                Paused
              </State>
              <span className={s.quiet}>The lines stand still.</span>
            </>
          ) : null}
          <span className={s.quiet}>{copied}</span>
        </span>
      </div>
      {problem ? (
        <Callout tone="bad" title="The log cannot be read now" role="alert">
          {problem}
        </Callout>
      ) : null}
      {look && look.lines.length > 0 ? (
        <Older
          name={name}
          wanted={wanted}
          asked={look.asked}
          given={look.lines.length}
          paused={paused}
          onMore={more}
        />
      ) : null}
      <Lines label={`Log of ${name}`}>
        {shown.map(({ line: [key, line], found, apart }) => (
          <div
            key={key}
            className={s.line}
            data-long={!wrap || undefined}
            data-apart={apart || undefined}
            data-found={(sought && around && found) || undefined}
          >
            <Time written={line.time} />
            <span>{line.text}</span>
          </div>
        ))}
        {look && shown.length === 0 ? (
          <p className={s.quiet}>
            {sought ? "No line contains these words." : "It has written nothing yet."}
          </p>
        ) : null}
      </Lines>
    </Window>
  );
}

/** What is before the first line: a way to read more, or why there is none. */
function Older({
  name,
  wanted,
  asked,
  given,
  paused,
  onMore,
}: {
  name: string;
  /** How many lines were asked for last, how many the answer on screen was asked for, and how many it has. */
  wanted: number;
  asked: number;
  given: number;
  paused: boolean;
  onMore: () => void;
}) {
  const reading = asked < wanted;
  if (!reading && given < asked) return <p className={s.quiet}>This is all it has written.</p>;
  if (!reading && wanted >= MOST) {
    return (
      <p className={s.quiet}>
        The page shows at most the last {MOST} lines. For older ones run{" "}
        <code>orcargo logs --lines 10000</code> on the machine.
      </p>
    );
  }
  return (
    <div className={s.actions}>
      <Button disabled={paused || reading} onClick={onMore}>
        {reading && !paused ? "Reading…" : `${STEP} more`}
      </Button>
      {paused ? <span className={s.hint}>Go on to read more.</span> : null}
    </div>
  );
}

/**
 * Each line with a name that stays its own while older lines leave and newer ones come, so that the browser keeps
 * the place of who reads further up.
 */
function keyed(lines: LogLine[]): [string, LogLine][] {
  const before = new Map<string, number>();
  return lines.map((line) => {
    const id = `${line.time} ${line.text}`;
    const times = before.get(id) ?? 0;
    before.set(id, times + 1);
    return [`${times} ${id}`, line];
  });
}

function Time({ written }: { written: string }) {
  const at = Date.parse(written);
  return Number.isNaN(at) ? <time /> : <When at={at / 1000} seconds />;
}
