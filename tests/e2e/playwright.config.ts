// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Browser tests in Chromium, Firefox, and WebKit, each in four cells:
// {light, dark} x {desktop 1280x800 mouse, touch 390x844}.
//
// Each test runs where what it checks can differ:
// - behavior (most specs): every engine on the desktop, and the engines
//   with touch support (Chromium, WebKit) on a phone, in the light theme;
// - layout (the Weave rules, the design catalog, themes): every engine
//   and both sizes, in the light theme, since spacing and layout don't
//   change with the colors;
// - what the theme changes: all twelve cells for the generated avatars,
//   and the four Chromium cells for the page sweep (axe with contrast on
//   every page). The tokens' contrast is checked without a browser
//   (scripts/check_contrast.py), the colors a page resolves to don't depend
//   on the engine, and the behavior specs run axe in every engine. In
//   all three engines the sweep was the longest spec of the run.
import { defineConfig, devices, type Project } from "@playwright/test";

const browsers = [
  { name: "chromium", device: devices["Desktop Chrome"] },
  { name: "firefox", device: devices["Desktop Firefox"] },
  { name: "webkit", device: devices["Desktop Safari"] },
] as const;

const cells = [
  { name: "light-desktop", colorScheme: "light", viewport: { width: 1280, height: 800 }, hasTouch: false },
  { name: "dark-desktop", colorScheme: "dark", viewport: { width: 1280, height: 800 }, hasTouch: false },
  { name: "light-touch", colorScheme: "light", viewport: { width: 390, height: 844 }, hasTouch: true },
  { name: "dark-touch", colorScheme: "dark", viewport: { width: 390, height: 844 }, hasTouch: true },
] as const;

const spec = (name: string) => new RegExp(`/${name}\\.spec\\.ts$`);

/** Specs about what the color theme changes: every cell (the page sweep only in Chromium). */
const THEMED = [spec("contrast"), spec("design-people"), spec("diagrams")];

/** Specs about layout: every engine and size, light theme. */
const LAYOUT = [...THEMED, spec("weave"), spec("appearance"), spec("design(-[a-z]+)?")];

/** The tests a cell runs: all, layout and themed ones, or themed ones. */
function testMatch(browser: string, cell: string): RegExp[] | undefined {
  if (cell === "light-desktop" || (cell === "light-touch" && browser !== "firefox")) return undefined;
  return cell.startsWith("light") ? LAYOUT : THEMED;
}

/**
 * Release builds don't serve the design catalog (scripts/e2e.sh finds out
 * and sets SLATH_E2E_CATALOG=0). Then its specs and the tests tagged
 * @catalog are left out; CI's debug builds run them.
 */
const CATALOG = process.env.SLATH_E2E_CATALOG !== "0";
const CATALOG_SPECS = [spec("design(-[a-z]+)?"), spec("htmx")];

/** The page sweep, which runs only in Chromium (see the top). */
const CHROMIUM_ONLY = [spec("contrast")];

/**
 * The specs a project leaves out. A project's testIgnore replaces the
 * config's, so the catalog specs are listed here too.
 */
function testIgnore(browser: string): RegExp[] {
  return [...(CATALOG ? [] : CATALOG_SPECS), ...(browser === "chromium" ? [] : CHROMIUM_ONLY)];
}

const projects: Project[] = browsers.flatMap((b) =>
  cells.map((c) => ({
    name: `${b.name}-${c.name}`,
    ...(testMatch(b.name, c.name) ? { testMatch: testMatch(b.name, c.name) } : {}),
    testIgnore: testIgnore(b.name),
    use: {
      ...b.device,
      colorScheme: c.colorScheme,
      viewport: c.viewport,
      hasTouch: c.hasTouch,
    },
  })),
);

export default defineConfig({
  testDir: "tests",
  globalSetup: "./global-setup.ts",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: process.env.CI ? 4 : undefined,
  reporter: [
    ["list"],
    ["junit", { outputFile: "../../target/e2e/junit.xml" }],
  ],
  outputDir: "../../target/e2e/results",
  ...(CATALOG ? {} : { grepInvert: /@catalog/ }),
  use: {
    trace: "retain-on-failure",
    serviceWorkers: "block",
  },
  projects,
});
