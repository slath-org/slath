// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The screenshots the documentation shows. Each one is a part of a page,
// cut at the edges of the page's own elements (left, top, right, bottom),
// and written to target/docs-shots/png/<section>/<name>-<theme>.png;
// scripts/docs-screenshots.sh turns them into docs/<section>/images/*.webp.
// When a page changes, adjust its cut here, run the script, and look at
// every shot in both themes.
import { expect, test, type Page } from "@playwright/test";

interface Shot {
  /** The file name, and the documentation folder it goes to. */
  name: string;
  section: "user" | "admin" | "ci";
  /** Who looks at the page (sample people of tests/docs-shots/seed.toml). */
  user: "sam" | "ada";
  path: string;
  /** Opens something on the page first. */
  open?: (page: Page) => Promise<void>;
  /** Selectors whose edges bound the cut; `bottomEdge: "top"` ends above the bottom one. */
  edges: { left: string; top: string; right: string; bottom: string; bottomEdge?: "top" };
}

const MR = "/acme/storefront/merge-requests";
const RUNNERS = "/acme/-/ci";

const shots: Shot[] = [
  {
    // What waits on Sam: a review request and a draft of their own.
    name: "your-work",
    section: "user",
    user: "sam",
    path: "/",
    // Recent lists the repositories opened last: the same one in every run.
    open: async (page) => {
      await page.goto("/acme/storefront");
      await page.goto("/");
    },
    edges: { left: "header.page-head", top: "header.page-head", right: "aside.details-column", bottom: "div.detail" },
  },
  {
    // A folder: the last change of each entry, and its README.
    name: "folder",
    section: "user",
    user: "sam",
    path: "/acme/storefront/tree/main/apps/web",
    edges: { left: ".repo-toolbar", top: ".repo-toolbar", right: ".repo-toolbar", bottom: "section.readme" },
  },
  {
    // A file with its actions and highlighted code.
    name: "file",
    section: "user",
    user: "sam",
    path: "/acme/storefront/blob/main/services/api/src/main.rs",
    edges: { left: ".repo-toolbar", top: ".repo-toolbar", right: ".repo-toolbar", bottom: ".code-wrap" },
  },
  {
    // A branch's history.
    name: "history",
    section: "user",
    user: "sam",
    path: "/acme/storefront/commits/main",
    edges: { left: "header.page-head", top: "header.page-head", right: "ol.item-list", bottom: "ol.item-list" },
  },
  {
    // The repository's merge requests, grouped by readiness.
    name: "merge-request-list",
    section: "user",
    user: "sam",
    path: MR,
    edges: { left: "header.page-head", top: "header.page-head", right: "#list-view", bottom: "#list-view" },
  },
  {
    // A merge request's headline and readiness card with what's missing.
    name: "merge-request",
    section: "user",
    user: "sam",
    path: `${MR}/1`,
    edges: { left: "header.page-head", top: "header.page-head", right: "#readiness", bottom: "#readiness" },
  },
  {
    // The conversation: revisions, a thread on a line, and approvals.
    name: "timeline",
    section: "user",
    user: "sam",
    path: `${MR}/1`,
    edges: { left: "#timeline-view", top: "#timeline-view", right: "#timeline-view", bottom: "ol.timeline" },
  },
  {
    // A merge request ready to merge: the merge box.
    name: "merge-box",
    section: "user",
    user: "sam",
    path: `${MR}/2`,
    edges: { left: "#merge-box", top: "#merge-box", right: "#merge-box", bottom: "#merge-box ~ section.frame" },
  },
  {
    // A thread on a line of the diff.
    name: "line-comment",
    section: "user",
    user: "sam",
    path: `${MR}/1/files`,
    edges: {
      left: "section.diff-file:has(tr.diff-thread-row)",
      top: "section.diff-file:has(tr.diff-thread-row)",
      right: "section.diff-file:has(tr.diff-thread-row)",
      bottom: "section.diff-file:has(tr.diff-thread-row)",
    },
  },
  {
    // The stack of a merge request's changes.
    name: "stack",
    section: "user",
    user: "sam",
    path: `${MR}/1/changes`,
    edges: { left: "section:has(> #changes-heading)", top: "section:has(> #changes-heading)", right: "section:has(> #changes-heading)", bottom: "section:has(> #changes-heading)" },
  },
  {
    // One change: its versions, the facts, and the start of its brief.
    name: "change",
    section: "user",
    user: "sam",
    path: `${MR}/1/changes`,
    open: (page) => page.getByRole("link", { name: "Accept coupon codes on carts" }).first().click(),
    edges: {
      left: "section:has(> #change-heading)",
      top: "section:has(> #change-heading)",
      right: "aside.details-column",
      bottom: "#brief-item-1",
      bottomEdge: "top",
    },
  },
  {
    // The projects of the monorepo.
    name: "projects",
    section: "user",
    user: "sam",
    path: "/acme/storefront/projects",
    edges: { left: "header.page-head", top: "header.page-head", right: "ul.item-list", bottom: "ul.item-list" },
  },
  {
    // Appearance settings: theme, density, font size, time zone, and tool.
    name: "appearance",
    section: "user",
    user: "sam",
    path: "/-/settings/appearance",
    edges: { left: "header.page-head", top: "header.page-head", right: "p.page-head-intro", bottom: "fieldset#tool" },
  },
  {
    // A repository's branch protection rules.
    name: "branch-protection",
    section: "admin",
    user: "ada",
    path: "/acme/storefront/settings/protections",
    edges: { left: "header.page-head", top: "header.page-head", right: "header.page-head", bottom: "section.section div.table-wrap" },
  },
  {
    // An organization's runners, and how long jobs waited for one.
    name: "runners",
    section: "ci",
    user: "ada",
    path: RUNNERS,
    edges: { left: "#runners-heading", top: "#runners-heading", right: "ul.item-list", bottom: "ul.item-list" },
  },
  {
    // The commands that set up a runner, and how far it is.
    name: "runner-setup",
    section: "ci",
    user: "ada",
    path: RUNNERS,
    open: async (page) => {
      await page.getByText("Add a runner").click();
      await page.getByRole("button", { name: "Show commands" }).click();
      // As on a server of one's own, and the same in every run.
      await page.locator("#register-runner").evaluate((commands) => {
        const walk = document.createTreeWalker(commands, NodeFilter.SHOW_TEXT);
        while (walk.nextNode()) {
          const text = walk.currentNode as Text;
          text.data = text.data.replace(/http:\/\/[\w.:]+/, "https://git.example.org").replace(/slath_reg_\w+/, "slath_reg_…");
        }
      });
    },
    edges: { left: ".frame:has(#register-runner)", top: ".frame:has(#register-runner)", right: ".frame:has(#register-runner)", bottom: ".frame:has(#register-runner)" },
  },
  {
    // What one runner did in the last day.
    name: "runner",
    section: "ci",
    user: "ada",
    path: RUNNERS,
    open: (page) => page.getByRole("link", { name: "build-1" }).click(),
    edges: { left: "header.page-head", top: "header.page-head", right: ".lanes", bottom: ".item-list > li:nth-child(4)", bottomEdge: "top" },
  },
  {
    // A run in which one test failed: its jobs in order, and their times.
    name: "run",
    section: "ci",
    user: "ada",
    path: "/acme/payments/runs/13",
    edges: { left: "header.page-head", top: "header.page-head", right: "ul.run-rows", bottom: "ul.run-rows" },
  },
  {
    // The step that failed, with what it printed.
    name: "failed-job",
    section: "ci",
    user: "ada",
    path: "/acme/payments/runs/13",
    open: (page) => page.getByRole("link", { name: "test (beta)" }).click(),
    edges: { left: ".run-job", top: ".run-job", right: ".run-job", bottom: ".run-job" },
  },
];

const PAD = 16;
const PASSWORD = "docs screenshots password";

async function box(page: Page, selector: string) {
  const b = await page.locator(selector).first().boundingBox();
  if (!b) throw new Error(`${selector}: not on the page`);
  return b;
}

for (const shot of shots) {
  test(shot.name, async ({ page }, info) => {
    await page.goto("/-/login");
    await page.getByLabel("Username").fill(shot.user);
    await page.getByLabel("Password").fill(PASSWORD);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page).not.toHaveURL(/\/-\/login/);
    await page.goto(shot.path);
    if (shot.open) {
      await Promise.all([page.waitForLoadState("load"), shot.open(page)]);
    }
    await page.waitForLoadState("networkidle");
    await page.evaluate(() => document.fonts.ready);
    // No focus ring or caret left from navigating.
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.locator(shot.edges.top).first().scrollIntoViewIfNeeded();
    const left = (await box(page, shot.edges.left)).x - PAD;
    const top = (await box(page, shot.edges.top)).y - PAD;
    const r = await box(page, shot.edges.right);
    const b = await box(page, shot.edges.bottom);
    const right = r.x + r.width + PAD;
    const bottom = shot.edges.bottomEdge === "top" ? b.y - PAD / 2 : b.y + b.height + PAD;
    const clip = { x: Math.max(0, left), y: Math.max(0, top), width: right - Math.max(0, left), height: bottom - Math.max(0, top) };
    const viewport = page.viewportSize();
    expect(clip.y + clip.height, "the cut fits in the viewport").toBeLessThanOrEqual(viewport?.height ?? 0);
    await page.screenshot({
      path: `../../target/docs-shots/png/${shot.section}/${shot.name}-${info.project.name}.png`,
      clip,
      animations: "disabled",
      caret: "hide",
    });
  });
}
