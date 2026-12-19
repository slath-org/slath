// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Navigation inside the page frame. The frame boosts its links and forms
// (base.html): htmx fetches the same URL a normal click would and swaps
// the frame, so the top bar stays, and back, reload, and shared links give
// the same page. This module keeps that to navigation (links and GET forms;
// POST forms stay ordinary submissions). A new page starts at its top,
// scrolled there in the same task that inserts it: htmx's own `show:top`
// runs only after a timer when the swap has settle tasks, and a browser
// may paint the new page scrolled in between.

const ACTIONS = ["hx-get", "hx-post", "hx-put", "hx-patch", "hx-delete", "hx-action"];

export function installNavigation(): void {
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
  document.addEventListener("htmx:before:settle", (evt) => {
    if (evt.target instanceof Element && evt.target.id === "app-frame") window.scrollTo(0, 0);
  });
}
