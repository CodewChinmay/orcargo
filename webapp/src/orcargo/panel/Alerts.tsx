import { useEffect, useRef, useState } from "react";
import { Callout } from "@/components/page/Callout";
import { Card } from "@/components/page/Card";
import { send } from "../api";
import s from "../page.module.css";
import { Button, moment, State, Window } from "../parts";
import { useLook } from "../useLook";
import { ActWindow } from "./ActWindow";
import { Field, Problem, SecretField, useSending } from "./fields";
import { signInProblem } from "./session";
import type { Me } from "./types";
import { useWait } from "./useWait";

/** Whether a chat is set for the alerts of the apps made in the panel. Never the token or the chat. */
export interface AlertsNow {
  set: boolean;
  kind?: string;
  since?: number;
  /** False when what is kept does not open with the key of this panel: then nobody is told. */
  readable?: boolean;
}

type Tested = { sent: true } | { sent: false; reason: string; advice: string };

/** One test message, at most once in 30 seconds; the answer says what to do when it did not arrive. */
function useTest() {
  const wait = useWait();
  const [sending, setSending] = useState(false);
  const [result, setResult] = useState<Tested | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const run = async () => {
    if (sending || wait.left > 0) return;
    setSending(true);
    setProblem(null);
    setResult(null);
    try {
      setResult(await send<Tested>("alerts/test", "POST"));
    } catch (error) {
      if (!wait.note(error)) setProblem(signInProblem(error));
    }
    setSending(false);
  };
  // The button is marked as off and stays a button, so the keyboard is still on it when the answer comes.
  return { run, sending, waits: wait.left, off: sending || wait.left > 0, result, problem };
}

function TestResult({ test }: { test: ReturnType<typeof useTest> }) {
  if (test.waits > 0) {
    return (
      <Callout tone="warn" title="Wait before the next test" role="status">
        A test message can be sent once in 30 seconds. Try again in {test.waits}{" "}
        {test.waits === 1 ? "second" : "seconds"}.
      </Callout>
    );
  }
  if (test.problem) {
    return (
      <Callout tone="bad" title="The test was not sent" role="alert">
        {test.problem}
      </Callout>
    );
  }
  if (!test.result) return null;
  return test.result.sent ? (
    <Callout title="The test message was sent" role="status">
      Look in the chat: a message from your bot that begins with “Orcargo” should be there now.
    </Callout>
  ) : (
    <Callout tone="warn" title="The test message did not arrive" role="alert">
      {test.result.advice}
    </Callout>
  );
}

/** The chat that is told of problems in the apps made here: its state for everybody, its settings for an owner. */
export function Alerts({ me }: { me: Me }) {
  const look = useLook(() => send<AlertsNow>("alerts", "GET"), 30_000);
  const [open, setOpen] = useState<"set" | "remove" | null>(null);
  const test = useTest();
  const now = look.seen?.value;
  const owner = me.role === "owner";
  const works = now?.set === true && now.readable !== false;
  const broken = now?.set === true && now.readable === false;
  return (
    <Card
      title="Alerts"
      actions={
        now ? (
          <State tone={works ? "good" : broken ? "crit" : "neutral"}>
            {works ? "A chat is told" : broken ? "Cannot be read" : "Nobody is told"}
          </State>
        ) : undefined
      }
    >
      <div className={s.form}>
        <p>
          Orcargo looks at every app that was made in this panel once a minute. With a Telegram chat
          set here, it writes there when a problem starts and when it is over.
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
        ) : works ? (
          <p>
            <strong>A Telegram chat is told</strong>
            {now.since ? `, since ${moment(now.since)}` : ""}. The token and the chat are sealed and
            are never shown again, here or anywhere.
          </p>
        ) : broken ? (
          <Callout tone="bad" title="Nobody is told now" role="alert">
            A bot and a chat are stored, but they cannot be opened with the key of this panel.{" "}
            {owner ? "Set them again to repair it." : "An owner can set them again."}
          </Callout>
        ) : (
          <p>
            <strong>No chat is set, so nobody is told.</strong> The apps are watched all the same:
            the screen{" "}
            <a className={s.alertLink} href="#/problems">
              Problems
            </a>{" "}
            shows what is wrong.
          </p>
        )}
        {now && owner ? (
          <div className={s.actions}>
            {works ? (
              <Button tone="main" aria-disabled={test.off} onClick={test.run}>
                {test.sending ? "Sending…" : "Send a test message"}
              </Button>
            ) : null}
            <Button tone={works ? "plain" : "main"} onClick={() => setOpen("set")}>
              {works ? "Replace…" : broken ? "Set them again…" : "Set up alerts…"}
            </Button>
            {now.set ? (
              <Button tone="risk" onClick={() => setOpen("remove")}>
                Remove…
              </Button>
            ) : null}
          </div>
        ) : null}
        {owner ? <TestResult test={test} /> : null}
        {now && !owner ? (
          <p className={s.quiet}>Only an owner can set, test or remove the chat.</p>
        ) : null}
        <ul className={s.points}>
          <li>
            A problem that already existed when the chat was set is not sent later. Only what starts
            after that is.
          </li>
          <li>
            A stack that was added in a terminal never uses this chat: it has its own alerts, in the{" "}
            <code>watch</code> part of its orcargo.yaml.
          </li>
        </ul>
      </div>
      {open === "set" && owner ? (
        <SetWindow replaces={now?.set === true} onClose={() => setOpen(null)} onSet={look.again} />
      ) : open === "remove" && owner ? (
        <ActWindow
          title="Remove the chat of the alerts?"
          yes="Remove"
          danger
          onClose={() => setOpen(null)}
          work={async () => {
            await send("alerts", "DELETE");
            setOpen(null);
            look.again();
          }}
        >
          <p>
            The apps are watched on and Problems keeps showing what is wrong, but nobody is told any
            more. The stored token and chat are deleted.
          </p>
        </ActWindow>
      ) : null}
    </Card>
  );
}

/** Characters a chat can have: a number, with a minus sign for a group, or the name of a public channel. */
const CHAT = "-?[0-9]{1,20}|@[A-Za-z0-9_]{5,}";

/**
 * Sets the bot and the chat, with the way to get both for somebody who never made a bot. The token leaves the
 * page when it is sent: the field is emptied whatever the answer, and the browser is asked not to keep it.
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
  const [token, setToken] = useState("");
  const [chat, setChat] = useState("");
  const [saved, setSaved] = useState(false);
  const [emptied, setEmptied] = useState(false);
  const sending = useSending();
  const test = useTest();
  const save = sending.submit(async () => {
    const body = { token: token.trim(), chat: chat.trim() };
    // The token is on its way: nothing of it stays in the page.
    setToken("");
    setEmptied(false);
    try {
      await send("alerts", "POST", body);
    } catch (error) {
      setEmptied(true);
      throw error;
    }
    setSaved(true);
    onSet();
  });

  // The form and its button are gone then, so the keyboard goes to what comes next.
  const next = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (saved) next.current?.focus();
  }, [saved]);

  if (saved) {
    return (
      <Window
        title="The chat is set"
        onClose={onClose}
        footer={
          <>
            <Button onClick={onClose}>{test.result?.sent ? "Done" : "Test it later"}</Button>
            <Button ref={next} tone="main" aria-disabled={test.off} onClick={test.run}>
              {test.sending
                ? "Sending…"
                : test.result
                  ? "Send another test message"
                  : "Send a test message"}
            </Button>
          </>
        }
      >
        <div className={s.form}>
          <p>
            The token and the chat are stored, sealed. <strong>Nothing was sent yet.</strong> Send a
            test message now to see that it arrives.
          </p>
          <TestResult test={test} />
          <p className={s.quiet}>
            Problems that existed before now are not sent to the chat later; only what starts from
            now on.
          </p>
        </div>
      </Window>
    );
  }
  return (
    <Window
      title={replaces ? "Replace the chat of the alerts" : "Set up alerts"}
      onClose={onClose}
      footer={
        <button
          type="submit"
          form="alerts"
          className={s.button}
          data-tone="main"
          disabled={sending.held}
        >
          {sending.sending ? "Saving…" : "Save"}
        </button>
      }
    >
      <form id="alerts" className={s.form} autoComplete="off" onSubmit={save}>
        <p>
          The messages come from a Telegram bot of your own. It takes a few minutes to make one, and
          it costs nothing.
        </p>
        <ol className={s.steps}>
          <li>
            <strong>Make the bot.</strong> In Telegram, open a chat with{" "}
            <a
              className={s.alertLink}
              href="https://t.me/BotFather"
              target="_blank"
              rel="noreferrer"
            >
              @BotFather
            </a>{" "}
            (the one with the blue tick). Send it <code>/newbot</code> and answer its two questions:
            a name, and a user name that ends in <code>bot</code>. It answers with a long{" "}
            <strong>token</strong> that looks like <code>123456:ABC-DEF…</code>. Whoever has the
            token can write as your bot, so keep it to yourself.
          </li>
          <li>
            <strong>Let the bot write to you.</strong> Open your new bot in Telegram and press
            Start. For a group: add the bot to the group, then write one message in the group.
          </li>
          <li>
            <strong>Find the chat number.</strong> In a private browser window, open{" "}
            <code>https://api.telegram.org/bot&lt;token&gt;/getUpdates</code> with your token in
            place of <code>&lt;token&gt;</code>. In the answer, look for{" "}
            <code>"chat":&#123;"id":</code>: the number after it is the chat number. For a group it
            begins with a minus sign. If the answer is empty, write to the bot once more and load
            the address again.
          </li>
        </ol>
        <SecretField
          label="Bot token"
          hint="As BotFather showed it. Hidden while you type, unless you choose Show. It is sent once, stored sealed, and never shown again."
          value={token}
          onChange={(event) => setToken(event.target.value)}
          name="orcargo-bot-token"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          data-1p-ignore
          data-lpignore="true"
          data-first
          maxLength={256}
          required
        />
        <Field
          label="Chat number"
          hint="Digits, with a minus sign in front for a group, such as -1001234567890. A public channel may be given by its name with @."
          value={chat}
          onChange={(event) => setChat(event.target.value)}
          name="orcargo-chat"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          pattern={CHAT}
          title="A number, with a minus sign for a group, or @ and the name of a public channel"
          maxLength={64}
          required
        />
        {replaces ? (
          <p className={s.quiet}>
            Saving takes the place of the bot and chat that are set now. Nothing is sent by saving.
          </p>
        ) : (
          <p className={s.quiet}>Nothing is sent by saving. You can send a test message next.</p>
        )}
        <Problem state={sending} />
        {emptied ? (
          <p className={s.quiet} role="status">
            The token field was emptied, as the token is never kept in the page. Paste it again
            before you save once more.
          </p>
        ) : null}
      </form>
    </Window>
  );
}
