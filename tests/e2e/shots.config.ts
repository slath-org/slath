// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The documentation's screenshots (not tests): scripts/docs-screenshots.sh
// runs this against an instance with the sample data of tests/docs-shots.
// Each shot is taken in the light and the dark theme at twice the pixel
// density, in a viewport tall enough that every cut fits without scrolling.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "shots",
  testMatch: "*.shots.ts",
  fullyParallel: true,
  reporter: [["list"]],
  outputDir: "../../target/docs-shots/results",
  use: {
    baseURL: process.env.SLATH_E2E_URL,
    browserName: "chromium",
    viewport: { width: 1280, height: 2400 },
    deviceScaleFactor: 2,
    locale: "en-GB",
    timezoneId: "Europe/Berlin",
    reducedMotion: "reduce",
    serviceWorkers: "block",
    // Hinting spaces glyphs unevenly at twice the pixel density.
    launchOptions: { args: ["--font-render-hinting=none"] },
  },
  projects: [
    { name: "light", use: { colorScheme: "light" } },
    { name: "dark", use: { colorScheme: "dark" } },
  ],
});
