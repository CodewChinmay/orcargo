/** A link that works once, and brought somebody here. */
export interface Arrival {
  kind: "setup" | "link";
  code: string;
}

let arrival: Arrival | null = null;

/**
 * Takes the code of a link out of the address at once, where a screenshot or the history of the browser would
 * keep it. It is held by the page only, and stored nowhere: the tab remembers only that such a form was open.
 */
export function takeCode(): void {
  const given = new URLSearchParams(location.hash.slice(1));
  for (const kind of ["setup", "link"] as const) {
    const code = given.get(kind);
    if (code === null) continue;
    arrival = { kind, code };
    keepUnsent(kind);
    history.replaceState(null, "", location.pathname);
    return;
  }
}

export const arrived = () => arrival;

export function forgetArrival(): void {
  arrival = null;
}

/** For the life of the tab, without the code: the kind of a link whose form was not sent. */
const UNSENT = "orcargo.unsent-link";

export function keepUnsent(kind: Arrival["kind"]): void {
  try {
    sessionStorage.setItem(UNSENT, kind);
  } catch {
    // A browser that keeps nothing shows the ordinary words after a reload.
  }
}

/** When the form was sent, or the link turned out not to work. */
export function dropUnsent(): void {
  try {
    sessionStorage.removeItem(UNSENT);
  } catch {
    // As above.
  }
}

export function unsentLink(): Arrival["kind"] | null {
  try {
    const kind = sessionStorage.getItem(UNSENT);
    return kind === "setup" || kind === "link" ? kind : null;
  } catch {
    return null;
  }
}
