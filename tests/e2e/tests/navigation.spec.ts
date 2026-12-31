// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// The navigation levels: the side menu of a context, tabs for the sections
// of an area, and a menu for the views of a list.
import { USERS, expect, expectAccessible, signIn, tapOrClick, test } from "../fixtures";

test("conf_a11y_04_side_menu_collapses_or_opens_as_a_drawer", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/");
  const menu = page.getByRole("navigation", { name: "Your work", exact: true });
  const toggle = page.getByRole("button", { name: "Side menu" });
  if (test.info().project.use.hasTouch) {
    // Narrow screens: a closed drawer the toggle opens and Escape closes.
    await expect(menu).toBeHidden();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await tapOrClick(page, toggle);
    await expect(menu).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(menu.getByRole("link", { name: "Your work" })).toBeFocused();
    await expectAccessible(page);
    await page.keyboard.press("Escape");
    await expect(menu).toBeHidden();
    await expect(toggle).toBeFocused();
    // The close button inside the drawer closes it too.
    await tapOrClick(page, toggle);
    await tapOrClick(page, menu.getByRole("link", { name: "Close side menu" }));
    await expect(menu).toBeHidden();
  } else {
    // Wide screens: shown next to the page; collapsing it is remembered.
    await expect(menu).toBeVisible();
    await expect(menu.getByRole("link", { name: "Your work" })).toHaveAttribute("aria-current", "page");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await tapOrClick(page, toggle);
    await expect(menu).toBeHidden();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-sidebar", "collapsed");
    await expect(menu).toBeHidden();
    await tapOrClick(page, toggle);
    await expect(menu).toBeVisible();
    await page.reload();
    await expect(menu).toBeVisible();
  }
});

test("conf_a11y_04_pages_without_a_context_have_no_side_menu", async ({ page }) => {
  await page.goto("/-/login");
  await expect(page.locator("#app-sidebar")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Side menu" })).toBeHidden();
});

test("conf_a11y_04_sections_of_an_area_are_tabs", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/commits");
  const code = page.getByRole("navigation", { name: "Code" });
  await expect(code.getByRole("link", { name: "Commits" })).toHaveAttribute("aria-current", "page");
  await tapOrClick(page, code.getByRole("link", { name: "Branches" }));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Branches");
});

test("conf_a11y_04_views_of_a_list_are_a_menu", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/issues");
  const view = page.locator("summary", { hasText: "State:" });
  await expect(view).toContainText("Open");
  await expectAccessible(page);
  await tapOrClick(page, view);
  const views = page.getByRole("list", { name: "State" });
  await expect(views.getByRole("link", { name: /^Open/ })).toHaveAttribute("aria-current", "page");
  // The open menu covers the list below it: check the menu alone.
  await expectAccessible(page, "details[open]");
  await tapOrClick(page, views.getByRole("link", { name: /^Closed/ }));
  await expect(page).toHaveURL(/state=closed/);
  await expect(page.locator("summary", { hasText: "State:" })).toContainText("Closed");
});

test("ux_nav_01_links_swap_the_page_and_views_swap_the_list", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  // A marker on window survives only if the page isn't reloaded.
  await page.evaluate(() => ((window as unknown as { kept: boolean }).kept = true));
  const kept = () => page.evaluate(() => (window as unknown as { kept?: boolean }).kept === true);

  // An area of the side menu: the URL, the title, and the menu's current
  // entry change; the page isn't reloaded.
  const menu = page.getByRole("navigation", { name: "Repository", exact: true });
  if (test.info().project.use.hasTouch) await tapOrClick(page, page.getByRole("button", { name: "Side menu" }));
  await tapOrClick(page, menu.getByRole("link", { name: "Issues" }));
  await expect(page).toHaveURL(/\/alice\/demo\/issues$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Issues");
  await expect(page).toHaveTitle(/^Issues · alice\/demo/);
  // On narrow screens the drawer closes, so look at the markup.
  await expect(page.locator('#app-sidebar a[aria-current="page"]')).toHaveText("Issues");
  if (test.info().project.use.hasTouch) await expect(menu).toBeHidden();
  expect(await kept()).toBe(true);

  // A view of the list swaps only the list: the heading stays the same node.
  await page.locator("h1").evaluate((h) => ((h as unknown as { kept: boolean }).kept = true));
  await tapOrClick(page, page.locator("summary", { hasText: "State:" }));
  await tapOrClick(page, page.getByRole("list", { name: "State" }).getByRole("link", { name: /^Closed/ }));
  await expect(page).toHaveURL(/\/alice\/demo\/issues\?state=closed/);
  await expect(page.locator("summary", { hasText: "State:" })).toContainText("Closed");
  await expect(page.locator("summary", { hasText: "State:" })).toBeFocused();
  expect(await page.locator("h1").evaluate((h) => (h as unknown as { kept?: boolean }).kept === true)).toBe(true);
  expect(await kept()).toBe(true);
  await expectAccessible(page);

  // The URLs are real: reloading gives the same view, and Back returns.
  await page.reload();
  await expect(page.locator("summary", { hasText: "State:" })).toContainText("Closed");
  await page.goBack();
  await expect(page).toHaveURL(/\/alice\/demo\/issues$/);
  await expect(page.locator("summary", { hasText: "State:" })).toContainText("Open");
});

test("conf_a11y_04_alternatives_show_one_at_a_time", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  await tapOrClick(page, page.locator("summary", { hasText: "Clone" }));
  // Git first (alice's tool), over HTTPS; the other tool's commands are hidden.
  await expect(page.locator("#clone-command-git-https")).toBeVisible();
  await expect(page.locator("#clone-command-git-ssh")).toBeHidden();
  await expect(page.locator("#clone-command-jj-https")).toBeHidden();
  await tapOrClick(page, page.getByRole("radio", { name: "SSH" }));
  await expect(page.locator("#clone-command-git-ssh")).toBeVisible();
  await expect(page.locator("#clone-command-git-https")).toBeHidden();
  await expectAccessible(page, ".menu-panel.clone-menu");
});

// Signed-in people start on "Your work": what waits on them, each group
// with a readiness bar, and their starred and recent repositories.
test("your_work_is_the_start_page_with_stars_and_recent_repositories", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  const star = page.locator(".repo-actions").getByRole("button", { name: /^(Star|Unstar) this repository$/ });
  if ((await star.textContent())?.startsWith("Star")) {
    await tapOrClick(page, star);
  }
  await expect(page.locator(".repo-actions").getByRole("button", { name: "Unstar this repository" })).toBeVisible();
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Your work");
  for (const name of [/^Review requests/, /^Your merge requests/, /^Assigned issues/]) {
    await expect(page.getByRole("heading", { level: 2, name })).toBeVisible();
  }
  const places = page.getByRole("complementary", { name: "Your repositories" });
  await expect(places.getByRole("region", { name: "Starred" }).getByRole("link", { name: "alice/demo" })).toBeVisible();
  await expect(places.getByRole("region", { name: "Recent" }).getByRole("link", { name: "alice/demo" })).toBeVisible();
  await expectAccessible(page);
  // Explore keeps its own place in the side menu.
  if (!test.info().project.use.hasTouch) {
    const menu = page.getByRole("navigation", { name: "Your work", exact: true });
    await tapOrClick(page, menu.getByRole("link", { name: "Explore" }));
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Explore");
    await expect(menu.getByRole("link", { name: "Explore" })).toHaveAttribute("aria-current", "page");
  }
});

// The context's name at the top of the side menu switches to another
// repository: starred and recent ones, and all of them.
test("context_switcher_lists_starred_and_recent_repositories", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/mono");
  await page.goto("/alice/demo/issues");
  const toggle = page.getByRole("button", { name: "Side menu" });
  const menu = page.getByRole("navigation", { name: "Repository", exact: true });
  if (!(await menu.isVisible())) await tapOrClick(page, toggle);
  const switcher = menu.locator("details.switcher");
  await tapOrClick(page, switcher.locator("summary"));
  await expect(switcher.getByRole("link", { name: "alice/mono" })).toBeVisible();
  await expect(switcher.getByRole("link", { name: "All repositories" })).toBeVisible();
  await expectAccessible(page, "details.switcher .menu-panel");
  await tapOrClick(page, switcher.getByRole("link", { name: "alice/mono" }));
  await expect(page).toHaveURL(/\/alice\/mono$/);
});

// "Go to" keys: g then a place's key; listed under ?, in the palette, and
// never acting while typing in a field.
test("go_to_keys_follow_the_places_links", async ({ page }) => {
  test.skip(!!test.info().project.use.hasTouch, "keyboard shortcuts");
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("g");
  await page.keyboard.press("i");
  await expect(page).toHaveURL(/\/alice\/demo\/issues$/);
  const menu = page.getByRole("navigation", { name: "Repository", exact: true });
  await expect(menu.getByRole("link", { name: "Issues" })).toHaveAttribute("aria-current", "page");
  await page.keyboard.press("g");
  await page.keyboard.press("m");
  await expect(page).toHaveURL(/\/alice\/demo\/merge-requests$/);
  await page.keyboard.press("g");
  await page.keyboard.press("r");
  await expect(page).toHaveURL(/\/-\/review-requests$/);
  // The bar marks it as the current place.
  await expect(page.getByRole("navigation", { name: "Main" }).locator('a[href="/-/review-requests"]')).toHaveAttribute("aria-current", "page");
  // Typing in a field: the keys are text.
  await page.goto("/-/search");
  const field = page.getByRole("searchbox").or(page.getByRole("textbox")).first();
  await field.click();
  await page.keyboard.type("gn");
  await expect(page).toHaveURL(/\/-\/search/);
  await expect(field).toHaveValue(/gn$/);
  // Listed under ?.
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("?");
  const list = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await expect(list.getByText("Go to your notifications")).toBeVisible();
  await expect(list.getByText("Go to the merge requests")).toBeVisible();
});

// The path line: the levels between the repository and the page's
// heading; on phones only the last one, as a back link.
test("path_line_names_the_levels_above_the_page", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo/merge-requests/1");
  const path = page.getByRole("navigation", { name: "Path" });
  await expect(path.getByRole("link")).toHaveText(["Merge requests"]);
  await tapOrClick(page, path.getByRole("link", { name: "Merge requests" }));
  // toHaveURL would read all of the old page for its message as long as the
  // new one isn't there. With this one, that blocks Firefox for seconds.
  await page.waitForURL(/\/alice\/demo\/merge-requests$/);
  // A list an area opens with has none.
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveCount(0);
  // The file browser's path is the same component, in the code face.
  await page.goto("/alice/demo/blob/main/src/main.rs");
  const files = page.getByRole("navigation", { name: "Path" });
  await expect(files.locator('[aria-current="page"]')).toHaveText("main.rs");
  const narrow = (test.info().project.use.viewport?.width ?? 1280) < 640;
  await expect(files.getByRole("link", { name: "demo", exact: true })).toBeVisible({ visible: !narrow });
  await expect(files.getByRole("link", { name: "src" })).toBeVisible();
  await expectAccessible(page);
});

// Branches pushed lately share one notice; on phones the header's actions
// are icons that keep their names.
test("recent_pushes_share_one_notice_and_header_actions_fit_on_phones", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/alice/demo");
  const notices = page.locator(".notice").filter({ hasText: "You pushed to" });
  await expect(notices).toHaveCount(1);
  const branches = notices.locator("p a");
  if ((await branches.count()) > 1) {
    const menu = notices.locator("details.menu");
    await tapOrClick(page, menu.locator("summary"));
    await expect(menu.getByRole("link")).toHaveCount(await branches.count());
    await expect(menu.getByRole("link").first()).toHaveAttribute("href", /\/compare\?source=/);
  }
  const actions = page.locator(".repo-actions");
  await expect(actions.getByRole("button", { name: /^(Star|Unstar) this repository$/ })).toBeVisible();
  await expect(actions.getByRole("link", { name: "Fork" })).toBeVisible();
  // On a phone the words are hidden, and the actions share the name's row.
  if (test.info().project.use.hasTouch) {
    await expect(actions.locator(".button-label").first()).toHaveCSS("position", "absolute");
    const title = await page.locator(".repo-title").boundingBox();
    const box = await actions.boundingBox();
    expect(Math.abs((box?.y ?? 0) - (title?.y ?? 0))).toBeLessThan(24);
  }
  await expectAccessible(page);
});

// Your work's full lists are tabs beside its overview.
test("your_work_lists_are_tabs_beside_the_overview", async ({ page }) => {
  await signIn(page, USERS.alice);
  await page.goto("/");
  const tabs = page.getByRole("navigation", { name: "Lists", exact: true });
  await expect(tabs.getByRole("link", { name: "Overview" })).toHaveAttribute("aria-current", "page");
  // Review requests left the side menu; the top bar and the tab have it.
  const side = page.locator("#app-sidebar");
  await expect(side.getByRole("link", { name: "Review requests" })).toHaveCount(0);
  await tapOrClick(page, tabs.getByRole("link", { name: "Merge requests" }));
  await expect(page).toHaveURL(/\/-\/merge-requests$/);
  await expect(tabs.getByRole("link", { name: "Merge requests" })).toHaveAttribute("aria-current", "page");
  // All of alice's open merge requests, by readiness, with the bar.
  await expect(page.locator(".readiness-bar")).toBeVisible();
  await expect(page.getByRole("heading", { level: 3, name: /Ready to merge/ })).toBeVisible();
  await expect(page.locator(".item-row").first()).toBeVisible();
  await expectAccessible(page);
  await tapOrClick(page, tabs.getByRole("link", { name: "Issues" }));
  await expect(page.getByRole("heading", { level: 2, name: /^Assigned issues/ })).toBeVisible();
  await tapOrClick(page, tabs.getByRole("link", { name: "Review requests" }));
  await expect(page).toHaveURL(/\/-\/review-requests$/);
  await expectAccessible(page);
});
