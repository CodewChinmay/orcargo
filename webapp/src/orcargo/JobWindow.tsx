import { type ReactNode, useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { api, type Job, problemOf, Refused, send } from "./api";
import { stagesOf } from "./flow";
import s from "./page.module.css";
import { Button, Flow, Lines, Window } from "./parts";

/** How often the page asks for new lines. */
export const JOB_EVERY = 700;

/**
 * What a change does, while it does it. Closing the window does not stop the change, and stopping Orcargo
 * does not either: it is a program of its own.
 */
export function JobWindow({
  stack,
  remote,
  environment,
  only,
  onClose,
  next,
  onEnd,
}: ({ stack: number; remote?: never } | { stack?: never; remote: string }) & {
  /** Names the folder of the stack that holds the whole output. */
  environment: string;
  /** A change from before; the last one when left out. */
  only?: number;
  /** What can be done after it failed, as buttons; the page of the stack offers the same. */
  next?: ReactNode;
  onClose: () => void;
  onEnd: () => void;
}) {
  const [job, setJob] = useState<Job | null>(null);
  const [lines, setLines] = useState<string[]>([]);
  /** How many lines come before the first one that is shown. */
  const [missing, setMissing] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  const [answered, setAnswered] = useState(0);
  const end = useRef(onEnd);
  end.current = onEnd;

  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout>;
    let after = 0;
    let id = -1;
    let crowded = 0;
    const ask = async () => {
      // Nothing is asked while nobody looks.
      if (document.hidden) {
        timer = setTimeout(ask, JOB_EVERY);
        return;
      }
      let wait = JOB_EVERY;
      try {
        const now =
          stack === undefined
            ? await send<Job>("workspace/job", "POST", { environment: remote, after, id: only })
            : await api.job(stack, after, only);
        if (gone) return;
        if (now.id !== id && id !== -1) {
          // Another page began another change: read that one from its start.
          id = now.id;
          after = 0;
          setLines([]);
          setMissing(0);
          timer = setTimeout(ask, 0);
          return;
        }
        id = now.id;
        after = now.next;
        crowded = 0;
        setProblem(null);
        setJob(now);
        if (now.left_out) {
          // More came than one answer holds: what is shown starts again with the newest, without a gap inside.
          setMissing(now.next - now.lines.length);
          setLines(now.lines);
        } else if (now.lines.length > 0) setLines((was) => [...was, ...now.lines]);
        if (!now.running) {
          end.current();
          return;
        }
      } catch (error) {
        if (gone) return;
        if (error instanceof Refused && error.retryAfter) wait = error.retryAfter * 1000;
        // "Too many at once" passes by itself; it is said only when it does not.
        const passing = error instanceof Refused && error.status === 429 && ++crowded <= 3;
        if (!passing) setProblem(problemOf(error));
      }
      timer = setTimeout(ask, wait);
    };
    void ask();
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [stack, remote, only]);

  const question = job?.question && job.question.number !== answered ? job.question : null;
  const reply = async (yes: boolean) => {
    if (!job || !question) return;
    setAnswered(question.number);
    try {
      if (stack === undefined) {
        await send("workspace/reply", "POST", {
          environment: remote,
          reply: { job: job.id, question: question.number, yes },
        });
      } else {
        await api.reply(stack, job.id, question.number, yes);
      }
    } catch (error) {
      setAnswered(0);
      setProblem(problemOf(error));
    }
  };

  const stages = job
    ? stagesOf(
        { title: job.title, running: job.running, problem: job.problem, asks: question !== null },
        lines,
        missing,
      )
    : null;

  return (
    <Window
      title={job?.title ?? (remote ? "Preparing deployment…" : "Starting…")}
      wide
      onClose={onClose}
      footer={
        question ? (
          <>
            <p className={s.question}>{question.text}</p>
            <Button onClick={() => void reply(false)}>No</Button>
            <Button tone="danger" onClick={() => void reply(true)}>
              {remote ? `Deploy to ${remote}` : "Yes, go on"}
            </Button>
          </>
        ) : null
      }
    >
      {stages ? (
        <Flow label="How far it is" stages={stages} live={job?.running && !question} />
      ) : null}
      {missing > 0 && job ? (
        <p className={s.quiet}>
          The first {missing.toLocaleString("en")} {missing === 1 ? "line is" : "lines are"} not
          shown here. The whole output is in {remote ? "this workspace" : "the folder of the stack"}
          :{" "}
          <code>
            .orcargo/{environment}/jobs/{job.id}.jsonl
          </code>
        </p>
      ) : null}
      <Lines label="What it does">
        <pre className={s.output}>{lines.join("\n").trim()}</pre>
        {job?.running && !question ? <p className={s.quiet}>Working…</p> : null}
      </Lines>
      {problem ? (
        <Callout tone="bad" title="No news from the change" role="alert">
          {problem} The change itself may still run.
        </Callout>
      ) : null}
      {job && !job.running ? (
        job.problem ? (
          <Callout tone="bad" title="It did not work" role="alert">
            <div className={s.said}>
              <p className={s.why}>{job.problem.split("\n\n")[0]}</p>
              {next}
              {next || job.problem.includes("\n\n") ? (
                <details className={s.more}>
                  <summary>Technical details</summary>
                  <pre className={s.output}>{job.problem}</pre>
                </details>
              ) : null}
            </div>
          </Callout>
        ) : (
          <Callout title="Done" role="status" />
        )
      ) : null}
    </Window>
  );
}
