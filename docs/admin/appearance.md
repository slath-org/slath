<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Instance logo

Every page shows a logo in its header and as the icon of the browser tab. This
is the Slath logo until a site administrator uploads your own under
**Administration → Appearance**. There's one image for the light theme and one
for the dark theme, and you can upload either or both. Pages use the image for
the theme that the viewer has chosen, or for the theme of their device if they
follow it.

## Uploading

You can upload an SVG, PNG, or WebP file. It can be up to 1 MiB large, unless
you change `limits.logo_max_bytes`. The header has a square space for the logo,
so a square image works best. Images with a different shape are scaled down to
fit into it.

SVG files are stored exactly as you've uploaded them. For this reason, Slath
only accepts files that just draw something. They can contain shapes, paths,
text, gradients, groups, clip paths, and masks, with their presentation
attributes and inline `style`. Slath refuses anything that could run or load
something, and tells you the reason. This includes scripts, event handlers
(`onload`, …), `<style>` sheets, `<foreignObject>`, `<image>`, links,
animation, `href` or `url()` values that point outside the file, and DTDs or
entities. It also refuses markup that belongs to an editor, for example
Inkscape's `inkscape:` attributes. In that case, save the file as **Plain SVG**
in Inkscape, or run it through `svgo`.

PNG and WebP images are converted to PNG and scaled down to at most 512 pixels
on the longer side. Only the pixels are kept, so metadata and anything that was
appended to the file are gone.

Slath serves the logos itself, from `/-/logos/<sha256>.svg` (or `.png`), with a
content security policy that puts them into a sandbox. Pages never load
anything from elsewhere.

## Going back

If you want the Slath logo back, select **Use the Slath logo again**. This
removes both of your images. Like other changes in the administration,
uploading a logo and going back both need a recent sign-in, and you'll find
them in the audit log (`admin.logo.set`, `admin.logo.reset`).

Backups contain the logos, so a restored instance shows the same logo as before.
