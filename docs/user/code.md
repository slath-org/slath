<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Browsing code

A repository's **Files** tab shows the default branch; the branch menu
switches to another branch or a tag. Every folder works the same way,
so a large repository with many projects reads like a small one.

## Folders

A folder lists its files and folders with the commit that last changed
each, and when. The commit's title links to the commit. In a large
repository that may take a moment the first time: the column then says
"Computing…" and fills in by itself (or after **Reload** without
scripts). Later visits are instant.

![The folder apps/web of a monorepo: its files and folders with the commit that last changed each and when, the Find file and History buttons, and the folder's README rendered below.](images/folder-light.webp "A folder with its README")

A folder with more than 150 entries lists the first 100 and says how
many there are in all; **Load 100 more** below the list adds the next
ones, and **Find file** reaches any of them directly.

If a folder has a `README.md`, `README.rst`, `README`, `README.txt`, or
`readme.md`, it's shown below the list: Markdown and reStructuredText
rendered, the others as text. With both a `README.md` and a
`README.rst`, the Markdown one is shown. Its relative links and
images work from that folder: `[guide](docs/guide.md)` in
`apps/web/README.md` opens `apps/web/docs/guide.md`.

## Files

A file shows its text with line numbers, highlighted by its language,
as Pygments would highlight it. The language comes from the file's name
(`main.rs`, `Dockerfile`, `CMakeLists.txt`) or, for a script without an
extension, from the interpreter on its `#!` line. Where several
languages share an extension, such as `.pl` for Perl and Prolog or `.m`
for MATLAB and Objective-C, the file's code decides. Every language
Pygments knows is highlighted, from C, Go, Java, Python, Rust, and
TypeScript to Haskell, Elixir, OCaml, Fortran, and VHDL, along with
configuration files (TOML, INI, YAML, Dockerfiles, CMake), templates
(Jinja, Handlebars), shell sessions, and diffs. Where Pygments itself
can't tell two languages apart by their code, Slath picks as Pygments
does.
Files in a language Pygments doesn't know show as plain text. Diffs are
highlighted the same way.

![The Rust file services/api/src/main.rs with line numbers and highlighting, below links to its raw text, blame, history, and permalink.](images/file-light.webp "A file")

## Documents

A Markdown (`.md`, `.markdown`) or reStructuredText (`.rst`, `.rest`)
file opens **Rendered**. **Source** above it shows the text with line
numbers, for line links, **Blame**, and copying; a link to a line of a
document opens its source.

reStructuredText supports the directives and roles of docutils and the
common ones of Sphinx, such as `code-block`, `note`, and `versionadded`,
in one file: references to other documents (`:doc:`, `:ref:`) show as
text, and `include` and `raw` aren't available. Admonitions such as
`.. note::` and `.. warning::` show as notices, and so do Markdown's
alerts (`> [!NOTE]`). Code blocks are highlighted as in the code view:
in Markdown those that name their language (```` ```rust ````), in
reStructuredText `code-block`, `code`, and `sourcecode` (in Python when
they name no language, and in the language their code looks like when
they name `guess`, as in Sphinx). Inline code (``` ``like this`` ```
in reStructuredText, `` `like this` `` in Markdown) shows in the code
font, unhighlighted. A document too large or too complex to render shows
its source with a notice.

### Diagrams

[Mermaid](https://mermaid.js.org/) diagrams in a document are drawn as
pictures: in Markdown a code block of the language `mermaid`
(```` ```mermaid ````), in reStructuredText `code-block:: mermaid` or
the `mermaid` directive of sphinxcontrib-mermaid with the diagram as
its content (a file named after the directive isn't read). Flowcharts,
sequence, class, state, entity-relationship, and Gantt diagrams work,
as do the others Mermaid has, but for diagrams that need the ELK
layout.

- A diagram follows the light or dark theme. A `%%{init}%%` line can't
  change its theme, colors, or fonts.
- Large diagrams scroll inside their box. With scripts, the controls
  above a diagram zoom out and in, and the level menu between them
  fits it into the box (**Fit** shows the level that is) or shows it at
  50 % to 400 %, 100 % being its own size; **Full screen** shows it over
  the page. On the focused diagram, `+` and `-` zoom, `0` fits, `1`
  shows it at 100 %, and Ctrl and the mouse wheel or a pinch zoom too.
- **Diagram source** below the diagram shows its text. Give a diagram
  `accTitle` and `accDescr` to name and describe it for screen readers.
- Links (`click`) don't work in diagrams.
- A diagram that can't be drawn, such as one with a mistake in it, one
  too large, or one past the twentieth in a document, shows as code with
  a note saying why.

Diagrams are drawn only in documents in repositories: issues, merge
requests, and comments show Mermaid as code.

## Finding a file

**Find file** on a folder (or the key `t`) searches the files in that
folder and below by their path. Type parts of the path in any order:
`web test` finds `apps/web/tests/cart.test.ts`. Files whose name
matches come first, then shorter paths. The search never leaves the
folder, so starting it in a project's folder searches only that
project. It shows up to 100 files; add a word to narrow it down. Results follow
as you type; ↓ moves into them, and Enter opens the first.

## Searching in files

**In files**, beside the names on the same page, finds lines in the files
of the folder and below, on the branch, tag, or commit that you're looking
at. It looks for exactly what you type, so `stop(now)` needs no escaping.
**Whole words** leaves out longer words, and **Regular expression** takes
the [syntax of Rust's `regex`](https://docs.rs/regex/latest/regex/#syntax),
which has no look-around and no back-references. Upper and lower case are
the same until you type an upper-case letter; **Match case** always tells
them apart.

Each line links to its place in the searched commit, so the link stays
right when the branch moves on. The page shows the first 100 lines that
match, each with the one before and after it. Files that aren't text are left
out, and so are very large ones, which the page counts. A regular expression
isn't tried on lines over 16 KiB, such as those of minified scripts; the page
counts them, too. If a search ends early, because the repository is huge, the
page says how far it came: start it in a folder then.

Nobody else learns what you searched for: Slath keeps neither the question
nor the results, also not in its logs.

Programs use [the API](../api/openapi.json) (`GET
/api/v1/repos/{owner}/{repo}/search/code`) or, as agents, the tool
[`search_code`](mcp.md#tools). They can also ask for the lines around each
match and search only the files of a [project](projects.md).

## History and blame

**History** on a folder lists the commits that changed something in it;
on a file, those that changed the file. **Blame** shows, for each line
of a file, the commit that last changed it. Both stay fast in large
repositories, because Slath keeps an index of which paths each commit
changes.

![The history of the branch main: seven commits by three people, newest first, each with its title, author, and when.](images/history-light.webp "A branch's history")

## Cloning part of a large repository

You don't need all of a large repository's history and files to work
on one part of it. Git can leave out file contents until they're needed
and check out only some folders:

```sh
git clone --filter=blob:none --sparse https://slath.example/acme/mono.git
cd mono
git sparse-checkout set apps/web
```

Slath serves `--filter=blob:none`, `--filter=blob:limit=<size>`, and
`--filter=tree:0`. jj has no partial clone, but it can clone only
recent history and limit its working copy to some folders:

```sh
jj git clone --depth 50 https://slath.example/acme/mono.git
cd mono
jj sparse set --clear --add apps/web
```
