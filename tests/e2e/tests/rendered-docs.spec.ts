// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Documents in the file view (alice/mono's docs/): reStructuredText and
// Markdown files open Rendered, with Source one tab away; a folder shows
// its README.rst; a link to a line of a document opens its source. What
// the renderers keep out is tested in the compat suite.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

test("conf_git_15_a_document_opens_rendered_with_its_source_one_tab_away", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/tree/main/docs");
  await expect(page.getByRole("heading", { name: "Documentation" })).toBeVisible();
  await tapOrClick(page, page.getByRole("link", { name: "guide", exact: true }));
  await expect(page).toHaveURL(/\/alice\/mono\/tree\/main\/docs\/guide\.rst$|\/blob\/main\/docs\/guide\.rst$/);
  const views = page.getByRole("navigation", { name: "View" });
  await expect(views.getByRole("link", { name: "Rendered" })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("heading", { name: "Guide", exact: true })).toBeVisible();
  await expect(page.getByText("Keep it free of IO.")).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, views.getByRole("link", { name: "Source" }));
  await expect(page).toHaveURL(/view=source$/);
  await expect(page.getByRole("region", { name: "File contents" })).toContainText("Keep it free of IO.");
  await expectAccessible(page);
});

test("conf_git_15_a_line_link_opens_the_source", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/blob/main/docs/guide.rst#L3");
  await expect(page).toHaveURL(/\/blob\/main\/docs\/guide\.rst\?view=source#L3$/);
  await expect(page.locator("#L3")).toBeVisible();
});
