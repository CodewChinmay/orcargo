import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { send } from "../api";
import s from "../page.module.css";
import { Button, bytes, moment, State, Window } from "../parts";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Field, Problem, SecretField, useSending } from "./fields";
import type { Me } from "./types";

/** How the copies of the panel stand. Never the address of the storage, a key or the passphrase. */
export interface CopiesNow {
  set: boolean;
  /** When the last good one arrived; null before the first. */
  sent?: number | null;
  sending?: boolean;
  problem?: string | null;
}

const GUIDE = "https://github.com/faridlab/orcargo/blob/main/docs/guide/copies.md";

/** The S3 storage of the panel: how it stands for everybody, its settings for an owner. */
export function Copies({ me }: { me: Me }) {
  const look = useLook(() => send<CopiesNow>("copies", "GET"), 15_000);
  const [open, setOpen] = useState<"set" | "stop" | null>(null);
  const [arrived, setArrived] = useState<number | null>(null);
  const copy = useSending();
  const now = look.seen?.value;
  const owner = me.role === "owner";
  const set = now?.set === true;
  const sending = copy.sending || now?.sending === true;
  const off = copy.held || sending;
  const sendNow = copy.submit(async () => {
    setArrived(null);
    try {
      setArrived((await send<{ bytes: number }>("copies/send", "POST")).bytes);
    } finally {
      look.again();
    }
  });
  return (
    <Card
      title="Copies in S3 storage"
      actions={
        now ? (
          <State tone={!set ? "neutral" : now.problem ? "crit" : "good"}>
            {!set
              ? "Not set up"
              : now.problem
                ? "Needs attention"
                : now.sent
                  ? "Sent every day"
                  : "First copy to come"}
          </State>
        ) : undefined
      }
    >
      <div className={s.form}>
        <p>
          A backup on this machine is lost with the machine. With an S3 storage set here, Orcargo
          sends a backup of this panel there every day, and the good backups of the catalogue apps.
          They are sealed before they leave.
        </p>
        {look.problem ? (
          <Callout tone="bad" title="This may be out of date" role="alert">
            {look.problem}
          </Callout>
        ) : null}
        {!now ? (
          look.problem ? null : (
            <p className={s.quiet} role="status">
              One moment…
            </p>
          )
        ) : !set ? (
          <p>
            <strong>No storage is set.</strong> The backups of this panel’s apps stay on this
            machine, unless an app has a storage of its own.
          </p>
        ) : (
          <>
            {now.problem ? (
              <Callout tone="bad" title="The copies need attention" role="alert">
                {now.problem.charAt(0).toUpperCase() + now.problem.slice(1)}. Orcargo tries again
                within the hour.
              </Callout>
            ) : null}
            <p>
              {now.sent ? (
                <strong>Last backup of this panel in the storage: {moment(now.sent)}.</strong>
              ) : (
                <>
                  <strong>No backup of this panel is in this storage yet.</strong> Orcargo sends the
                  first within a few minutes.
                </>
              )}{" "}
              The keys and the passphrase are never shown again.
            </p>
          </>
        )}
        {now && owner ? (
          <div className={s.actions}>
            {set ? (
              <Button tone="main" aria-disabled={off} onClick={off ? undefined : () => sendNow()}>
                {sending ? "Sending…" : "Send a copy now"}
              </Button>
            ) : null}
            <Button tone={set ? "plain" : "main"} onClick={() => setOpen("set")}>
              {set ? "Replace…" : "Set up copies…"}
            </Button>
            {set ? (
              <Button tone="risk" onClick={() => setOpen("stop")}>
                Stop…
              </Button>
            ) : null}
          </div>
        ) : null}
        {owner ? <Problem state={copy} /> : null}
        {owner && set && arrived !== null ? (
          <Callout title="The copy arrived" role="status">
            A backup of this panel is in the storage, {bytes(arrived)} large.
          </Callout>
        ) : null}
        {now && !owner ? (
          <p className={s.quiet}>Only an owner can set or remove the storage, or send a copy.</p>
        ) : null}
        <ul className={s.points}>
          <li>
            The backup of the panel holds its people, settings and apps, not the data of the apps.
            That comes with their own backups: choose their times on the page of each app.
          </li>
          <li>
            Orcargo never deletes a copy.{" "}
            <a className={s.alertLink} href={GUIDE} target="_blank" rel="noreferrer">
              The guide
            </a>{" "}
            tells how to remove old ones, and how to get everything back on a new machine.
          </li>
        </ul>
      </div>
      {open === "set" && owner ? (
        <SetWindow
          replaces={set}
          onClose={() => setOpen(null)}
          onSet={() => {
            setArrived(null);
            copy.setProblem(null);
            look.again();
          }}
        />
      ) : open === "stop" && owner ? (
        <ActWindow
          title="Stop sending copies?"
          yes="Stop"
          danger
          onClose={() => setOpen(null)}
          work={async () => {
            await send("copies", "DELETE");
            setOpen(null);
            setArrived(null);
            look.again();
          }}
        >
          <p>
            New backups stay on this machine only. The copies in the storage stay there, and open
            with their passphrase. The keys are deleted here.
          </p>
        </ActWindow>
      ) : null}
    </Card>
  );
}

const PLAIN = {
  autoComplete: "off",
  autoCorrect: "off",
  autoCapitalize: "off",
  "data-1p-ignore": true,
  "data-lpignore": "true",
} as const;

/**
 * Sets the storage. The secrets leave the page when they are sent: their fields are emptied whatever the
 * answer, and the browser is asked not to keep them.
 */
function SetWindow({
  replaces,
  onClose,
  onSet,
}: {
  replaces: boolean;
  onClose: () => void;
  onSet: () => void;
}) {
  const [place, setPlace] = useState({ address: "", bucket: "", folder: "", region: "", key: "" });
  const [secret, setSecret] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [again, setAgain] = useState("");
  const [kept, setKept] = useState(false);
  const [emptied, setEmptied] = useState(false);
  const [done, setDone] = useState<{ new: boolean } | null>(null);
  const sending = useSending();
  const plain = (name: keyof typeof place) => ({
    ...PLAIN,
    name: `orcargo-copy-${name}`,
    value: place[name],
    onChange: (event: { target: { value: string } }) =>
      setPlace({ ...place, [name]: event.target.value }),
  });
  const save = sending.submit(async () => {
    const trimmed = Object.fromEntries(
      Object.entries(place).map(([name, value]) => [name, value.trim()]),
    );
    const body = { ...trimmed, secret: secret.trim(), passphrase };
    setSecret("");
    setPassphrase("");
    setAgain("");
    setEmptied(false);
    try {
      setDone(await send<{ new: boolean }>("copies", "POST", body));
    } catch (error) {
      setEmptied(true);
      throw error;
    }
    onSet();
  });

  // The form is long: on most screens the refusal is below what is in view.
  const form = useRef<HTMLFormElement>(null);
  const refused = sending.problem !== null || sending.waits > 0;
  useEffect(() => {
    if (refused) form.current?.lastElementChild?.scrollIntoView?.({ block: "nearest" });
  }, [refused]);

  if (done) {
    return (
      <Window
        title="The storage is set"
        onClose={onClose}
        footer={
          <Button tone="main" autoFocus onClick={onClose}>
            Done
          </Button>
        }
      >
        <div className={s.form}>
          <p>
            {done.new
              ? "The storage answered, and a new place for the copies was made in it."
              : "The storage answered. There are copies in this folder already, and the passphrase opens them."}
          </p>
          <p>The first backup of this panel is sent within a few minutes.</p>
        </div>
      </Window>
    );
  }
  return (
    <Window
      title={replaces ? "Replace the S3 storage" : "Set up copies in S3 storage"}
      onClose={onClose}
      footer={
        <button
          type="submit"
          form="copies"
          className={s.button}
          data-tone="main"
          disabled={sending.held}
        >
          {sending.sending ? "Trying the storage…" : "Try and save"}
        </button>
      }
    >
      <form id="copies" ref={form} className={s.form} autoComplete="off" onSubmit={save}>
        <p>
          Make a bucket and a key for this server at Amazon, or at any other storage that speaks S3.
          The key needs no right to delete copies:{" "}
          <a className={s.alertLink} href={`${GUIDE}#the-key`} target="_blank" rel="noreferrer">
            what it needs
          </a>
          .
        </p>
        <Field
          label="Address of the storage"
          hint="Without the bucket, such as https://s3.eu-central-1.amazonaws.com."
          {...plain("address")}
          inputMode="url"
          pattern="https?://[^/]+/?"
          title="https:// and the name of the storage, without the bucket"
          maxLength={200}
          data-first
          required
        />
        <Field label="Bucket" {...plain("bucket")} maxLength={200} required />
        <Field
          label="Folder in the bucket"
          hint="A name for this server, such as my-server. Every panel needs a folder of its own."
          {...plain("folder")}
          maxLength={200}
          required
        />
        <Field
          label="Region (optional)"
          hint="Such as eu-central-1. Most storages do not need it."
          {...plain("region")}
          maxLength={200}
        />
        <Field label="Access key" {...plain("key")} maxLength={512} required />
        <SecretField
          label="Secret key"
          {...PLAIN}
          name="orcargo-copy-secret"
          value={secret}
          onChange={(event) => setSecret(event.target.value)}
          maxLength={512}
          required
        />
        <SecretField
          label="Passphrase"
          hint="Seals the copies. 12 characters or more. For a folder that has copies already, give the one they were made with."
          {...PLAIN}
          name="orcargo-copy-passphrase"
          value={passphrase}
          onChange={(event) => setPassphrase(event.target.value)}
          minLength={12}
          maxLength={1024}
          required
        />
        <Field
          label="Passphrase, once more"
          type="password"
          {...PLAIN}
          name="orcargo-copy-passphrase-again"
          value={again}
          onChange={(event) => setAgain(event.target.value)}
          required
          // The browser shows this and does not send the form.
          ref={(input) =>
            input?.setCustomValidity(
              again && again !== passphrase ? "The two are not the same." : "",
            )
          }
        />
        <label className={`${s.check} ${s.pledge}`}>
          <input
            type="checkbox"
            checked={kept}
            onChange={(event) => setKept(event.target.checked)}
            required
          />
          <span>
            I keep the passphrase somewhere else too. Without it nobody can open the copies, and
            this page never shows it again.
          </span>
        </label>
        <p className={s.quiet}>
          The storage is tried first, which can take a minute. Nothing changes when it does not
          work.
        </p>
        <Problem state={sending} />
        {emptied ? (
          <p className={s.quiet} role="status">
            The secret key and the passphrase were emptied, as they are never kept in the page. Give
            them again before you try once more.
          </p>
        ) : null}
      </form>
    </Window>
  );
}
