# Templates for issues and merge requests

A template is a text that a new issue or merge request starts from, so that
people don't forget what you need to know. Templates are files in the
repository. Only those on the **default branch** count, for everybody and for
every target branch: nobody can bring their own with a fork or a merge
request.

## Issues

Put Markdown files into `.slath/issue_templates/`, one for each kind of
issue:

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

| Key | |
|---|---|
| `name` | what the list calls it; required |
| `about` | a sentence below the name |
| `title` | what the title starts with |
| `labels`, `assignees` | a list, or names with commas between them |

**New issue** then shows the templates in the order of their file names, so
`1-bug.md` comes before `2-idea.md`. With only one way to begin, its form
opens at once.

Labels and assignees are set if the author of the issue could set them, too:
that takes write access. For everyone else, only the texts count. So
nobody outside your project can assign people, or start something that waits
for a label.

### Other places to go

`.slath/issue_templates/config.yml` adds links to the list, and can turn off
blank issues:

```yaml
blank_issues_enabled: false
contact_links:
  - name: Report a security problem
    url: SECURITY.md
    about: Not in public, please
  - name: Questions
    url: https://chat.example.org/
```

A `url` is an address, or the path of a file on the default branch. Turning
off blank issues only changes the page; the API takes any issue.

## Merge requests

`.slath/merge_request_template.md` is what the description of a new merge
request starts with. It's plain Markdown, without keys. A merge request that
you open [by pushing](merge-requests.md#without-naming-a-branch) has the
message of its commit instead.

## When something is wrong

A file with a mistake is left out, and the page works without it. People who
can push see which file it is, in which line, and why, at the top of **New
issue** or of the page for a new merge request.

## Coming from another forge

The format is the one that GitHub, Forgejo, and Gitea use for Markdown
templates. Rename the folder:

```sh
git mv .github/ISSUE_TEMPLATE .slath/issue_templates
git mv .github/PULL_REQUEST_TEMPLATE.md .slath/merge_request_template.md
```

Issue forms (`*.yml` files with fields) aren't supported. Write them as
Markdown.

## For programs

`GET /api/v1/repos/{namespace}/{repo}/templates` has everything in one answer:
the templates, the links, the one for merge requests, and what's wrong with
the files if you can push. When you open an issue, `template` with the `id` of
one sets its labels and assignees by the same rule.
