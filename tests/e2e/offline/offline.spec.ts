// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Every page renders completely from the release image with outbound
// networking disabled: no request leaves the origin and none fails.
import { type Page, expect, test } from "@playwright/test";

const BASE = process.env.SLATH_OFFLINE_URL ?? "";
const PASSWORD = process.env.SLATH_OFFLINE_PASSWORD ?? "";

function watch(page: Page): string[] {
  const problems: string[] = [];
  const origin = new URL(BASE).origin;
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (u.protocol !== "data:" && u.protocol !== "blob:" && u.origin !== origin) problems.push(`external request: ${r.url()}`);
  });
  page.on("requestfailed", (r) => problems.push(`failed: ${r.url()} ${r.failure()?.errorText ?? ""}`));
  page.on("console", (m) => {
    if (m.type() === "error" && /Content Security Policy|Refused to/.test(m.text())) problems.push(`console: ${m.text()}`);
  });
  return problems;
}

async function signIn(page: Page): Promise<void> {
  await page.goto("/-/login");
  await page.getByLabel("Username").fill("ada");
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  // Signed in, the top bar links to the account (in its menu).
  await expect(page.getByRole("navigation", { name: "Main" }).locator('[href="/ada"]').first()).toBeAttached();
}

test("setup", async ({ page }) => {
  await signIn(page);
  await page.goto("/-/new");
  await page.getByLabel("Name", { exact: true }).fill("offline");
  await page.locator("#vis-public").check();
  await page.getByRole("button", { name: "Create repository" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toContainText("offline");
  await page.goto("/-/orgs/new");
  await page.getByLabel("Name", { exact: true }).fill("acme");
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("acme");
  // An instance logo of the administrators' own, for every page below.
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="#0a7"/></svg>';
  await page.goto("/-/admin/appearance");
  await page.getByLabel("Logo for the light theme").setInputFiles({ name: "light.svg", mimeType: "image/svg+xml", buffer: Buffer.from(svg) });
  await page.getByLabel("Logo for the dark theme").setInputFiles({ name: "dark.svg", mimeType: "image/svg+xml", buffer: Buffer.from(svg.replace("#0a7", "#7fd")) });
  await page.getByRole("button", { name: "Save logo" }).click();
  await expect(page.locator("main").getByRole("status")).toContainText("Logo saved.");
});

test("pages", async ({ page }) => {
  const problems = watch(page);
  const anonymous = ["/", "/-/login", "/-/no-such-page", "/ada", "/acme", "/ada/offline", "/-/docs/", "/-/docs/user/merge-requests.html", "/-/docs/api/index.html"];
  for (const path of anonymous) {
    await page.goto(path, { waitUntil: "networkidle" });
    if (path.startsWith("/-/docs/")) continue;
    await expect(page.locator(".site-name .logo-light")).toHaveAttribute("src", /^\/-\/logos\//);
  }
  await signIn(page);
  const pages = [
    "/",
    "/-/new",
    "/-/orgs/new",
    "/-/settings/profile",
    "/-/settings/security",
    "/-/settings/sessions",
    "/-/settings/keys",
    "/-/settings/tokens",
    "/-/admin/users",
    "/-/admin/orgs",
    "/-/admin/repos",
    "/-/admin/audit",
    "/-/admin/health",
    "/-/admin/appearance",
    "/acme",
    "/acme/-/members",
    "/acme/-/settings",
    "/acme/-/audit",
    "/ada",
    "/ada/offline",
    "/ada/offline/tree/main/src",
    "/ada/offline/blob/main/src/main.rs",
    "/ada/offline/blob/main/README.md",
    "/ada/offline/commits/main",
    "/ada/offline/settings/general",
    "/ada/offline/settings/access",
    "/ada/offline/settings/danger",
  ];
  for (const path of pages) {
    const r = await page.goto(path, { waitUntil: "networkidle" });
    expect(r?.status(), path).toBeLessThan(400);
  }
  await page.goto("/ada/offline/commits/main");
  const commit = await page.locator("a[href*='/commit/']").first().getAttribute("href");
  expect(commit).toBeTruthy();
  const r = await page.goto(commit ?? "/", { waitUntil: "networkidle" });
  expect(r?.status()).toBeLessThan(400);
  expect(problems).toEqual([]);
});
