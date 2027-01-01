// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Shared fixtures for every browser test:
//  - baseURL from the launched server;
//  - a network recorder that fails the test on any request to another origin;
//  - failures on CSP violations and on htmx:security:strip events;
//  - expectAccessible(page): axe-core with the WCAG 2.0-2.2 A/AA rules;
//  - tapOrClick(locator): tap on touch projects, click otherwise. Tests never
//    hover, so nothing can depend on hover.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { test as base, expect, type Locator, type Page } from "@playwright/test";

interface Exception {
  rule: string;
  selector?: string;
  reason: string;
  issue: string;
}

const exceptions: Exception[] = JSON.parse(
  readFileSync(resolve(import.meta.dirname, "a11y-exceptions.json"), "utf8"),
).exceptions;

export const WCAG_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

/**
 * Runs axe on the page (or only the elements matching `include`, e.g. an
 * open menu, which covers the content below it) and fails on any violation
 * not listed in a11y-exceptions.json.
 */
export async function expectAccessible(page: Page, include?: string): Promise<void> {
  // A step of its own, so reports show how long the checks take; boxed, so
  // a failure points at the caller.
  await base.step(include ? `axe ${include}` : "axe", () => checkAccessible(page, include), { box: true });
}

async function checkAccessible(page: Page, include?: string): Promise<void> {
  let axe = new AxeBuilder({ page }).withTags(WCAG_TAGS);
  if (include) {
    axe = axe.include(include);
  }
  const results = await axe.analyze();
  const violations = results.violations
    .map((v) => ({
      ...v,
      nodes: v.nodes.filter(
        (n) => !exceptions.some((e) => e.rule === v.id && (!e.selector || n.target.join(" ") === e.selector)),
      ),
    }))
    .filter((v) => v.nodes.length > 0);
  expect(
    violations.map((v) => `${v.id}: ${v.help} (${v.nodes.map((n) => n.target.join(" ")).join(", ")})`),
  ).toEqual([]);
  // The page itself never scrolls sideways; wide content scrolls in its
  // own region (WCAG 1.4.10 reflow).
  if (!include) {
    expect(await sideways(page), "the page scrolls horizontally").toBeLessThanOrEqual(0);
  }
}

/** How many pixels of the page are beyond its right edge. */
async function sideways(page: Page): Promise<number> {
  return page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
}

/** The page fits the narrowest screen it has to, 320 pixels wide (WCAG 1.4.10). */
export async function expectFitsNarrow(page: Page): Promise<void> {
  const size = page.viewportSize();
  await page.setViewportSize({ width: 320, height: 640 });
  expect(await sideways(page), "the page scrolls horizontally at 320 pixels").toBeLessThanOrEqual(0);
  if (size) await page.setViewportSize(size);
}

/**
 * The side menu named `name` (Repository, Settings, Administration, …),
 * opened first where it's a closed drawer (narrow screens).
 */
export async function sideMenu(page: Page, name: string): Promise<Locator> {
  const menu = page.getByRole("navigation", { name, exact: true });
  if (!(await menu.isVisible())) {
    await tapOrClick(page, page.getByRole("button", { name: "Side menu" }));
    await expect(menu).toBeVisible();
  }
  return menu;
}

/** Taps on touch projects and clicks otherwise. */
export async function tapOrClick(_page: Page, target: Locator): Promise<void> {
  if (base.info().project.use.hasTouch) {
    await target.tap();
  } else {
    await target.click();
  }
}

/**
 * The editing surface of a Markdown editor whose label starts with `label`
 * (the editor names it "<label> (rich text)" or "<label> (Markdown source)").
 */
export function editor(page: Page, label: string): Locator {
  return page.getByRole("textbox", { name: new RegExp(`^${label} \\(`) });
}

/**
 * Makes the editor on the page use rich text. The mode is stored per
 * account, and tests running in parallel share the account.
 */
export async function richText(page: Page): Promise<void> {
  await expect(page.locator("slath-editor[data-state=ready]").first()).toBeVisible();
  const toRich = page.getByRole("button", { name: "Switch to rich text" }).first();
  if (await toRich.isVisible()) await toRich.click();
  await expect(page.getByRole("button", { name: "Switch to Markdown source" }).first()).toBeVisible();
}

/** Types into a Markdown editor (works for both modes in every browser). */
export async function write(page: Page, label: string, text: string): Promise<void> {
  const box = editor(page, label);
  await tapOrClick(page, box);
  await page.keyboard.type(text);
}

/**
 * A link or button in the global bar by its name: one of the bar's own
 * (search, review requests, notifications), or else one of the person's
 * places in the account menu, which this opens first.
 */
export async function navItem(page: Page, name: string, role: "link" | "button" = "link"): Promise<Locator> {
  const nav = page.getByRole("navigation", { name: "Main" });
  const direct = nav.locator(".nav-end > *").getByRole(role, { name, exact: true }).filter({ visible: true });
  const menu = nav.locator("details.account-menu");
  const summary = menu.locator(":scope > summary");
  // Wait for the bar of the page that's loading.
  await expect(direct.or(summary).first()).toBeVisible();
  if (await direct.first().isVisible()) return direct.first();
  if ((await menu.getAttribute("open")) === null) await tapOrClick(page, summary);
  return menu.getByRole(role, { name, exact: true });
}

/** A link in the global bar by its name (see navItem). */
export async function navLink(page: Page, name: string): Promise<Locator> {
  return navItem(page, name, "link");
}

/**
 * A list's row by its title, following "Next page" until it shows: lists
 * fill up with what other tests open, so a seeded item may be paged.
 */
export async function listRow(page: Page, path: string, title: string): Promise<Locator> {
  await page.goto(path);
  const row = page.locator(".item-row").filter({ has: page.getByRole("link", { name: title, exact: true }) });
  // Loads each page by its address, so no swap is half done when the
  // next one is looked for.
  for (let i = 0; i < 20 && (await row.count()) === 0; i++) {
    const next = page.getByRole("link", { name: "Next page" });
    if ((await next.count()) === 0) break;
    const href = await next.getAttribute("href");
    if (!href) break;
    // The pager's links are relative to the list ("?page=2").
    await page.goto(new URL(href, page.url()).toString());
  }
  return row.first();
}

/** Signs out through the global bar. */
export async function signOut(page: Page): Promise<void> {
  await tapOrClick(page, await navItem(page, "Sign out", "button"));
  await expect(page.getByRole("link", { name: "Sign in" })).toBeVisible();
}

/**
 * An action was confirmed: a success message (a status in the page's main
 * region) appears. Tests check what changed, not the message's wording.
 */
export async function expectConfirmed(page: Page): Promise<void> {
  await expect(page.locator("main").getByRole("status").filter({ hasText: /\S/ }).first()).toBeVisible();
}

/** A submit failed: the error summary (an alert) appears. */
export async function expectProblem(page: Page): Promise<void> {
  await expect(page.getByRole("alert").filter({ hasText: /\S/ }).first()).toBeVisible();
}

/** A toast appeared in the live region. */
export function toast(page: Page): Locator {
  return page.locator("#toasts .toast");
}

/** Accounts created by slath-e2e-server. */
export const USERS = {
  admin: { name: "sysadmin", password: "e2e admin password" },
  alice: { name: "alice", password: "slath test password" },
  newcomer: { name: "e2e-newcomer", password: "slath test password" },
} as const;

/** Contributes to alice/contrib from forks. */
export const OUTSIDER = { name: "e2e-outsider", password: USERS.alice.password } as const;

/**
 * Sessions of accounts without a password, which the login form can't sign
 * in: one with a passkey and a link to a provider, one with only the link.
 */
export const NO_PASSWORD = {
  passkey: "e2e-session-of-the-account-with-a-passkey-1",
  provider: "e2e-session-of-the-account-with-a-link-only",
} as const;

/** Signs in with a session the server was seeded with. */
export async function useSession(page: Page, id: string): Promise<void> {
  await page.context().addCookies([{ name: "slath_session", value: id, url: process.env.SLATH_E2E_URL! }]);
}

/** Signs in through the login form. */
export async function signIn(page: Page, user: { name: string; password: string }): Promise<void> {
  await page.goto("/-/login");
  await page.getByLabel("Username").fill(user.name);
  await page.getByLabel("Password").fill(user.password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Main" }).locator(`[href="/${user.name}"]`).first()).toBeAttached();
}

interface Fixtures {
  /** Problems collected during the test; checked after it. */
  guard: { foreignRequests: string[]; cspViolations: string[]; stripped: string[]; allowStrip: boolean };
}

export const test: ReturnType<typeof base.extend<Fixtures>> = base.extend<Fixtures>({
  baseURL: async ({}, use) => {
    const url = process.env.SLATH_E2E_URL;
    if (!url) throw new Error("SLATH_E2E_URL is not set (global setup failed?)");
    await use(url);
  },
  guard: [
    async ({ page, baseURL }, use) => {
      const origin = new URL(baseURL!).origin;
      const guard = { foreignRequests: [] as string[], cspViolations: [] as string[], stripped: [] as string[], allowStrip: false };
      let sawSelect = false;
      page.on("request", (req) => {
        const url = req.url();
        if (url.startsWith("data:") || url.startsWith("blob:") || url === "about:blank") return;
        if (new URL(url).origin !== origin) guard.foreignRequests.push(url);
      });
      page.on("console", (msg) => {
        const text = msg.text();
        if (text === "slath-e2e:has-select") {
          sawSelect = true;
          return;
        }
        if (/Content[- ]Security[- ]Policy|Refused to (load|execute|apply)|trusted.?types/i.test(text)) {
          guard.cspViolations.push(text);
        }
      });
      await page.exposeFunction("__slathStrip", (desc: string) => guard.stripped.push(desc));
      await page.addInitScript(() => {
        // Pages that links swap in without a reload count too.
        const check = () => {
          if (document.querySelector("select")) console.log("slath-e2e:has-select");
        };
        document.addEventListener("DOMContentLoaded", check);
        document.addEventListener("htmx:after:swap", check);
        document.addEventListener("securitypolicyviolation", (e) => {
          console.error(`Content Security Policy violation: ${e.violatedDirective} ${e.blockedURI}`);
        });
        document.addEventListener("htmx:security:strip", (e) => {
          const t = e.target as Element;
          (window as unknown as { __slathStrip(d: string): void }).__slathStrip(t.outerHTML.slice(0, 200));
        });
      });
      await use(guard);
      // WebKit's built-in <select> rendering reports an inline-style CSP
      // violation of its own (reproduced with a bare <select> under
      // style-src 'self'). It isn't page content, so on WebKit pages that
      // contained a <select> (on any page of the test) exactly these two
      // messages are ignored; Chromium
      // and Firefox still check those pages fully.
      let violations = guard.cspViolations;
      if (test.info().project.name.startsWith("webkit") && sawSelect) {
        violations = violations.filter(
          (v) =>
            !v.startsWith("Refused to apply a stylesheet because its hash, its nonce, or 'unsafe-inline'") &&
            v !== "Content Security Policy violation: style-src-attr inline",
        );
      }
      expect(guard.foreignRequests, "requests to other origins").toEqual([]);
      expect(violations, "CSP violations").toEqual([]);
      if (!guard.allowStrip) {
        expect(guard.stripped, "htmx:security:strip (unstamped htmx element)").toEqual([]);
      }
    },
    { auto: true },
  ],
});

export { expect };
