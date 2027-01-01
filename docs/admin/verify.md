<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Verifying a release

Every release since 0.3.0 is signed, so you can check that a file really comes
from us. Please do this before you install Slath, and again before each update.

The release workflow signs the binaries, `SHA256SUMS`, the Compose bundle, and
the container image with Sigstore. From 0.5.0 on, it also signs `slath-runner`.
It uses its own GitHub identity for this, so there’s no long-lived key that
someone could steal. The signature also contains the provenance of a file,
which says which workflow has built it, and from which tag and commit.

A valid signature proves that Slath’s release workflow has built the file from
the release tag. It doesn’t prove that the code has no bugs.

## With the GitHub CLI

Download the file for your machine and verify it:

```sh
v=0.4.1
gh release download "v$v" --repo slath-org/slath --pattern "slath-$v-x86_64-linux"
gh attestation verify "slath-$v-x86_64-linux" --repo slath-org/slath \
    --signer-workflow slath-org/slath/.github/workflows/release.yml \
    --source-ref "refs/tags/v$v"
```

You can verify the container image in the same way:

```sh
gh attestation verify "oci://ghcr.io/slath-org/slath:$v" --repo slath-org/slath \
    --signer-workflow slath-org/slath/.github/workflows/release.yml \
    --source-ref "refs/tags/v$v"
```

If you want to set up a machine for CI jobs, take
`slath-runner-$v-x86_64-linux` instead. For ARM64, the name contains `aarch64`,
and for a Mac, it contains `macos`.

Please make sure that `--source-ref` has the version that you want to install,
because the signature of an older release is valid, too.

## Offline

You can also verify files on a machine without access to the internet. Each
release has a signature bundle, `slath-<version>.sigstore.json`. On a machine
that is online, download it together with the files. You also need Sigstore’s
trusted root, but only once:

```sh
gh release download "v$v" --repo slath-org/slath --pattern "slath-$v.sigstore.json"
gh attestation trusted-root > trusted_root.jsonl
```

Then verify the files on the offline machine:

```sh
gh attestation verify "slath-$v-x86_64-linux" --bundle "slath-$v.sigstore.json" \
    --custom-trusted-root trusted_root.jsonl --repo slath-org/slath \
    --signer-workflow slath-org/slath/.github/workflows/release.yml \
    --source-ref "refs/tags/v$v"
```

## With cosign

If you prefer cosign, you can use this command:

```sh
cosign verify-blob-attestation --new-bundle-format \
    --bundle "slath-$v.sigstore.json" --type slsaprovenance1 \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com \
    --certificate-identity "https://github.com/slath-org/slath/.github/workflows/release.yml@refs/tags/v$v" \
    "slath-$v-x86_64-linux"
```

## Checksums

`SHA256SUMS` contains the checksums of all files that you can install, and it’s
signed as well. Once you’ve verified it, you can check the files that you’ve
downloaded with `sha256sum -c --ignore-missing SHA256SUMS`.
