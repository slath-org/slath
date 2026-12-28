// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Forms with files that may take a while (`form[data-upload]`): a bar shows
// how much has been sent, and a button stops it. The server answers as it
// does without this script: with the next page, or with this one and what
// was wrong with a file. Then the part of the page around the form
// (`data-upload` names it) is replaced, since the files before that one
// have been added.
import { csrfToken } from "./csrf";
import { t } from "./i18n/en";
import { showToast } from "./toast";

/** Asks before the page is left, which would stop the upload. */
function ask(e: Event): void {
  e.preventDefault();
}

/** Shows what the server says about the files. */
function answer(form: HTMLFormElement, request: XMLHttpRequest): void {
  if (request.responseURL !== form.action) {
    location.assign(request.responseURL);
    return;
  }
  const id = form.dataset.upload ?? "";
  const next = (request.response as Document | null)?.getElementById(id);
  if (!next) {
    showToast(t("requestFailedStatus", String(request.status)));
    return;
  }
  document.getElementById(id)?.replaceWith(next);
  // Other scripts set new parts of a page up after this event.
  next.dispatchEvent(new CustomEvent("htmx:after:swap", { bubbles: true }));
  next.querySelector<HTMLElement>("input[type=file]")?.focus();
}

function send(form: HTMLFormElement): void {
  const state = form.querySelector<HTMLElement>("[data-upload-state]");
  const bar = state?.querySelector("progress");
  const text = state?.querySelector("output");
  const stop = state?.querySelector("button");
  if (!state || !bar || !text || !stop) return;
  const request = new XMLHttpRequest();
  const files = new FormData(form);
  const controls = form.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input[type=file], button[type=submit]");
  const show = (going: boolean) => {
    state.hidden = !going;
    for (const control of controls) control.disabled = going;
    if (going) window.addEventListener("beforeunload", ask);
    else window.removeEventListener("beforeunload", ask);
  };
  request.upload.addEventListener("progress", (e) => {
    const percent = Math.floor((e.loaded / e.total) * 100);
    bar.value = percent;
    text.value = `${percent}%`;
  });
  request.addEventListener("loadend", () => show(false));
  request.addEventListener("load", () => answer(form, request));
  request.addEventListener("error", () => showToast(t("requestFailed")));
  stop.onclick = () => request.abort();
  bar.value = 0;
  text.value = "0%";
  show(true);
  request.open("POST", form.action);
  request.responseType = "document";
  request.setRequestHeader("X-CSRF-Token", csrfToken() ?? "");
  request.send(files);
}

export function installUploads(): void {
  document.addEventListener("submit", (e) => {
    const form = e.target;
    if (!(form instanceof HTMLFormElement) || form.dataset.upload === undefined) return;
    // Without a file, the server says what's missing.
    if (!form.querySelector<HTMLInputElement>("input[type=file]")?.files?.length) return;
    e.preventDefault();
    send(form);
  });
}
