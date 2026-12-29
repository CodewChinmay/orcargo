import { useEffect, useMemo, useRef, useState } from "react";
import { AROUND, nearby } from "../../nearby";
import s from "../../page.module.css";
import { Button } from "../../parts";
import e from "./environment.module.css";

/**
 * Everything a deployment printed, for who wants more than its stages: lines with their numbers, a search, a
 * pause for reading while more arrives, wrapping, and a copy of what is shown.
 */
export function LogPane({
  lines,
  missing,
  running,
}: {
  lines: string[];
  /** How many lines before the first one are not here. */
  missing: number;
  running: boolean;
}) {
  const [words, setWords] = useState("");
  const [follow, setFollow] = useState(true);
  const [wrap, setWrap] = useState(true);
  const [around, setAround] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);
  const box = useRef<HTMLElement>(null);
  const all = useMemo(
    () =>
      lines
        .join("\n")
        .replace(/\n+$/, "")
        .split("\n")
        .map((text, place) => ({ text, number: missing + place + 1 })),
    [lines, missing],
  );
  const wanted = words.trim().toLowerCase();
  const shown = nearby(
    all,
    (one) => one.text.toLowerCase().includes(wanted),
    wanted && around ? AROUND : 0,
  );
  const found = shown.filter((one) => one.found).length;
  const empty = all.length === 1 && all[0]?.text === "";

  // After new lines: stays at the end only while the person follows.
  useEffect(() => {
    void shown.length;
    if (follow && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [shown.length, follow]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(
        shown.map(({ line, apart }) => (apart ? "--\n" : "") + line.text).join("\n"),
      );
      setCopied(`Copied ${shown.length} ${shown.length === 1 ? "line" : "lines"}.`);
    } catch {
      setCopied("The browser did not allow it. Select the lines to copy them.");
    }
  };

  return (
    <div>
      <div className={e.logTools}>
        <label className={s.field}>
          <span>Only lines with</span>
          <input type="search" value={words} onChange={(event) => setWords(event.target.value)} />
        </label>
        {running ? (
          <Button aria-pressed={!follow} onClick={() => setFollow((was) => !was)}>
            Pause following
          </Button>
        ) : null}
        <Button aria-pressed={wrap} onClick={() => setWrap((was) => !was)}>
          Wrap lines
        </Button>
        {wanted ? (
          <Button aria-pressed={around} onClick={() => setAround((was) => !was)}>
            With {AROUND} lines around each
          </Button>
        ) : null}
        <Button onClick={() => void copy()}>{wanted ? "Copy these lines" : "Copy all"}</Button>
      </div>
      <p className={s.quiet} role="status">
        {wanted
          ? `${found} of ${all.length} lines contain these words.`
          : running && !follow
            ? "Paused: new lines arrive below, the view stays where it is."
            : ""}{" "}
        {copied}
      </p>
      <section
        ref={box}
        className={e.box}
        data-nowrap={!wrap || undefined}
        // biome-ignore lint/a11y/noNoninteractiveTabindex: the keyboard must be able to scroll it
        tabIndex={0}
        aria-label="Full output"
      >
        {empty ? (
          <p className={s.quiet} style={{ padding: "12px 14px" }}>
            It has printed nothing yet.
          </p>
        ) : (
          <ol>
            {shown.map(({ line: one, apart }) => (
              <li key={one.number} data-number={one.number} data-apart={apart || undefined}>
                <span>{wanted ? <Found text={one.text} wanted={wanted} /> : one.text}</span>
              </li>
            ))}
          </ol>
        )}
      </section>
    </div>
  );
}

/** A line with the words that were looked for marked in it. */
function Found({ text, wanted }: { text: string; wanted: string }) {
  const at = text.toLowerCase().indexOf(wanted);
  if (at < 0) return text;
  return (
    <>
      {text.slice(0, at)}
      <mark>{text.slice(at, at + wanted.length)}</mark>
      {text.slice(at + wanted.length)}
    </>
  );
}
