// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Find file's keys (form[data-find-form]): ↓ in the field moves to the
// first result, ↑ and ↓ move between results, ↑ on the first goes back to
// the field, and Enter in the field opens the first result when the list
// shows that query's results (ul[data-find-results] carries its query);
// otherwise the form submits as it does without scripts. The results come
// from the server as you type (htmx). The listener is on the document, so
// it also works on a page that htmx loaded.

function list(): HTMLElement | null {
  return document.querySelector<HTMLElement>("[data-find-results]");
}

function links(): HTMLAnchorElement[] {
  return Array.from(list()?.querySelectorAll<HTMLAnchorElement>("a") ?? []);
}

function field(): HTMLInputElement | null {
  return document.querySelector<HTMLInputElement>("form[data-find-form] input[name=q]");
}

export function installFindFile(): void {
  document.addEventListener("keydown", (e) => {
    const input = field();
    if (!input || e.defaultPrevented) return;
    const all = links();
    if (e.target === input) {
      if (e.key === "ArrowDown" && all.length > 0) {
        e.preventDefault();
        all[0].focus();
      } else if (e.key === "Enter" && all.length > 0 && list()?.dataset.findResults === input.value.trim()) {
        e.preventDefault();
        all[0].click();
      }
      return;
    }
    const at = all.indexOf(e.target as HTMLAnchorElement);
    if (at < 0) return;
    if (e.key === "ArrowDown" && at + 1 < all.length) {
      e.preventDefault();
      all[at + 1].focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      (at > 0 ? all[at - 1] : input).focus();
    }
  });
}
