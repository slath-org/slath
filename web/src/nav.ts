// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Navigation inside the page frame. The frame boosts its links and forms
// (base.html): htmx fetches the same URL a normal click would and swaps
// the frame, so the top bar stays, and back, reload, and shared links give
// the same page. This module keeps that to navigation (links and GET forms;
// POST forms stay ordinary submissions). A new page starts at its top: the
// frame's boost scrolls the top bar into view as part of the swap
// (show:top showTarget:#site-header in base.html), so a view transition
// captures the new page where it stays.

const ACTIONS = ["hx-get", "hx-post", "hx-put", "hx-patch", "hx-delete", "hx-action"];

/** View transitions for the frame's swaps, unless reduced motion is asked
 *  for: then a swap changes the page at once, without a snapshot. */
function followMotionPreference(): void {
  const h = (window as unknown as { htmx?: { config: { transitions: boolean } } }).htmx;
  const reduce = matchMedia("(prefers-reduced-motion: reduce)");
  const apply = () => {
    if (h) h.config.transitions = !reduce.matches;
  };
  apply();
  reduce.addEventListener("change", apply);
}

export function installNavigation(): void {
  followMotionPreference();
  document.addEventListener("htmx:before:init", (evt) => {
    const elt = evt.target;
    if (
      elt instanceof HTMLFormElement &&
      elt.method !== "get" &&
      !ACTIONS.some((a) => elt.hasAttribute(a))
    ) {
      evt.preventDefault();
    }
  });
}
