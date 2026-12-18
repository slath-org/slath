// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// "Go to" keys: g, then within a moment a place's key, follows the page's
// link for that place (a[data-go], such as the side menu's Issues with
// data-go="i"). Like every single-key shortcut, never while typing in a
// field and not when single keys are off. The second key goes to the
// place and to nothing else, so "g n" doesn't also move a diff to its
// next change. Where the page has no such link, the keys do nothing.

import { singleKey } from "./keys";

/** How long after g the place's key counts, in milliseconds. */
const WINDOW = 1500;

export function installGoTo(): void {
  let since = 0;
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.defaultPrevented || !singleKey(e) || document.querySelector("dialog[open]")) {
        since = 0;
        return;
      }
      if (since && e.timeStamp - since < WINDOW) {
        since = 0;
        const link = [...document.querySelectorAll<HTMLAnchorElement>("a[data-go]")].find((a) => a.dataset.go === e.key);
        if (!link) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        link.click();
        return;
      }
      since = e.key === "g" ? e.timeStamp : 0;
    },
    true,
  );
}
