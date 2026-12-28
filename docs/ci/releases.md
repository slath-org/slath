<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Releasing from CI

A workflow can build your files when you push a tag, and publish them as a
[release](../user/releases.md). It needs no stored token: the job's own
token may do it if the workflow asks for `contents: write`.

> Running workflows comes with the next release, which this page describes.

This workflow runs for every tag that begins with `v`. Your `build.sh` puts
the files into `dist/`; their names have no spaces. The job's image needs
`curl` 7.82 or newer and `jq`.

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

It first makes a draft, then adds the files, and publishes the draft last,
with the names and SHA-256 of what it has built. If the draft has other
files, Slath refuses. So nobody sees a release that lacks a file, or has one
that somebody else has added.

If the job fails on the way, the draft stays: delete it on its page before
you run the job again.

To look at a release before others do, leave out the last line. You then
publish the draft on its page.

## What such a job may do

- **Only the job that asks.** Give `contents: write` to the job that
  publishes, not to the whole workflow. Tests then run without it.
- **Only code of people.** A job can't prepare or publish a release if its
  run is one of [code from outside](security.md), or if a bot has had a part
  in it. Such a run may still build and test.
- **Not withdraw.** That takes a person with the maintain role.

The page of the release names the run that published it.

Anyone who can push a tag that starts the workflow can publish this way.
[Tag rules](../admin/repositories.md#tag-rules) decide who that is.

## Actions made for GitHub

Actions that create releases, such as `softprops/action-gh-release`, talk to
GitHub's own API and don't work here. Use the step above instead.
