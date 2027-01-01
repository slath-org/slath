<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Templates for issues and merge requests

A template is a text that a new issue or merge request starts with. It reminds
people of what you need to know, for example which version they use. Templates
are files in the repository. Only those on the default branch count, so nobody
can bring their own with a fork or a merge request.

## Issues

For each kind of issue, put a Markdown file into the folder
`.slath/issue_templates/`:

```markdown
---
name: Bug report
about: Something doesn't work
title: "[Bug]"
labels: bug
assignees: alice
---
**What happened?**

**What did you expect?**
```

The part between the lines `---` describes the template:

| Key | What it’s for |
|---|---|
| `name` | The name in the list of templates. Every template needs one |
| `about` | A sentence that shows below the name |
| `title` | What the title of the issue starts with |
| `labels`, `assignees` | What the issue gets, as a list or with commas in between |

When somebody chooses **New issue**, they see the templates in the order of
their file names. Start the names with numbers, such as `1-bug.md` and
`2-idea.md`, to choose the order. If there’s only one way to begin, its form
opens at once.

Labels and assignees need write access, also when they come from a template.
For everybody else, only the texts count. Otherwise a stranger could assign
people, or start something that waits for a label.

### Other places to go

Some questions don’t belong into an issue. The file
`.slath/issue_templates/config.yml` adds links to the list, and it can remove
the choice to start with an empty issue:

```yaml
blank_issues_enabled: false
contact_links:
  - name: Report a security problem
    url: SECURITY.md
    about: Not in public, please
  - name: Questions
    url: https://chat.example.org/
```

A `url` can be an address or the path of a file on the default branch. The
setting for empty issues only changes the page. A program can still open any
issue through the API.

## Merge requests

The description of a new merge request starts with the file
`.slath/merge_request_template.md`. It’s plain Markdown, without the part
between `---`. If you open a merge request [with a
push](merge-requests.md#without-naming-a-branch), its description is the
message of the commit instead.

## When something is wrong

If a file has a mistake, Slath leaves it out, and everything else works. At the
top of the page for a new issue or merge request, people who can push see which
file it is, in which line the mistake is, and what’s wrong.

## Coming from another forge

GitHub, Forgejo, and Gitea use the same format for templates in Markdown, so
it’s enough to move the files:

```sh
mkdir -p .slath
git mv .github/ISSUE_TEMPLATE .slath/issue_templates
git mv .github/PULL_REQUEST_TEMPLATE.md .slath/merge_request_template.md
```

Forms, which are `*.yml` files with fields, aren’t supported. Write them as
Markdown.

## For programs

`GET /api/v1/repos/{namespace}/{repo}/templates` returns all templates, the
links, and the text for merge requests, and if you can push, also what’s wrong
with the files. To use a template for a new issue, send its `id` as `template`.
Labels and assignees follow the same rule as in the browser.
