import { useSyncExternalStore } from "react";

/**
 * Where in the panel the page is. It is the part of the address after `#/`, so a reload stays there and the
 * server is not told.
 */
export type Route =
  | { screen: "stacks" }
  | { screen: "stack"; number: number; change?: number }
  | {
      screen:
        | "addresses"
        | "disk"
        | "activity"
        | "problems"
        | "people"
        | "settings"
        | "account"
        | "commands";
    };

export function routeOf(hash: string): Route {
  const [first, second, third, fourth] = hash.replace(/^#\/?/, "").split("/");
  if (first === "stacks" && second && /^\d+$/.test(second)) {
    const change =
      third === "change" && fourth && /^\d+$/.test(fourth) ? Number(fourth) : undefined;
    return { screen: "stack", number: Number(second), change };
  }
  switch (first) {
    case "addresses":
    case "disk":
    case "activity":
    case "problems":
    case "people":
    case "settings":
    case "account":
    case "commands":
      return { screen: first };
    default:
      return { screen: "stacks" };
  }
}

const listen = (changed: () => void) => {
  window.addEventListener("hashchange", changed);
  return () => window.removeEventListener("hashchange", changed);
};

export const useRoute = (): Route => routeOf(useSyncExternalStore(listen, () => location.hash));

export function go(path: string): void {
  location.hash = `#/${path}`;
}
