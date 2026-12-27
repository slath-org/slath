// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `/-/design`: the living component catalog (development builds only).

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use serde::Deserialize;

use super::{HxRequest, PageCtx, render, render_hx};
use crate::AppState;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

#[derive(Deserialize)]
pub struct DemoQuery {
    #[serde(default)]
    count: u32,
}

/// The icons in the sprite, in allowlist order.
fn icon_names() -> Vec<&'static str> {
    include_str!("../../../../web/src/icons/icons.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// A diff with every kind of file and change, rendered by the same
/// templates as real diffs: changed characters, several hunks, a long
/// line, a whitespace-only file, a rename, a binary file, and a generated
/// one.
const REVIEW_DIFF: &str = concat!(
    "diff --git a/src/config.rs b/src/config.rs\n",
    "index 1111111..2222222 100644\n",
    "--- a/src/config.rs\n",
    "+++ b/src/config.rs\n",
    "@@ -1,6 +1,6 @@ pub struct Config {\n",
    " pub struct Config {\n",
    "-    pub timeout: u32,\n",
    "+    pub timeout_secs: u32,\n",
    "     pub retries: u8,\n",
    "-    pub url: String,\n",
    "+    pub url: Url,\n",
    " }\n",
    "@@ -40,4 +40,5 @@ impl Config {\n",
    "     fn load(path: &Path) -> Result<Self> {\n",
    "-        let text = std::fs::read_to_string(path)?;\n",
    "+        let text = std::fs::read_to_string(path).context(\"reading the configuration\")?;\n",
    "+        // A comment long enough to need scrolling sideways, so the line numbers and markers stay where they are while the code moves.\n",
    "         toml::from_str(&text)\n",
    "     }\n",
    "diff --git a/README.md b/README.md\n",
    "index 3333333..4444444 100644\n",
    "--- a/README.md\n",
    "+++ b/README.md\n",
    "@@ -1,2 +1,2 @@\n",
    "-# Demo  project\n",
    "+# Demo project\n",
    " Read the guide first.\n",
    "diff --git a/docs/old.md b/docs/new.md\n",
    "similarity index 100%\n",
    "rename from docs/old.md\n",
    "rename to docs/new.md\n",
    "diff --git a/assets/logo.png b/assets/logo.png\n",
    "index 5555555..6666666 100644\n",
    "Binary files a/assets/logo.png and b/assets/logo.png differ\n",
);

#[derive(Template)]
#[template(path = "design.html")]
struct Catalog {
    ctx: PageCtx,
    count: u32,
}

#[derive(Template)]
#[template(path = "design_demo.html")]
struct DemoFragment {
    ctx: PageCtx,
    count: u32,
}

/// `GET /-/design[?count=N]`: the index of every component and its status.
/// The counter is the progressive-enhancement sample: a plain link without
/// JavaScript, an htmx fragment swap with it.
pub async fn catalog(ctx: PageCtx, hx: HxRequest, Query(q): Query<DemoQuery>) -> Response {
    let count = q.count.min(1_000_000);
    render_hx(
        hx,
        &Catalog {
            ctx: ctx.clone(),
            count,
        },
        &DemoFragment { ctx, count },
    )
}

/// The foundations family: typography, code, buttons, icons.
#[derive(Template)]
#[template(path = "design/foundations.html")]
struct FoundationsFamily {
    ctx: PageCtx,
    icons: Vec<&'static str>,
}

/// The code family: the code pages' parts, diffs, rendered Markdown, the
/// editor.
#[derive(Template)]
#[template(path = "design/code.html")]
struct CodeFamily {
    ctx: PageCtx,
    diff: super::diff::DiffView,
    recent: super::Time,
    /// A drawn diagram and one that can't be drawn, as documents show them.
    diagrams: super::MarkupHtml,
    /// The clone menu's tool: not known, so Git first.
    tool: super::repos::ToolChoice,
}

/// The diagram component's examples: a flowchart, and a block Mermaid
/// can't read.
const DEMO_DIAGRAMS: &str = "```mermaid\nflowchart LR\n  accTitle: Sorting photos\n  \
    accDescr: Photos are read, sorted by the day they were taken, and saved\n  \
    read[Read photos] --> sort{Taken on one day?}\n  sort -->|yes| folder[One folder]\n  \
    sort -->|no| days[A folder per day]\n```\n\n```mermaid\nflowchart LR\n  a -->\n```\n";

/// The layout family: stack, cluster, page, section, subsection, frame.
#[derive(Template)]
#[template(path = "design/layout.html")]
struct LayoutFamily {
    ctx: PageCtx,
}

/// The messages family: notices, summaries, empty and busy states.
#[derive(Template)]
#[template(path = "design/messages.html")]
struct MessagesFamily {
    ctx: PageCtx,
}

/// The forms family: fields, questions, groups, buttons, danger.
#[derive(Template)]
#[template(path = "design/forms.html")]
struct FormsFamily {
    ctx: PageCtx,
}

/// The disclosure family: disclosures, menus, the reply box.
#[derive(Template)]
#[template(path = "design/disclosure.html")]
struct DisclosureFamily {
    ctx: PageCtx,
}

/// The lists family: list rows, tables, facts, the pager.
#[derive(Template)]
#[template(path = "design/lists.html")]
struct ListsFamily {
    ctx: PageCtx,
    demo_bar: super::projects::ReadinessBar,
    outcome_bar: super::projects::ReadinessBar,
}

/// The CI family: the rows of a run, and logs.
#[derive(Template)]
#[template(path = "design/ci.html")]
struct CiFamily {
    ctx: PageCtx,
}

/// The people family: avatars, account names, Git identities.
#[derive(Template)]
#[template(path = "design/people.html")]
struct PeopleFamily {
    ctx: PageCtx,
    few: Vec<String>,
    many: Vec<String>,
    no_teams: Vec<String>,
    release_team: Vec<String>,
}

/// The basic controls family: links, tooltips, times, hashes, paths.
#[derive(Template)]
#[template(path = "design/controls.html")]
struct ControlsFamily {
    ctx: PageCtx,
    recent: super::Time,
    soon: super::Time,
    older: super::Time,
    oid: String,
}

/// The timeline and status family: status lines, the readiness card,
/// the timeline, threads, badges.
#[derive(Template)]
#[template(path = "design/review.html")]
struct ReviewFamily {
    ctx: PageCtx,
    recent: super::Time,
    older: super::Time,
}

/// The frame family: global bar, navigation levels, context headers.
#[derive(Template)]
#[template(path = "design/frame.html")]
struct FrameFamily {
    ctx: PageCtx,
}

/// `GET /-/design/{family}`: one family of components, each with its
/// contract and examples.
async fn family(
    State(state): State<AppState>,
    ctx: PageCtx,
    hx: HxRequest,
    Path(name): Path<String>,
    Query(dq): Query<super::diff::DiffQuery>,
) -> Result<Response, AppError> {
    match name.as_str() {
        "foundations" => Ok(render(&FoundationsFamily {
            ctx,
            icons: icon_names(),
        })),
        "code" => {
            let diff = super::diff::view(
                &slath_git::diff::parse(REVIEW_DIFF.as_bytes(), usize::MAX, usize::MAX),
                &state.config.limits,
                &std::collections::HashSet::new(),
                &super::diff::sample_highlights(REVIEW_DIFF.as_bytes(), &state.config.limits),
                &dq,
                &ctx,
                "/-/design/code".to_owned(),
            );
            let limits = &state.config.limits;
            let opts = slath_markup::MarkdownOptions {
                external_images: false,
                diagrams: Some(slath_markup::DiagramOptions {
                    max_source_bytes: limits.diagram_max_source_bytes.as_usize(),
                    per_document: limits.diagrams_per_document,
                    timeout: limits.diagram_render_timeout.0,
                    icons_url: ctx.icons_url.as_str().into(),
                }),
                ..slath_markup::MarkdownOptions::default()
            };
            let page = CodeFamily {
                ctx: ctx.clone(),
                diff,
                recent: (time::OffsetDateTime::now_utc() - time::Duration::hours(3)).into(),
                diagrams: super::MarkupHtml::from_markup(slath_markup::render_markdown_at(
                    DEMO_DIAGRAMS,
                    opts,
                    None,
                )),
                tool: super::repos::ToolChoice::default(),
            };
            super::diff::respond(&state, hx, &ctx, &page.diff, &page).await
        }
        "layout" => Ok(render(&LayoutFamily { ctx })),
        "messages" => Ok(render(&MessagesFamily { ctx })),
        "forms" => Ok(render(&FormsFamily { ctx })),
        "disclosure" => Ok(render(&DisclosureFamily { ctx })),
        "lists" => Ok(render(&ListsFamily {
            ctx,
            outcome_bar: super::projects::ReadinessBar::of(&[
                ("done", 14, "held"),
                ("changed", 3, "changed again"),
                ("blocking", 1, "reverted"),
                ("unknown", 2, "too recent to say"),
            ]),
            demo_bar: super::projects::ReadinessBar::new(
                slath_service::projects::ReadinessCounts {
                    ready: 2,
                    blocking: 1,
                    waiting: 2,
                    unknown: 1,
                },
            ),
        })),
        "ci" => Ok(render(&CiFamily { ctx })),
        "controls" => {
            let now = time::OffsetDateTime::now_utc();
            Ok(render(&ControlsFamily {
                ctx,
                recent: (now - time::Duration::hours(3)).into(),
                soon: (now + time::Duration::days(2) + time::Duration::hours(1)).into(),
                older: (now - time::Duration::days(40)).into(),
                oid: "a1e62f5c7d0b9a8e3f41c2d6b7e8f90a1b2c3d4e".to_owned(),
            }))
        }
        "frame" => Ok(render(&FrameFamily { ctx })),
        "review" => {
            let now = time::OffsetDateTime::now_utc();
            Ok(render(&ReviewFamily {
                ctx,
                recent: (now - time::Duration::hours(2)).into(),
                older: (now - time::Duration::days(12)).into(),
            }))
        }
        "people" => {
            let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect();
            Ok(render(&PeopleFamily {
                ctx,
                few: names(&["alice", "bob"]),
                many: names(&["alice", "bob", "carol", "dee", "eve"]),
                no_teams: Vec::new(),
                release_team: names(&["acme/release"]),
            }))
        }
        _ => Err(AppError::not_found()),
    }
}

pub fn router() -> axum::Router<AppState> {
    axum::Router::new()
        .route_as("/-/design", Access::Public, axum::routing::get(catalog))
        .route_as(
            "/-/design/{family}",
            Access::Public,
            axum::routing::get(family),
        )
}
