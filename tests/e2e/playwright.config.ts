// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Browser tests in Chromium, Firefox, and WebKit, each in four cells:
// {light, dark} x {desktop 1280x800 mouse, touch 390x844}.
//
// Each test runs where what it checks can differ:
// - behavior (most specs): Chromium, on the desktop and on a phone, in
//   the light theme. What a page does comes from the server and the same
//   scripts in every engine;
// - what engines do differently (ENGINE below: layout and the design
//   catalog, the editor, keys, focus and dialogs, the side menu's drawer,
//   diagrams, htmx swaps, passkeys, signing in): also in Firefox and
//   WebKit, on the desktop and (WebKit, with touch) on a phone;
// - checks of the rendered page's rules (the Weave sweep, axe over every
//   catalog page in every token set): Chromium only, as the DOM they read
//   doesn't depend on the engine;
// - what the color theme changes: all twelve cells for the generated
//   avatars and diagrams, and the four Chromium cells for the page sweep
//   (axe with contrast on every page). The tokens' contrast is checked
//   without a browser (scripts/check_contrast.py).
// SLATH_E2E_ALL_ENGINES=1 runs every spec in every engine's light cells,
// as before a release.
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

/** Specs about what engines do differently: every engine, light theme. */
const ENGINE = [
  ...THEMED,
  spec("appearance"),
  spec("design(-[a-z]+)?"),
  spec("editor"),
  spec("navigation"),
  spec("palette"),
  spec("shortcuts"),
  spec("browse"),
  spec("diff"),
  spec("htmx"),
  spec("motion"),
  spec("passkeys"),
  spec("login"),
];

/** Every spec in every engine's light cells (before a release). */
const ALL_ENGINES = process.env.SLATH_E2E_ALL_ENGINES === "1";

/** Firefox has no touch: at the phone's size only layout and themes. */
const FIREFOX_TOUCH = [...THEMED, spec("appearance"), spec("design(-[a-z]+)?")];

/** The tests a cell runs: all, the engine-dependent and themed ones, or themed ones. */
function testMatch(browser: string, cell: string): RegExp[] | undefined {
  if (cell.startsWith("dark")) return THEMED;
  if (browser === "firefox" && cell === "light-touch") return FIREFOX_TOUCH;
  if (browser === "chromium" || ALL_ENGINES) return undefined;
  return ENGINE;
}

/**
 * Release builds don't serve the design catalog (scripts/e2e.sh finds out
 * and sets SLATH_E2E_CATALOG=0). Then its specs and the tests tagged
 * @catalog are left out; CI's debug builds run them.
 */
const CATALOG = process.env.SLATH_E2E_CATALOG !== "0";
const CATALOG_SPECS = [spec("design(-[a-z]+)?"), spec("htmx")];

/** The page sweep and the Weave sweep, which run only in Chromium (see the top). */
const CHROMIUM_ONLY = [spec("contrast"), ...(ALL_ENGINES ? [] : [spec("weave")])];

/**
 * The specs a project leaves out. A project's testIgnore replaces the
 * config's, so the catalog specs are listed here too.
 */
/**
 * Tests tagged @one-engine read only the rendered DOM (axe over every
 * catalog page in every token set and density) and run in Chromium.
 */
function grepInvert(browser: string): RegExp | undefined {
  const skip = [...(CATALOG ? [] : ["@catalog"]), ...(browser === "chromium" || ALL_ENGINES ? [] : ["@one-engine"])];
  return skip.length ? new RegExp(skip.join("|")) : undefined;
}

function testIgnore(browser: string): RegExp[] {
  return [...(CATALOG ? [] : CATALOG_SPECS), ...(browser === "chromium" ? [] : CHROMIUM_ONLY)];
}

const projects: Project[] = browsers.flatMap((b) =>
  cells.map((c) => ({
    name: `${b.name}-${c.name}`,
    ...(testMatch(b.name, c.name) ? { testMatch: testMatch(b.name, c.name) } : {}),
    testIgnore: testIgnore(b.name),
    ...(grepInvert(b.name) ? { grepInvert: grepInvert(b.name) } : {}),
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
  use: {
    trace: "retain-on-failure",
    serviceWorkers: "block",
    // Tests run without motion, as people who ask for less of it get;
    // motion.spec.ts checks the motion itself.
    reducedMotion: "reduce",
  },
  projects,
});
