/** How many lines are shown before and after a line that was found, when somebody asks for them. */
export const AROUND = 3;

/**
 * The lines that were found, each with its neighbours. `apart` is true for a line that does not follow the one shown
 * before it, as something between them was left out.
 */
export function nearby<T>(
  lines: T[],
  found: (line: T) => boolean,
  around: number,
): { line: T; found: boolean; apart: boolean }[] {
  const hits = lines.map(found);
  // How far each line is from the nearest one that was found, before or after it.
  const far = hits.map(() => Number.POSITIVE_INFINITY);
  let last = Number.NEGATIVE_INFINITY;
  hits.forEach((hit, place) => {
    if (hit) last = place;
    far[place] = place - last;
  });
  last = Number.POSITIVE_INFINITY;
  for (let place = hits.length - 1; place >= 0; place -= 1) {
    if (hits[place]) last = place;
    far[place] = Math.min(far[place] ?? last, last - place);
  }
  let before: number | null = null;
  return lines.flatMap((line, place) => {
    if ((far[place] ?? around + 1) > around) return [];
    const apart = around > 0 && before !== null && before !== place - 1;
    before = place;
    return [{ line, found: hits[place] === true, apart }];
  });
}
