# Changelog

All notable changes to Slath are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Before 1.0.0, minor versions may contain breaking changes.

## [Unreleased]

## [0.5.0] - 2027-01-02

CI that runs on your own machines and reads the workflow syntax of GitHub Actions, a merge queue, releases with notes and files, private reports of security problems, and search in files and merge requests. Four changes may need something from you; see `docs/admin/upgrading.md` before upgrading.

### Security

- Merge when ready merges only the commit you saw when you turned it on; one that someone pushed at the same moment could be merged, too.
- Files that can make an agent or editor run something, such as `.claude/`, `.mcp.json`, and `.vscode/`, are sensitive paths: bots can’t push them.
- The Check out menu of a merge request warns when it changes such files, before you open them in an agent or editor.
- The audit log of an organization no longer shows its owners the IP addresses of others. Administrators of the server still see them.
- A link, an API request, or a mention with a commit ID always means that commit, also when a branch or tag has the same name.
- New branches and tags can’t be named like a full commit ID; existing ones can still be moved and deleted.
- Imports leave out branches named `mr/…`: Slath uses these names for merge requests, which could overwrite an imported branch unnoticed.
- A fork that’s locked because its owner can’t read the original anymore no longer shows up in lists and searches; its pages were hidden already.
- Updates ammonia to 4.2.9 for RUSTSEC-2026-0716 and RUSTSEC-2026-0756. Slath wasn’t affected by either of them.

### Added

- Slath runs CI: workflows in the syntax of GitHub Actions start with a push, a merge request, on a schedule, or by hand, and each job reports a check.
- CI is off until an administrator switches it on (`[ci] enabled = true`) and adds a runner; the documentation shows how.
- Jobs run on machines of your own with `slath-runner`, one program for Linux and Macs: in containers with Podman or Docker, or on the machine itself.
- A runner can share the machine with Slath. It then only gets code of people with write access, in containers, and `slath-runner doctor` checks that its user can’t get at Slath.
- The page of a run shows which job needs which, how long each waited and ran, and logs while they’re written. Failed jobs can run again without a new commit.
- Code from people who can’t write to a repository runs in CI only after an approval, which gives it no secrets.
- CI jobs can keep files for people and later jobs, cache what they download, and use secrets and variables of the repository or organization.
- Workflows take actions from mirrors on your own server, which `slath admin actions-mirror sync` fills, so jobs work without the internet.
- CI jobs can sign in to other services without a stored password (`id-token: write`); what they show has the same form as on GitHub.
- A CI job of an outside contribution that needs a trusted machine says so, and after a review you can run it as trusted: “Run trusted” on its page.
- `slath ci lint` checks CI workflows without a server and shows each problem in its line.
- `slath ci lint --fix` moves expressions such as `${{ github.head_ref }}` out of scripts and into variables, so they can’t run as code.
- `slath ci plan` shows which CI jobs a push or merge request would run, and what changes in the workflows, before it happens.
- `slath ci run` runs CI jobs in containers on your own machine, with what you haven’t committed yet, and without asking the server.
- `slath ci run --may-build-images` lets jobs build container images with Buildah, without a privileged container.
- `slath ci pin` replaces the tags of actions in workflows with the commits they point to.
- A merge request that changes CI workflows shows what: jobs, permissions, secrets, runners, and triggers, before and after; also in the API and MCP.
- The API checks workflow files with `POST …/ci/lint`; `[ci.script_inputs]` names more action inputs that can’t contain expressions.
- CI workflows can ask which projects and path classes a change touches (`slath.affected`), without fetching the history.
- A build tool can report which of its targets a commit affects with its check; the merge request shows them there.
- Checks can report `skipped` or `neutral`, and a branch rule can accept that a required check was skipped: `ci/web or skipped`.
- Settings show what each runner does, how long jobs wait for one, and which jobs none can take.
- Metrics say how many CI jobs wait for a runner and for how long the oldest one has waited.
- A merge queue lands changes one after the other, each tested as the commit the branch will point to; nobody has to update branches anymore.
- A merge queue can have lanes: changes to different projects of a repository are tested and land independently of each other.
- When many changes wait, a merge queue can test several as one commit. If they fail, smaller parts find the cause, and only that change leaves.
- The ledger of a merge request says which commit its merge queue tested, and what else landed before it.
- Webhooks can send `merge_queue`, so that other CI systems test what the queue would land.
- What landed with less than the full review stays on a list until a second person has looked at it, who can also revert it from there.
- Branch protection shows for each review tier how much of what landed was later reverted or soon changed again; also in the API.
- A check can propose a review tier: Slath records it, never applies it, and shows how the changes with that proposal turned out.
- Organizations can set after how many days a merge request counts as stalled, for all their repositories that don’t set it themselves.
- An agent can run as a CI job and claim its bot’s work orders without a stored token: add the workflow on the bot’s page.
- What bots push can run CI without an approval and without secrets, on runners that are there for one job. An admin of the repository switches it on.
- With `fails-without-change` in a job, Slath runs it again without the merge request’s change and says whether its tests fail there.
- A work order limits how long CI works for it (`max_ci_minutes`, 500 by default). Its page shows how much is used.
- Agents can wait for a change instead of polling: `wait` on the iteration endpoint and on a work order’s state, through the API and MCP.
- The agent sandbox has an example of an agent that evaluates its own merge request, reports what it finds, and fixes it until CI passes.
- Releases have pages: prepare notes and files for a tag, then publish them. The front page of a repository shows the latest release.
- Files of releases have addresses that never lead to another file. `releases/feed.json` lists the releases for programs that look for updates.
- Releases through the API: prepare a tag’s notes and files as a draft, then publish them for good. Bots and CI jobs can prepare one, too.
- The documentation shows how a workflow publishes a release when you push a tag, without a stored token.
- Issues can start from templates in `.slath/issue_templates/`, in the format of GitHub and Forgejo, with labels and assignees.
- The template for merge requests always comes from the default branch, not from the target branch.
- `/api/v1/repos/{ns}/{repo}/templates` tells programs which templates a repository has for issues and merge requests.
- People can report security problems in private: only the maintainers and those they add see it. Turn it on in the repository’s settings.
- A solved private report can be published as an issue, with its comments, files, and history.
- Private reports have an API and a token scope of their own, `reports:write`, so agents with other tokens never read them.
- A repository can have a member look at merge requests from outside first: until then, nobody is asked, nobody is notified, and CI doesn’t start.
- A repository can limit how many merge requests one person from outside has open, or take them from members and trusted contributors only.
- Members can close a merge request with a reason, such as spam or a duplicate; its author reads it, and only a member can reopen it.
- You can block accounts, and organizations can, too: they can only read in your repositories, and you hear nothing from them.
- On servers where anybody can make an account, people can report spam and abuse to the administrators, who get a list of what was reported.
- Administrators can hide everything a suspended account has written, and show it again later.
- Accounts that strangers have made lately can open only so many issues, merge requests, comments, and repositories a day (`limits.new_account_*`).
- Search in the files of a repository at any branch, tag, or commit, by text or regular expression: on a page, through the API, and as the MCP tool `search_code`.
- Search finds merge requests by title, description, and comments: on the search page, through the API, and as the MCP tool `search_merge_requests`.
- The API says which commit a merge request landed as (`merged_oid`), also in the answer to a merge.
- Your work shows new accounts how to start: create a repository or import one.
- Administrators can turn off the issues of a repository under Settings → General, and turn them on again. The issues are kept.
- Administrators can show links under every page, such as an imprint or a privacy policy, with `ui.footer_links`.
- `/robots.txt` lets search engines read repositories, issues, and releases, and keeps crawlers out of old versions, blame, and archives; `server.robots_file` replaces it.
- `slath upgrade --check` also checks whether there’s enough disk space for the backup.
- `slath config check` also checks the files with the password for mail and with the secrets for single sign-on.
- JSON Schemas describe the output of all commands with `--output json`, now also of `upgrade`, `backup`, `fsck`, `migrate`, `setup`, `config`, and `version`.
- Releases and the image have the license texts of all Rust crates in the binaries, and the image has that of its Git.
- The documentation shows how to bring workflows from GitHub: what to change, and which commands do it for you.
- The documentation lists the workflow syntax Slath reads, and why the rest of GitHub’s isn’t supported.
- The documentation compares Slath’s CI with GitHub Actions and other systems, and explains why Slath has its own runner.
- The documentation explains how to monitor Slath: health checks, metrics, logs, and the audit log.
- The documentation lists all settings with their defaults on one page.
- A page in the documentation lists all commands of the `slath` program and says where you can read more.
- The user guide has pages on connecting Git, repositories and roles, issues, writing texts, notifications, and protecting branches and tags.
- The long guides on agents and merge requests are now several shorter ones, for example on work orders, reviewing, merging, checks, and review tiers.

### Changed

- Push protection no longer stops a push for passwords of local development setups, such as `postgres://postgres:postgres@localhost`.
- The documentation and the interface use typographic quotes and apostrophes, and code keeps the straight ones.
- The API’s lists of issues and merge requests answer an unknown `state` or `sort` with 422 instead of the list of open entries.
- The API needs `expected_head_oid` to turn on merge when ready, as for merging; without it, the answer is `422`.
- The container image contains Git 2.98.0. Other installations can keep Git 2.56.1 or newer.
- The page of an empty repository starts a new one with `git clone`, which also works with Git 3.0, where `git init` makes SHA-256 repositories.
- The audit log shows names with links instead of IDs, and details without the notation of JSON.
- The cells of a table’s row start on the same line of text, and opening details in one of them no longer moves the others.
- The first push to a new repository sets its default branch if the branch has another name, such as `master`.
- `slath admin apply` refuses to run as root if the data directory belongs to another user. Before, it left files that the server couldn’t read.
- Labels, milestones, and attachments also work when a repository’s issues are turned off, because merge requests and releases use them.
- The log has no entries for successful health checks anymore, and none for each table that exists already when Slath is updated.
- The logs of Slath and its runners only have color codes in a terminal, no longer in files, in the journal, or in `docker logs`.
- The agent sandbox has CI switched on.

### Fixed

- The name suggested for a fork is always free; after 99 forks with the same name, there’s no suggestion.
- When you push the merge of a branch and delete the branch right after, the merge request keeps the branch’s last version, even if recording it during the push failed.
- If handling a push is repeated after an error, merge requests no longer note twice that a change has possibly landed.
- With Docker and Podman, a few attempts with an unknown SSH key no longer lock out everybody whose connections arrive with the same address.
- If one of a repository’s settings for merge requests is refused, none of them is saved, and the page shows what you entered.
- A request to the API that changes several settings of a repository saves none of them if one is refused.
- A search for a phrase also works with curly quotes, which phones type by themselves.
- If you sign in through a provider and have no password, you confirm sensitive actions by signing in again. Until now, Slath asked for a password.
- If two administrators remove each other’s rights at the same moment, one of them remains an administrator.
- The last owner of an organization who can sign in can’t leave it anymore when all other owners are suspended.
- The API reference shows code in its summaries as code, not with backticks around it.
- The guide for installing without containers asked for a newer system than necessary: Ubuntu 24.04 and RHEL 10 are enough for the program `slath`.
- Large pushes over HTTPS no longer hang when nginx is in front of Slath.
- `slath backup restore` and `slath doctor` tell you if the master key that your stored secrets need is missing.
- A push over HTTPS that takes longer than `limits.git_transport_idle_timeout` to upload is no longer cut off while data still arrives.
- The name of a deleted repository is free again right away; for a week, a new one couldn’t have it.
- An archived fork is still archived after its owner has lost and regained access to the original; it became writable.
- A fork whose owner doesn’t get access back is deleted completely; its entry stayed and could be unlocked later, without any contents.
- Names with an ampersand or apostrophe show as they are in menus and hints, such as a saved view’s; they showed as `&#38;`.
- Saving an organization’s settings stays on the settings page, which says that they’re saved; it led to the organization’s repositories.
- “Older entries” in the audit log leads to older entries again; it showed the first page once more.
- The history of a file with a name such as `[id].tsx` shows only its own commits, and no longer those of files that match the name as a pattern.
- The Compose archive of a release now also has the example scripts of the agent sandbox, which the guides describe.
- Saving a webhook’s form keeps its work order events, and payloads without text say which work order they are about.
- When the server can’t check a password, for example for lack of memory, it says so instead of calling the password wrong.
- Checkboxes and radio buttons in forms line up with their labels.
- The API accepts an empty request that names a JSON type where the body is optional; it answered `400`.
- `slath --help` describes `upgrade` again; its description stood at `docs`.
- Opening a very large file, its blame, or a large diff no longer delays the answers to other people’s requests.
- A push whose checks take longer than 5 seconds, such as the first push of a large repository, is no longer refused.
- The default branch can only be set to a branch that exists; before, a typo left the repository’s pages without files.
- File pages and file requests stay fast in repositories with tens of thousands of branches.
- The `Link` header of the API’s lists keeps the filters of the request; the next page used to list everything.
- The API accepts the word `Bearer` in any case, as HTTP says; it answered `401` to `bearer`.
- Each check of a commit or merge request keeps its icon beside its name, also if its text is long.
- Text in backticks shows as code in the descriptions of checks.
- The API says which member of a request is missing, unknown, or of the wrong type; before, it often answered only “Validation failed”.
- On phones, values in tables such as the rules of branch protection stay together beside their label instead of breaking apart.
- On phones less than 390 pixels wide, pages no longer move sideways: the bar at the top fits, and so does the full ID of a commit.
- Forms that open in place, such as “Limits and review” of a work order, no longer show their labels in the pale color of hints.
- Long commands to copy no longer show parts of letters beside the copy button.
- “Sign in” on the sign-in page no longer makes the address longer with every click, which led search engines into an endless number of pages.
- The branch menu above files is part of its line again; browsers took it out, since it was inside a paragraph.
- Switching to a branch without the file one looks at says so and offers the nearest folder and the branch menu, instead of “Page not found”.
- Counts of one no longer come with a plural, such as “1 comments” in lists or “1 secret(s) found” after a push.
- A merge request that a push has merged is no longer closed instead if its branch is deleted right afterwards while the server is busy.
- Two updates of the same branch or merge request at the same moment wait for each other; on slow disks, one of them could fail.
- Merging while somebody pushes to the same merge request no longer fails with an internal error after the branch has already moved.
- A merged merge request no longer shows a commit that was pushed during the merge and isn’t part of it.
- A merge request takes new versions again after recording one has failed halfway, for example because the server stopped.
- Blame and the review after landing also show every commit with Git 2.98, which skips those that a file `.git-blame-ignore-revs` lists.
- An edit pushed to a fork’s merge request (`mr/…`) is no longer reported as lost when it has arrived; if it hasn’t, the message gives the right reason.
- An organization’s audit log contains everything about its repositories from now on, such as branch protection and secrets; before, some was missing.
- An organization’s audit log is in its side menu now. Owners had to know its address before, and it showed the menu of the administration.
- Deleting an account no longer asks for repositories to be transferred, which isn’t possible.
- A push with a token that can’t push says so and names the scope it needs, and the page for new tokens preselects it.
- Amended commits of one to three lines are recognized as the same change if part of their content is still there.
- If `slath admin apply` stops with an error, it still prints the passwords and tokens that it has made.
- If the checks before `slath upgrade --output json` fail, it prints one JSON document instead of two.
- All settings in the section `[storage]` are optional now, as the documentation says.

## [0.4.1] - 2026-12-22

Security fixes for sign-in, approvals, private forks, and pages that could be made slow or huge, and pushes that are on disk before Slath confirms them. Some approvals of open merge requests may become stale; see `docs/admin/upgrading.md` before upgrading.

### Security

- Second-factor codes are limited to 10 wrong ones per 15 minutes even for someone who has the password; signing in with it reset the count.
- Passwords, second-factor codes, and registrations sent at the same moment can no longer pass their limits together.
- Approvals no longer carry over to a version that changes only whitespace or puts the same lines in another place; they stay over plain rebases by Git, jj, or Update branch.
- A private fork stops feeding a public merge request when whoever agreed to publish its commits loses access; someone who can push to it can agree again.
- A fork made less visible than the original after its merge request was opened publishes no new commits until someone who can push to it agrees.
- Deeply nested Markdown quotes no longer hold up the server: nesting and the size of the HTML are limited, and rendering no longer blocks other requests.
- The editor’s preview (`/-/ui/markdown/preview`) needs a signed-in person.
- Lists of files, branches, tags, and commits cut commit subjects and author names after 1 KB; one commit with a huge subject could make such a page many megabytes large.
- The source and blame views of files with very many lines show the first ones and say how many there are; a 1 MB file could make a page of over 100 MB.
- A commit whose header repeats `parent` or `author` lines after the committer shows the parents, changes, and author that Git sees.

### Added

- Backups and restores keep repositories that use Git’s reftable ref format, with every ref; such a backup needs this release or newer to restore.
- The documentation draws Mermaid diagrams as pictures for the light and the dark theme, in every installation and on slath.org.
- A contributor guide explains Slath’s architecture: its processes, where data lives, what a push does, how merge requests follow Git and jj changes, and how Slath compares with JJ Server.
- The documentation shows screenshots of the pages it describes, in the light or the dark version to match your color scheme.
- More diagrams in the user guides: the states of a merge request, merge when ready, stacks, forks, webhooks, bots, work orders, MCP, and projects.
- More diagrams in the administration guides: what each system user runs, sign-in with OpenID Connect, restores, upgrades, push and branch protection, and the master key.
- A new page, Evaluating Slath, says what Slath is for, how to try it in a sandbox, and what it doesn’t do yet.
- `just docs-screenshots` takes the documentation’s screenshots again from a fresh instance with made-up sample data.

### Changed

- New repositories and forks always use SHA-1 object IDs and the files ref format, also with a Git whose defaults are SHA-256 and reftable, as Git 3.0’s will be.
- Tables in the documentation keep their words whole on narrow screens and scroll sideways instead.
- The documentation lists its pages in reading order, from evaluating and installing Slath to setting it up and using it, instead of by title; Next follows the same order.

### Fixed

- A commit pushed to the target branch no longer counts as a landed change when it differs in whitespace or has the lines in another place.
- Comparing two versions after a rebase says when their patches read the same but the lines are in another place.
- The last way to sign in can’t be removed: an account without a password keeps its last sign-in provider or passkey until its owner sets one.
- A server’s only administrator can’t delete their own account anymore; `slath admin delete-user` still can, and warns.
- Slath confirms a push or merge only when every object and branch is synced to disk, so a power cut doesn’t lose it. A push takes about 13 ms longer on a fast solid-state disk.
- `slath admin rotate-key` no longer retires the old master key while a queued email or import still needs it; it says how many wait.
- The upgrade guide names the binary the install guide puts in place (`/usr/local/bin/slath`) instead of `/usr/bin/slath`.

## [0.4.0] - 2026-12-20

Stacks reviewed and landed change by change with Git and jj, work orders and MCP for agents, review that scales with facts, tiers, and owners, and monorepo projects. Updates from 0.3.0.

### Added

- Your work has tabs with the full lists: review requests, your merge requests by readiness, and your assigned issues, paged.
- The API lists your merge requests (as author or reviewer) and assigned issues across repositories under `/api/v1/user/`.
- Signed-in people start on Your work: review requests, their open merge requests, and assigned issues, each with a readiness bar.
- Your work lists your starred and recently opened repositories.
- Star repositories to find them again; stars are private, and the API lists and changes them under `/api/v1/user/starred`.
- Tag rules say who may create, move, or delete tags matching a pattern (`v*`, `web@*`), by role or team, and can make them immutable.
- Tag rules hold for `git push` and `jj git push` alike, and a rejected push names the rule.
- The Tags page and API filter tags by the start of their name and by project (`web@1.2.0`, `web-v1.2.0`, `apps/web/v1.2.0`).
- Each change in a diff names the function it’s in (Rust, Python methods, Go, Java, C++, and more), also in plain-text diffs.
- A repository’s `.gitattributes` on its default branch chooses the function rules for its files; a merge request’s own changes to it count once merged.
- Mermaid diagrams in Markdown and reStructuredText documents in repositories are drawn as pictures that follow the light or dark theme.
- Large diagrams can be zoomed with buttons, keys, Ctrl and the mouse wheel, or a pinch, and shown full screen; their source stays one click away.
- A diagram’s zoom menu fits it or shows it at 50 % to 400 %; `1` shows it at its own size.
- A diagram that can’t be drawn shows as code with a note saying why; `[limits]` sets its size, how many a document draws, and their time.
- The readiness card shows whom a merge request waits on and for how long, with a bar against the reminder time; the API returns it as `waiting_on`.
- Reviewers who haven’t answered, and authors, get one reminder at each of a repository’s ages (2 and 7 days unless changed under Settings).
- A work order with a path scope gets only the instruction files on the way to its scope, root first.
- Work orders offer Git and jj sparse-checkout commands that check out only their scope.
- A work order lists the files of its scope (`…/work-orders/{n}/tree`, MCP, and the iteration with `scope_tree=true`).
- Markdown code blocks that name their language (```` ```rust ````) are highlighted as in the code view, in comments, issues, READMEs, and documents.
- reStructuredText code blocks (`code-block`, `code`, `sourcecode`) are highlighted as in the code view.
- Markdown and reStructuredText files open rendered in the file view, with their source one tab away; `README.rst` renders in its folder.
- Markdown alerts (`> [!NOTE]`, `[!WARNING]`, and the others) and reStructuredText admonitions show as notices.
- Find file (or `t`) searches a folder and below by path as you type; long folders list 100 entries at first, with Load more and the total.
- Folders show the commit that last changed each file and folder, and when; slow ones fill in by themselves.
- Every folder shows its own README, with relative links and images that work from that folder.
- `slath doctor` warns about repositories whose maintenance failed or left many packs or loose objects; metrics show maintenance results.
- A required check can apply to some projects, path classes, or globs (`ci/web when web, docs/**`); elsewhere it isn’t required.
- The merge box folds the required checks that don’t apply to a merge request into one row that says why for each.
- People can watch a project of a repository to hear of merge requests touching it and issues naming it.
- A project’s page shows its open merge requests as a bar by readiness, the first of them, and its open issues.
- The Projects tab shows each project’s open merge requests as a small bar by readiness and its number of open issues.
- An issue can name a project of its repository: it starts with the project’s labels, and issue lists filter by project.
- Merge request lists filter by project, in the web list’s filters and with `project=` in the API.
- The Facts panel and the facts API list the projects a merge request or change touches, each linking to its page.
- A repository with projects has a Projects tab; each project’s page shows its folder, owners, recent commits, and README.
- Repositories have projects: folders named in `.slath/projects.toml` or detected from Cargo, pnpm, uv, and Go workspaces, listed with their problems by `GET …/projects`.
- A path class in `.slath/paths.toml` can have a `description` of what to check in its files; the Facts panel and the Path classes page show it with the class.
- Agents get the descriptions of the path classes their merge request or work order touches with their instructions, in the iteration and the state reads.
- Bazel’s `MODULE.bazel`, `MODULE.bazel.lock`, and `WORKSPACE` files count as dependency files in facts and the `dependencies` path class.
- Settings → Owners shows owner files with their errors and warnings, folders without owners, owners who can’t approve, and who approved changes there recently.
- A merge request that changes owner files shows their problems as a fact; where owners are required, errors block the merge.
- Owner files can be proposed from a `CODEOWNERS` file: Slath opens a merge request with the converted files and a report of what doesn’t convert exactly.
- The person accountable for a bot’s merge request can record that they reviewed the bot’s work; review tiers can ask for it with `needs accountable review`.
- Under the one-maintainer policy, a merge request that adds hidden characters needs the maintainer to have viewed every file.
- Opening a merge request, and each revision that touches a new area, asks the area’s owners to review.
- Branch protection can require the owners of every area a merge request touches, from `OWNERS.toml` files on the default branch, with an optional team that may approve for any owner.
- The merge box lists each touched area with its owners and whether it’s approved; review tiers can ask for owners with `needs owners`.
- `OWNERS.toml` files in any folder are sensitive paths, and the built-in path class `owners` holds them in place of `.slath/REVIEWERS`.
- Branch protection can define review tiers: each change of a merge request needs the approvals, checks, and viewed files of the first tier its diff matches.
- A review tier that needs no approvals lets changes merge without human review, never for sensitive paths, files outside a work order’s scope, or hidden characters; only people can save one.
- Every merge records its review tier and whether it had independent approvals, the accountable person’s review, or no human review.
- The agent sandbox has a helper that claims a work order and keeps its task token for MCP clients, Git, and jj; its agent helpers are Apache-2.0.
- The MCP guide has recipes for Claude Code and Codex on work orders, and says how an agent finds out what an instance supports.
- The agent sandbox adds a bot that works only through work orders, and a token for ada to open issues and delegate them from a shell.
- A scripted MCP client in the agent sandbox carries a work order through without a model, to check an agent setup.
- The brief form attaches screenshots to an item by file choice, paste, or drop.
- The change’s page shows the images of brief items, an effect’s Before and After side by side; a carried item links to the version with its images.
- Comparing two versions’ briefs lists images added and removed per item.
- Brief items can show screenshots by API and MCP: still images the author uploaded, each with a text alternative, and for effects before or after.
- Repository settings say who may show images in briefs: everyone (the default), people only, or nobody (`claim_media`).
- `GET /api/v1/repos/{ns}/{repo}/attachments/{id}` serves an attachment to tokens; a work order’s task token gets 404 for images from below its content trust.
- People can delete their own account from the end of Settings → Profile; a page lists what it blocks on and what it changes before confirming.
- Administrators delete accounts with `slath admin delete-user`; deleting stops the person’s bots and ends the work orders they delegated.
- People who can push can propose an edit of an agent instruction file from a review thread; Slath commits it on a new branch and opens a merge request.
- Review threads offer Propose instruction change to people who can push, and show the open merge request it led to.
- A file’s commit history marks commits of a proposed instruction change with the review thread they came from, for those who can read it.
- The state reads of work orders and merge requests take `max_bytes` too; their `omitted` names each cut kind with its merge request.
- The iteration endpoint takes `max_bytes`: the response fits the budget, the core is never cut, and `omitted` lists every cut part with the endpoint that returns it.
- Opening or updating a merge request and disclosing AI involvement refuse unknown members with a 422 that names them, instead of ignoring them.
- MCP write tools open a merge request and mark it ready (`open_merge_request`, `update_merge_request`), so an agent carries a work order through with MCP, Git, and jj alone.
- MCP write tools take an `idempotency_key`, so an agent can retry a lost call without writing twice; a replayed result is marked in `_meta`.
- Merge request and change pages have an AI involvement section that keeps what Slath saw apart from the disclosure and commit trailers; authors disclose from there.
- Repository settings can require a disclosure of AI involvement from outside contributors or from everyone before merging.
- Merge request lists filter by observed and by claimed AI involvement, apart: the views AI observed and AI claimed, and `observed` and `claimed` in the API.
- Merge requests can carry a disclosure of AI involvement (none, assisted, or generated for code, tests, docs, and review, plus tools), by API and MCP; repositories can require it from outside contributors or everyone before merging.
- The API and MCP report a merge request’s AI involvement: commits a bot pushed (with its work order) or Slath wrote for a bot, apart from commit trailers that claim an agent took part.
- Every merge request has one person who answers for it: its author, the person who delegated its work order, or the bot’s owner; the API, the merge box, and the details column show who.
- The ledger records who answered for a merge request when it merged, in Slath or by a push to the target.
- The Facts panel and API report commits signed off by a bot, which can’t certify the DCO, and protection can require a person’s approval for them.
- A writer can take responsibility for an organization bot’s merge request, which can’t be marked ready or merged before that; the accountable person can hand it over, and the other person accepts.
- When a merge request changes agent instruction files, its instructions come with Git and jj commands that restore the target’s versions in a checkout, and the Delegate form says so.
- Agents get instruction files such as AGENTS.md as they stand on the target branch, through the API, the iteration endpoint, and the state reads, never a merge request’s own versions.
- A work order records which instruction files and blobs its task token got, and its page lists each delivery.
- Issues, comments, and other user text with hidden characters carry `hidden_characters: true` in the API, MCP, and webhooks, so agents can tell text that hides words.
- The Facts panel and API report added lines with hidden characters (text-direction controls, zero-width and tag characters), and protection can require a person’s approval for them.
- The Facts panel says when a merge request changes agent instruction files such as AGENTS.md, which apply to agents only after merge.
- Work orders can ask the bot for a plan first: approach, paths, tests, and acceptance criteria, versioned and approved by a person; with “required”, the bot can’t push before the approval.
- An approved plan’s paths become the order’s scope for the merge request’s facts, and its criteria that name a status context become required checks.
- Repositories can import Entire CLI checkpoint sessions as context records (experimental); pushes of agent context refs say to upload instead and link the guide’s upload script.
- Agents can upload a record of how they made a change (summary, and transcript where a repository allows it) that stays with the change through rebases.
- Context records are encrypted, never written into the repository, refused when they contain a secret, and shown only to writers, the person who asked, and the bot’s owner.
- Repository admins can show context records to everyone who can read the code, or stop accepting them, and keep them for a set number of days, under Settings → General → Agent context or by API.
- The person who asked, the bot’s owner, and repository admins can delete a context record on its page or by API; it’s unreadable at once.
- A deleted or expired context record leaves a note without its text: who uploaded it, what it was about, and who deleted it or that retention did.
- Comparing two versions of a change also shows how its commit description changed, line by line.
- Agents and people can write a brief for each version of a change through the API: items saying what it’s for, what it changes, its risks, gaps, rollout, and how it was checked; MCP reads it.
- A change’s page shows its version’s brief above the diff, lets authors and writers write or edit it item by item, and marks items new, updated, or removed between versions.
- Reviewers can comment on one item of a change’s brief; the thread shows in the conversation with the item quoted and follows the item while a newer brief keeps it.
- People with write access can delegate an issue or merge request to a bot as a work order through the API, with a goal, limits, and a record of what happened under it.
- Bots pick up their work orders with a token that can only claim them (`work_orders:claim`) and get a task token for one hour, renewed by claiming again.
- A work order’s task token reads its repository and comments, opens merge requests, and reports statuses only for its order; each write it tries is recorded with the rule that decided.
- A task token pushes only branches under `wo/<number>/` with `git push` or `jj git push`, within the order’s revision budget; other pushes are rejected with the reason.
- Work orders end on their own when their merge request merges, their issue or merge request closes, their time is up, or their bot is stopped or loses access.
- A work order’s merge requests need the order’s required checks on top of branch protection’s and ask its reviewers when they open.
- A bot can be set to work only through work orders: its own tokens and SSH keys then only read and claim orders, set on its page, by API, or in a bootstrap file.
- Work orders reach agents by the `work_order` webhook event, the pull API, and MCP read tools; an order’s merge requests show their order in the iteration endpoint.
- Agents that speak MCP upload context records, write briefs and plans, claim work orders, and disclose AI involvement with write tools that answer exactly like the API’s operations.
- A work order’s or merge request’s state comes in one read (API and MCP): goal, change versions, checks, verdicts, open threads, and blockers, each linked to its record.
- Issues and merge requests have Delegate to a bot for writers; a work order’s page shows its limits, merge requests, and events, and can stop it.
- A work order’s task token reads only text from members (or, if chosen, writers or everyone); other text reaches it as a placeholder, on the API and MCP.
- A work order’s target and a finding’s thread now say who wrote them (`origin`, `reporter`).
- Merge requests with code from below a work order’s content trust are withheld from its task token as a whole, in the API, MCP, and Git fetches.
- Delegating an outside contributor’s merge request to a bot needs `content_trust: all`, so the bot reads their code only when you choose it.
- The Delegate form chooses whose text the bot reads, and warns before a bot reads an outside contributor’s merge request; the order’s page shows the choice.
- Bots push at most 600 times per hour over HTTP and SSH together (`[limits] bot_pushes_per_hour`); a push over it says when to try again. People aren’t limited.
- Each revision and change has facts Slath computes from Git (size, sensitive paths, dependency and lockfile changes, deleted tests, binaries, modes, possible secrets), by API and MCP.
- A Facts panel on merge request and change pages lists what Slath sees in the diff: its size, then only the facts that apply.
- Path classes name groups of files, such as migrations or CI workflows: five are built in, and `.slath/paths.toml` on the default branch adds more.
- Facts and the Facts panel list the path classes a diff touches; the path classes API reports mistakes in `.slath/paths.toml` and proposes classes from the tree.
- Branch protection can make changes to a path class need an approval from named people or teams, such as `migration by alice, acme/ops`.
- A path class with `fold = true` folds its files in merge request diffs and leaves them out of approval coverage, for files such as generated API documents.
- Repository settings have a Path classes page: the classes in effect and their files, mistakes in `.slath/paths.toml`, and suggested classes to paste.
- Branch protection can require a person’s approval when a merge request changes dependencies, deletes tests, adds binaries or possible secrets, changes modes, or leaves a work order’s scope.
- Branch protection can require every changed file to have been viewed by an approver when they approved.
- A branch protection rule opens in its form to be changed, and a rule that fails to save keeps what was entered.
- A finding left unresolved on an earlier revision is marked Stale in the conversation and has the state `stale` in the API.
- A thread marked addressed says whether its lines changed since, or are unchanged.
- A brief’s verification items show the checks reported on that version’s own commit.
- Brief items can point at files or lines of the version’s diff; places outside it are refused with what the diff shows, and the page links each place to its hunk.
- The brief form lists the places of the diff an item can point at and suggests them while you type.
- A brief that points at the code says which changed hunks none of its items points at, as its author’s claim, and those hunks say so in the diff.
- A new version without a brief shows the earlier brief’s items whose lines are unchanged, at their new places; writing one starts from that brief.
- A merge request with several changes can have its own brief per revision, written on its page or through the API, whose items point across its changes; MCP reads it.
- Agents can read through MCP at `/api/mcp` with an API token: repositories, files, issues, merge requests with stacks, iteration, and mergeability, threads, and checks.
- Under the one-maintainer policy, a required check counts statuses from the maintainer’s own bot when the rule names it as the reporter and it didn’t push to the merge request.
- Requirements nobody can meet say so: a merge request stuck on approvals names what helps, and branch protection warns about such rules while one person has write access.
- A protected branch can let its only maintainer’s own review count in place of approvals, also for sensitive paths once every file was viewed; a second writer ends it.
- Merge requests in one or several repositories can be linked on their pages or by API to land together in a chosen order; a linked one no longer merges alone.
- Merge requests merge when their commits reach the target by a push: merge or fast-forward locally, then `git push` or `jj git push` the target branch.
- Rebased or cherry-picked changes land one by one when the target gains their exact patch; the merge request merges once all have.
- A pushed commit that carries a change’s ID with different content notes that the change possibly landed with modifications.
- Diffs show the unchanged lines hidden above, between, and below changes on request, in place or, without JavaScript, on the file’s own page.
- An approval’s coverage counts the hunks the approver had viewed as well as the files, for example “12 of 15 files and 40 of 52 hunks viewed”.
- Each change of a diff can be marked viewed on its own; after a new revision, only new or changed hunks of a file you viewed open again, also after a rebase.
- An approval can leave the decision to another user or team: it counts for no requirement, shows as the reviewer’s, and asks them to review.
- The fields for reviewers and for who decides on an approval suggest the organization’s teams as well as people while you type.
- Reviews can target one change of a merge request through the API; such a verdict stays current while that change keeps its patch.
- Required approvals hold for every change: approving one change no longer leaves the others unreviewed, and the readiness card names the changes missing an approval.
- A request for changes on one change blocks merging; sensitive paths need a maintainer who approved every change.
- The ledger records for each approval of one change whether it carried or went stale, and the timeline names the changes whose approvals went stale.
- A merge request’s Commits and Changes tabs show how many commits and changed files the current revision has, as Conversation shows its comments.
- A change’s page lists its versions with author, age, size, comments, checks, and how each was matched, and compares any two versions picked there.
- Webhooks can send payloads with only IDs, names, and API links, so no titles, descriptions, comments, or commit messages reach the receiver’s logs.
- Every webhook payload object carries the `api_url` it can be read at again, also for pushes, comments, reviews, statuses, and forks.
- A stack guide shows, for Git and jj side by side, how to push a stack, change a commit in the middle, hand it between both tools, and land it in parts.
- Ctrl+K (⌘K) or the command button in the top bar finds any of the page’s actions by name, with its shortcut, and does what its link or button does.
- Press ? on any page, or choose Keyboard shortcuts at its foot, for the list of all keyboard shortcuts by where they work.
- Single-key shortcuts, such as j and n, can be turned off under Settings → Appearance; shortcuts with Ctrl or ⌘ keep working.
- The fork guide shows how to rebase a fork’s branch onto the original’s latest commits with Git and jj; rebased changes keep their approvals.
- In a stack, a change’s page shows the whole stack beside it, with each change’s state, approvals, and checks, and buttons to the previous and next change and version.
- The readiness card lists a sixth file not viewed by an approver instead of hiding it behind “and 1 more”.
- Unresolved threads on a later change’s own diff don’t block landing the changes below it; general threads still do.
- Land part of a stack with **Land up to here** on a change’s page, or through the API: the changes up to it merge with any strategy, and the rest stays open as a new revision.
- The mergeability API reports what landing the changes up to one of a stack needs (`?upto_change=`): approvals of those changes and checks of the top one.
- Push output names changes of the branch that already landed and suggests a rebase or Update branch; the timeline says when a partial landing couldn’t rebase the rest.
- Rebases on the server leave out changes that already landed instead of writing empty commits.
- The merge request list shows one icon per open merge request: ready, waiting, or where someone must act, with the readiness headline as its tooltip.
- The list of open merge requests is grouped by readiness: ready to merge first, then what needs action, then what is waiting, each group with its count.
- Save a merge request list’s state, filters, view, and order under a name; saved views are yours alone and appear in the View menu.
- The merge request list has views: Review requests, Mine, Stalled, and Ready to merge, combined with the filters.
- Repository administrators set after how many days without activity a merge request counts as stalled (14 by default), in the settings or the API.
- Each open merge request in the list shows its checks and approvals in words, such as “1 of 3 checks failed” and “Approval required”.
- Merge request lists load faster: each row’s readiness is stored and computed again only after something it depends on changes.
- `slath fsck` reports stored list readiness that differs from a fresh computation, and `--reconcile` rebuilds it.
- Conflicts and unresolved commits show as status lines with an icon, like checks, instead of red badges.
- Statuses in email settings, the instance’s health page, and webhook deliveries keep a gap between their icon and words.
- Commits with a conflict recorded by jj explain on their change’s page how to read their tree and resolve them with jj or Git, starting with the lowest conflicted change.
- A merge request’s tabs are now Conversation, Changes (the stack, each title leading to its change’s page), and Files (the diff); links to the old Commits and Changes pages still work.
- On a change’s page, j and k move to the next and previous change, and ] and [ between versions, while focus is on the page.
- A change that comes back after a push without it is reported as “returned” in push output and the timeline, not as new; it keeps its history.
- The Changes tab says what the latest push did to each change: new, updated, unchanged (same patch), or returned; removed changes show the revision that removed them.
- The stack API gives each change’s outcome in the current revision (new, unchanged, updated, returned, unresolved) and the revision that removed each removed change.
- A change’s page lists the checks of the shown version with their reporters; an earlier version’s checks are marked as no longer counting.
- Branch lists leave out change sources: branches such as jj’s `push-*` bookmarks that exist only for a merge request. Administrators set their prefix or turn it off.
- `jj git push --change` opens a merge request right away, titled by the commit; so does pushing any branch starting with `push-`. Lists show it as the change, not the bookmark.
- A change source is deleted when its merge request closes or lands by a push, as on a merge in Slath, so nothing is left behind.
- `git push origin HEAD:refs/for/main` opens a merge request into main without a branch of your own; pushing the same way again updates it.
- A change pushed with `refs/for/` by Git and with `jj git push --change` by jj lands in the same merge request when it carries a change ID.
- Opening a merge request by a push needs only what the push needs: an SSH key, or a token with `repo:write`.
- `slath admin reset-password` sets a new password for a user (generated or read from standard input) and signs them out, for instances without email.

### Changed

- Connections Slath opens over TLS (webhooks, sign-in providers, email, the database) use post-quantum hybrid key exchange where the other side supports it.
- Slath requires Git 2.56.1, the newest stable release; the container image includes it.
- The release binary and container image are about 30 MB smaller: release builds leave out the symbol table, so a panic’s backtrace no longer names functions.
- Mermaid diagrams follow Mermaid 13’s syntax and are laid out more compactly (merman 0.13).
- A merge request has one editor for comments and reviews: its buttons Comment, Approve, and Request changes record the decision.
- Approving while someone else decides, and reviewing as the accountable person or only maintainer, are under More ways to review.
- The editor’s toolbar fits on one line: its Shortcuts button is gone, and the keyboard shortcuts list (?) names every editor key, suggestions included.
- The merge box above the review and merge forms is one line now: the readiness headline, its strip, and a link up to what’s missing.
- The readiness card keeps the review tier in a row of its own, with the repository’s tiers drawn as steps and the applied one filled.
- A merge request’s Plan panel shows each criterion as passed, failed, waiting, or claimed only, with a bar of the counts.
- A brief shows how many changed hunks its items point at as a bar beside the words.
- A merge request’s readiness card no longer repeats the first missing requirement above its row; the headline and strip lead.
- Merge request list rows grouped by readiness no longer repeat their group’s heading, such as “Approval required”.
- Empty details of a merge request or issue (checks, reviewers, assignees, labels, milestone) share one line instead of a section each.
- The top bar is calmer: one Search or jump to… field (Ctrl+K), counts on review requests and notifications, and settings, admin, appearance, and sign out in the account menu.
- The command palette searches for what you type when no action matches, and jumps to your starred and recent repositories.
- Go to keys: g r for review requests, g n for notifications, and g c, g i, g m for a repository’s code, issues, and merge requests.
- The name at the top of the side menu switches to a starred or recent repository, or to all of them.
- Merge requests, issues, commits, projects, files, webhooks, and context records show the levels above them in one path line; on phones it’s a back link.
- Branches you pushed recently share one notice, with a choice of branch for the new merge request.
- On phones, a repository’s Star, Watch, and Fork show as icons beside its name.
- Loading signs wait a moment before they show, so fast pages don’t flicker; screen readers hear “Loading…” once when it takes longer.
- A form that takes a while to send shows a spinner on its button and can’t be sent twice.
- File lists show placeholder bars while their last changes are computed, so the table doesn’t jump when they arrive.
- Menus, folded sections, button presses, and moves between pages have short transitions, the new page’s content settling in quickly while the top bar and side menu stay as they are; none when your device asks for reduced motion.
- Code in meta lines, status lines, and hints is a step smaller, so it no longer looks bigger than the text around it.
- Form buttons leave out what their heading already says (Save under Assignees, Create under New token); screen readers still hear the whole action.
- Actions in page headings show short words: Edit, Close, Reopen instead of an icon alone or “Close merge request”.
- The current place is marked the same way in the side menu, tabs, menus, and the top bar.
- Review requests left the side menu; they’re a tab of Your work and keep their icon with a count in the top bar.
- Explore moved to `/-/explore` for signed-in people; signed-out visitors still see it at `/`.
- A change’s page and the Changes tab draw the stack as a graph from the target branch, with an icon each for a change’s review and its checks; linked merge requests look the same.
- A change’s versions are drawn as circles on a dashed line, each with an icon for its checks.
- The readiness card folds the requirements that are met into one line and shows all of them as a strip, met, waiting, and blocking.
- Commands to copy (checking out a merge request, resolving conflicts, a new repository’s first push, a bot’s address) are highlighted as shell code, one per line.
- Pages say checks where some said statuses, and empty lists say what they lack (“No tags yet.”, “No allowances are in force.”).
- An empty repository’s page offers jj commands too, for pushing an existing repository and for starting a new one.
- A bot’s page shows the commands that set its address for your tool first, as merge request pages do.
- Issues and merge requests have Watch and Unwatch in their page head, like repositories and projects; “Subscribe” is gone.
- Closing and reopening a merge request are buttons in its page head, as on issues.
- Labels and milestones are deleted from a danger section under their edit form, no longer from an icon in the list.
- The Clone menu shows clone commands for Git or jj, your tool first, over HTTPS or SSH.
- Merge request lists show checks and approvals in a row only while something is missing, and a draft once.
- Landing part of a stack has its own icon.
- The Changes tab folds the form that matches a commit to another change under Match it differently, except for unresolved commits.
- Diffs head each change with its line and function instead of Git’s `@@ -10,4 +10,6 @@` ranges.
- Code is highlighted with Pygments’ lexers, much faster and in linear time; TypeScript, TOML, Dockerfiles, Kotlin, Swift, Zig, CMake, and INI are new.
- Every language Pygments knows is highlighted, Haskell, Scala, Erlang, OCaml, Clojure, Lisp, and Objective-C among them, in files, diffs, and documents.
- Scripts without a file extension are highlighted by the interpreter on their `#!` line.
- Highlighting code takes about a third of the memory it took (rubricator 0.4, rstx 0.3.8).
- Perl, R, MATLAB, PowerShell, Dart, GDScript, Nix, and Visual Basic .NET code is highlighted (rubricator 0.5, rstx 0.4).
- Files whose extension several languages share, such as `.pl` (Perl or Prolog) and `.m` (MATLAB or Objective-C), are highlighted by what their code looks like.
- Terraform, BibTeX, HTTP, PostgreSQL, JSP, Smarty, and console sessions such as psql and Julia’s are highlighted too (rubricator 0.7, rstx 0.4.2).
- reStructuredText code blocks in the language `guess` are highlighted in the language their code looks like, as in Sphinx.
- Repository maintenance merges packs step by step with a multi-pack bitmap and Bloom filters, and repacks fully every 30 days.
- Partial clones with a `sparse:oid` filter are refused; `blob:none`, `blob:limit`, and `tree:0` clones keep working.
- Explore lists internal repositories and those you belong to when you’re signed in, not only public ones; site administrators see what their own access gives them.
- Text a work order’s content trust withholds now says why in its placeholder, `"reason": "content_trust"`, as withheld merge requests and images do.
- Context records whose initiating person was deleted show a deleted user instead of the name.
- A person who loses write access no longer answers for merge requests; until a writer takes responsibility they can’t be marked ready or merged.
- Work orders stop, and their task tokens fail at once, when the person who delegated them loses write access; the API’s `end_cause` and the page say why.
- Breaking: a 409 an agent can act on now has its own code instead of `conflict`, such as `head_moved`, `not_open`, `merge_conflicts`, `not_mergeable`, `ended`, or `version`.
- Those conflicts carry the state they’re about as fields of the problem document (the head and revision, the unmet requirements, the newest plan version), in the API and MCP alike.
- A group merge with a stale head is refused before anything merges, naming each member whose head moved.
- `/api/mcp` answers `400` to an `Idempotency-Key` header instead of keeping the whole response, which could hold a claim’s task token; write tools take the key as an argument.
- Generated avatars in the top bar, on profile and settings pages, and on bot pages follow the dark theme like the small ones next to names.
- The approval of a merge request’s accountable person no longer counts for it, so a bot’s work always needs someone else’s approval where approvals are required.
- Zero-width and tag characters show as `[U+200B]` wherever text is shown, as text-direction controls already did; emoji and scripts that use joiners stay as they are.
- An instance’s built-in documentation at /-/docs/ asks search engines not to index it, so searches find the published documentation on slath.org.
- Forms and pages leave out what doesn’t apply (Freeze bots without bots, who may allow findings unless pushes are blocked, a commit message for strategies that write none) and say shared hints once.
- A bot of an organization whose only owner is a merge request’s author counts as the author’s bot: its statuses no longer satisfy that merge request’s required checks.

### Fixed

- On a first start with Docker Compose, Slath no longer starts against the database while PostgreSQL is still setting it up.
- Code parts that a language marks with kinds of its own (such as YAML’s plain scalars) are colored like their kind instead of plain.
- Landing a merge request by pushing its branch with Git no longer makes Slath show you jj commands: only commits new to the repository count.
- Code blocks in rendered Markdown and reStructuredText that are wider than the screen can be focused and scrolled with the keyboard.
- Iteration and state reads with `max_bytes` return a withheld merge request’s placeholder unchanged instead of adding empty parts to it.
- Git over HTTPS tells a token without the `repo:read` scope that it needs it, instead of saying it may not push.
- A push no longer fails with “unable to migrate objects to permanent storage” when repository maintenance runs at the same moment; pushes wait for it.
- On narrow screens the top bar shows the logo without the product name, so it stays one row and the page no longer jumps down once the actions button appears.
- Signing out from an error page, such as “not found” for another person’s private repository, works again; its forms had no valid token.
- Simultaneous pushes no longer wait for each other until refused when there are more of them than the Git process limit (2 per CPU).
- Merge requests no longer stop recording revisions when many are updated at once on a small server.
- A push refused because the server was too slow to check it now says so, instead of that the server can’t be reached.
- The API description lists the filters of issue, merge request, search, notification, and delivery lists as optional query parameters instead of required path parameters.
- Picking a suggested name in a field for one person (collaborator, author and assignee filters) no longer adds a comma that made saving or filtering fail.
- Merging in Slath no longer counts as your push, so the branch it merged into doesn’t show as “You pushed to … recently”.
- An API request refused under an `Idempotency-Key` isn’t remembered: retrying it shows the full error again, and the corrected request may use the same key.
- A work order’s events no longer list each MCP request of its task token as a write; reading through MCP is no event, as reading the API isn’t.

### Security

- Updates serde_json to 1.0.157, which fixes JSON nested through raw values overflowing the stack and raw values skipping validation (RUSTSEC-2026-0649, RUSTSEC-2026-0650).
- Path globs like `**/*.pem` now match files in every directory, not only at the root: in sensitive paths, path classes, and the secret-scan allowlist.
- Attached images are stored without their metadata (EXIF, XMP, comments, text chunks, data after the image), keeping only what showing them needs.
- An attached image’s metadata is scanned for secrets first; where push protection blocks, a secret refuses the upload, other findings are warnings.
- Animated images are attached as downloads, never shown inline, and images over `[limits] image_max_pixels` are refused.
- `[limits] image_max_pixels` counts all frames of an animated image together, and a frame outside the image is refused.
- At most `[limits] image_max_concurrent` (2) images are decoded at once; further uploads wait.
- The uploader and repository admins can remove an attachment (Remove image, or `DELETE` in the API); its bytes are deleted at once and pages say who removed it.
- A stored `Idempotency-Key` result is replayed only to the credential that made it (a work order’s renewed task token counts as the same).
- Stored `Idempotency-Key` results are deleted after their 24 hours instead of staying in the database.
- A merge request stacked on a work order’s own branch gets agent instructions from the branch the stack lands on, never from a branch the agent wrote.
- Protection rules on facts now apply when a limit kept a fact from being checked (a diff over 64 MiB, a cut secret scan, many commits), and say so.
- A work order’s task token gets 404 for the statuses of a commit that only merge requests withheld by its content trust reach.
- Claiming a work order whose bot or delegating person lost write access ends it with 409 `ended` instead of returning a token that fails at once.
- The agent sandbox’s token helper never follows redirects, needs `https://` unless the instance is on the same machine, and accepts no password in the URL.
- Commands that `slath-task-token exec` starts no longer get the claim token’s variables, so they can’t claim the order again.
- The token helper keeps its cache directory private even when it already existed, and writes the cache without following links.
- The URL library is updated to a version whose origin lookup can’t overflow the stack on deeply nested `blob:` URLs; Slath doesn’t look up such origins itself.

## [0.3.0] - 2026-11-18

Merge requests and forks for Git and jj alike, webhooks, bots, push protection, and signed prebuilt releases. Later releases update from it; install it fresh (see `docs/admin/upgrading.md`).

### Added

- Installations of a release candidate, such as 0.3.0-rc.1, update to later candidates and to the release itself.
- Choose your time zone under Settings → Appearance: pages and emails show times in it, and the page proposes your device’s zone.
- `slath doctor` and `slath serve` warn when the time zone database built into Slath is older than the host’s.
- Site administrators can replace the Slath logo in the header and browser tab with their own, for light and dark themes, under Administration → Appearance.
- Diffs on commits, compare pages, and merge requests are syntax-highlighted like file views, with the changed characters marked on top.
- Files too large to highlight in a diff are shown plain with a note; `[limits] diff_highlight_max_file_bytes` and `diff_highlight_max_bytes` set the sizes.
- Every installation serves its own version’s documentation at `/-/docs/`, without internet access; Help in the footer and the guides linked from pages lead there.
- `slath docs build --out DIR` writes that documentation as static HTML.
- A merge request’s file list marks the files you viewed and counts their threads; Next unviewed file and Next unresolved thread (keys v and t) jump there.
- Accounts can have several email addresses, each confirmed by a link, and choose which one is primary under Settings → Email addresses.
- Commits with any of an account’s confirmed addresses show as that account; `slath admin add-email` confirms an address when email is off.
- Commits a bot pushed show the bot as committer, and as author unless a person’s address is written there.
- A bot’s page shows its no-reply address, with the Git and jj commands that make an agent’s or CI’s commits show as the bot.
- Merge requests (first part): open them through the API from a branch, and each push to the branch records a new revision, fetchable at `refs/merge-requests/<n>/head`. Numbers are shared with issues.
- Merge request pages: a list with state tabs and filters, a compare page that creates them (template, draft, reviewers, assignees, labels, milestone), and the conversation.
- Merge requests show their commits and changes, each revision with a link to what changed since the previous one, and copy-paste checkout commands for Git and jj.
- A “Recently pushed” banner on the repository front page, branch list, and merge request list links to creating a merge request for the branch.
- Merge requests can be marked as draft or ready, closed, reopened, and their deleted source branch restored, all from the page.
- Merge requests track each commit as a change across pushes, using jj change IDs, `Change-Id` trailers, identical patches, or similar content; Git and jj users need no setup.
- Change IDs use jj’s format: jj users see the same IDs as in `jj log`, and Git commits get the ID jj would give them.
- Commits with conflicting or duplicate IDs are marked unresolved and block merging until someone picks a change; wrongly matched commits can be split off or attached.
- The merge request timeline sums up each push, such as “rebased onto main, 2 changes modified, 1 added”.
- A push to a merge request’s branch lists each change as unchanged, updated, inferred, new, or removed, for Git and jj alike; past `[limits] push_feedback_timeout`, only the link.
- Diffs have a file tree, a split view on wide screens, and an option to ignore whitespace; signed-in users’ choices are remembered.
- Review threads on lines of a diff (either side) or on the whole merge request, with replies, resolving, and pending comments sent with the review.
- Threads move with their lines when a new revision leaves them unchanged and are marked outdated otherwise; resolved threads can be required for merging.
- Comment on a line or range from the Changes tab by selecting a line number; threads show under their lines, and files can be marked viewed until they change.
- The conversation shows each thread with its code, replies, and state, and filters to unresolved threads or your own comments.
- Merge request pages open with a readiness card: a headline, the reason, and your one next step; each requirement shows as done, waiting, or blocking.
- Returning reviewers see how much is new since their review, marked in the timeline; metadata changes fold into one line, and bot comments are marked as claims.
- Draft, ready, close, and reopen moved to a menu next to the merge request’s title; commits show their check results.
- Branch protection can dismiss approvals on every new revision, even after a rebase that keeps every patch.
- A review ledger records how each commit was matched to a change, which approvals were kept or went stale and why, stale statuses, target moves, and removed signatures.
- Each change’s page shows how its versions were matched and its history; `GET …/merge-requests/{n}/ledger` returns the ledger.
- Merge requests merge on the server with fast-forward, rebase, merge commit, or squash, using the head you reviewed and retrying when the target moves.
- Rebase merges keep authors, messages, and change IDs, drop signatures, and write each change’s ID into commits made with Git, so jj shows the same IDs.
- Conflicts with the target are listed in the merge box with commands for Git and jj; the source branch can be deleted after merging.
- Commit statuses: tools report `pending`, `success`, `failure`, or `error` per context on a commit, and every status shows its reporter.
- Branch protection can require status contexts, optionally only from listed reporters; the author’s own and their bots’ statuses never count.
- The merge box shows each required check with its reporter, and why a status didn’t count.
- Commit statuses can carry up to 50 line annotations (path, lines, severity, category, message); the API returns them and the `status` webhook sends them.
- Status annotations show as finding threads on open merge request revisions whose head they annotate, marked with their context and severity, with the message as plain text.
- A later status of the same context resolves the findings it no longer reports; findings never count as reviews or for resolved-threads protection, and send no notifications.
- Merge requests can be reviewed: comment, approve, or request changes on the current revision; the author can only comment.
- Reviews can be requested from users and teams; requested reviewers find them under Review requests until they review.
- Approvals stay current after a rebase that keeps every patch and go stale after content changes; the timeline notes both.
- A merge box lists each requirement of the target branch with its reason and fix; `GET …/merge-requests/{n}/mergeability` returns it as data.
- Returning reviewers get links to the changes since their last review.
- Branch protection rules set merge request requirements: approvals needed, dismissing stale approvals, resolved threads, being up to date, and whether bots’ approvals count.
- Diffs mark the changed characters within changed lines, also in combining marks, emoji, CJK, and right-to-left text; `[limits]` bound the lines and pairs this applies to.
- Files marked generated in `.gitattributes` (`linguist-generated`, `slath-generated`) are collapsed in diffs, and large diffs load file by file as you scroll.
- Each change of a merge request has a page with its versions; two versions compare exactly (same parent) or as a diff of patches or a tree diff (after a rebase).
- “Compare with previous” in the timeline compares two revisions with `git range-diff`, marked heuristic, with a link to the tree diff.
- `GET /api/v1/repos/{ns}/{repo}/merge-requests/{n}/stack` lists the current revision’s changes; `POST …/stack/{position}/bind` resolves, splits, or joins them.
- After a push, Git prints a link to create a merge request for the branch, or the link of its open merge request.
- Scheduled daily backups (`[backup] schedule`, `keep`) with retention; failures show on the Health page and in `slath doctor`. The backup guide explains copying backups off the host.
- The Compose TLS profile also works on private networks, with Caddy’s internal CA or your own certificate (`SLATH_TLS`).
- `slath doctor` checks an installation (configuration, SSH separation, database, schema, Git, disk, backups, TLS, update readiness) and says what to fix; `--output json` is for monitoring.
- Push protection rejects pushes that contain secrets, such as provider tokens, private keys, passwords in URLs, and Slath tokens, before anything of them is stored. It works the same for Git and jj.
- Rejections name the commit, file, line, and rule, show a shortened excerpt, and explain how to remove the secret with Git or jj.
- Repository administrators choose block, warn, or off for push protection; the site configuration can enforce a minimum and add or disable rules.
- A rejected push links to a page where repository writers allow a false positive for a limited time; the same push then passes.
- `.slath/secret-scan.toml` on the default branch lists paths and fingerprints that push protection lets through, such as test fixtures.
- Rejected pushes are recorded in the audit log with the rule and fingerprint, never the secret; repositories can require an administrator to allow findings.
- Repository administrators can accept all findings of the first push into an empty repository in one step, for history that exists elsewhere.
- Imported repositories are scanned for secrets afterwards; findings are reported to the repository’s administrators but don’t stop the import.
- Each release publishes a prebuilt `slath` binary for x86-64 and aarch64 Linux and a container image, with SHA-256 digests and a report of the tests run on exactly those files.
- Releases are signed with Sigstore and carry build provenance; `docs/admin/verify.md` shows how to verify them, also offline.
- `slath setup` installs Slath on a systemd host in one command: users, files, database, service, sshd, and the first administrator. `--check` shows what it would do.
- An opt-in update check (`[upgrade] check_for_updates`) shows administrators when a newer release is available; it makes no request unless turned on.
- Notifications cover merge requests: review requests, ready for review, new revisions, comments, reviews, merges, closing, and reopening, in the inbox and by email.
- Drafts send no review requests; requested reviewers hear about a merge request once it’s marked ready.
- Fork repositories through the API: branches and tags are copied in the background with hardlinked packs, and the fork stays whole if its parent is deleted.
- A fork can’t be more visible than its parent was; pushes to a fork wait until its copy is done.
- Fork from the repository header: choose the owner, name, and visibility, or copy only the default branch. Forks show where they came from, and each repository lists its forks.
- Forks show how far their default branch is ahead of or behind the original’s, and Sync fork brings it forward (or, after confirming, discards the fork’s own commits).
- A fork of a private repository is locked when its creator loses access to the original, unlocked when access returns, and deleted after the retention period.
- Open merge requests from a fork through the API: the original receives only that branch’s history, gets a revision per push, and merges it like any other.
- A merge request from a less visible fork needs the author’s confirmation that its commits become readable in the original; the timeline records it.
- Pushes to a fork’s merge request branch meet the original’s push protection before the original takes them over; findings show on the merge request with allow links.
- Writers of the original can push to an open fork merge request’s branch unless its author turns edits by maintainers off; each such push is audited.
- The compare page can merge from a fork, with Allow edits by maintainers and the confirmation for less visible forks; forks link to it from Contribute, pushes, and the banner.
- Fork merge requests show their source as owner/repository:branch, and the More menu turns edits by maintainers on or off.
- `#n` links to merge requests as well as issues, with their state, and issues and merge requests show where they were mentioned, once per source.
- `Fixes #n`, `Closes #n`, and `Resolves #n` close the issue when the commit lands on the default branch or the merge request with it in its description is merged there.
- Closing keywords act only on issues the pusher or merger may close; the issue’s timeline links the commit or merge request that closed it.
- Update branch merges the target into a merge request’s branch or rebases the branch onto it on the server, keeping change IDs; the result is a new revision.
- Writers of the original can update a fork merge request’s branch while edits by maintainers are allowed; the source branch’s protection applies as for a push.
- Merge when ready merges a merge request as the person who set it as soon as every requirement is met, once; a push by anyone else cancels it.
- Whoever sets merge when ready is notified when it merged, failed, or was cancelled; the timeline records each step.
- The merge box offers Merge when ready while a requirement is missing, and once it’s set, shows who set it with a button to cancel.
- The merge box shows each action (update the branch, merge, merge when ready, resolving conflicts) as its own titled group.
- Alternatives show one at a time behind a choice: Git or jj commands, HTTPS or SSH clone URLs; the browser remembers the choice.
- Deploy keys: per-repository SSH keys, read-only or allowed to push, that reach only their own repository; managed by repository admins through the API.
- Repository settings have a Deploy keys page to add keys, allow pushing, see when each was last used, and remove them.
- Suggestions: a suggestion block in a line comment can be applied through the API, alone or with others, as a commit by the suggester with a Co-authored-by trailer.
- Suggestions can also be folded into the change that introduced their lines; later commits are rebased and every change keeps its ID, for Git and jj alike.
- Suggestions show the change they make in the conversation, with Apply suggestion, Add to batch, and an Apply suggestions group in the merge box.
- Commands on merge request pages (checking out, resolving conflicts) follow your tool: a new Commands for setting, else the tool your recent pushes came from, else Git.
- A merge request from a fork shows in its target as the branch mr/<n>, to its reviewers and assignees only; branches under mr/ can’t be pushed otherwise.
- Maintainers push edits to a fork merge request through mr/<n>, with Git or jj; the fork’s branch follows by compare-and-swap.
- Every repository is also served under /-/auth/<owner>/<repo>.git, which always asks for credentials, so HTTPS fetches can show your mr/<n> branches.
- Check out on a fork merge request adds its mr/<n> branch to your fetches, and then shows Git and jj commands that use it.
- The merge request and fork guides show every step with Git and jj side by side, and a test runs every command in them.
- The API lists every file of a merge request’s diff, a change’s diff, or a commit in exactly one class (content, rename, mode only, whitespace only, generated, binary, symlink, submodule, not shown) with the reason.
- Diff inventories name the limit a file or the file list stopped at and count the files left out.
- Diffs fold renames, mode and whitespace changes, generated, binary, symlink, and submodule files with the reason.
- The file list above a diff shows files with changed content; All files adds the folded ones with their reasons.
- Each file of a diff has its own frame, and Load diff sits at the same place for every folded file.
- An approval records how many files of the diff the approver had viewed; the readiness card and the mergeability API show it and the files no approver viewed.
- A push rejected for several secrets can be allowed in one step, with one reason and one period, by whoever may allow findings.
- Push protection names the type of a private key it finds, such as “OpenSSH private key” or “PGP private key”.
- The allow pages and the allowances list say what each finding is and where it is (file, line, and commit), never the secret.
- Readiness card lines that open show a chevron after their text.
- Repositories and organizations can send events to webhooks: pushes, merge requests, comments, reviews, issues, statuses, forks, and repository changes.
- Webhook deliveries are signed with a timestamp, retried with the same delivery ID, and switched off after 50 failures in a row.
- Webhooks never reach internal networks unless the site allows them, and only carry what the person they act for can read.
- The API manages webhooks of repositories and organizations, lists their deliveries with every attempt, and redelivers or pings.
- Settings → Webhooks (repositories) and Webhooks (organizations) add webhooks, show each one’s deliveries and attempts, and redeliver or ping.
- Diff line numbers are plain until you point at them, and stay in place while long lines scroll sideways.
- Review threads show a Reply button that opens the reply form in place; a started reply opens again by itself.
- Each change in a diff links to the previous and next change; with the diff focused, n and p do the same.
- On phones, a long changed line in a diff no longer makes the whole page scroll sideways.
- The diff options read “Unified view” or “Split view”, next to Ignore whitespace and Apply on one line.
- Text in backticks in merge request and issue titles shows as code in headings, lists, search, and the inbox.
- Merge request lists show each open merge request’s checks next to its title.
- `slath doctor` and `slath upgrade --check` warn when PostgreSQL lacks its latest security release or Slath connects as a superuser.
- The Compose file gives Slath a database role that only owns its database, and refuses network logins as the PostgreSQL superuser.
- `slath healthcheck` lets Docker and Podman report the health of the Slath and sshd containers; the Compose file uses it.
- The Compose setup runs on rootless Podman, with bind mounts labeled for SELinux and setup steps in the install guide.
- Merge and squash messages and applied suggestions honor the repository’s secret allowances and allowlist, as pushes do.
- Import reports count findings the imported allowlist covers apart, as allowed by the repository, not as secrets to revoke.
- Bot accounts for automation: people create their own and organization owners their organization’s through the API; bots never sign in.
- Bots can be organization members but not owners, and can’t create organizations or bots.
- Bot tokens start with `slath_bot_`, name the repositories they work for, can’t manage accounts, and expire after 30 days by default (90 at most).
- `slath admin create-bot` creates a bot and, with `--token-scopes` and `--repo`, a token for it, printed once.
- The API lists and revokes a bot’s tokens and manages its SSH keys; bots get their own, lower API rate limit.
- A person’s bot can do no more than the person on any repository, in lists and search too; owners also own their bots’ repositories.
- Suspending a person suspends their bots, and reactivating the person brings back exactly those bots.
- Branch protection lists the bots that may merge into and push to its branches; other bots can’t, whatever their role.
- A bot’s approval never counts for its owner’s merge request, even where bot approvals count.
- Settings → Bots and an organization’s Bots page list and create bots; each bot’s page manages its tokens and SSH keys.
- A Bot badge follows bots’ names on issues, merge requests, comments, reviews, statuses, member lists, and the audit log; a bot’s profile names its owner.
- Stop a bot through the API or `slath admin bot stop`: it’s suspended, its tokens are revoked, its SSH keys are removed, and its pushes are refused at once.
- Re-enable a stopped bot through the API or `slath admin bot start`; it comes back without credentials. Both are audited.
- A bot’s overview in the API lists its open merge requests and recent pushes (only in repositories you can read), its next token expiry, and its API requests this hour.
- Freeze all bots of an organization (its owners) or of the instance (site administrators) through the API or `slath admin bot freeze`; nothing is revoked, and unfreezing restores access.
- Bot lists show each bot’s state, open merge requests, last push, next token expiry, and API requests this hour; a bot’s page lists its newest merge requests and pushes.
- Stop bot and Re-enable bot on a bot’s page, Freeze bots on an organization’s Bots page, and Administration → Bots for every bot of the instance.
- A bot’s page changes its avatar and display name.
- Commits and merge requests come as plain-text diffs and patches: `.diff` and `.patch` after their address, and `…/diff` and `…/patch` in the API.
- `slath admin apply FILE` creates the users, organizations, bots, repositories, and tokens a TOML file lists; running it again changes nothing.
- `slath admin apply` writes generated passwords and new tokens only to the files the bootstrap file names, with mode 0600.
- Every `slath admin` command’s `--output json` has a JSON Schema in `docs/cli/`.
- `deploy/compose/agent-sandbox/` starts a throwaway Slath for AI agents in one command, with an administrator, an organization, a repository, and a bot token.
- The guide “Working with AI agents” covers the sandbox, one bot per agent, least privilege, branch- or fork-based work, and the API for programs.
- The release’s Compose bundle includes the agent sandbox.
- The API lists a merge request’s revisions, serves the interdiff between two of them as plain text, and filters threads by whether they’re resolved.
- `GET …/merge-requests/{n}/iteration?since=` returns the current revision, the interdiff since an earlier one, failing required checks, unresolved threads, and mergeability in one call.
- Bots can’t push changes to CI workflows, `.slath/` files, code owners, or agent instructions such as `AGENTS.md`; the rejection names each file and commit.
- Bots can’t apply review suggestions to those files either.
- Repositories add their own sensitive paths in the branch protection settings or through `…/sensitive-paths` in the API.
- On protected branches, merge requests that change sensitive paths need an approval from a maintainer other than the author; bot approvals never count.
- Administrators add sensitive paths for every repository with `[sensitive_paths] extra` in the configuration; the built-in paths can’t be removed.
- A bot’s merge request iterates without notifying its reviewers, and can’t be merged, until the bot or a person marks it ready.
- On protected branches, a bot’s merge request marked ready asks its reviewers once its required checks pass on the latest revision.
- Merge requests in the API and in webhooks show this as `attention`: `iterating`, `waiting_for_checks`, or `ready`.
- Merge request pages and lists show a bot’s merge request as “Iterating”, with “Mark as ready” or “Mark as draft”, and fold its consecutive revisions into one timeline entry.
- Text people and bots write (issues, merge requests, comments, reviews, statuses, labels, milestones) carries `untrusted_content` and its author’s `origin` in the API and webhooks.
- The origin is `writer`, `member`, `bot`, `outside_contributor`, or `anonymous`, as the author stood when writing; an edit by someone else keeps the less trusted one.
- Bots can’t resolve or reopen review threads people started; they mark them addressed, which shows on the thread and keeps it open until a person resolves it.
- While a page or a list loads in place, a thin bar along its top shows that it’s busy; it stays still when reduced motion is preferred.
- A menu’s chevron turns while the menu is open.
- Password fields have an eye button inside them that reveals what you typed.
- Fields with a length limit show how many characters are left once you get close to it.
- On phones the top bar is one row again: your own places (review requests, notifications, profile, settings, administration, appearance, sign out) are in a menu behind your avatar.

### Changed

- When a Git command fails, the server log names it and shows Git’s message, with credentials in URLs masked.
- Text areas grow with what you type, up to most of the screen, in browsers that support it.
- Headings wrap into lines of similar length, and paragraphs in comments and descriptions avoid a lone last word.
- Full-height layouts and the side menu follow the visible screen on phones as the browser’s address bar shows and hides.
- Dialogs open and close through the browser’s own button commands; older browsers load a small polyfill.
- Updating means installing the new version and restarting: Slath checks, backs up, and migrates when it starts, and refuses to start, changing nothing, when it can’t update safely.
- Pre-upgrade backups are on by default everywhere, and only the newest two are kept (`[upgrade] backups_kept`).
- `slath serve` has no `--migrate` flag any more; it always applies a pending update first.
- Docker Compose runs the published image and needs only the database password and the public URL in `.env`; backups get their own volume.
- The Compose TLS profile serves the host in `SLATH_PUBLIC_URL` and trusts only its own proxy address, without a subnet to look up.
- The first administrator is created with one `docker compose run` command.
- Access tokens have a new format: a prefix that names the kind, and a checksum so mistyped or fake tokens are rejected at once. Tokens from 0.1 and 0.2 no longer work; create new ones.
- The top bar and favicon show the new Slath logo, in the variant for the light or dark theme in use.
- Repository pages: Clone and Download are menus next to the branch, clone URLs have copy buttons, and the files sit in a rounded box.
- The branch name above the files opens a branch picker that keeps the current view and path.
- A fork’s origin shows next to the repository name, and how its default branch compares with the original next to the branch.
- A side menu on the left shows where you are (a repository, an organization, your settings, administration, or your work) and its areas.
- The side menu collapses with the button at the start of the top bar, and the choice is remembered; on narrow screens it opens as a drawer.
- Repository pages: Code, Issues, Merge requests, and Settings are in the side menu; Files, Commits, Branches, Tags, and Forks are tabs under Code.
- Issues, Labels, and Milestones, the repository settings sections, and a merge request’s Conversation, Commits, and Changes are tabs.
- Open, Closed, and All on issue and merge request lists, All and Unread in notifications, and All, Unresolved, and Mine in a merge request are a menu.
- Merge request checkout commands are in a Check out menu next to the title, with icon copy buttons.
- The repository description shows under the repository name on every repository page, above the tabs.
- Fork is offered only where you can fork to: not into the original’s own owner, so your own repositories need an organization to fork into.
- A README’s file name sits above its box, so it doesn’t read as part of the file.
- The Clone and Check out menus say what they’re for, and checkout commands sit in bordered fields to copy, like clone URLs.
- The top bar spans the window: the logo lines up with the side menu’s entries, and the icons on the right keep the same distance from the edge.
- Moving between pages no longer reloads the whole window: links swap the page next to the top bar, and every address can still be reloaded and shared.
- Choosing a list view such as Closed, filtering, or paging replaces only the list.
- Repository pages space their parts by how they belong together: the header and tabs, the page’s heading, then its sections.
- Commits, branches, tags, and forks are lists and tables like the rest of the UI; tables become stacked blocks on phones.
- Commit authors show as the account whose confirmed email address (or no-reply address) the commit uses, with its avatar; other authors show as written, with a person icon.
- The email address moved from the profile settings to its own settings page.
- Accounts that reported statuses show with their avatars, and times in short form with the exact time on hover or tap.
- Commit hashes show their first 12 characters, with the full hash on hover or tap; blame cuts long summaries and shows them in full the same way.
- The commit page lists the full hash and parents as facts, and Browse files is a button next to the title.
- New repository, import, fork, and sync are narrow form pages; an import’s credentials are a group of fields, and visibility is a question with explained options.
- A failed fork or import shows as a warning on the repository instead of a form error; the commit list’s pager says “Newer commits” and “Older commits”.
- Issue lists sort with a Sort menu next to the state menu; filters open in place with a turning arrow and keep the order.
- An issue is closed from a Close menu next to its title, as completed, not planned, or a duplicate; Reopen is a button there.
- Every name in issues shows the account’s avatar: authors, commenters, assignees, and the people named in events.
- Names in list rows, such as an issue’s author and assignees, link to the account like everywhere else.
- Merge request lists have the same Sort menu and filters as issue lists; review requests show authors with their avatars.
- A merge request’s pages share one heading: title, state line, Check out, and a More actions menu; the commits tab lists each commit as a row with its change.
- The compare page puts choosing branches, the new merge request, the commits, and the changes in sections; reviewers, assignees, and labels take chips.
- Commit authors on the compare page and a merge request’s commits tab show as their accounts, like the repository’s commit list.
- A reply can resolve its thread: at once, or with a pending reply when the review is submitted; the API takes `resolve: true` on a thread comment.
- A thread’s reply box opens in place with Cancel, and its Resolve thread checkbox replaces the Resolve button while it’s open.
- In the conversation, every name shows the account’s avatar, bots included: who pushed a revision, merged, reviewed, commented, or changed labels; Slath itself is named as such.
- The merge box is one frame per step (update the branch, apply suggestions, merge when ready, merge), and the details column uses the same fields as issues.
- The push protection pages list findings as rows and allowances as a table that stacks on phones, with who allowed each one.
- User settings pages put each part in its own section with its form; tables of keys, tokens, sessions, and passkeys stack on phones.
- A new access token is shown in a field with a copy button; two-factor setup shows its setup key the same way.
- Sign out everywhere is a danger section at the end of Sessions; appearance and notification choices explain each option.
- Repository settings put each part in its own section; collaborators, teams, deploy keys, and protection rules are tables that stack on phones, each followed by its form.
- Deleting a repository is a danger section; deploy keys show who added them with their avatar.
- Webhook pages show deliveries and attempts as lists and tables, a new webhook’s secret with a copy button, and deleting a webhook as a danger section.
- Organization settings, members, teams, and bots pages are built like the other settings pages; members and team members show with their avatars.
- A bot’s page groups activity, commits, profile, tokens, and SSH keys in sections; a new token comes with a copy button, and stopping the bot is a danger section.
- Freezing bots is a danger section at the end of the bots page; while they’re frozen, a notice at the top says since when and by whom, with Unfreeze.
- Administration pages use tables that stack on phones; a new user’s password and an invitation link come with a copy button.
- The audit log’s filters fold away, and its actors show with their avatars; health problems are marked with an icon.
- Sign-in, two-factor, password reset, registration, and email confirmation pages share one narrow layout; other ways to sign in sit apart from the password form.
- An expired or used link for a password reset or an email confirmation is a warning with the way to get a new one.
- Profiles show the avatar next to the display name, with the account name under it; a bot’s profile links its owner with their avatar.
- Explore puts New repository, Import, and New organization on the heading’s row; repository lists use the same rows as other lists.
- Notifications put their mark buttons at the end of each row with a tooltip, and say “Unread” in the row’s details.
- Error pages say in plain words what went wrong and what to do, with Sign in first when signing in may help and the request ID for administrators.
- Empty details of issues and merge requests are full sentences, such as “No one is assigned.” and “No labels.”, in the same style as other empty states.
- Merge request lists show each request’s reviewers as a small group of avatars; hovering or tapping it shows all their names.
- A merge request’s readiness names five files an approver didn’t view, then links to the full list in the merge box.
- Push protection settings and a bot’s API request count explain themselves in a popover next to them.
- Assignees and label filters take several names as chips; the details column beside an issue uses the same fields and full-width buttons.
- Labels and milestones put their forms in a section under the list; a milestone’s state is chosen with two options.
- Search says how many results it found for the query, and an empty result suggests how to widen the search.

### Removed

- Databases and backups from the 0.1 and 0.2 previews can no longer be upgraded or restored. Install 0.3 with an empty database and import the repositories; see the upgrading guide.

### Fixed

- A diff’s Load diff answers with `Vary: HX-Request`, so caches keep the single file and the whole page apart.
- Updating a fork merge request’s branch no longer fails with an internal error when the merge request is synced at the same moment.
- Line numbers in diffs, which open a comment on their line, are targets of at least 24 pixels, so neighboring lines are easier to hit.
- Folded lines in a merge request’s history (for example “3 changes to labels and assignees”) are tall enough to tap.
- In the secret-scan allowlist, `**/name` matches only whole folder and file names: `**/testdata/*` no longer matches `mytestdata/`.
- On narrow screens, pages with tables, the profile and organization avatar forms, and the editor’s suggestions no longer make the page scroll sideways.
- Menus that open near the edge of a narrow screen move inside it instead of running off the side.
- Two merges of the same merge request at once can no longer both land; the second one stops with a conflict.
- Labels of choices with a bold name, such as visibility and push protection, wrap as one sentence instead of splitting into columns.
- The jj checkout command for a merge request from a fork fetches the branch from the fork.
- The administration Upgrades page has a proper browser tab title.
- Re-running `slath upgrade` right after an interrupted upgrade no longer fails because the new backup would reuse the earlier backup’s directory.
- Tooltips, such as the exact time behind “3 days ago”, work again after going back to a page, and no longer clash with a heading of the same name.
- Updating a merge request’s branch or applying suggestions answers “forbidden” to anyone who can’t write the source branch, before saying whether it’s open or current.
- Updating a merge request’s branch with a token needs the `mrs:write` scope, as the API reference says.
- Turning edits by maintainers on or off with a token needs the `mrs:write` scope, like every other change to a merge request.
- On phones, the commands to resolve a merge request’s conflicts scroll inside their box instead of widening the page.

### Security

- Email goes out through a fixed version of the mail library: a man-in-the-middle can no longer forge SMTP replies after STARTTLS, and bare line breaks can’t inject SMTP commands.
- A malicious SMTP server can no longer crash Slath or exhaust its memory, and addresses with a quoted local part reach the right mailbox.

## [0.2.0] - 2026-11-02

Team alpha: issues, notifications, single sign-on, and one-command upgrades. Administrators need two-factor authentication; see `docs/admin/upgrading.md` before upgrading.

### Changed

- Administrators need two-factor authentication to use administration unless `require_mfa_for_admins` is turned off; see the upgrading guide.
- Search, notifications, settings, administration, sign out, and edit or delete actions are icon buttons with names for screen readers and tooltips.
- The Slath logo appears in the top bar and as the favicon, in the variant for the light or dark theme in use.
- The top bar shows your avatar instead of your user name; it links to your profile and shows the name as a tooltip.
- Repository pages show Watch/Unwatch on every tab, at the right of the repository name on wide screens.
- Issues, Labels, and Milestones are a side menu, like the repository settings; section headings have more space above them.

### Added

- Secrets that Slath must read again are encrypted with AES-256-GCM under the master key; each value is bound to its row.
- `slath admin rotate-key` re-encrypts stored secrets with a new master key and retires old keys once nothing uses them.
- `slath config migrate` rewrites renamed configuration keys and keeps comments; old keys keep working with a warning.
- `slath upgrade` upgrades from any earlier release in one command: preflight checks, an automatic backup, migrations, verification, and a history.
- `slath upgrade --check` shows the plan and the upgrade notes of every skipped release without changing anything.
- During an upgrade a running server becomes read-only: pages show a banner, and saving and pushing are refused with a message.
- `serve --migrate` runs the same preflight and refuses to migrate when a check fails or a manual upgrade step is required.
- An older binary on an upgraded database names the upgrade and the backup to restore.
- Issues: open, edit, close with a reason, reopen, and comment, with a timeline of changes, in the web UI and the API.
- References in issues and comments (`#12`, `owner/repo#12`, `@name`, commit IDs) link only for people who can read the target.
- Reference labels (`~bug`, `~"needs review"`), milestones (`%v1.0`), and teams (`@org/team`) in issues and comments.
- Reference suggestions for the editor and the API; they cover only readable repositories and never show email addresses.
- Labels and milestones for issues, managed by maintainers in the web UI and the API.
- Assign up to 10 people to an issue, set its labels and milestone; each change is shown on the timeline.
- Filter issues by labels, assignee, author, and milestone, and sort them by last update.
- A Markdown editor for issues and comments with rich-text and source modes, a toolbar, shortcuts, and a server-rendered preview.
- The editor suggests people, issues, labels, and milestones, uploads pasted or dropped files, and keeps unsent drafts in the browser.
- Internal repositories: visible to every signed-in user and “not found” for signed-out visitors and anonymous Git clients.
- Sign in with OpenID Connect providers (`[[auth.oidc]]`), link them under Settings → Security, and optionally register at first sign-in.
- OpenID sign-ins check every token property, never link accounts by email, and still ask for the second factor.
- Import a repository (all branches and tags) from an https:// URL in the web UI or the API, with a report of what arrived.
- Imports refuse internal and reserved addresses, pin the checked address, ignore redirects, and don’t keep credentials.
- Blame view: see which commit last changed each line of a file, linked from every file page.
- Search issues (titles, descriptions, comments) and repositories, in the web UI and the API, showing only what you can read.
- Notifications about issues you take part in, are mentioned or assigned in, or watch, in an inbox and by email.
- Watch or unwatch repositories and subscribe to or unsubscribe from single issues; emails have a one-click unsubscribe link.
- New repositories start with a set of common labels such as bug, enhancement, and good first issue.
- Comment and close (or reopen) an issue in one step, also with Ctrl+Shift+Enter; the assignee field suggests names as you type.
- Issues show when they were last updated.
- Notifications stop, and older ones are hidden, when someone loses access to the repository.
- Attach files to issues and comments (web UI and API); images display inline, everything else including SVG downloads.
- Attachments of private repositories are only served to people who can read the repository.
- Upload avatars for users and organizations; they are re-encoded as 256 × 256 PNG without EXIF or GPS metadata.
- Unused attachment and avatar files are deleted after a grace period (`limits.blob_grace_period`); backups include them.
- Branch protection: block force pushes and deletion, limit who may push directly, and require merge requests with an audited admin bypass.
- Teams: organization owners group members into teams, and repository administrators give teams a role.
- Organizations can require two-factor authentication for access to their repositories and give every member read access.
- Registration modes: `disabled` (default), `invite` with single-use invitation links from administrators, and `open` self-registration.
- On open instances with email, accounts must confirm their address before creating repositories or organizations.
- Password reset by email: single-use links valid for 30 minutes, the same answer for unknown addresses, and every session signed out afterwards.
- Email addresses are confirmed by a link; users change theirs under Settings → Profile, and resets go only to confirmed addresses.
- Two-factor authentication with authenticator apps (TOTP) and single-use recovery codes, set up under Settings → Security.
- Passkeys: sign in without a password, use one as the second step, or confirm sensitive actions with it; managed under Settings → Security.
- Signing in and confirming sensitive actions ask for a two-factor code when it’s set up; five wrong codes end the attempt.
- With `require_mfa_for_admins` (on by default), administration works only after signing in with a second factor.
- `slath admin reset-mfa` removes a user’s second factors after a lost device; audited, and the user is notified by email.
- Outgoing email over SMTP with retries; `slath admin send-test-email` and the admin Health page check the settings.
- Without SMTP settings, email features are hidden.
- `slath serve` waits up to a minute for the database at startup instead of failing at once.
- Long data migrations run in the background in resumable batches; `slath admin background-migrations` and the admin page Upgrades show progress and pause, resume, or retry them.
- Every release ships machine-readable upgrade notes, and releases without them fail the release checks.

### Fixed

- The Commits tab of a repository without commits, or whose default branch doesn’t exist yet, now explains that instead of showing “Not found”.

## [0.1.1] - 2026-11-01

Security hardening: the SSH login no longer shares the server’s system user. See `docs/admin/upgrading.md` before upgrading a systemd installation.

### Security

- The SSH login `git` can be a separate system user that reaches only the server’s socket; Git for SSH now runs in the server, so the login can’t read repositories or secrets.
- The container image and the Compose setup separate the SSH login by default, and the sshd container no longer mounts the data volume.
- `slath config check` fails if the SSH login’s group can read the data directory, the master key, or the database URL file.

### Added

- `storage.socket_group` lets the SSH login’s group connect to the server’s socket. Without it, only the server’s own user can, as before.

### Changed

- The sshd drop-in runs `slath ssh-keys` as `git` instead of `slath`, and the systemd files create `git` as its own user. See `docs/admin/upgrading.md` for existing installations.
- The install guide shows how to trust only the reverse proxy’s actual subnet instead of a broad private range.

## [0.1.0] - 2026-11-01

First release: self-hosted Git and Jujutsu hosting for small teams.

### Added

- Cargo workspace with the `core`, `db`, `git`, `markup`, `auth`, `service`, `http`, and `ci` crates, the `slath` binary, strict workspace lints, and `just check`.
- License texts under `LICENSES/`, a `cargo deny` policy, and a check that no Apache-2.0 crate depends on an AGPL crate.
- Core types: UUIDv7 IDs, name validation with reserved names, the redacting `Secret<T>`, and authorization types.
- Hardened Git runner: scrubbed environment, fixed config, timeouts, output caps, concurrency limit, and a check for the newest stable Git.
- Validators for revisions, ref names, and paths; an object reader over `git cat-file`; a byte-exact commit parser that exposes jj change IDs.
- CI running `just check`, an MSRV build, and `scripts/guards.sh`, which enforces SPDX headers, no shells, no `|safe`, and no third-party URLs.
- Developer environment: PostgreSQL 18 via `deploy/dev/compose.yml`, `just setup`, `just dev-db`, and `docs/dev/setup.md`.
- Database layer: connection pool, embedded migrations with a schema version check, and the first schema.
- Durable job queue with dedupe keys, `SKIP LOCKED` leases, heartbeats, exponential backoff, a dead state, and `LISTEN/NOTIFY` wake-ups.
- Deterministic Git fixture generators with identical OIDs on every run, and installers for SHA-256-pinned Git and jj versions.
- Conformance harness: JUnit output and `just conformance-report`, which maps `conf_*` tests to conformance cases.
- Git smart HTTP (protocol v0 and v2) with managed pre- and post-receive hooks that talk to the server over a 0600 Unix socket and fail closed.
- Git over SSH through OpenSSH: `slath ssh-keys` and `slath ssh-serve` allow only fetch and push on permitted repositories; shells and forwarding are refused.
- `deploy/sshd/slath.conf`, the sshd drop-in, tested against a containerized sshd.
- Jujutsu compatibility tests: `jj git clone` and `jj git push` over HTTPS and SSH for every pinned jj version.
- README with the project’s purpose, status, and development quick start.
- TOML configuration with `SLATH__<SECTION>__<KEY>` overrides, typed defaults, all limits under `[limits]`, and errors naming unknown keys.
- `slath config check`, `slath version`, `slath migrate`, and `slath admin gen-key`; admin commands accept `--output json`.
- HTTP server basics: request IDs, access logs, Prometheus metrics on a separate listener, body limits, and security headers with a CSP nonce.
- RFC 9457 problem JSON for API errors, HTML error pages for the UI, and `/-/healthz`, `/-/readyz`, and `/-/csp-report`.
- UI shell: Askama layouts with landmarks and skip link, and a Vite bundle (htmx 4 with `hx-csp`) embedded under content-hashed URLs.
- Development-only component catalog at `/-/design`.
- Browser tests (`just test-e2e`) in Chromium, Firefox, and WebKit, light and dark, desktop and touch, with axe accessibility checks.
- Weave design tokens: light, dark, and high-contrast colors plus typography, spacing, radii, motion, and density, with contrast checks.
- Bundled Source Sans 3 and JetBrains Mono fonts (OFL-1.1) with metric-matched fallbacks, and a Lucide (ISC) icon sprite.
- `THIRD-PARTY-NOTICES.md` lists every bundled component; `just check` fails if one is missing.
- Local accounts: `slath admin create-user`, Argon2id password hashes, and a 12–1024 character password policy.
- Sign-in and sign-out with hashed session cookies, idle and absolute expiry, and throttling per account and per IP.
- CSRF protection for every state-changing browser request: same-origin checks plus a token.
- Account settings: display name, generated avatar, password change, and a sessions list with sign-out per session or everywhere.
- Sudo mode: sensitive actions ask for the password again, valid for 15 minutes.
- Personal access tokens with scopes and expiry, shown once and stored only as a hash.
- `/api/v1` accepts only `Authorization: Bearer` tokens and ignores cookies.
- SSH keys in account settings: Ed25519, ECDSA, security keys, and RSA of at least 3072 bits; weak or malformed keys are rejected with a reason.
- Organizations with owners and members, a protected last owner, and profile pages at `/<name>`.
- Users and organizations share one case-insensitive namespace.
- Repositories: create in your namespace or an organization, with clone URLs and push instructions on the empty-repository page.
- Repository settings: description, default branch, visibility, rename with redirects for readers, archive, and collaborators with roles.
- Repository deletion: invisible at once, then kept in the trash for `maintenance.deleted_repo_days` before it’s purged.
- Authorization policy for every repository action, pinned by a 1444-cell matrix test; invisible resources answer “not found”.
- Git over HTTPS and SSH serve repositories from the database; HTTPS uses tokens as passwords, and private and missing repos look the same.
- Push policy: internal refs are refused, pushes need write access, archived repos are read-only, and moving tags needs the maintain role.
- Accepted pushes are recorded as push events, ref updates, and a ref snapshot.
- Reconciler: `slath fsck --reconcile` and `slath serve` repair database refs that differ from Git.
- Markdown rendering with an allowlist sanitizer, CSS-class syntax highlighting, and visible text-direction controls; pinned by an XSS corpus.
- Code browser: files, README, highlighted code with line anchors, history, commits with diffs, and branch and tag lists.
- Raw files are served as text, verified images, or downloads, always with a sandbox CSP; symlinks are served as their target text.
- Archive downloads as `.tar.gz` and `.zip`, with the code browser’s access rules, a timeout, a size cap, and a concurrency limit.
- REST API for the user, keys, tokens, organizations, members, repositories, settings, collaborators, refs, history, and file contents.
- API cursor pagination with `Link` headers, rate limits with `RateLimit-*` headers, and `Idempotency-Key` on mutating requests.
- OpenAPI document at `/api/v1/openapi.json`, committed as `docs/api/openapi.json`; contract tests check real responses against it.
- Append-only audit log of sign-ins, passwords, sudo, tokens, keys, organizations, and repositories, with no secrets; old entries are purged.
- Site administration at `/-/admin`: create, suspend, and promote users, restore deleted repositories, and view the audit log and health.
- Suspending a user signs them out everywhere and revokes their tokens.
- Organization owners see their organization’s audit log at `/<org>/-/audit`.
- `slath backup create` takes a consistent backup while the server runs, without `pg_dump`, with a checksummed manifest.
- `slath backup restore` verifies the whole backup first, never takes repository config from it, and reconciles afterwards.
- `docs/admin/backup.md` and `just test-backup-restore`, the restore drill.
- Release container image with the embedded UI, a pinned Git, and OpenSSH, running as an unprivileged user.
- `deploy/compose/` (PostgreSQL, Slath, sshd, optional Caddy TLS), `deploy/systemd/`, `deploy/slath.example.toml`, and `docs/admin/install.md`.
- `slath admin gen-key --output FILE` writes a new master key with mode 0600 and never replaces an existing one.
- `just test-compose` follows the install guide end to end and renders every page of the image with outbound networking disabled.
- Repository maintenance runs `git gc` after 50 pushes or daily, never twice at once on a repository, and records the repository size.
- Pushes warn when a repository exceeds `limits.repo_soft_quota_bytes`.
- Every HTTP route declares its access level; Clippy rejects routes without one.
- Security tests sweep every route as anonymous and as a stranger, and check the authorization matrix on every surface, including SSH.
- A log test checks that passwords, tokens, cookies, and keys never reach the log, even at debug level.
- Regression tests modeled on recent advisories in other forges and in Git, covering injection, traversal, authorization, XSS, and CSRF.
- Appearance menu in the header for theme and density, saved in cookies or the account, and rendered by the server for the first paint.
- Settings → Appearance sets theme, density, and code font size; touch screens get 44 px targets in every density.
- Weave components: menus, dialogs, drawers, toasts, and loading and error states, shown on the component catalog.
- `just css-lint` rejects raw colors, font sizes, spacing, and shadows outside the design tokens.

### Fixed

- API tokens without `user:read` could list the user’s organizations and their members.
- API tokens without `repo:read` could list the user’s private repositories.

[Unreleased]: https://github.com/slath-org/slath/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/slath-org/slath/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/slath-org/slath/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/slath-org/slath/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/slath-org/slath/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/slath-org/slath/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/slath-org/slath/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/slath-org/slath/releases/tag/v0.1.0
