import { useEffect, useRef, useState } from "react";
import { api, type Job, problemOf, Refused, send } from "./api";

/** How often the page asks for new lines. */
export const JOB_EVERY = 700;

/** Whose change it is: a stack of this machine, or an environment of the workspace on a server. */
export type JobOf = { stack: number; remote?: never } | { stack?: never; remote: string };

/**
 * Follows one change while something shows it: its state, the lines it printed, and whether news still
 * arrives. Leaving does not stop the change, which is a program of its own.
 */
export function useJob<J extends Job = Job>({
  stack,
  remote,
  only,
  onEnd,
}: JobOf & {
  /** A change from before; the last one when left out. */
  only?: number;
  onEnd: () => void;
}) {
  const [job, setJob] = useState<J | null>(null);
  const [lines, setLines] = useState<string[]>([]);
  /** How many lines come before the first one that is shown. */
  const [missing, setMissing] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  /** When the program last answered. */
  const [news, setNews] = useState<Date | null>(null);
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
            ? await send<J>("workspace/job", "POST", { environment: remote, after, id: only })
            : ((await api.job(stack, after, only)) as J);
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
        setNews(new Date());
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

  return { job, lines, missing, problem, news, question, reply };
}
