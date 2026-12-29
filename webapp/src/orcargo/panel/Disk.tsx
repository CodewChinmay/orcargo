import { IconLoader2 } from "@tabler/icons-react";
import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { problemOf, Refused, send } from "../api";
import s from "../page.module.css";
import { Button, moment, PageHead, State, When } from "../parts";
import { HIDDEN } from "../report";
import { useLook } from "../useLook";
import { atLeast } from "./session";
import type { Me } from "./types";

/** What Docker says about one kind of thing it holds. A number that is null is not known, never zero. */
interface Kind {
  count: number | null;
  active: number | null;
  size: number | null;
  reclaimable: number | null;
}

/** A stack of the list that names the repository of an image, and whether it still needs this one. */
interface Needs {
  number: number;
  name: string;
  environment: string;
  need: "current" | "previous" | null;
}

interface UnusedImage {
  id: string;
  names: string[];
  size: number | null;
  /** What only this image holds: what removing it alone would free. */
  unique: number | null;
  stacks: Needs[];
}

interface Named {
  number: number;
  name: string;
  environment: string;
}

/** One look at what uses the disk. Each part is known or not by itself. */
interface Looked {
  looked: number;
  took: number;
  disk: { folder: string; total: number; free: number; used_percent: number } | null;
  disk_problem: string | null;
  docker: { images: Kind; containers: Kind; volumes: Kind; build_cache: Kind } | null;
  docker_problem: string | null;
  unused_images: UnusedImage[] | null;
  images_problem: string | null;
  stacks_not_read: Named[];
}

/** What `GET disk` and `POST disk/look` answer. */
export interface DiskLook {
  /** Since when a look runs, in seconds since 1970. */
  looking: number | null;
  /** How many seconds a new look still has to wait. */
  rest: number;
  age: number | null;
  answer: Looked | null;
}

/** How often the last look is read again: often while one runs, seldom otherwise. Reading asks Docker nothing. */
const WHILE_LOOKING = 4_000;
const OTHERWISE = 30_000;
/** How many unused images are shown before the person asks for all. */
const FIRST = 12;

/**
 * A size as a person reads it, cut and not rounded up, as `orcargo disk` prints it. What is not known is said so
 * and never shown as zero.
 */
export function bytes(size: number | null | undefined): string {
  if (size === null || size === undefined) return "not known";
  if (size < 1000) return `${size} B`;
  if (size < 1_000_000) return `${Math.floor(size / 1000)} kB`;
  if (size < 1_000_000_000) return `${Math.floor(size / 1_000_000)} MB`;
  return `${(Math.floor(size / 100_000_000) / 10).toFixed(1)} GB`;
}

const number = (value: number | null) => (value === null ? "not known" : String(value));

/** How long ago, in the words of a person. */
export function ago(seconds: number): string {
  if (seconds < 60) return "less than a minute ago";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} ${minutes === 1 ? "minute" : "minutes"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} ${hours === 1 ? "hour" : "hours"} ago`;
  return `${Math.floor(hours / 24)} days ago`;
}

/** The four kinds of thing Docker holds, each in a few plain words. */
const KINDS = [
  {
    key: "images",
    name: "Images",
    what: "The programs of your stacks, as they were downloaded or built. Every new version brings a new image, and the old one stays until somebody removes it.",
  },
  {
    key: "containers",
    name: "Containers",
    what: "The programs as they run, or stopped. Their size is what they wrote outside of a volume, such as logs.",
  },
  {
    key: "volumes",
    name: "Volumes",
    what: "Where a stack keeps its data, such as a database. A volume that nothing uses now can be the data of a stack that is stopped.",
  },
  {
    key: "build_cache",
    name: "Build cache",
    what: "What Docker keeps from building images, to build faster the next time.",
  },
] as const;

/** What uses the disk of the machine, as Docker said at the last look. Nothing here removes anything. */
export function Disk({ me }: { me: Me }) {
  const mayLook = atLeast(me.role, "operator");
  // The answer of a look that this page asked for, which is newer than what it read before.
  const [asked, setAsked] = useState<{ value: DiskLook; at: number } | null>(null);
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // The request was cut off while the look goes on: read until it is over.
  const [cut, setCut] = useState(false);
  const read = useLook(
    () => send<DiskLook>("disk", "GET"),
    sending || cut || asked?.value.looking ? WHILE_LOOKING : OTHERWISE,
  );
  const newest =
    asked && (!read.seen || asked.at >= read.seen.at.getTime())
      ? asked
      : read.seen
        ? { value: read.seen.value, at: read.seen.at.getTime() }
        : null;
  const seen = newest?.value;
  const looking = sending || cut || (seen?.looking ?? null) !== null;
  // A look that another person or tab started is followed too, until it is over.
  const others = (read.seen?.value.looking ?? null) !== null;
  const again = read.again;
  useEffect(() => {
    if (!others) return;
    const timer = setInterval(again, WHILE_LOOKING);
    return () => clearInterval(timer);
  }, [others, again]);
  useEffect(() => {
    if (cut && read.seen && read.seen.value.looking === null && !read.looking) setCut(false);
  }, [cut, read.seen, read.looking]);

  // How long a new look has to wait, counted down from when the answer came.
  const [now, setNow] = useState(() => Date.now());
  const rest = newest
    ? Math.max(0, Math.ceil(newest.value.rest - Math.max(0, now - newest.at) / 1000))
    : 0;
  useEffect(() => {
    if (rest === 0) return;
    const timer = setTimeout(() => setNow(Date.now()), 1000);
    return () => clearTimeout(timer);
  });

  const button = useRef<HTMLButtonElement>(null);
  const look = async () => {
    if (looking || rest > 0) return;
    setSending(true);
    setProblem(null);
    try {
      const value = await send<DiskLook>("disk/look", "POST");
      setAsked({ value, at: Date.now() });
      setNow(Date.now());
    } catch (error) {
      if (error instanceof Refused) setProblem(problemOf(error));
      // Nobody answered: the look goes on without this page, so what it finds is read when it is over.
      else setCut(true);
      again();
    }
    setSending(false);
  };

  const answer = seen?.answer ?? null;
  const since = seen?.looking ?? null;
  const lookButton = mayLook ? (
    <Button
      ref={button}
      tone={answer ? "plain" : "main"}
      aria-disabled={looking || rest > 0}
      aria-describedby="look-says"
      onClick={() => void look()}
    >
      {looking ? "Looking…" : "Look now"}
    </Button>
  ) : null;

  return (
    <>
      <PageHead
        title="Disk"
        lead="What fills the disk of this machine, as Docker counts it. Nothing on this screen removes anything."
        actions={answer ? lookButton : undefined}
      />
      {read.problem && !seen ? (
        <Callout tone="bad" title="This cannot be read now" role="alert">
          {read.status === 503
            ? "Docker cannot be asked from the panel while no stack of the list can be used."
            : read.problem}
        </Callout>
      ) : null}
      {read.problem && seen ? (
        <Callout tone="bad" title="This may be out of date" role="alert">
          {read.problem}
        </Callout>
      ) : null}
      {problem ? (
        <Callout tone="bad" title="The look did not start" role="alert">
          {problem}
        </Callout>
      ) : null}
      {!seen && !read.problem ? (
        <p className={s.quiet} role="status">
          One moment…
        </p>
      ) : null}

      {seen ? (
        <div className={s.lookState} role="status">
          {looking ? (
            <>
              <p className={s.lookRuns}>
                <IconLoader2 className={s.spinner} size={18} stroke={1.8} aria-hidden />
                <strong>Docker is measuring every image and every volume.</strong>
              </p>
              <p className={s.quiet} id="look-says">
                {since ? `Since ${moment(since)}. ` : ""}This can take up to two minutes on a full
                machine. You can leave this screen: the look goes on, and its answer is here when
                you come back.
                {answer ? " Below is the look before this one." : ""}
              </p>
            </>
          ) : answer ? (
            <p className={s.quiet} id="look-says">
              <strong>Looked {ago(seen.age ?? 0)}</strong>, <When at={answer.looked} />. Measuring
              took {answer.took < 90 ? `${answer.took} s` : `${Math.round(answer.took / 60)} min`}.{" "}
              {mayLook
                ? rest > 0
                  ? `A new look can start in ${rest} s: Docker is asked once a minute at most.`
                  : "This does not change by itself: choose Look now for a new look."
                : "An operator can take a new look."}
            </p>
          ) : null}
        </div>
      ) : null}

      {seen && !answer && !looking ? (
        <Card title="Nobody has looked yet">
          <div className={s.said}>
            <p>
              Since the panel started, nobody asked Docker what uses the disk. Looking makes Docker
              measure every image and every volume, which takes seconds on a small machine and up to
              two minutes on a full one, so it happens only when somebody asks for it.
            </p>
            {mayLook ? (
              <>
                {lookButton}
                <p className={s.quiet} id="look-says">
                  {rest > 0
                    ? `A look can start in ${rest} s.`
                    : "Looking only reads. It removes nothing."}
                </p>
              </>
            ) : (
              <p className={s.quiet}>An operator can take a look. You will see it here then.</p>
            )}
          </div>
        </Card>
      ) : null}

      {answer ? <Answer answer={answer} old={looking} /> : null}
    </>
  );
}

/** One look, part by part. While a new look runs it is the one before, and looks like it. */
function Answer({ answer, old }: { answer: Looked; old: boolean }) {
  const { disk, docker } = answer;
  return (
    <div className={s.body} data-old={old || undefined}>
      <Card title="The disk">
        {disk ? (
          <div className={s.form}>
            <p className={s.diskNow}>
              <strong>{disk.used_percent}% used</strong>
              <span>
                {bytes(disk.free)} free of {bytes(disk.total)}
              </span>
            </p>
            {/* Used and free are the two parts of one disk, so they may share one bar. */}
            <div
              className={s.meter}
              role="img"
              aria-label={`${disk.used_percent}% of the disk is used`}
              data-full={disk.used_percent >= 90 || undefined}
            >
              <span style={{ width: `${Math.min(100, Math.max(0, disk.used_percent))}%` }} />
            </div>
            <p className={s.quiet}>
              The disk that holds <code>{disk.folder}</code>, where Docker keeps everything below.
              Other things on the same disk count too, such as the backups of your apps and the
              system itself.
            </p>
          </div>
        ) : (
          <div className={s.form}>
            <p>
              <State>Not known</State> <strong>How full the disk is could not be read.</strong>
            </p>
            <Why text={answer.disk_problem} />
            {/* An operator reads the reason above; a viewer gets the most common one named. */}
            {answer.disk_problem === HIDDEN || !answer.disk_problem ? (
              <p className={s.quiet}>
                When Docker runs in a virtual machine, as Docker Desktop does, its disk is not
                visible from the panel.
              </p>
            ) : null}
          </div>
        )}
      </Card>

      <Card title="What Docker holds" flush={Boolean(docker)}>
        {docker ? (
          <>
            <ul className={s.rows}>
              {KINDS.map(({ key, name, what }) => {
                const one = docker[key];
                return (
                  <li key={key} className={`${s.row} ${s.kind}`}>
                    <span className={s.what}>
                      <span className={s.name}>{name}</span>
                      <span className={s.quiet}>{what}</span>
                    </span>
                    <dl className={s.figures}>
                      <div>
                        <dt>Size</dt>
                        <dd>{bytes(one.size)}</dd>
                      </div>
                      <div>
                        <dt>In use</dt>
                        <dd>
                          {one.active === null || one.count === null
                            ? "not known"
                            : `${one.active} of ${one.count}`}
                        </dd>
                      </div>
                      <div>
                        <dt>Docker calls reclaimable</dt>
                        <dd>{bytes(one.reclaimable)}</dd>
                      </div>
                    </dl>
                  </li>
                );
              })}
            </ul>
            <div className={s.note}>
              <p className={s.quiet}>
                <strong>“Reclaimable” is Docker's word and Docker's estimate</strong>: what it
                counts as not in use at this moment. It is not a list of what may go, and nothing
                that Orcargo promises. For volumes it can be the database of a stack that is only
                stopped.
              </p>
            </div>
          </>
        ) : (
          <div className={s.form}>
            <p>
              <State>Not known</State> <strong>Docker gave no totals.</strong>
            </p>
            <Why text={answer.docker_problem} />
          </div>
        )}
      </Card>

      <Unused answer={answer} />

      <Card title="What you can do">
        <div className={s.form}>
          <p>
            <strong>Orcargo removes nothing here</strong>, and it does not say that something may
            go: it knows only the stacks of its list, not what else runs on this machine.
          </p>
          <ul className={s.points}>
            <li>
              <strong>Backups of an app from the catalogue</strong> grow with every backup and
              update. An owner can choose on the page of the app how many of the newest stay.
            </li>
            <li>
              <strong>An image</strong> is removed in a terminal on the machine, with{" "}
              <code>docker image rm</code> and its name. Docker refuses while a container uses it. A
              stack that needs the image again downloads or builds it again, if it still can.
            </li>
            <li>
              <strong>Volumes hold your data</strong> and are never listed here. Do not remove one
              unless you know whose data it is and have a backup.
            </li>
          </ul>
        </div>
      </Card>
    </div>
  );
}

/** Why a part is not known, for who may read the words of a program. */
function Why({ text }: { text: string | null }) {
  if (!text) return null;
  return <p className={`${s.quiet} ${s.why}`}>{text === HIDDEN ? `Why: ${HIDDEN}.` : text}</p>;
}

/** The images that no container uses, each by itself: their sizes do not add up. */
function Unused({ answer }: { answer: Looked }) {
  const [all, setAll] = useState(false);
  const images = answer.unused_images;
  const unread = answer.stacks_not_read;
  // A few more than the first ones are simply shown: a button for two rows is in the way.
  const cut = !all && images !== null && images.length > FIRST + 8;
  const shown = images && cut ? images.slice(0, FIRST) : images;
  // After "Show all" the keyboard goes on from the first image that came.
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (all) list.current?.querySelector<HTMLElement>(`li:nth-child(${FIRST + 1})`)?.focus();
  }, [all]);
  return (
    <Card
      title={
        images && images.length > 0
          ? `Images that no container uses (${images.length})`
          : "Images that no container uses"
      }
      flush={Boolean(images && images.length > 0)}
    >
      {!images ? (
        <div className={s.form}>
          <p>
            <State>Not known</State> <strong>The images could not be listed.</strong>
          </p>
          <Why text={answer.images_problem} />
        </div>
      ) : images.length === 0 ? (
        <div className={s.form}>
          <p>
            {answer.docker === null ? (
              <>
                <strong>Docker listed no image.</strong> As its totals are not known either, that
                may only mean that Docker did not answer.
              </>
            ) : (
              <>
                <strong>Docker listed none:</strong> every image on this machine belongs to a
                container, running or stopped.
              </>
            )}
          </p>
          <Why text={answer.images_problem} />
        </div>
      ) : (
        <>
          <div className={s.note}>
            <p>
              The largest first. <strong>Do not add the sizes up:</strong> images share parts, and a
              shared part is counted in each of them. “Only its own” is what removing that one image
              alone would free.
            </p>
            <Why text={answer.images_problem} />
          </div>
          {unread.length > 0 ? (
            <div className={s.note}>
              <Callout
                tone="warn"
                title={
                  unread.length === 1
                    ? "One stack of the list could not be read"
                    : `${unread.length} stacks of the list could not be read`
                }
              >
                {unread.map((one) => `${one.name} ${one.environment}`).join(", ")}. An image that
                names no stack below may still be needed by{" "}
                {unread.length === 1 ? "it" : "one of them"}.
              </Callout>
            </div>
          ) : null}
          <ul className={s.rows} ref={list}>
            {named(shown ?? []).map(([key, image]) => (
              <li key={key} className={`${s.row} ${s.kind}`} tabIndex={-1}>
                <span className={s.what}>
                  <span className={s.name}>
                    {image.names.length === 0
                      ? "An image without a name"
                      : image.names.every((name) => name === HIDDEN)
                        ? "An image whose name an operator can read"
                        : image.names.join(", ")}
                  </span>
                  <Verdict image={image} unread={unread.length > 0} />
                </span>
                <dl className={s.figures}>
                  <div>
                    <dt>Size</dt>
                    <dd>{bytes(image.size)}</dd>
                  </div>
                  <div>
                    <dt>Only its own</dt>
                    <dd>{bytes(image.unique)}</dd>
                  </div>
                </dl>
              </li>
            ))}
          </ul>
          {cut ? (
            <div className={s.note}>
              <Button onClick={() => setAll(true)}>Show all {images.length} images</Button>
            </div>
          ) : null}
        </>
      )}
    </Card>
  );
}

/**
 * Each image with a name of its own for the list: a viewer gets the same words in place of every id, so the id
 * alone does not tell two of them apart.
 */
function named(images: UnusedImage[]): [string, UnusedImage][] {
  const seen = new Map<string, number>();
  return images.map((image) => {
    const times = seen.get(image.id) ?? 0;
    seen.set(image.id, times + 1);
    return [`${image.id}#${times}`, image];
  });
}

/** What Orcargo knows about who needs an image. It never says that one may go. */
function Verdict({ image, unread }: { image: UnusedImage; unread: boolean }) {
  if (image.stacks.length === 0) {
    return (
      <span className={s.verdict}>
        <State>Not of this list</State>
        <span className={s.quiet}>
          No stack of the list names it. It may belong to something else on this machine
          {unread ? ", or to a stack that could not be read" : ""}.
        </span>
      </span>
    );
  }
  return (
    <>
      {image.stacks.map((one) => {
        const stack = (
          <a href={`#/stacks/${one.number}`}>
            {one.name} {one.environment}
          </a>
        );
        return (
          <span key={one.number} className={s.verdict}>
            {one.need ? <State tone="good">Keep</State> : <State>Another version</State>}
            <span className={s.quiet}>
              {one.need === "current" ? (
                <>The files of {stack} name this image now, so its next start uses it.</>
              ) : one.need === "previous" ? (
                <>The last change of {stack} names this version, so going back would start it.</>
              ) : (
                <>
                  Of {stack}, and neither its files nor its last change name this version. Orcargo
                  does not know whether something else needs it.
                </>
              )}
            </span>
          </span>
        );
      })}
    </>
  );
}
