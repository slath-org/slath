// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The Weave rules, measured in the browser:
// - on every catalog page, strictly: gaps inside the layout components are
//   the relationship distances, headings have more space above than below,
//   every disclosure shows an indicator that turns, no heading level skips;
// - on one page per page group, the structural rules (indicators, heading
//   levels) against weave-baseline.json, which lists the violations of
//   pages not yet built from the components. The baseline only shrinks: a
//   new violation fails, and so does a listed one that's gone;
// - on the pages of the groups built from the components, every rule,
//   strictly, as on the catalog.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { type Page } from "@playwright/test";
import { USERS, expect, signIn, tapOrClick, test } from "../fixtures";
import { CATALOG, GROUPS, MIGRATED, openPage } from "./pages";

const baseline: Record<string, string[]> = JSON.parse(
  readFileSync(resolve(import.meta.dirname, "../weave-baseline.json"), "utf8"),
);

/** Structural rules: every disclosure shows an indicator; no heading skips. */
async function structure(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const out: string[] = [];
    for (const d of document.querySelectorAll<HTMLDetailsElement>("main details")) {
      const s = d.querySelector(":scope > summary");
      if (!s) continue;
      const name = d.className.split(" ")[0] || "unnamed";
      if (d.classList.contains("reply-box")) continue;
      const chevron = s.querySelector(".disclosure-indicator, .disclosure, svg:has(use[href$='#chevron-down'])");
      const cs = getComputedStyle(s);
      const native = cs.display === "list-item" && cs.listStyleType !== "none";
      if (native) out.push(`details-native-marker ${name}`);
      else if (!chevron) out.push(`details-no-indicator ${name}`);
    }
    let prev = 0;
    for (const h of document.querySelectorAll("h1, h2, h3, h4, h5, h6")) {
      const level = Number(h.tagName[1]);
      if (prev && level > prev + 1) out.push(`heading-skip h${prev}->h${level}`);
      prev = level;
    }
    return [...new Set(out)].sort();
  });
}

/** Spacing rules for pages built from the components. */
async function spacing(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const out: string[] = [];
    const root = getComputedStyle(document.documentElement);
    const px = (name: string) => parseFloat(root.getPropertyValue(name)) * parseFloat(root.fontSize);
    const allowed = new Set(
      ["--gap-inside", "--gap-inline", "--gap-items", "--gap-groups", "--gap-sections", "--gap-below-h2", "--gap-below-h3"].map((t) => Math.round(px(t))),
    );
    allowed.add(0);
    const visible = (el: Element) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== "hidden";
    };
    const containers = document.querySelectorAll(
      "main :is(.stack, .stack-inside, .stack-groups, .stack-sections, .page, .section, .subsection, .frame, .form-layout, .form-layout-wide)",
    );
    for (const c of containers) {
      const kids = [...c.children].filter((k) => visible(k) && getComputedStyle(k).position !== "absolute");
      for (let i = 1; i < kids.length; i++) {
        const a = kids[i - 1].getBoundingClientRect();
        const b = kids[i].getBoundingClientRect();
        if (b.top < a.bottom - 1) continue; // side by side
        const g = Math.round(b.top - a.bottom);
        if (!allowed.has(g)) out.push(`gap ${g}px in ${c.className.split(" ")[0]} before ${kids[i].tagName.toLowerCase()}.${kids[i].className.split(" ")[0]}`);
      }
    }
    // A heading has more space above it than below it.
    for (const h of document.querySelectorAll("main :is(h2, h3)")) {
      if (!visible(h)) continue;
      let prev = h.previousElementSibling;
      let host: Element | null = h.parentElement;
      while (!prev && host && host.tagName !== "MAIN") {
        // The first heading of a frame or a catalog example has the
        // frame's padding above it instead.
        if (host.matches(".frame, .catalog-canvas, .readiness-text, .section-head, .markdown")) break;
        prev = host.previousElementSibling;
        host = host.parentElement;
      }
      const next = h.nextElementSibling ?? (h.parentElement?.matches(".section-head") ? h.parentElement.nextElementSibling : null);
      if (!prev || !next) continue;
      const r = h.getBoundingClientRect();
      const above = Math.round(r.top - prev.getBoundingClientRect().bottom);
      const below = Math.round(next.getBoundingClientRect().top - r.bottom);
      if (above >= 0 && above <= below) out.push(`heading "${h.textContent?.trim().slice(0, 30)}" ${above}px above, ${below}px below`);
    }
    return [...new Set(out)].sort();
  });
}

/** Rows whose columns don't start on the same line of text, and icons that
    aren't level with the title after them. */
async function firstLines(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const ink = document.createElement("canvas").getContext("2d")!;
    // Where the first line of text in a cell stands, whatever its font.
    const line = (cell: Element) => {
      const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const parent = node.parentElement!;
        if (!node.textContent?.trim() || parent.closest(".visually-hidden, option")) continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        const rect = range.getClientRects()[0];
        if (!rect?.width) continue;
        const { fontStyle, fontWeight, fontSize, fontFamily } = getComputedStyle(parent);
        ink.font = `${fontStyle} ${fontWeight} ${fontSize} ${fontFamily}`;
        return rect.top + ink.measureText("x").fontBoundingBoxAscent;
      }
      return null;
    };
    const out: string[] = [];
    for (const row of document.querySelectorAll("main :is(.table tr, .run-row)")) {
      // On a phone, the cells of a record are below each other.
      if (row.matches("tr") && getComputedStyle(row).display !== "table-row") continue;
      const lines = [...row.children].map(line).filter((y) => y !== null);
      const apart = Math.max(...lines) - Math.min(...lines);
      if (apart > 1.5) out.push(`${apart.toFixed(1)}px apart: ${row.textContent?.replace(/\s+/g, " ").trim().slice(0, 60)}`);
    }
    for (const row of document.querySelectorAll("main .item-row:has(> .item-state > svg):has(.item-title)")) {
      const icon = row.querySelector(".item-state > svg")!.getBoundingClientRect();
      const title = document.createRange();
      title.selectNodeContents(row.querySelector(".item-title")!);
      const first = title.getClientRects()[0];
      if (!first) continue;
      const apart = Math.abs(icon.top + icon.height / 2 - (first.top + first.height / 2));
      if (apart > 1.5) out.push(`icon ${apart.toFixed(1)}px off: ${row.textContent?.replace(/\s+/g, " ").trim().slice(0, 60)}`);
    }
    return out;
  });
}

for (const path of CATALOG) {
  test(`conf_design_03_catalog_follows_the_rules ${path}`, { tag: "@catalog" }, async ({ page }) => {
    await page.goto(path);
    expect(await structure(page)).toEqual([]);
    expect(await spacing(page)).toEqual([]);
    expect(await firstLines(page)).toEqual([]);
    for (const density of ["compact"]) {
      await page.evaluate((d) => {
        document.documentElement.dataset.density = d;
      }, density);
      expect(await spacing(page), density).toEqual([]);
    }
  });
}

test("conf_design_03_disclosure_indicators_turn_when_open", { tag: "@catalog" }, async ({ page }) => {
  for (const path of ["/-/design/disclosure", "/-/design/review"]) {
    await page.goto(path);
    const summaries = page.locator("main details:not(.reply-box) > summary");
    for (const s of await summaries.all()) {
      if (!(await s.isVisible())) continue;
      const chevron = s.locator(".disclosure-indicator svg, .disclosure svg, svg:has(use[href$='#chevron-down'])").last();
      const before = await chevron.evaluate((e) => getComputedStyle(e).transform);
      await tapOrClick(page, s);
      await expect.poll(() => chevron.evaluate((e) => getComputedStyle(e).transform)).not.toBe(before);
      await page.keyboard.press("Escape");
      if (await s.evaluate((e) => (e.parentElement as HTMLDetailsElement).open)) await tapOrClick(page, s);
    }
  }
});

for (const { path, who } of GROUPS) {
  test(`conf_design_03_page_groups_shrink_their_baseline ${path}`, async ({ page }) => {
    if (who === "alice") await signIn(page, USERS.alice);
    await page.goto(path);
    const found = await structure(page);
    expect(found, `${path}: new violations, or fixed ones still in tests/e2e/weave-baseline.json`).toEqual(
      [...(baseline[path] ?? [])].sort(),
    );
  });
}

for (const path of MIGRATED) {
  test(`conf_design_03_migrated_pages_follow_the_rules ${path}`, async ({ page }) => {
    await openPage(page, path, "weave");
    expect(await structure(page)).toEqual([]);
    expect(await spacing(page)).toEqual([]);
    expect(await firstLines(page)).toEqual([]);
    await page.evaluate(() => {
      document.documentElement.dataset.density = "compact";
    });
    expect(await spacing(page), "compact").toEqual([]);
  });
}

test("conf_design_03_checks_catch_violations", { tag: "@catalog" }, async ({ page }) => {
  await page.goto("/-/design/layout");
  await page.evaluate(() => {
    const main = document.querySelector("main")!;
    const d = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "Bare marker";
    d.append(summary);
    main.append(d);
    const h = document.createElement("h4");
    h.textContent = "Skipped";
    main.querySelector("h1")!.after(h);
    const stack = document.querySelector("main .stack")!;
    const odd = document.createElement("div");
    odd.className = "catalog-block";
    odd.textContent = "Own margin";
    odd.style.marginBlockStart = "5px";
    stack.append(odd);
    const table = document.createElement("table");
    table.className = "table";
    const row = table.insertRow();
    row.insertCell().textContent = "Centered";
    row.insertCell().append("Two", document.createElement("br"), "lines");
    row.cells[0].style.verticalAlign = "middle";
    stack.append(table);
  });
  const found = await structure(page);
  expect(found.some((v) => v.startsWith("details-native-marker") || v.startsWith("details-no-indicator"))).toBe(true);
  expect(found).toContain("heading-skip h1->h4");
  expect((await spacing(page)).some((v) => v.startsWith("gap 21px"))).toBe(true);
  expect(await firstLines(page)).toContainEqual(expect.stringMatching(/ apart: Centered/));
});
