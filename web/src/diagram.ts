// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Diagrams in rendered documents (Weave: Diagram). The server draws each
// one as an image per theme inside `.diagram-view`, a scroll box that
// shows it at its natural size; without this script it pans by scrolling.
// With it, the diagram starts fitted to the box (never enlarged), and
// buttons above it zoom out, zoom in, fit, and open it full screen in a
// dialog with the same controls. On the focused box, + and - zoom and 0
// fits; Ctrl and the wheel, or a pinch, zoom around the pointer; dragging
// with the mouse pans. Every gesture has a button or key that does the
// same.
import { t } from "./i18n/en";
import { openDialog } from "./dialog";
import { singleKey } from "./keys";

const STEP = 1.25;
const MIN = 0.1;
const MAX = 8;

/** An icon from the page's sprite (the same one the server's icons use). */
function icon(name: string): SVGSVGElement {
  const NS = "http://www.w3.org/2000/svg";
  const sprite = document.querySelector("svg.icon use")?.getAttribute("href")?.split("#")[0] ?? "";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  const use = document.createElementNS(NS, "use");
  use.setAttribute("href", `${sprite}#${name}`);
  svg.append(use);
  return svg;
}

/** An icon-only button, named by hidden text and its tooltip. */
function iconButton(name: string, label: string, keys?: string): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "button button-quiet button-icon";
  b.dataset.tip = keys ? `${label} (${keys})` : label;
  // "+" separates keys in aria-keyshortcuts, so the key itself is "Plus".
  if (keys) b.setAttribute("aria-keyshortcuts", keys === "+" ? "Plus" : keys);
  const hidden = document.createElement("span");
  hidden.className = "visually-hidden";
  hidden.textContent = label;
  b.append(icon(name), hidden);
  return b;
}

/** A quiet button with its name as text, and an icon before it if given. */
function textButton(label: string, keys?: string, iconName?: string): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "button button-quiet";
  if (keys) {
    b.dataset.tip = `${label} (${keys})`;
    b.setAttribute("aria-keyshortcuts", keys);
  }
  if (iconName) b.append(icon(iconName));
  b.append(label);
  return b;
}

/** Zoom, fit, and panning for one scroll box of images. */
class Viewer {
  private scale = 1;
  private fitted = true;
  private readonly level: HTMLOutputElement;
  private readonly pointers = new Map<number, { x: number; y: number }>();
  private pinch: { distance: number; scale: number } | null = null;
  private drag: { x: number; y: number; left: number; top: number } | null = null;

  /**
   * `fullScreen` opens the full-screen view (the page's viewer has one);
   * `fitHeight` fits the diagram into the box's height too (the dialog's
   * box has one; the page's grows with the diagram).
   */
  constructor(
    private readonly view: HTMLElement,
    tools: HTMLElement,
    fullScreen?: () => void,
    private readonly fitHeight = false,
  ) {
    const out = iconButton("zoom-out", t("zoomOut"), "-");
    this.level = document.createElement("output");
    this.level.className = "diagram-level";
    this.level.setAttribute("aria-live", "polite");
    const into = iconButton("zoom-in", t("zoomIn"), "+");
    const fit = textButton(t("fit"), "0");
    out.addEventListener("click", () => this.zoomBy(1 / STEP));
    into.addEventListener("click", () => this.zoomBy(STEP));
    fit.addEventListener("click", () => this.fit());
    tools.append(out, this.level, into, fit);
    if (fullScreen) {
      const full = textButton(t("fullScreen"), undefined, "maximize");
      full.addEventListener("click", fullScreen);
      tools.append(full);
    }
    view.addEventListener("keydown", (e) => this.key(e));
    view.addEventListener("wheel", (e) => this.wheel(e), { passive: false });
    view.addEventListener("pointerdown", (e) => this.down(e));
    view.addEventListener("pointermove", (e) => this.move(e));
    for (const end of ["pointerup", "pointercancel", "lostpointercapture"]) {
      view.addEventListener(end, (e) => this.up(e as PointerEvent));
    }
    // Images keep their natural size in their attributes; dragging one
    // would carry it away instead of panning.
    for (const img of this.images()) img.draggable = false;
    new ResizeObserver(() => {
      if (this.fitted) this.fit();
    }).observe(view);
    this.fit();
  }

  private images(): HTMLImageElement[] {
    return [...this.view.querySelectorAll<HTMLImageElement>("img")];
  }

  /** The natural size of the diagram (both themes' images share it). */
  private natural(): { width: number; height: number } {
    const of = (name: "width" | "height", img: HTMLImageElement) =>
      Number(img.getAttribute(name)) || (name === "width" ? img.naturalWidth : img.naturalHeight) || 1;
    return {
      width: Math.max(...this.images().map((i) => of("width", i))),
      height: Math.max(...this.images().map((i) => of("height", i))),
    };
  }

  /** The room the box has for the diagram, inside its padding. */
  private room(): { width: number; height: number } {
    const s = getComputedStyle(this.view);
    return {
      width: this.view.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight),
      height: this.view.clientHeight - parseFloat(s.paddingTop) - parseFloat(s.paddingBottom),
    };
  }

  /** Fitted into the box, never enlarged. */
  fit(): void {
    const room = this.room();
    const natural = this.natural();
    let scale = room.width / natural.width;
    if (this.fitHeight) scale = Math.min(scale, room.height / natural.height);
    this.apply(Math.min(1, Math.max(MIN, scale)));
    this.fitted = true;
  }

  /** Zooms by `factor` around a point of the box (its middle by default). */
  zoomBy(factor: number, at?: { x: number; y: number }): void {
    const v = this.view;
    const rect = v.getBoundingClientRect();
    const px = at ? at.x - rect.left : v.clientWidth / 2;
    const py = at ? at.y - rect.top : v.clientHeight / 2;
    // The point of the diagram under (px, py), as a share of its size.
    const fx = (v.scrollLeft + px) / Math.max(1, v.scrollWidth);
    const fy = (v.scrollTop + py) / Math.max(1, v.scrollHeight);
    this.apply(Math.min(MAX, Math.max(MIN, this.scale * factor)));
    this.fitted = false;
    v.scrollLeft = fx * v.scrollWidth - px;
    v.scrollTop = fy * v.scrollHeight - py;
  }

  private apply(scale: number): void {
    this.scale = scale;
    for (const img of this.images()) {
      const w = Number(img.getAttribute("width")) || img.naturalWidth;
      const h = Number(img.getAttribute("height")) || img.naturalHeight;
      img.style.width = `${w * scale}px`;
      img.style.height = `${h * scale}px`;
    }
    this.level.value = `${Math.round(scale * 100)}%`;
  }

  private key(e: KeyboardEvent): void {
    if (!singleKey(e)) return;
    if (e.key === "+" || e.key === "=") this.zoomBy(STEP);
    else if (e.key === "-") this.zoomBy(1 / STEP);
    else if (e.key === "0") this.fit();
    else return;
    e.preventDefault();
  }

  private wheel(e: WheelEvent): void {
    // Ctrl and the wheel (and a trackpad's pinch, which browsers send as
    // that) zoom; the wheel alone scrolls as anywhere.
    if (!e.ctrlKey) return;
    e.preventDefault();
    this.zoomBy(Math.exp(-e.deltaY / 300), { x: e.clientX, y: e.clientY });
  }

  private down(e: PointerEvent): void {
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (this.pointers.size === 2) {
      this.drag = null;
      this.pinch = { distance: this.distance(), scale: this.scale };
    } else if (e.pointerType === "mouse" && e.button === 0) {
      const v = this.view;
      this.drag = { x: e.clientX, y: e.clientY, left: v.scrollLeft, top: v.scrollTop };
      v.setPointerCapture(e.pointerId);
      v.classList.add("is-dragging");
    }
  }

  private move(e: PointerEvent): void {
    if (!this.pointers.has(e.pointerId)) return;
    this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (this.pinch && this.pointers.size === 2) {
      const [a, b] = [...this.pointers.values()];
      const target = (this.pinch.scale * this.distance()) / this.pinch.distance;
      this.zoomBy(target / this.scale, { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });
    } else if (this.drag) {
      this.view.scrollLeft = this.drag.left - (e.clientX - this.drag.x);
      this.view.scrollTop = this.drag.top - (e.clientY - this.drag.y);
    }
  }

  private up(e: PointerEvent): void {
    this.pointers.delete(e.pointerId);
    if (this.pointers.size < 2) this.pinch = null;
    if (this.drag) {
      this.drag = null;
      this.view.classList.remove("is-dragging");
    }
  }

  private distance(): number {
    const [a, b] = [...this.pointers.values()];
    return Math.hypot(a.x - b.x, a.y - b.y);
  }
}

let dialogs = 0;

/** A dialog that shows the figure's diagram over the page. */
function fullScreenDialog(figure: HTMLElement, view: HTMLElement): { dialog: HTMLDialogElement; viewer: Viewer } {
  const id = `diagram-dialog-${++dialogs}`;
  const dialog = document.createElement("dialog");
  dialog.className = "dialog diagram-dialog";
  dialog.id = id;
  dialog.setAttribute("aria-labelledby", `${id}-title`);
  const head = document.createElement("div");
  head.className = "dialog-head";
  const title = document.createElement("h2");
  title.id = `${id}-title`;
  title.textContent = view.getAttribute("aria-label") ?? t("diagram");
  const form = document.createElement("form");
  form.method = "dialog";
  const close = iconButton("x", t("close"));
  close.type = "submit";
  form.append(close);
  head.append(title, form);
  const tools = document.createElement("div");
  tools.className = "diagram-tools cluster";
  const big = document.createElement("div");
  big.className = "diagram-view";
  big.tabIndex = 0;
  big.setAttribute("role", "group");
  big.setAttribute("aria-label", title.textContent);
  for (const img of view.querySelectorAll("img")) {
    const copy = img.cloneNode() as HTMLImageElement;
    copy.removeAttribute("style");
    big.append(copy);
  }
  dialog.append(head, tools, big);
  figure.append(dialog);
  return { dialog, viewer: new Viewer(big, tools, undefined, true) };
}

function install(figure: HTMLElement): void {
  if (figure.dataset.diagramReady) return;
  const view = figure.querySelector<HTMLElement>(":scope > .diagram-view");
  if (!view) return;
  figure.dataset.diagramReady = "true";
  const tools = document.createElement("div");
  tools.className = "diagram-tools cluster";
  view.before(tools);
  let full: { dialog: HTMLDialogElement; viewer: Viewer } | null = null;
  new Viewer(view, tools, () => {
    full ??= fullScreenDialog(figure, view);
    openDialog(full.dialog.id, document.activeElement);
    // Fitted to the dialog's room, which it has only once it's open.
    full.viewer.fit();
  });
}

function installAll(root: ParentNode): void {
  root.querySelectorAll<HTMLElement>("figure[data-diagram]").forEach(install);
}

export function installDiagrams(): void {
  installAll(document);
  document.addEventListener("htmx:after:swap", (e) => {
    if (e.target instanceof Element) installAll(e.target);
  });
}
