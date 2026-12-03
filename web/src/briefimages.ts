// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Images for a brief item (`[data-brief-images]`, around the item's
// fields, with its `input[type=file]`): choosing files, pasting images
// into the item, or dropping them on it uploads them as attachments
// (`data-upload`, streamed, up to the attachment limit) and sends the form
// with their IDs and `attached` naming the item, so the page comes back
// with the images and a field for each one's text alternative. If an
// upload fails, the files go with the form, and the page says why at the
// item. Without JavaScript, the person chooses files and saves; the server
// answers the same way.
import { csrfToken } from "./csrf";

/** The image files of a paste or a drop. */
function images(list: FileList | null | undefined): File[] {
  return Array.from(list ?? []).filter((f) => f.type.startsWith("image/"));
}

function hidden(form: HTMLFormElement, name: string, value: string): void {
  const i = document.createElement("input");
  i.type = "hidden";
  i.name = name;
  i.value = value;
  form.append(i);
}

async function send(item: HTMLElement, input: HTMLInputElement, files: File[]): Promise<void> {
  const form = input.form;
  if (files.length === 0 || !form) return;
  const prefix = item.dataset.briefImages ?? "";
  const upload = item.dataset.upload;
  let next = Number(item.dataset.mediaCount ?? "0");
  const ids: string[] = [];
  try {
    for (const f of files) {
      const body = new FormData();
      body.append("file", f);
      const res = await fetch(upload ?? "", {
        method: "POST",
        body,
        headers: { "X-CSRF-Token": csrfToken() ?? "" },
        credentials: "same-origin",
      });
      if (!res.ok || !upload) throw new Error(String(res.status));
      ids.push(((await res.json()) as { id: string }).id);
    }
  } catch {
    // The server says what's wrong when the files come with the form.
    const t = new DataTransfer();
    for (const f of files) t.items.add(f);
    input.files = t.files;
    form.requestSubmit();
    return;
  }
  input.value = "";
  for (const id of ids) hidden(form, `${prefix}-media-${next++}-id`, id);
  hidden(form, "attached", prefix);
  form.requestSubmit();
}

function attach(item: HTMLElement): void {
  const input = item.querySelector<HTMLInputElement>("input[type=file]");
  if (!input) return;
  // Pasting and dropping work only with this script, so it says so.
  const hint = document.getElementById(`${input.id}-hint`);
  if (hint) hint.append(" You can also paste or drop them on the item.");
  input.addEventListener("change", () => {
    void send(item, input, Array.from(input.files ?? []));
  });
  item.addEventListener("paste", (e) => {
    const files = images(e.clipboardData?.files);
    if (files.length === 0) return;
    e.preventDefault();
    void send(item, input, files);
  });
  const dragging = (e: DragEvent) => Array.from(e.dataTransfer?.types ?? []).includes("Files");
  item.addEventListener("dragover", (e) => {
    if (!dragging(e)) return;
    e.preventDefault();
    item.classList.add("is-dropping");
  });
  item.addEventListener("dragleave", (e) => {
    if (!item.contains(e.relatedTarget as Node | null)) item.classList.remove("is-dropping");
  });
  item.addEventListener("drop", (e) => {
    item.classList.remove("is-dropping");
    const files = images(e.dataTransfer?.files);
    if (files.length === 0) return;
    e.preventDefault();
    void send(item, input, files);
  });
}

export function installBriefImages(): void {
  for (const item of document.querySelectorAll<HTMLElement>("[data-brief-images]")) attach(item);
}
