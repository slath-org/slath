<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Releasing from CI

A workflow can build your files when you push a tag and publish them as a
[release](../user/releases.md). You don't need to store a token for this,
because the job can use its own if the workflow asks for `contents: write`.

> Running workflows comes with the next release, which this page describes.

The following workflow runs for every tag that begins with `v`. It expects a
`build.sh` that puts your files into `dist/`, and the names of these files must
not contain spaces. The image of the job needs `curl` 7.82 or newer and `jq`.

```yaml
name: Release
on:
  push:
    tags: ['v*']
permissions:
  contents: read
jobs:
  release:
    runs-on: linux
    permissions:
      contents: write
    steps:
      - uses: actions/checkout@v6
      - name: Build
        run: ./build.sh
      - name: Publish
        env:
          TOKEN: ${{ github.token }}
          TAG: ${{ github.ref_name }}
          RELEASES: ${{ github.api_url }}/repos/${{ github.repository }}/releases
        run: |
          set -eo pipefail
          call() { curl -sSf -H "Authorization: Bearer $TOKEN" "$@"; }
          draft="$(call --json "$(jq -n '{tag: env.TAG}')" "$RELEASES" | jq -r .id)"
          cd dist
          for file in *; do
            call -T "$file" "$RELEASES/$draft/assets/$file"
          done
          files="$(sha256sum * | jq -Rn '[inputs | split("  ") | {name: .[1], sha256: .[0]}]')"
          call --json "{\"expected_assets\": $files}" "$RELEASES/$draft/publish"
```

The workflow creates a draft first, then uploads the files, and publishes the
draft at the end. When it publishes, it sends the names and SHA-256 checksums
of the files it has built, and Slath refuses if the draft contains anything
else. This way, nobody ever sees a release where a file is missing, or one that
contains a file from someone else.

If the job fails on the way, the draft is still there. Delete it on its page
before you run the job again.

If you'd like to look at a release before everyone else can see it, leave out
the last line and publish the draft on its page.

## What such a job may do

It's best to give `contents: write` only to the job that publishes, and not to
the whole workflow. Your tests then run without it.

A job can only prepare or publish a release if its code comes from people with
write access. This isn't possible for
[code from outside](security.md#whose-code-runs), or if a bot was involved in
the run. Such runs can still build and test. No job can withdraw a release.
That takes a person with the maintain role.

Anyone who can push a tag that starts the workflow can publish a release this
way. You can use [tag rules](../user/branch-rules.md#rules-for-tags) to decide
who that is. The page of the release shows which run has published it.

## Actions made for GitHub

Actions that create releases, such as `softprops/action-gh-release`, use
GitHub's own API and don't work here. Use the step from the workflow above
instead.
