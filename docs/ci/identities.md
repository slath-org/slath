<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Signing in elsewhere without a password

A job that deploys or signs something needs access to another service. You
could store a password for it as a secret, but there’s a better way: the
service can trust your repository directly. The job then shows it a signed
statement from your Slath server that says which repository, branch, and
workflow it belongs to. You don’t have to store or renew anything, and there’s
no password that could leak.

> Running workflows comes with the next release, which this page describes.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 48, "padding": 12}}}%%
flowchart LR
    accTitle: How a job signs in to another service
    accDescr: The job asks Slath for an identity and gets a signed one that is valid for five minutes. It shows the identity to the service. The service reads Slath’s public keys, compares what the identity says with its rule, and gives the job access.
    classDef client fill:#6F8F7F14,stroke:#6F8F7F,stroke-width:1.5px,rx:10,ry:10;
    classDef server fill:#4A5E55,stroke:#6F8F7F,stroke-width:1.5px,color:#FFFFFF,rx:10,ry:10;

    Job("Job"):::client
    Slath("Slath"):::server
    Service("Service<br/>with a rule for your repository"):::client

    Job -->|1. asks| Slath
    Slath -->|2. identity, 5 minutes| Job
    Job -->|3. shows it| Service
    Service -->|4. reads the public keys| Slath

    linkStyle default stroke:#6F8F7F,stroke-width:1.5px
```

The technical name for this is OpenID Connect. Most services that accept
identities from GitHub Actions also accept these, because they contain the same
information under the same names.

## In the workflow

The job needs the permission `id-token: write`. Actions and tools that work with
GitHub’s identities then find everything they need. If you want to do it
yourself, a single request is enough:

```yaml
name: Deploy
on:
  push:
    branches: [main]
jobs:
  deploy:
    runs-on: linux
    permissions:
      contents: read
      id-token: write
    steps:
      - uses: actions/checkout@v4
      - run: |
          curl -sSf -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
            "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=deploy.example.org" |
            jq -r .value > "$RUNNER_TEMP/identity"
          ./deploy.sh --identity "$RUNNER_TEMP/identity"
```

The image of the job needs `curl` and `jq`, which Debian’s image, the default,
doesn’t have.

The `audience` says which service the identity is for. Use a different one for
each service, so that none of them can use the identity to sign in to another.

An identity is valid for five minutes. If a later step needs one, it can simply
ask again.

The permission `write-all` doesn’t include `id-token`, so you always have to
name it.

## In the service

Your service needs to know three things:

| What | Value |
| --- | --- |
| Issuer | The address of your Slath server, for example `https://git.example.org` |
| Audience | The one that the workflow asks for |
| Subject | `repo:acme@<ID>/shop@<ID>:ref:refs/heads/main` for the branch `main` of `acme/shop` |

**Always include the branch or tag in the rule.** Everyone who can push to the
repository can change the workflow on a branch of their own and get an identity
there, so a rule for the whole repository would let all of them in. A rule for
`main` only accepts what’s on `main`, which is why you should also
[protect that branch](../user/branch-rules.md).

The IDs belong to the owner and the repository. If a name becomes free and
someone else takes it, they get another ID, and your rule doesn’t let them in.
You can let a job show you the subject once:

```yaml
name: Show the subject
on: workflow_dispatch
jobs:
  show:
    runs-on: linux
    permissions: {id-token: write}
    steps:
      - run: |
          curl -sSf -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
            "$ACTIONS_ID_TOKEN_REQUEST_URL" |
            jq -r '.value | split(".")[1] | gsub("-"; "+") | gsub("_"; "/") | @base64d | fromjson | .sub'
```

In a run of a merge request, the subject ends with `:pull_request` instead of a
branch.

## What the identity contains

| Claim | Meaning |
| --- | --- |
| `sub` | The subject, as described above |
| `repository`, `repository_owner`, `repository_visibility` | The repository. If you add `_id` to the first two, you get IDs that never change |
| `ref`, `ref_type`, `sha` | The branch or tag, and the commit |
| `event_name`, `head_ref`, `base_ref` | What started the run, and the branches if it was a merge request |
| `workflow`, `workflow_ref`, `workflow_sha` | The name, file, and commit of the workflow |
| `job_workflow_ref`, `job_workflow_sha` | The same file and commit, under the names that signing services look for |
| `run_id`, `run_number`, `run_attempt`, `run_url` | The run |
| `job`, `job_id` | The job |
| `actor`, `actor_id` | The person who started the run, if there was one |
| `trust`, `runner_environment` | Always `trusted` and `self-hosted` |

This means that the service learns the names of your repository, branch, and
workflow, and who started the run. It doesn’t learn anyone’s email address.

## Which jobs get an identity

Only jobs with code that was pushed by people with write access can get an
identity. Code from outside never gets one. Neither does the code of bots, even
if the repository [trusts them with secrets](security.md#code-of-bots). Such a
job says so at the beginning of its log.

## Signing with cosign

With [cosign](https://github.com/sigstore/cosign), a job can sign what it has
built, and you don’t have to look after a signing key. cosign shows the job’s
identity to a service called Fulcio and gets a certificate that is valid for a
few minutes. The certificate names the workflow, the commit, and the run.

Sigstore’s public Fulcio only accepts identities from servers it knows. If you
run your own Fulcio, you can use this configuration to make it accept those of
your server:

```yaml
oidc-issuers:
  https://git.example.org:
    issuer-url: https://git.example.org
    client-id: sigstore
    type: ci-provider
    ci-provider: slath
ci-issuer-metadata:
  slath:
    default-template-values:
      url: https://git.example.org
    extension-templates:
      build-config-uri: "{{ .url }}/{{ .workflow_ref }}"
      build-signer-digest: job_workflow_sha
      build-trigger: event_name
      run-invocation-uri: run_url
      runner-environment: runner_environment
      source-repository-digest: sha
      source-repository-identifier: repository_id
      source-repository-ref: ref
      source-repository-uri: "{{ .url }}/{{ .repository }}"
    subject-alternative-name-template: "{{ .url }}/{{ .job_workflow_ref }}"
```

A job can then sign like this. `$FULCIO` is the address of your Fulcio, and
`root.pem` is its root certificate:

```sh
cosign signing-config create --out signing.json \
  --fulcio="url=$FULCIO,api-version=1,start-time=2024-01-01T00:00:00Z,operator=us"
cosign trusted-root create --out root.json \
  --fulcio="url=$FULCIO,certificate-chain=root.pem"
cosign sign-blob --yes --signing-config signing.json --trusted-root root.json \
  --bundle tool.bundle tool
```

You can download the root certificate from Fulcio at `/api/v1/rootCert`. Keep it
in your repository, because everyone who checks a signature needs it, too. If
you leave out `--trusted-root`, cosign asks Sigstore’s servers for their
certificates and rejects yours.

## What the service must be able to reach

The service reads your server’s public keys from
`/.well-known/openid-configuration` and `/.well-known/jwks.json`, over HTTPS. If
your server can only be reached from your own network, this only works for
services in the same network.

Slath creates a new key every 90 days and publishes it a day before it’s used,
so you don’t have to do anything. If you think that someone else has the keys,
you can [replace them](../admin/secrets.md#keys-for-the-identities-of-ci-jobs).
