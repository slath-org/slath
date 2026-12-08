// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// t on a tree view follows its "Find file" button (a[data-find-file]), so
// the key never does more than the button. Like every single-key shortcut
// it waits while focus is in a field or a dialog is open, and stays off
// when the viewer turned single keys off (WCAG 2.1.4).

import { singleKey } from "./keys";

export function installFindKey(): void {
  document.addEventListener("keydown", (e) => {
    if (e.key !== "t" || e.defaultPrevented || !singleKey(e) || document.querySelector("dialog[open]")) return;
    const to = document.querySelector<HTMLAnchorElement>("a[data-find-file]");
    if (!to) return;
    e.preventDefault();
    to.click();
  });
}
