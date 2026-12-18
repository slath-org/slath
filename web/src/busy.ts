// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Busy states that need a script:
// - the page's status region (p#busy-status, empty in every page) says
//   "Loading…" once a load takes longer than the busy delay, and is
//   emptied when it ends, so screen readers hear it once and never late;
// - a form that submits without htmx (a POST that loads the next page)
//   marks its submit button busy, which shows its spinner after the busy
//   delay, and ignores a second submit meanwhile. Going back to the page
//   (the back-forward cache) clears both.
// Without scripts, the browser's own loading indicator is the busy state.

import { t } from "./i18n/en";

/** The --busy-delay token in milliseconds (400 if it can't be read). */
function delay(): number {
  const v = getComputedStyle(document.documentElement).getPropertyValue("--busy-delay").trim();
  const ms = v.endsWith("ms") ? parseFloat(v) : parseFloat(v) * 1000;
  return Number.isFinite(ms) ? ms : 400;
}

let timer = 0;
let last = "";

/** Says "Loading…" in the status region if the load is still running after the delay. */
export function announceBusy(): void {
  window.clearTimeout(timer);
  timer = window.setTimeout(() => {
    const status = document.getElementById("busy-status");
    if (!status) return;
    let message = t("loading");
    // VoiceOver skips a message equal to the last one from the region.
    if (message === last) message += "\u00A0";
    last = message;
    status.textContent = message;
  }, delay());
}

/** Ends the announcement: nothing stale is read later. */
export function quietBusy(): void {
  window.clearTimeout(timer);
  const status = document.getElementById("busy-status");
  if (status) status.textContent = "";
}

export function installBusy(): void {
  document.addEventListener("submit", (e) => {
    const form = e.target;
    if (!(form instanceof HTMLFormElement) || e.defaultPrevented) return;
    // A form that opens elsewhere leaves this page as it is.
    if (form.target && form.target !== "_self") return;
    if (form.dataset.submitting === "true") {
      e.preventDefault();
      return;
    }
    const button =
      e.submitter instanceof HTMLElement
        ? e.submitter
        : form.querySelector<HTMLElement>("button[type=submit], button:not([type])");
    form.dataset.submitting = "true";
    button?.setAttribute("aria-busy", "true");
    announceBusy();
    // A script that handles the form itself (htmx, the theme menu) cancels
    // the submit after this listener: then nothing is loading.
    setTimeout(() => {
      if (!e.defaultPrevented) return;
      delete form.dataset.submitting;
      button?.removeAttribute("aria-busy");
      quietBusy();
    }, 0);
  });
  window.addEventListener("pageshow", (e) => {
    if (!e.persisted) return;
    for (const f of document.querySelectorAll<HTMLFormElement>("form[data-submitting]")) delete f.dataset.submitting;
    for (const b of document.querySelectorAll<HTMLElement>("[aria-busy=true]")) b.removeAttribute("aria-busy");
    quietBusy();
  });
}
