// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Releases: from a tag to a published one, and what happens on the way.
// The e2e server seeds alice/tool with v1.2.0 (the latest), v1.1.0
// (withdrawn), v2.0.0-rc.1 (a prerelease), and the draft v2.0.0, and with
// the tags try-<n> and wrong-<n> for each browser that runs these tests.
import type { Page, TestInfo } from "@playwright/test";
import { expect, expectAccessible, expectFitsNarrow, signIn, tapOrClick, test, USERS } from "../fixtures";

/** Which of the browsers this is. */
function which(info: TestInfo): number {
  return info.config.projects.findIndex((project) => project.name === info.project.name);
}

function file(name: string, size: number) {
  return { name, mimeType: "application/gzip", buffer: Buffer.alloc(size, name) };
}

/** Prepares a release of the tag; the page of the draft is open then. */
async function prepare(page: Page, tag: string): Promise<void> {
  await signIn(page, USERS.alice);
  await page.goto("/alice/tool/releases");
  await tapOrClick(page, page.getByRole("link", { name: "New release" }));
  await page.getByLabel("Tag", { exact: true }).fill(tag);
  await page.getByLabel(/^Title/).fill(`Trying ${tag}`);
  // So v1.2.0 stays the latest one for the others.
  await tapOrClick(page, page.getByLabel("It's a prerelease"));
  await tapOrClick(page, page.getByRole("button", { name: "Create draft" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(`Trying ${tag}`);
}

test("conf_release_01_from_a_tag_to_a_published_release", async ({ page }, info) => {
  const tag = `try-${which(info)}`;
  await prepare(page, tag);
  await expect(page.locator(".page-head-meta .badge")).toHaveText(["Draft", "Prerelease"]);
  const files = page.getByRole("region", { name: "Files" });
  await files.getByLabel("Add files").setInputFiles([file("tool.tar.gz", 300_000), file("tool.zip", 7_000_000)]);
  await tapOrClick(page, files.getByRole("button", { name: "Upload" }));
  await expect(files.getByRole("link", { name: "tool.zip" })).toBeVisible();
  await expect(files.getByRole("listitem")).toHaveCount(4);
  await expectAccessible(page);

  await tapOrClick(page, files.locator("summary", { hasText: "Remove tool.zip" }));
  await tapOrClick(page, files.getByRole("button", { name: "Remove for good" }));
  await expect(files.getByRole("listitem")).toHaveCount(3);

  await tapOrClick(page, page.getByRole("button", { name: "Publish" }));
  await expect(page.locator(".page-head-meta")).toContainText("published by alice");
  await expect(page.locator(".page-head-meta .badge")).toHaveText(["Prerelease"]);
  await expect(files.getByLabel("Add files")).toHaveCount(0);
  const download = page.waitForEvent("download");
  await tapOrClick(page, files.getByRole("link", { name: "tool.tar.gz" }));
  expect((await download).suggestedFilename()).toBe("tool.tar.gz");
  await tapOrClick(page, page.getByText("Check what you have downloaded"));
  await expect(page.getByRole("region", { name: "Command that checks the files" })).toContainText("sha256sum --check");
  await expectAccessible(page);
  await expectFitsNarrow(page);

  await tapOrClick(page, page.getByRole("link", { name: "Edit" }));
  await expect(page.getByRole("heading", { name: "Withdraw this release" })).toBeVisible();
  await expectAccessible(page);
  await expectFitsNarrow(page);
});

test("conf_release_01_an_upload_shows_how_far_it_is_and_can_be_stopped", async ({ page }, info) => {
  const tag = `wrong-${which(info)}`;
  await prepare(page, tag);
  const files = page.getByRole("region", { name: "Files" });
  const choose = files.getByLabel("Add files");
  const upload = files.getByRole("button", { name: "Upload" });
  await expect(files.getByRole("progressbar")).toBeHidden();
  // It doesn't arrive before the button is used.
  let arrive = () => {};
  await page.route("**/files", async (route) => {
    await new Promise<void>((resolve) => (arrive = resolve));
    await route.abort().catch(() => {});
  });
  await choose.setInputFiles(file("tool.tar.gz", 300_000));
  await tapOrClick(page, upload);
  await expect(files.getByRole("progressbar", { name: "Upload" })).toBeVisible();
  await expect(choose).toBeDisabled();
  await expectAccessible(page);
  await tapOrClick(page, files.getByRole("button", { name: "Cancel" }));
  await expect(files.getByRole("progressbar")).toBeHidden();
  await expect(choose).toBeEnabled();
  arrive();
  await page.unroute("**/files");

  // The files before the one that's wrong are there, and the page says why.
  await choose.setInputFiles([file("tool.tar.gz", 1000), file(".hidden", 1000)]);
  await tapOrClick(page, upload);
  await expect(files.getByText(".hidden: Its name can't begin with a dot.")).toBeVisible();
  await expect(files.getByRole("link", { name: "tool.tar.gz" })).toBeVisible();
  await expect(files.getByLabel("Add files")).toBeFocused();
  await expectAccessible(page);

  await tapOrClick(page, page.getByRole("link", { name: "Edit" }));
  await tapOrClick(page, page.getByRole("button", { name: "Delete draft" }));
  await expect(page).toHaveURL(/\/alice\/tool\/releases$/);
  await expect(page.getByRole("link", { name: `Trying ${tag}` })).toHaveCount(0);
});

test("conf_release_01_the_latest_release_is_on_the_front_page", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/tool");
  await expect(page.getByText("Latest release v1.2.0")).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "v1.2.0" }));
  await expect(page).toHaveURL(/\/releases\/tag\/v1\.2\.0$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tool 1.2.0");
  await tapOrClick(page, page.getByRole("link", { name: "Releases", exact: true }));
  await expect(page.locator(".item-row", { hasText: "Tool 1.2.0" }).getByText("Latest")).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "Tool 1.1.0" }));
  await expect(page.getByText("Withdrawn: It moved photos")).toBeVisible();
  await expect(page.getByRole("link", { name: "tool-1.1.0-linux-x86_64.tar.gz" })).toHaveCount(0);
});
