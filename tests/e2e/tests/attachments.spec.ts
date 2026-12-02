// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Attached images (SEC-09): the editor says the metadata was removed and
// warns about what looked like a secret in it; the uploader removes an
// image through its confirmation page, and the issue then says who
// removed it. Keyboard, mouse, and touch in both themes, checked by axe.
import { crc32, deflateSync } from "node:zlib";
import { USERS, editor, expect, expectAccessible, richText, signIn, tapOrClick, test } from "../fixtures";

function chunk(kind: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(kind, "latin1"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
}

/** A 2 × 2 PNG with a text chunk after its header. */
function pngWithText(text: string): Buffer {
  const ihdr = Buffer.from([0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
  const rows = Buffer.from([0, 200, 30, 30, 30, 30, 200, 0, 30, 200, 30, 200, 200, 30]);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("tEXt", Buffer.from(`Comment\0${text}`, "latin1")),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("conf_sec_09_upload_warning_removal_and_the_removed_state", async ({ page }) => {
  test.slow();
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/issues/new");
  await richText(page);
  await tapOrClick(page, editor(page, "Description"));
  // A warn rule's finding: the upload goes through with a warning.
  await page.locator("slath-editor input[type=file]").setInputFiles({
    name: "shot.png",
    mimeType: "image/png",
    buffer: pngWithText('password = "Zq3Rt7Lm2Xv9Kp4W"'),
  });
  const status = page.getByRole("status").filter({ hasText: "Attached shot.png" });
  await expect(status).toContainText("looks like a secret");
  await expect(status).toContainText("Slath can't check what an image shows for secrets.");
  await expectAccessible(page);

  const title = `Screenshot ${test.info().project.name} ${Date.now()}`;
  await page.getByLabel("Title").fill(title);
  await tapOrClick(page, page.getByRole("button", { name: "Open issue" }));
  await expect(page.getByRole("heading", { level: 1 })).toContainText(title);
  const issueUrl = page.url();

  // The uploader sees a way to remove it, under the image.
  const remove = page.getByRole("link", { name: "Remove image" });
  await expect(remove).toBeVisible();
  await tapOrClick(page, remove);
  await expect(page.getByRole("heading", { level: 1, name: "Remove image" })).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, page.getByRole("button", { name: "Remove", exact: true }));

  // Back on the issue, the image's place says who removed it.
  await expect(page).toHaveURL(issueUrl);
  await expect(page.getByText("Image removed by @alice")).toBeVisible();
  await expect(page.getByRole("link", { name: "Remove image" })).toHaveCount(0);
  await expectAccessible(page);
});
