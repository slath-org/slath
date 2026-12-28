<!--
SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Signing in elsewhere without a password

A job that deploys or signs something needs access to another service. You
can give it a password as a secret. Or the service can trust your
repository: the job then shows it a signed note from your Slath server that
says which repository, branch, and workflow it runs. There's nothing to
store, nothing to renew, and nothing that could leak and still work
tomorrow.

> Running workflows comes with the next release, which this page describes.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"curve": "basis", "wrappingWidth": 400, "nodeSpacing": 22, "rankSpacing": 48, "padding": 12}}}%%
flowchart LR
    accTitle: How a job signs in to another service
    accDescr: The job asks Slath for an identity and gets a signed one that is valid for five minutes. It shows the identity to the service. The service reads Slath's public keys, compares what the identity says with its rule, and gives the job access.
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

The technical name is OpenID Connect. Services that take identities of
GitHub Actions mostly take these, too, since they say the same things under
the same names.

## In the workflow

The job asks for the permission `id-token: write`. Actions and tools that
know GitHub's way then find what they need. By hand it's one request:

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

- `audience` names the service that the identity is for. Take a new one for
  each service: none can then use it at another.
- An identity is valid for five minutes. A step that needs one later asks
  again.
- `write-all` doesn't include this permission.

## In the service

Tell the service three things:

| What | Value |
| --- | --- |
| Issuer | the address of your Slath server, such as `https://git.example.org` |
| Audience | what the workflow asks for |
| Subject | `repo:acme@<ID>/shop@<ID>:ref:refs/heads/main` for the branch `main` of `acme/shop` |

**Always name the branch or tag.** Everyone who can push to the repository
can change the workflow on a branch of their own and get an identity there.
A rule for the whole repository would let all of them in. A rule for `main`
lets in what's on `main`, so [protect that branch](../admin/repositories.md).

The IDs belong to the owner and the repository. If one of the names is
given up and someone else takes it, the rule doesn't let them in. A job can
show you the subject once:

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

The subject of a merge request's run ends with `:pull_request` instead of a
branch.

## What it says

| Claim | Meaning |
| --- | --- |
| `sub` | The subject, as above |
| `repository`, `repository_owner`, `repository_visibility` | The repository. With `_id` at the end, the first two are IDs that never change |
| `ref`, `ref_type`, `sha` | The branch or tag, and the commit |
| `event_name`, `head_ref`, `base_ref` | What started the run; for a merge request also its branches |
| `workflow`, `workflow_ref`, `workflow_sha` | The workflow: its name, file, and commit |
| `job_workflow_ref`, `job_workflow_sha` | The same; services for signatures look for these names |
| `run_id`, `run_number`, `run_attempt`, `run_url` | The run |
| `job`, `job_id` | The job |
| `actor`, `actor_id` | Who started the run, if somebody did |
| `trust`, `runner_environment` | Always `trusted` and `self-hosted` |

The service therefore learns the names of your repository, branch, and
workflow, and who started the run. It learns no email address.

## Who gets one

Only jobs with code that people with write access have pushed. Code from
outside never gets one, and neither does code of bots, also where
[bots are trusted with secrets](security.md#code-of-bots). Such a job says
so at the start of its log.

## Signing with cosign

[cosign](https://github.com/sigstore/cosign) signs what a job has built
without a key that you'd have to keep: it shows the job's identity to
Fulcio, which answers with a certificate for a few minutes. The certificate
names the workflow, the commit, and the run.

Sigstore's public Fulcio only takes identities of servers it knows. If you
run one yourself, this configuration makes it take those of your server:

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

A job then signs like this, where `$FULCIO` is its address and `root.pem`
its root certificate:

```sh
cosign signing-config create --out signing.json \
  --fulcio="url=$FULCIO,api-version=1,start-time=2024-01-01T00:00:00Z,operator=us"
cosign trusted-root create --out root.json \
  --fulcio="url=$FULCIO,certificate-chain=root.pem"
cosign sign-blob --yes --signing-config signing.json --trusted-root root.json \
  --bundle tool.bundle tool
```

Fulcio gives out its root certificate at `/api/v1/rootCert`. Keep it in the
repository: whoever checks a signature needs it, too. Without
`--trusted-root`, cosign asks Sigstore's servers for theirs, and refuses
your certificates.

## What the service must reach

The service reads your server's public keys from
`/.well-known/openid-configuration` and `/.well-known/jwks.json`, over HTTPS.
If your server can only be reached in your network, this works only with
services there.

Slath makes a new key every 90 days and publishes it a day before using it.
You don't have to do anything. If someone else may have got hold of the
keys, [replace them](../admin/secrets.md#keys-for-the-identities-of-ci-jobs).
