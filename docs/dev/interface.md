<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Working on pages and guides

This guide is for you if you change how Slath looks, or what its documentation
says.

## How pages work

The server renders the pages, from Askama templates in `crates/http/templates`.
In addition, there’s htmx, and some small TypeScript modules in `web/src` for
what can’t be done without a script. Each page has to work without JavaScript.
Run `just web` after you’ve changed something in `web/src`.

If you can do something with HTML or CSS, don’t write a script for it. You can
use every feature that’s Baseline Widely available. If one is newer, the page
also has to work without it, or you load a replacement with `import()` if the
browser needs it. List code by others in `THIRD-PARTY-NOTICES.md`.

If many pages share a large part, make it a template of its own, as
`crates/http/src/ui/frame.rs` does. What a page includes is compiled again for
this page, so this saves time and memory when you build Slath.

### Layout and components

Pages consist of components. The catalog shows all of them, with their variants
and with what they’re for. It’s at `/-/design`, but only in a debug build. If
you need something that a component already does, use the component. If you
change one or add a new one, change its page in the catalog in the same commit.

- The distance between things shows what belongs together. It only comes from
  the layout components in `web/src/components/layout.css`, and there are four
  sizes: `--gap-inside`, `--gap-items`, `--gap-groups`, and `--gap-sections`. A
  component never sets a margin around itself.
- Widths and colors come from tokens, too. You change them in
  `web/src/tokens.json`, and `just tokens` then writes the CSS.

`just guards` checks what can be checked without a browser, for example that no
heading level is left out, that there are no inline styles, and that the
catalog shows every class that a page uses. The browser tests in
`weave.spec.ts` measure the distances. A few old pages don’t follow all rules
yet. They’re listed in `scripts/weave-allowlist.txt` and
`tests/e2e/weave-baseline.json`, and these lists may only get shorter.

[Testing](testing.md#running-part-of-the-browser-tests) says which browser
tests to run.

## Documentation

What you’re reading is in `docs/`, and every server shows it at `/-/docs/`.
Describe a change in the same commit that makes it, and write as you would
explain it to a colleague.

`docs/README.md` is the table of contents. It lists the guides in the order in
which people need them, and the navigation follows it. Add a new page there, or
the build fails. It also fails if a link leads nowhere, so link to other guides
with the path of the file, such as `../user/webhooks.md#events`.

A code block with the language `mermaid` becomes a diagram. Keep it narrow,
because the column is about 740 pixels wide. If you want to look at the result
as files:

```sh
cargo run -p slath -- docs build --out target/docs
```

## Screenshots

The pictures in the guides are in `docs/<section>/images/`. There’s a light and
a dark version of each, and a page shows the one that fits. In the text, you
only name the light one, in a paragraph of its own:
`![What it shows](images/merge-request-light.webp "Caption")`. Describe the
picture for people who can’t see it. If a version is missing, or no page uses a
picture, the build fails.

Don’t edit the pictures by hand. `just docs-screenshots` takes all of them
again within a minute, from a new server with invented people and code.
`tests/e2e/shots/docs.shots.ts` says which part of which page each one shows,
and `tests/docs-shots/` has the data. You need Git, jj (from `just tools`),
Python 3, `cwebp`, and Docker or Podman for this. With `--serve`, the server
keeps running, so you can look around.

Look at each picture in both versions before you commit it. They’re part of the
program, so only show what the guide explains. 50 to 150 KB each is a good
size.
