// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Counts on, second by second, how long something has been running. The
// server says how long that was when it made the page
// (`<span data-running="68">1 min 8 s</span>`); only what has passed since
// is measured here, so a wrong clock on this device doesn't matter.
// Without this script the times are those of the last load.

interface Known {
  /** What the server said, and when it arrived. */
  said: string;
  at: number;
  shown: number;
}

/** The words of the server: `duration` in `ui/ci_runs.rs`. */
function words(seconds: number): string {
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  if (h > 0) return `${h} h ${m} min`;
  return m > 0 ? `${m} min ${s} s` : `${s} s`;
}

export function installElapsedTimes(): void {
  const all = new WeakMap<Element, Known>();
  const count = () => {
    for (const element of document.querySelectorAll<HTMLElement>("[data-running]")) {
      const said = element.dataset.running ?? "";
      const now = performance.now();
      const before = all.get(element);
      const known = before?.said === said ? before : { said, at: now, shown: before?.shown ?? 0 };
      let seconds = Number(said) + Math.floor((now - known.at) / 1000);
      // An answer was a moment under way. The time doesn't go back for that.
      if (known.shown > seconds && known.shown <= seconds + 2) seconds = known.shown;
      known.shown = seconds;
      all.set(element, known);
      const text = words(seconds);
      if (element.textContent !== text) element.textContent = text;
    }
  };
  count();
  setInterval(count, 1000);
  document.addEventListener("htmx:after:swap", count);
}
