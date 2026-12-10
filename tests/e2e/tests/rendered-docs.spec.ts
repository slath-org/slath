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
  // The code block is highlighted as in the code view.
  await expect(page.locator(".markdown pre span", { hasText: /^fn$/ })).toHaveClass(/\bhl-k/);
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

test("conf_git_15_code_blocks_are_highlighted_in_rendered_documents", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono/blob/main/docs/usage.md");
  await expect(page.getByRole("heading", { name: "Usage", exact: true })).toBeVisible();
  const code = page.locator(".markdown pre code");
  await expect(code).toContainText('let value: i64 = engine::eval("1 + 2")?;');
  // Tokens carry the code view's classes, and so its colors.
  await expect(code.locator("span.hl-kd", { hasText: "let" })).toBeVisible();
  await expect(code.locator("span.hl-s")).toHaveText('"1 + 2"');
  await expectAccessible(page);
});

test("conf_git_15_inline_code_looks_alike_in_both_formats", async ({ page }) => {
  await signIn(page, USERS.alice);
  const looks: string[] = [];
  for (const [doc, text] of [["usage.md", "eval"], ["guide.rst", "eval()"]]) {
    await page.goto(`/alice/mono/blob/main/docs/${doc}`);
    // Inline code is code, in the code font, on the code blocks' background.
    const inline = page.locator(".markdown p > code", { hasText: text });
    await expect(inline).toHaveText(text);
    const block = page.locator(".markdown pre").first();
    const [font, background] = await inline.evaluate((e) => [getComputedStyle(e).fontFamily, getComputedStyle(e).backgroundColor]);
    expect(background).toBe(await block.evaluate((e) => getComputedStyle(e).backgroundColor));
    looks.push(`${font} ${background}`);
  }
  expect(looks[0]).toBe(looks[1]);
  await expectAccessible(page);
});
