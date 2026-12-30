import { useRef, useState } from "react";
import { Card } from "@/components/page/Card";
import { api, Refused, type Stack, send } from "../api";
import s from "../page.module.css";
import { Button } from "../parts";
import { ActWindow } from "./ActWindow";
import { Field } from "./fields";
import { go } from "./route";

/** The most that the server takes. */
const MOST = 200_000_000;

const inMegabytes = (bytes: number) => `${Math.max(1, Math.ceil(bytes / 1_000_000))} MB`;

/** The zip file of a window, which is sent once, also when what comes after it is refused and tried again. */
export function useZip() {
  const [file, setFile] = useState<File>();
  const [sending, setSending] = useState(false);
  const sent = useRef<{ file: File; upload: string } | null>(null);
  /** Sends the file when it was not sent yet, and then does what is done with it. */
  const use = async <T,>(what: (upload: string) => Promise<T>): Promise<T> => {
    if (!file) throw new Error("no file was chosen");
    if (sent.current?.file !== file) {
      setSending(true);
      try {
        const { upload } = await send<{ upload: string }>("uploads", "POST", file);
        sent.current = { file, upload };
      } finally {
        setSending(false);
      }
    }
    try {
      return await what(sent.current.upload);
    } catch (error) {
      // It is not there any more, so the next try sends it again.
      if (error instanceof Refused && error.status === 410) sent.current = null;
      throw error;
    }
  };
  return { file, setFile, sending, use };
}

export function ZipField({ zip, first }: { zip: ReturnType<typeof useZip>; first?: boolean }) {
  return (
    <>
      <Field
        label="Zip file with the code"
        type="file"
        accept=".zip,application/zip"
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.setCustomValidity(
            file && file.size > MOST
              ? `This file has ${inMegabytes(file.size)}. At most ${inMegabytes(MOST)} can be sent.`
              : "",
          );
          zip.setFile(file);
        }}
        hint={`It needs a Dockerfile, at the top or in its only folder. At most ${inMegabytes(MOST)}.`}
        required
        data-first={first}
      />
      <p className={s.quiet}>
        Env files such as <code>.env</code>, and what <code>.gitignore</code> names, are left out of
        the build. Build only code that you trust.
      </p>
      {zip.sending && zip.file ? (
        <p className={s.quiet} role="status">
          Sending {inMegabytes(zip.file.size)}. Keep this page open.
        </p>
      ) : null}
    </>
  );
}

/** Waits until the list has this stack: the panel reads its list again every few seconds. */
export async function listed(number: number, pause = 1_000): Promise<void> {
  for (let tries = 0; tries < 15; tries += 1) {
    const all = await api.stacks().catch(() => []);
    if (all.some((one) => one.number === number)) return;
    await new Promise((resolve) => setTimeout(resolve, pause));
  }
}

/** A new version of an app that Orcargo builds. */
export function NewVersion({ stack }: { stack: Stack }) {
  const [open, setOpen] = useState(false);
  return (
    <Card title="Code">
      <div className={s.said}>
        <p>Orcargo builds this app from its code. Send the code again to make a new version.</p>
        <div className={s.actions}>
          <Button onClick={() => setOpen(true)}>New version from a zip file…</Button>
        </div>
      </div>
      {open ? <NewVersionWindow stack={stack} onClose={() => setOpen(false)} /> : null}
    </Card>
  );
}

function NewVersionWindow({ stack, onClose }: { stack: Stack; onClose: () => void }) {
  const zip = useZip();
  return (
    <ActWindow
      title={`New version of ${stack.name}`}
      yes="Build and update"
      onClose={onClose}
      work={async () => {
        const { id } = await zip.use((upload) =>
          send<{ id: number }>(`stacks/${stack.number}/build`, "POST", { upload }),
        );
        onClose();
        go(`stacks/${stack.number}/change/${id}`);
      }}
    >
      <ZipField zip={zip} first />
      <p className={s.quiet}>
        The version before goes on until the build is done. Then Orcargo updates to the new one,
        without a backup: it does not know where the app keeps its data.
      </p>
    </ActWindow>
  );
}
