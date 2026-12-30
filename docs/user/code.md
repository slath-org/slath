<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: AGPL-3.0-or-later
-->

# Browsing code

You don't have to clone a repository to look around in it. **Code** in the side
menu starts with the files of the default branch, and the menu above them
switches to another branch or a tag. Every folder works like the first page, so
you can treat a part of a large repository as if it were a small one.

## Folders

Next to each file and folder, you see the commit that last changed it, and
when. Its title leads to the commit. In a large repository, this can take a
moment when you open a folder for the first time. The column then says
"Computing…" and fills in by itself (without scripts, choose **Reload**). After
that, it's there at once.

![The folder apps/web of a monorepo: its files and folders with the commit that last changed each and when, the Find file and History buttons, and the folder's README rendered below.](images/folder-light.webp "A folder with its README")

If a folder has more than 150 entries, you see the first 100 and how many there
are in all. **Load 100 more** below the list adds the next ones, and with [Find
file](#finding-a-file) you get to any of them directly.

If the folder has a README, it's shown below the list. Slath takes `README.md`,
`README.rst`, `README`, `README.txt`, or `readme.md`, and prefers the first of
these that exists. Links and pictures in it start from the folder it's in:
`[guide](docs/guide.md)` in `apps/web/README.md` opens
`apps/web/docs/guide.md`.

## Files

A file shows with line numbers and colored by its language. If you select the
number of a line, the address in your browser points to this line, so you can
send it to somebody.

![The Rust file services/api/src/main.rs with line numbers and highlighting, below links to its raw text, blame, history, and permalink.](images/file-light.webp "A file")

Slath tells the language from the file's name, such as `main.rs` or
`Dockerfile`, or from the first line of a script (`#!`). If several languages
use the same ending, such as `.m` for MATLAB and Objective-C, it looks at the
code. It knows all languages that [Pygments](https://pygments.org/languages/)
knows and colors them the same way. Files in other languages show as plain
text. Diffs have the same colors.

## Documents

Markdown files (`.md`, `.markdown`) and reStructuredText files (`.rst`,
`.rest`) open the way they're meant to be read. **Source** above the document
shows the text with line numbers, for example to link to a line or to see who
wrote it. If somebody sends you a link to a line of a document, it opens the
source.

Code blocks are colored if they name their language, and Markdown's alerts
(`> [!NOTE]`) show as notices ([Writing
texts](writing.md#notices-code-and-lists) has more). For reStructuredText,
Slath knows the directives and roles of docutils and the usual ones of Sphinx,
such as `code-block`, `note`, and `versionadded`. Because it looks at one file
at a time, references to other documents (`:doc:`, `:ref:`) show as text, and
`include` and `raw` don't work. A code block in `sourcecode`, `code`, or
`code-block` that names no language counts as Python, as in Sphinx, and with
`guess`, Slath looks at the code.

If a document is too large or too complex, you see its source and a note.

### Diagrams

Slath draws [Mermaid](https://mermaid.js.org/) diagrams in documents. In
Markdown, that's a code block with the language `mermaid`, and in
reStructuredText `code-block:: mermaid` or the directive `mermaid`. All kinds
of diagrams work, except for those that need the ELK layout. Issues, merge
requests, and comments don't draw diagrams; there, you see the code.

The buttons above a diagram make it larger or smaller, fit it into the page, or
show it on the full screen. If the diagram has the focus, you can also use `+`
and `-`, `0` to fit it, `1` for its own size, and Ctrl with the mouse wheel.
**Diagram source** below it shows the text it's made from.

A few things are good to know when you write one:

- It follows the light or dark theme of whoever looks at it. A line with
  `%%{init}%%` can't change its colors or fonts.
- Give it a name with `accTitle` and a description with `accDescr`, so that
  people who can't see it know what it shows.
- Links with `click` don't work.
- If it has a mistake or is too large, it shows as code with a note that says
  why. The same happens after the twentieth diagram of a document.

## Finding a file

If you know a part of the name, choose **Find file** or press `t`. Type words
in any order: `web test` finds `apps/web/tests/cart.test.ts`. The results
follow as you type, the ones whose name matches first. ↓ takes you into the
list, and Enter opens the first one.

The search only looks in the folder where you started it and below, so in a
project's folder you only find files of this project. It shows up to 100 files.
If that's too many, add a word.

## Searching in files

On the same page, **In files** searches the text of the files. It also starts
in the folder you came from, and on the branch, tag, or commit you were looking
at. What you type is taken literally, so you can look for `stop(now)` as it is.
Upper and lower case only matter once you type an upper-case letter. Three
options change that:

- **Match case** always distinguishes between upper and lower case.
- **Whole words** leaves out longer words that contain yours.
- **Regular expression** takes the [syntax of Rust's
  `regex`](https://docs.rs/regex/latest/regex/#syntax). It has no look-around
  and no back-references.

You see the first 100 lines that match, with the one before and after each. A
link to a result leads to the commit that was searched, so it still fits when
the branch has moved on. The search leaves out files that aren't text and those
that are very large, and a regular expression isn't tried on lines over 16 KiB,
such as those of minified scripts. The page tells you how many it left out. In
a huge repository, a search can also end early. The page then says how far it
came, and you can start again in a folder.

Nobody else learns what you've searched for. Slath doesn't store the question
or the results, and they don't appear in its logs.

Programs use [the API](../api/openapi.json)
(`GET /api/v1/repos/{owner}/{repo}/search/code`), and agents the tool
[`search_code`](mcp.md#tools). They can ask for more lines around each result
and search only the files of a [project](projects.md).

## History and blame

**History** lists the commits that changed a file or anything in a folder.
**Blame** shows next to each line of a file which commit last changed it, so
you can find out why it's there. Both are fast in large repositories, too,
because Slath keeps an index of the paths that each commit changes.

![The history of the branch main: seven commits by three people, newest first, each with its title, author, and when.](images/history-light.webp "A branch's history")

## Cloning part of a large repository

To work on one part of a large repository, you don't need all its files. With
Git, you can clone without the contents, which Git then fetches when it needs
them, and check out only some folders:

```sh
git clone --filter=blob:none --sparse https://slath.example/acme/mono.git
cd mono
git sparse-checkout set apps/web
```

`--filter=blob:limit=<size>` only leaves out large files, and `--filter=tree:0`
also leaves out the lists of files, which makes a clone even smaller but the
history slower.

jj can't do this yet. It can clone only the recent history, and you can limit
your working copy to some folders:

```sh
jj git clone --depth 50 https://slath.example/acme/mono.git
cd mono
jj sparse set --clear --add apps/web
```
