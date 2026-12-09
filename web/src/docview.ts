// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// A link to a line of a document (#L12, #L12-L20) opens its source: the
// rendered view ([data-rendered-doc], whose value is the source's URL) has
// no lines. Without scripts, the Source tab does it.

const LINE = /^#L\d+(-L\d+)?$/;

function toSource(): void {
  const doc = document.querySelector<HTMLElement>("[data-rendered-doc]");
  const source = doc?.dataset.renderedDoc;
  if (source && LINE.test(location.hash)) {
    location.replace(source + location.hash);
  }
}

export function installDocView(): void {
  toSource();
  window.addEventListener("hashchange", toSource);
  document.addEventListener("htmx:after:swap", toSource);
}
