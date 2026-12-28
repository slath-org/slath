// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Follows the links from the start page through the whole instance and
// checks each page's markup: links that lead to errors, addresses that
// grow with each click, IDs used twice, references to nothing, blocks in
// paragraphs, and "1 comments". Pages are fetched, not drawn.
import { type Page } from "@playwright/test";
import { USERS, expect, signIn, test } from "../fixtures";

/** Pages of one kind (same address but for names and numbers) to look at. */
const PER_KIND = 2;
/** Fetched at the same time. */
const AT_ONCE = 4;
/** Files and other things that aren't pages, and the documentation, which has its own check. */
const NOT_PAGES = /^\/-\/(assets|avatars|logos|docs|openapi)|\/(raw|archive|attachments|artifacts|files)\/|\/logs?(\?|$)|\.(png|svg|zip|gz|diff|patch|json)(\?|$)/;

/** What's the same for all pages of a kind. */
function kind(path: string): string {
  return path
    .replace(/^\/(?!-\/)[^/?]+\/(?!-\/)[^/?]+/, "/REPO")
    .replace(/^\/(?!-\/|REPO)[^/?]+/, "/NAME")
    // A branch and a path, and what's searched for.
    .replace(/^(\/REPO\/(?:blob|blame|tree|commits|find|search|releases\/tag|projects|compare))\/[^?]+/, "$1/PATH")
    .replace(/=[^&]*/g, "=")
    .replace(/[0-9a-f-]{12,}|\d+/g, "N");
}

/** What's wrong with a page's markup, and its links. */
function look(page: Page, html: string): Promise<{ wrong: string[]; links: string[] }> {
  return page.evaluate((html) => {
    const doc = new DOMParser().parseFromString(html, "text/html");
    const wrong: string[] = [];
    const ids = new Set<string>();
    for (const e of doc.querySelectorAll("[id]")) {
      if (ids.has(e.id)) wrong.push(`the ID ${e.id} twice`);
      ids.add(e.id);
    }
    // Hidden by CSS on pages without a side menu.
    ids.add("app-sidebar");
    for (const name of ["for", "aria-labelledby", "aria-describedby", "aria-controls", "data-copy"]) {
      for (const e of doc.querySelectorAll(`[${name}]`)) {
        for (const id of (e.getAttribute(name) ?? "").split(/\s+/)) {
          if (id && !ids.has(id)) wrong.push(`${name}="${id}" leads to nothing`);
        }
      }
    }
    // A block ends the paragraph it's in; the paragraph's end tag then
    // makes an empty one, without attributes.
    for (const e of [...doc.querySelectorAll("p:empty")].filter((e) => e.attributes.length === 0)) {
      wrong.push(`an empty paragraph after ${e.previousElementSibling?.outerHTML.slice(0, 80)}`);
    }
    const text = doc.body.textContent ?? "";
    const one = /(?<![\d.,:/-])\b1 (comment|line|file|commit|change|job|run|branche|tag|issue|merge request|finding|secret|review|account|day)s\b/;
    const plural = one.exec(text);
    if (plural) wrong.push(`"${plural[0]}"`);
    const links = [...doc.querySelectorAll("a[href]")].map((a) => a.getAttribute("href") ?? "");
    for (const l of links) {
      if (l.length > 1 && l.startsWith("#") && !ids.has(decodeURIComponent(l.slice(1)))) wrong.push(`href="${l}" leads to nothing`);
    }
    return { wrong, links: links.filter((l) => /^\/(?!\/)/.test(l)).map((l) => l.replace(/#.*/, "")) };
  }, html);
}

for (const who of ["anon", "alice", "admin"] as const) {
  test(`every link of ${who} leads to a page with sound markup`, async ({ page }) => {
    test.skip(test.info().project.name !== "chromium-light-desktop", "the server's answers are the same in every cell");
    test.setTimeout(180_000);
    if (who !== "anon") await signIn(page, USERS[who]);
    const get = page.request;
    // A page without a content security policy, to read the others in.
    await page.goto("about:blank");
    const wrong = new Set<string>();
    const kinds = new Map<string, number>();
    const seen = new Set<string>(["/"]);
    const todo = [{ path: "/", from: "" }];
    let pages = 0;
    const visit = async ({ path, from }: { path: string; from: string }) => {
      const r = await get.get(path, { maxRedirects: 5 });
      const type = r.headers()["content-type"] ?? "";
      const body = type.startsWith("text/html") ? await r.text() : "";
      // The branch menu leads to the same path on each branch. Where it's
      // missing, the page says so and has the menu again.
      const isMissing = r.status() === 404 && body.includes("ref-menu");
      if (r.status() >= 400 && !isMissing) {
        // Another test may have deleted it since; then the link is gone, too.
        const again = from ? await (await get.get(from)).text() : "";
        if (!from || again.includes(`"${path.replaceAll("&", "&amp;")}`)) wrong.add(`${from}: ${path} answers ${r.status()}`);
        return;
      }
      if (body === "") return;
      pages += 1;
      const found = await look(page, body);
      for (const w of found.wrong) wrong.add(`${kind(path)} (${path}): ${w}`);
      for (const next of found.links) {
        if (seen.has(next) || NOT_PAGES.test(next)) continue;
        seen.add(next);
        if (next.length > 400) wrong.add(`${path}: a link of ${next.length} characters: ${next.slice(0, 120)}…`);
        const k = kind(next);
        const n = kinds.get(k) ?? 0;
        if (n >= PER_KIND) continue;
        kinds.set(k, n + 1);
        todo.push({ path: next, from: path });
      }
    };
    while (todo.length > 0) await Promise.all(todo.splice(0, AT_ONCE).map(visit));
    console.log(`${who}: ${pages} pages of ${kinds.size} kinds`);
    expect([...wrong].sort()).toEqual([]);
    expect(pages).toBeGreaterThan(who === "anon" ? 5 : 100);
  });
}
