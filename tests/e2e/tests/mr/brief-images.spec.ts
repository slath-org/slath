// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Images in brief items (AGENT-27): an effect's author attaches a
// screenshot, by keyboard on desktop and by touch, describes it, marks it
// as After, and readers see it under After with its text alternative.
// Checked by axe in both themes.
import { crc32, deflateSync } from "node:zlib";
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../../fixtures";

function chunk(kind: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(kind, "latin1"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
}

/** A 2 × 2 PNG. */
function png(): Buffer {
  const ihdr = Buffer.from([0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
  const rows = Buffer.from([0, 200, 30, 30, 30, 30, 200, 0, 30, 200, 30, 200, 200, 30]);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("conf_agent_27_an_effect_shows_its_after_image", async ({ page }, testInfo) => {
  test.slow();
  await signIn(page, USERS.alice);
  const p = testInfo.project.name;
  await page.goto(`/alice/demo/compare?source=${encodeURIComponent(`briefimg/${p}`)}`);
  const create = page.getByRole("button", { name: "Create merge request" });
  if (await create.isVisible()) {
    await tapOrClick(page, create);
  } else {
    // A retry: the merge request is open already.
    await tapOrClick(page, page.getByRole("note").getByRole("link"));
  }
  await expect(page.getByRole("heading", { level: 1 })).toContainText(`Underline links for ${p}`);
  await tapOrClick(page, page.getByRole("navigation", { name: "Merge request" }).getByRole("link", { name: "Changes" }));
  await tapOrClick(page, page.locator("section[aria-labelledby=changes-heading] .item-list > li a.item-title").first());
  await tapOrClick(page, page.getByRole("link", { name: /^(Write a brief|Edit the brief)$/ }));
  await page.getByRole("group", { name: "Motivation", exact: true }).getByRole("textbox", { name: /^(Text|Motivation 1)$/ }).fill("Links were hard to see");
  await page.getByLabel("Kind", { exact: true }).selectOption("effect");
  await tapOrClick(page, page.getByRole("button", { name: "Add", exact: true }));
  const effect = () => page.getByRole("group", { name: /^Effect( \d+)?$/ }).last();
  await effect().getByRole("textbox", { name: /^(Text|Effect \d+)$/ }).fill("Links are underlined");

  // Choosing a file sends the form and brings it back with the image.
  const chooser = page.waitForEvent("filechooser");
  const files = effect().getByLabel(/^Add images/);
  if (testInfo.project.use.hasTouch) {
    await files.tap();
  } else {
    await files.focus();
    await page.keyboard.press("Space");
  }
  await (await chooser).setFiles({ name: "after.png", mimeType: "image/png", buffer: png() });
  const alt = effect().getByRole("textbox", { name: "Image 1: what it shows" }).last();
  await expect(alt).toBeFocused();
  const said = `Underlined links, seen in ${p}`;
  await alt.fill(said);
  await tapOrClick(page, effect().getByRole("radio", { name: "After" }).last());
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Save brief" }));

  const brief = page.getByRole("region", { name: "Brief", exact: true });
  const image = brief.getByRole("img", { name: said });
  await expect(image).toBeVisible();
  await expect(brief.locator(".brief-sides")).toContainText("After");
  await expect(brief.getByRole("link", { name: "Remove image" }).first()).toBeVisible();
  await expectAccessible(page);
  // Closed again, so the fixture's open merge requests stay few.
  await tapOrClick(page, page.getByText("More actions"));
  await tapOrClick(page, page.getByRole("button", { name: "Close merge request" }));
  await expect(page.locator(".state-label")).toHaveText("Closed");
});
