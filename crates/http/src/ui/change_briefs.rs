// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Change briefs in the UI: the Brief section of a change's page (the
//! shown version's newest edit), the comparison of two versions' briefs,
//! and the page that writes one
//! (`…/merge-requests/{n}/changes/{change}/brief`). A brief is its
//! author's claim, shown as plain text: a list of items, grouped by kind.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Router};
use slath_db::merge_requests::MergeRequest;
use slath_service::brief_schema::{Anchor, Compared, Item, Kind, SCHEMA, Side, compare, numbered};
use slath_service::change_briefs::ChangeBrief;
use slath_service::{FieldError, ServiceError};

use super::repos::RepoHeader;
use super::settings::error_for;
use super::{PageCtx, Time, Who, render};
use crate::AppState;
use crate::attachments::unreadable;
use crate::auth::RequireSession;
use crate::error::AppError;
use crate::routes::{Access, RouteExt};

/// A version's brief as the change's page shows it.
pub struct BriefView {
    pub id: String,
    pub author: Who,
    pub created: Time,
    /// How many edits the version's brief has (1 without edits).
    pub edits: usize,
    /// Its items, by kind in the order a brief shows them.
    pub items: Vec<ItemView>,
    /// When an item points at the code: how many changed hunks they point
    /// at, of how many, and the others.
    pub coverage: Option<CoverageView>,
}

/// Claimed coverage as the brief shows it.
pub struct CoverageView {
    pub covered: usize,
    pub hunks: usize,
    /// The first hunks no item points at ("big.txt, lines 1–30"), with
    /// links into the diff once found, and how many more there are.
    pub uncovered: Vec<(String, Option<String>)>,
    pub more: usize,
    places: Vec<slath_service::brief_schema::HunkPlace>,
}

impl CoverageView {
    /// The hunks pointed at and the others, as a bar beside the words.
    pub(crate) fn bar(&self) -> super::projects::ReadinessBar {
        let n = |v: usize| i64::try_from(v).unwrap_or(i64::MAX);
        super::projects::ReadinessBar::of(&[
            ("done", n(self.covered), "pointed at"),
            (
                "unknown",
                n(self.hunks.saturating_sub(self.covered)),
                "not pointed at",
            ),
        ])
    }
}

/// The most uncovered hunks the brief lists by name.
const UNCOVERED_LISTED: usize = 10;

impl CoverageView {
    fn new(c: &slath_service::brief_schema::Coverage) -> Self {
        let name = |h: &slath_service::brief_schema::HunkPlace| {
            let (start, n, removed) = if h.new_lines > 0 {
                (h.new_start, h.new_lines, "")
            } else {
                (h.old_start, h.old_lines, " (removed)")
            };
            if n <= 1 {
                format!("{}, line {start}{removed}", h.path)
            } else {
                format!("{}, lines {start}–{}{removed}", h.path, start + n - 1)
            }
        };
        Self {
            covered: c.covered,
            hunks: c.hunks,
            uncovered: c
                .uncovered
                .iter()
                .take(UNCOVERED_LISTED)
                .map(|h| (name(h), None))
                .collect(),
            more: c.uncovered.len().saturating_sub(UNCOVERED_LISTED),
            places: c.uncovered.clone(),
        }
    }
}

/// One item of the shown brief, with the threads on it.
pub struct ItemView {
    /// Its index in the edit's items, and its name ("Effect 2").
    pub index: usize,
    pub name: String,
    pub text: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// Where it points, as links into the diff below once they're found.
    pub places: Vec<Place>,
    /// Each thread's ID, starter, number of comments, and whether it's
    /// resolved.
    pub threads: Vec<(String, Who, usize, bool)>,
    /// Opens the comment form under the item, for those who may comment.
    pub comment_href: Option<String>,
    /// The comment form is open here.
    pub form_open: bool,
    /// Under the last verification item: the checks reported on the
    /// version's own commit (context, state, reporter), since what it
    /// claims can be held against them, and never statuses of another
    /// commit.
    pub checks: Option<Vec<(String, String, Who)>>,
    /// Its images: of the item as a whole, and an effect's before and
    /// after.
    pub images: Vec<ImageView>,
    pub before_images: Vec<ImageView>,
    pub after_images: Vec<ImageView>,
    /// A carried item's images stay on their version: how many, and
    /// where ("2 images on version 2").
    pub images_elsewhere: Option<(String, Option<String>)>,
}

/// An image of a brief item: shown inline, or the note that it was
/// removed.
pub struct ImageView {
    pub src: String,
    pub alt: String,
    pub removed: Option<String>,
    /// The page that removes it, for its uploader and admins.
    pub remove: Option<String>,
}

impl ImageView {
    fn of(
        m: &slath_service::brief_schema::Media,
        brief: &ChangeBrief,
        remove: Removal,
    ) -> Option<Self> {
        let id = m.attachment()?;
        let info = brief.media.get(&id)?;
        let may = remove.any || (remove.own.is_some() && remove.own == info.uploader_id);
        Some(Self {
            remove: (may && info.removed.is_none()).then(|| {
                // The attachment's page path, with `remove` in place of
                // its file name.
                let base = info.url.rsplit_once("/attachments/").map_or("", |(b, _)| b);
                format!("{base}/-/attachments/{id}/remove")
            }),
            src: info.url.clone(),
            alt: m.alt.clone(),
            removed: info.removed.as_ref().map(|(_, by)| match by {
                Some(name) => format!("Image removed by @{name}"),
                None => "Image removed".to_owned(),
            }),
        })
    }
}

/// A place an item points at.
pub struct Place {
    /// As written: `src/a.rs:10–20`.
    pub text: String,
    anchor: Anchor,
    /// The hunk (or the file) in the page's diff.
    pub href: Option<String>,
}

impl Place {
    fn new(a: &Anchor) -> Self {
        Self {
            text: a
                .notation()
                .replacen('-', "–", usize::from(a.lines().is_some())),
            anchor: a.clone(),
            href: None,
        }
    }
}

/// Who views the change's page, as the brief section needs it.
pub struct Viewer<'a> {
    pub subject: &'a slath_core::authz::Subject,
    /// May write briefs (the latest version's) and comment.
    pub write: bool,
    pub comment: bool,
    /// The item whose comment form is open (`?brief_comment=`).
    pub open: Option<usize>,
    /// Which images they may remove.
    pub remove: Removal,
}

/// Which attachments a viewer may remove: their own, and anyone's for
/// repository admins.
#[derive(Clone, Copy, Default)]
pub struct Removal {
    pub own: Option<slath_core::ids::UserId>,
    pub any: bool,
}

impl Removal {
    #[must_use]
    pub fn of(s: &slath_core::authz::Subject, a: &slath_service::repos::RepoAccess) -> Self {
        use slath_core::authz::{Action, Subject};
        Self {
            own: match s {
                Subject::User { id, .. } if a.can(s, Action::AttachmentRemoveOwn) => Some(*id),
                _ => None,
            },
            any: a.can(s, Action::AttachmentRemove),
        }
    }
}

/// One item of two versions' briefs compared: its name, `new`,
/// `updated`, or `removed`, and its lines compared.
pub struct ItemDiff {
    pub name: String,
    pub mark: &'static str,
    /// Its text compared; `None` when only its images changed.
    pub diff: Option<Result<Vec<super::merge_requests::DescriptionLine>, ()>>,
    /// Images added and removed, by digest and role: `added` or
    /// `removed`, and the image as "After image: <alt>".
    pub images: Vec<(&'static str, String)>,
}

/// A brief's items with each image named by its digest, so that the same
/// picture uploaded again compares as the same.
fn by_digest(v: &ChangeBrief) -> Vec<Item> {
    let mut items = v.items.clone();
    for m in items.iter_mut().flat_map(|i| i.media.iter_mut()) {
        if let Some(info) = m.attachment().and_then(|id| v.media.get(&id)) {
            m.id.clone_from(&info.sha256);
        }
    }
    items
}

/// The images of `new` that `old` lacks (by digest and role), as
/// "After image: <alt>".
fn images_beyond(new: &Item, old: Option<&Item>) -> Vec<String> {
    new.media
        .iter()
        .filter(|m| !old.is_some_and(|o| o.media.iter().any(|x| x.id == m.id && x.role == m.role)))
        .map(|m| {
            let what = match m.role {
                Some(slath_service::brief_schema::Role::Before) => "Before image",
                Some(slath_service::brief_schema::Role::After) => "After image",
                None => "Image",
            };
            format!("{what}: {}", m.alt)
        })
        .collect()
}

/// An earlier version's items shown on a version without a brief: those
/// whose lines are unchanged here, at their places here.
pub struct CarriedView {
    /// What it's from ("version 1", "revision 2"), and as a mark ("v1").
    pub from: String,
    pub mark: String,
    /// The earlier brief's page (a change version's; a revision's brief
    /// has none of its own).
    pub href: Option<String>,
    pub items: Vec<ItemView>,
    /// How many of its items stay there.
    pub left: usize,
}

/// What the change's page shows of briefs.
pub struct BriefParts {
    /// The shown version's brief, when not comparing.
    pub shown: Option<BriefView>,
    /// Without one: what carries forward from an earlier version's.
    pub carried: Option<CarriedView>,
    /// The items that differ when comparing two versions, and how many
    /// are the same.
    pub changed: Vec<ItemDiff>,
    pub unchanged: usize,
    /// The page that writes the brief of the latest version, for those
    /// who may, with whether one exists.
    pub write: Option<(String, bool)>,
    /// Where an item's comment form posts, and the page it returns to.
    pub threads_action: String,
    pub back: String,
    /// What the brief is of (`version`, `revision`), and why to write one.
    pub what: &'static str,
    pub write_hint: &'static str,
}

const VERSION_HINT: &str = "for reviewers: what this version is for and how it was checked.";

impl BriefParts {
    /// Links each place of the shown brief to its hunk in `diff` (or to
    /// its file, when the hunk isn't loaded).
    pub fn link(&mut self, diff: &mut super::diff::DiffView) {
        if let Some(c) = &mut self.carried {
            link_places(&mut c.items, diff);
        }
        let Some(b) = &mut self.shown else { return };
        // Hunks no item points at say so in their header, and the brief
        // links to them.
        if let Some(c) = &mut b.coverage {
            let hrefs = mark(&c.places, diff);
            for (entry, href) in c.uncovered.iter_mut().zip(hrefs) {
                entry.1 = href;
            }
        }
        link_places(&mut b.items, diff);
    }

    /// "1 new, 1 updated, 3 unchanged" for a comparison.
    #[must_use]
    pub fn summary(&self) -> String {
        let count = |mark: &str| self.changed.iter().filter(|d| d.mark == mark).count();
        [
            (count("new"), "new"),
            (count("updated"), "updated"),
            (count("removed"), "removed"),
            (self.unchanged, "unchanged"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// Marks the hunks of `diff` that no item of a brief points at, and
/// returns a link to each (its hunk, or its file while the hunk isn't
/// loaded).
fn mark(
    places: &[slath_service::brief_schema::HunkPlace],
    diff: &mut super::diff::DiffView,
) -> Vec<Option<String>> {
    places
        .iter()
        .map(|h| {
            let f = diff.files.iter_mut().find(|f| f.path == h.path)?;
            let found = f
                .hunks
                .iter()
                .position(|x| x.old_start == h.old_start && x.new_start == h.new_start);
            if let Some(k) = found {
                f.hunks[k].unbriefed = true;
            }
            Some(match found {
                Some(k) => format!("#{}-h{k}", f.anchor),
                None => format!("#{}", f.anchor),
            })
        })
        .collect()
}

/// Marks the hunks of `diff` that the brief's coverage `c` says no item
/// points at.
pub fn mark_unbriefed(c: &slath_service::brief_schema::Coverage, diff: &mut super::diff::DiffView) {
    mark(&c.uncovered, diff);
}

/// Links each place of `items` to its hunk in `diff` (or to its file,
/// when the hunk isn't loaded).
fn link_places(items: &mut [ItemView], diff: &super::diff::DiffView) {
    for p in items.iter_mut().flat_map(|i| i.places.iter_mut()) {
        let Some(f) = diff.files.iter().find(|f| f.path == p.anchor.path) else {
            continue;
        };
        let hunk = p.anchor.lines().and_then(|(start, _)| {
            let start = start.to_string();
            f.hunks.iter().position(|h| {
                h.lines.iter().any(|l| match p.anchor.side() {
                    Side::New => l.kind != "del" && l.new_no == start,
                    Side::Old => l.kind != "add" && l.old_no == start,
                })
            })
        });
        p.href = Some(match hunk {
            Some(k) => format!("#{}-h{k}", f.anchor),
            None => format!("#{}", f.anchor),
        });
    }
}

/// Indexes of `items` in the order a brief shows them: by kind, then as
/// the author ordered them.
fn shown_order(items: &[Item]) -> Vec<usize> {
    Kind::ALL
        .iter()
        .flat_map(|k| (0..items.len()).filter(move |i| items[*i].kind == *k))
        .collect()
}

/// The briefs of `change` for its page: `shown` is the version shown,
/// `from` the one compared from, `latest` the change's latest version's
/// commit; `writable` says whether the viewer may write briefs.
pub async fn parts(
    state: &AppState,
    m: &MergeRequest,
    (ns, repo, change): (&str, &str, &str),
    (shown, from, latest): (&str, Option<&str>, Option<&str>),
    viewer: &Viewer<'_>,
) -> Result<BriefParts, AppError> {
    let writable = viewer.write;
    let all = state
        .services
        .mr_change_briefs(m, change, None, 1000)
        .await?;
    let of = |commit: &str| all.iter().find(|b| b.brief.commit_oid == commit);
    let edits = |commit: &str| all.iter().filter(|b| b.brief.commit_oid == commit).count();
    let write = (writable && latest == Some(shown)).then(|| {
        (
            format!(
                "/{ns}/{repo}/merge-requests/{}/changes/{change}/brief",
                m.number
            ),
            of(shown).is_some(),
        )
    });
    let Some(from) = from else {
        let page = format!("/{ns}/{repo}/merge-requests/{}/changes/{change}", m.number);
        let carried = match of(shown) {
            Some(_) => None,
            None => state
                .services
                .carried_brief(m, change, shown)
                .await?
                .map(|c| carried_view(&c, Some(&page))),
        };
        let shown = match of(shown) {
            None => None,
            Some(v) => {
                let threads = state
                    .services
                    .brief_threads(viewer.subject, m, v.brief.id)
                    .await?;
                let mut b = view(v, edits(shown), &threads, &page, viewer);
                if let Some(it) = b
                    .items
                    .iter_mut()
                    .rev()
                    .find(|it| v.items[it.index].kind == Kind::Verification)
                {
                    let mut statuses = state
                        .services
                        .commit_statuses(viewer.subject, (ns, repo), shown)
                        .await?;
                    statuses.sort_by(|a, b| a.context.cmp(&b.context));
                    it.checks = Some(
                        statuses
                            .into_iter()
                            .map(|st| {
                                let who = Who::from(&st);
                                (st.context, st.state, who)
                            })
                            .collect(),
                    );
                }
                Some(b)
            }
        };
        return Ok(BriefParts {
            shown,
            carried,
            changed: Vec::new(),
            unchanged: 0,
            write,
            threads_action: format!("/{ns}/{repo}/merge-requests/{}/threads", m.number),
            back: page,
            what: "version",
            write_hint: VERSION_HINT,
        });
    };
    let old = of(from).map(by_digest).unwrap_or_default();
    let new = of(shown).map(by_digest).unwrap_or_default();
    let (old_names, new_names) = (numbered(&old), numbered(&new));
    let lines = |it: &Item| it.lines().join("\n");
    let mut changed = Vec::new();
    let mut unchanged = 0;
    for c in compare(&old, &new) {
        let (name, mark, (o, n)) = match c {
            Compared::Same(..) => {
                unchanged += 1;
                continue;
            }
            Compared::Updated(i, j) => (&new_names[j].1, "updated", (Some(&old[i]), Some(&new[j]))),
            Compared::New(j) => (&new_names[j].1, "new", (None, Some(&new[j]))),
            Compared::Removed(i) => (&old_names[i].1, "removed", (Some(&old[i]), None)),
        };
        let text = |it: Option<&Item>| it.map(lines).unwrap_or_default();
        let diff = super::merge_requests::description_diff(&text(o), &text(n));
        let mut images: Vec<(&'static str, String)> = Vec::new();
        if let Some(n) = n {
            images.extend(images_beyond(n, o).into_iter().map(|x| ("added", x)));
        }
        if let Some(o) = o {
            images.extend(images_beyond(o, n).into_iter().map(|x| ("removed", x)));
        }
        if diff.is_some() || !images.is_empty() {
            changed.push(ItemDiff {
                name: name.clone(),
                mark,
                diff,
                images,
            });
        }
    }
    Ok(BriefParts {
        shown: None,
        carried: None,
        changed,
        unchanged,
        write: None,
        threads_action: String::new(),
        back: String::new(),
        what: "version",
        write_hint: VERSION_HINT,
    })
}

/// The merge request's own brief for its page: its current revision's,
/// or what carries from an earlier revision's. Writing one is offered on
/// merge requests with more than one change, as a single change's brief
/// says the same; an existing one can always be edited.
pub async fn mr_parts(
    state: &AppState,
    m: &MergeRequest,
    (ns, repo): (&str, &str),
    changes: usize,
    viewer: &Viewer<'_>,
) -> Result<BriefParts, AppError> {
    let page = format!("/{ns}/{repo}/merge-requests/{}", m.number);
    let all = state
        .services
        .mr_revision_briefs(m, Some(m.revisions), 1000)
        .await?;
    let shown = match all.first() {
        None => None,
        Some(v) => {
            let threads = state
                .services
                .brief_threads(viewer.subject, m, v.brief.id)
                .await?;
            let mut b = view(v, all.len(), &threads, &page, viewer);
            // The page has no diff: places lead to the whole one.
            let files = format!("{page}/files");
            for p in b.items.iter_mut().flat_map(|i| i.places.iter_mut()) {
                p.href = Some(files.clone());
            }
            if let Some(c) = &mut b.coverage {
                for entry in &mut c.uncovered {
                    entry.1 = Some(files.clone());
                }
            }
            Some(b)
        }
    };
    let carried = match shown {
        Some(_) => None,
        None => state
            .services
            .carried_mr_brief(m, m.revisions)
            .await?
            .map(|c| carried_view(&c, None)),
    };
    let write = (viewer.write && m.revisions > 0 && (changes > 1 || shown.is_some()))
        .then(|| (format!("{page}/brief"), shown.is_some()));
    Ok(BriefParts {
        shown,
        carried,
        changed: Vec::new(),
        unchanged: 0,
        write,
        threads_action: format!("{page}/threads"),
        back: page,
        what: "revision",
        write_hint: "for reviewers: what the changes do together, across the stack.",
    })
}

fn view(
    v: &ChangeBrief,
    edits: usize,
    threads: &[slath_service::mr_threads::BriefThread],
    page: &str,
    viewer: &Viewer<'_>,
) -> BriefView {
    BriefView {
        id: v.brief.id.to_string(),
        author: Who::account(v.author.clone()),
        created: v.brief.created_at.into(),
        edits,
        coverage: v.coverage.as_ref().map(CoverageView::new),
        items: item_views(&v.items, |_| true, threads, page, viewer)
            .into_iter()
            .map(|mut it| {
                use slath_service::brief_schema::Role;
                for m in &v.items[it.index].media {
                    let Some(img) = ImageView::of(m, v, viewer.remove) else {
                        continue;
                    };
                    match m.role {
                        None => it.images.push(img),
                        Some(Role::Before) => it.before_images.push(img),
                        Some(Role::After) => it.after_images.push(img),
                    }
                }
                it
            })
            .collect(),
    }
}

/// The items of `items` that `keep` keeps, in the order a brief shows
/// them, with their threads and, for `viewer`, links to comment.
fn item_views(
    items: &[Item],
    keep: impl Fn(usize) -> bool,
    threads: &[slath_service::mr_threads::BriefThread],
    page: &str,
    viewer: &Viewer<'_>,
) -> Vec<ItemView> {
    let names = numbered(items);
    shown_order(items)
        .into_iter()
        .filter(|i| keep(*i))
        .map(|i| {
            let it = &items[i];
            let reveal = |s: &str| slath_markup::reveal_hidden(s).into_owned();
            ItemView {
                index: i,
                name: names[i].1.clone(),
                text: reveal(&it.text),
                before: it.before.as_deref().map(reveal),
                after: it.after.as_deref().map(reveal),
                places: it.anchors.iter().map(Place::new).collect(),
                threads: threads
                    .iter()
                    .filter(|t| t.item == i)
                    .map(|t| {
                        (
                            t.id.to_string(),
                            Who::account(t.author.clone()),
                            t.comments,
                            t.resolved,
                        )
                    })
                    .collect(),
                comment_href: viewer
                    .comment
                    .then(|| format!("{page}?brief_comment={i}#brief-item-{i}")),
                form_open: viewer.comment && viewer.open == Some(i),
                checks: None,
                images: Vec::new(),
                before_images: Vec::new(),
                after_images: Vec::new(),
                images_elsewhere: None,
            }
        })
        .collect()
}

/// What carries forward from an earlier version's brief, without threads
/// or comments: they belong to the brief they were written on.
fn carried_view(c: &slath_service::change_briefs::Carried, page: Option<&str>) -> CarriedView {
    let nobody = slath_core::authz::Subject::Anonymous;
    let viewer = Viewer {
        subject: &nobody,
        write: false,
        comment: false,
        open: None,
        remove: Removal::default(),
    };
    let (from, mark) = match c.from_version {
        Some(v) => (format!("version {v}"), format!("v{v}")),
        None => (
            format!("revision {}", c.from_revision),
            format!("r{}", c.from_revision),
        ),
    };
    CarriedView {
        from: from.clone(),
        mark,
        href: page.map(|p| format!("{p}?rev={}#brief", c.from_revision)),
        items: item_views(&c.items, |i| c.carries[i], &[], page.unwrap_or(""), &viewer)
            .into_iter()
            .map(|mut it| {
                let n = c.items[it.index].media.len();
                if n > 0 {
                    let what = if n == 1 { "image" } else { "images" };
                    it.images_elsewhere = Some((
                        format!("{n} {what} on {from}"),
                        page.map(|p| {
                            format!("{p}?rev={}#brief-item-{}", c.from_revision, it.index)
                        }),
                    ));
                }
                it
            })
            .collect(),
        left: c.carries.iter().filter(|x| !**x).count(),
    }
}

/// One kind's items in the form.
struct GroupView {
    kind: &'static str,
    heading: &'static str,
    hint: &'static str,
    items: Vec<SlotView>,
}

/// A kind in the form's "Add an item" choice: its value, its text ("Risk —
/// what could go wrong, and where"), and whether it's the one chosen.
struct KindChoice {
    value: &'static str,
    text: String,
    chosen: bool,
}

/// One item in the form: its fields' ID prefix (`item-effect-0`), its
/// name, its text, and an effect's Before and After fields (ID, label,
/// value).
struct SlotView {
    id: String,
    /// The item's name ("Effect 2"), its group's legend, and its text's
    /// label: the name when the kind has several items, else "Text", as
    /// the group's heading already names it.
    name: String,
    label: String,
    text: String,
    /// Where it points, one place per line.
    places: String,
    extra: Vec<(String, &'static str, String)>,
    /// Its images: field ID prefix (`item-effect-0-media-1`), the
    /// attachment, where the picture is, its text alternative, and its
    /// role, and the label of its text alternative.
    media: Vec<(String, String, String, String, String, String)>,
}

#[derive(Template)]
#[template(path = "repo/change_brief.html")]
struct FormPage {
    ctx: PageCtx,
    header: RepoHeader,
    heading: String,
    action: String,
    back: String,
    /// The first sentence of the intro, and what the diff is
    /// (`version`, `revision`).
    intro: &'static str,
    what: &'static str,
    /// Where the brief belongs: a version's commit, or a revision.
    at: String,
    /// Every place of the diff an item can point at, in the notation.
    places: Vec<String>,
    groups: Vec<GroupView>,
    kinds: Vec<KindChoice>,
    /// The field to focus (the item just added).
    focus: Option<String>,
    errors: Vec<FieldError>,
    /// What the images just uploaded lost: metadata that looked secret.
    notices: Vec<String>,
}

impl FormPage {
    fn error(&self, field: &str) -> Option<&str> {
        error_for(&self.errors, field)
    }

    fn is_effect(kind: &str) -> bool {
        kind == Kind::Effect.as_str()
    }
}

/// One item in the form: text, before, after, and the places it points
/// at (one per line), and its images.
#[derive(Default, Clone)]
struct Slot {
    fields: [String; 4],
    media: Vec<MediaSlot>,
}

/// An image of an item in the form: the attachment, its text
/// alternative, its role (`before`, `after`, or empty), and whether it's
/// left out.
#[derive(Default, Clone)]
struct MediaSlot {
    id: String,
    alt: String,
    role: String,
    drop: bool,
}

/// The form's items, for each kind in order.
#[derive(Default, Clone)]
struct Slots(Vec<(Kind, Vec<Slot>)>);

impl Slots {
    fn of_items(items: &[Item]) -> Self {
        Self(
            Kind::ALL
                .iter()
                .map(|k| {
                    let mine = items
                        .iter()
                        .filter(|it| it.kind == *k)
                        .map(|it| Slot {
                            fields: [
                                it.text.clone(),
                                it.before.clone().unwrap_or_default(),
                                it.after.clone().unwrap_or_default(),
                                it.anchors
                                    .iter()
                                    .map(Anchor::notation)
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            ],
                            media: it
                                .media
                                .iter()
                                .map(|m| MediaSlot {
                                    id: m.id.clone(),
                                    alt: m.alt.clone(),
                                    role: m.role.map(|r| r.as_str().to_owned()).unwrap_or_default(),
                                    drop: false,
                                })
                                .collect(),
                        })
                        .collect();
                    (*k, mine)
                })
                .collect(),
        )
    }

    /// Reads `item-<kind>-<n>-<text|before|after|anchors>` fields, and
    /// `item-<kind>-<n>-media-<j>-<id|alt|role|drop>` for its images.
    fn of_form(fields: &[(String, String)]) -> Self {
        let mut out = Self::of_items(&[]);
        for (key, value) in fields {
            let Some(rest) = key.strip_prefix("item-") else {
                continue;
            };
            let mut parts = rest.splitn(3, '-');
            let (Some(kind), Some(n), Some(part)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Some(kind), Ok(n)) = (Kind::parse(kind), n.parse::<usize>()) else {
                continue;
            };
            // A form names at most a few dozen items per kind.
            if n > 200 {
                continue;
            }
            let Some((_, slots)) = out.0.iter_mut().find(|(k, _)| *k == kind) else {
                continue;
            };
            if slots.len() <= n {
                slots.resize(n + 1, Slot::default());
            }
            let slot = &mut slots[n];
            if let Some(rest) = part.strip_prefix("media-") {
                let Some((j, what)) = rest.split_once('-') else {
                    continue;
                };
                let Ok(j) = j.parse::<usize>() else { continue };
                if j > 100 {
                    continue;
                }
                if slot.media.len() <= j {
                    slot.media.resize(j + 1, MediaSlot::default());
                }
                let m = &mut slot.media[j];
                match what {
                    "id" => m.id.clone_from(value),
                    "alt" => m.alt.clone_from(value),
                    "role" => m.role.clone_from(value),
                    "drop" => m.drop = true,
                    _ => {}
                }
                continue;
            }
            let at = match part {
                "text" => 0,
                "before" => 1,
                "after" => 2,
                "anchors" => 3,
                _ => continue,
            };
            slot.fields[at].clone_from(value);
        }
        // Images left out, and slots of no image, go.
        for (_, slots) in &mut out.0 {
            for slot in slots {
                slot.media.retain(|m| !m.drop && !m.id.is_empty());
            }
        }
        out
    }

    /// Adds the attachment `id` to the item whose fields start with
    /// `item` (`item-effect-0`); returns the new image's alt field.
    fn attach(&mut self, item: &str, id: String) -> Option<String> {
        let rest = item.strip_prefix("item-")?;
        let (kind, n) = rest.split_once('-')?;
        let (kind, n) = (Kind::parse(kind)?, n.parse::<usize>().ok()?);
        let (_, slots) = self.0.iter_mut().find(|(k, _)| *k == kind)?;
        let slot = slots.get_mut(n)?;
        slot.media.push(MediaSlot {
            id,
            ..MediaSlot::default()
        });
        Some(format!("{item}-media-{}-alt", slot.media.len() - 1))
    }

    /// The text alternative field of the last image of the item whose
    /// fields start with `item`.
    fn last_image_alt(&self, item: &str) -> Option<String> {
        let rest = item.strip_prefix("item-")?;
        let (kind, n) = rest.split_once('-')?;
        let (kind, n) = (Kind::parse(kind)?, n.parse::<usize>().ok()?);
        let (_, slots) = self.0.iter().find(|(k, _)| *k == kind)?;
        let last = slots.get(n)?.media.len().checked_sub(1)?;
        Some(format!("{item}-media-{last}-alt"))
    }

    /// The items to save, and each one's field ID prefix; items with
    /// nothing typed are dropped.
    fn items(&self) -> (Vec<serde_json::Value>, Vec<String>) {
        let mut items = Vec::new();
        let mut ids = Vec::new();
        for (kind, slots) in &self.0 {
            for (n, slot) in slots.iter().enumerate() {
                if slot.fields.iter().all(|v| v.trim().is_empty()) && slot.media.is_empty() {
                    continue;
                }
                let [text, before, after, places] = &slot.fields;
                let mut v = serde_json::json!({"kind": kind.as_str(), "text": text});
                if *kind == Kind::Effect {
                    v["before"] = before.clone().into();
                    v["after"] = after.clone().into();
                }
                let anchors: Vec<Anchor> = places.lines().filter_map(Anchor::parse).collect();
                if !anchors.is_empty() {
                    v["anchors"] = serde_json::to_value(anchors).unwrap_or_default();
                }
                if !slot.media.is_empty() {
                    v["media"] = slot
                        .media
                        .iter()
                        .map(|m| {
                            let mut x = serde_json::json!({"id": m.id, "alt": m.alt});
                            if !m.role.is_empty() {
                                x["role"] = m.role.clone().into();
                            }
                            x
                        })
                        .collect();
                }
                items.push(v);
                ids.push(format!("item-{}-{n}", kind.as_str()));
            }
        }
        (items, ids)
    }

    /// The kinds to choose a new item from, in order, the first one
    /// without items chosen (it's the likeliest next one).
    fn kinds(&self) -> Vec<KindChoice> {
        let first_empty = self
            .0
            .iter()
            .find(|(_, slots)| slots.is_empty())
            .map_or(Kind::ALL[0], |(k, _)| *k);
        Kind::ALL
            .iter()
            .map(|k| {
                let hint = k.hint().trim_end_matches('.');
                let mut c = hint.chars();
                let hint = c
                    .next()
                    .map(|f| f.to_lowercase().chain(c).collect::<String>())
                    .unwrap_or_default();
                KindChoice {
                    value: k.as_str(),
                    text: format!("{} — {hint}", k.label()),
                    chosen: *k == first_empty,
                }
            })
            .collect()
    }

    /// The groups of the kinds that have items; the others are a choice
    /// away in "Add an item".
    fn groups(&self, repo: &str) -> Vec<GroupView> {
        self.0
            .iter()
            .filter(|(_, slots)| !slots.is_empty())
            .map(|(kind, slots)| {
                let label = kind.label();
                GroupView {
                    kind: kind.as_str(),
                    heading: kind.heading(),
                    hint: kind.hint(),
                    items: slots
                        .iter()
                        .enumerate()
                        .map(|(n, slot)| {
                            let [text, before, after, places] = &slot.fields;
                            let id = format!("item-{}-{n}", kind.as_str());
                            let name = if slots.len() > 1 {
                                format!("{label} {}", n + 1)
                            } else {
                                label.to_owned()
                            };
                            SlotView {
                                label: if slots.len() > 1 {
                                    name.clone()
                                } else {
                                    "Text".to_owned()
                                },
                                name,
                                text: text.clone(),
                                places: places.clone(),
                                extra: if *kind == Kind::Effect {
                                    vec![
                                        (format!("{id}-before"), "Before", before.clone()),
                                        (format!("{id}-after"), "After", after.clone()),
                                    ]
                                } else {
                                    Vec::new()
                                },
                                media: slot
                                    .media
                                    .iter()
                                    .enumerate()
                                    .map(|(j, m)| {
                                        (
                                            format!("{id}-media-{j}"),
                                            m.id.clone(),
                                            format!("{repo}/attachments/{}/image", m.id),
                                            m.alt.clone(),
                                            m.role.clone(),
                                            format!("Image {}: what it shows", j + 1),
                                        )
                                    })
                                    .collect(),
                                id,
                            }
                        })
                        .collect(),
                }
            })
            .collect()
    }
}

/// What the form was sent with: its items, where it belongs, errors, the
/// field to focus, and notes about the images just uploaded.
type FormValues = (Slots, String, Vec<FieldError>, Option<String>, Vec<String>);

/// The form page's frame for merge request `n`'s change `change` (its
/// own brief without one), with `values` typed so far (and errors), or
/// the brief there is: the latest version's (or revision's), else the
/// newest earlier one's, carried items at their new places.
async fn form_page(
    state: &AppState,
    s: &slath_core::authz::Subject,
    (ns, repo, n, change): (&str, &str, i32, Option<&str>),
    ctx: PageCtx,
    values: Option<FormValues>,
) -> Result<Response, AppError> {
    let (a, m) = state.services.mr(s, ns, repo, n).await?;
    if !slath_service::Services::may_write_brief(s, &a, &m) || m.revisions < 1 {
        return Err(AppError::not_found());
    }
    let mr_url = format!("/{ns}/{repo}/merge-requests/{n}");
    // Where it goes back to, what it's for, its brief, what an earlier
    // one carries, and where it belongs (a commit or a revision).
    let (page_url, name, current, earlier, at) = match change {
        Some(change) => {
            let info = state.services.mr_change(&m, change).await?;
            let latest = info.versions.last().ok_or_else(AppError::not_found)?;
            let current = state
                .services
                .mr_change_briefs(&m, &info.display_id, Some(&latest.commit_oid), 1)
                .await?
                .into_iter()
                .next();
            let earlier = match &current {
                Some(_) => None,
                None => {
                    state
                        .services
                        .carried_brief(&m, &info.display_id, &latest.commit_oid)
                        .await?
                }
            };
            let short: String = info.display_id.chars().take(8).collect();
            (
                format!("{mr_url}/changes/{}", info.display_id),
                format!("change {short}"),
                current,
                earlier,
                latest.commit_oid.clone(),
            )
        }
        None => {
            let current = state
                .services
                .mr_revision_briefs(&m, Some(m.revisions), 1)
                .await?
                .into_iter()
                .next();
            let earlier = match &current {
                Some(_) => None,
                None => state.services.carried_mr_brief(&m, m.revisions).await?,
            };
            (
                mr_url.clone(),
                format!("!{n}"),
                current,
                earlier,
                m.revisions.to_string(),
            )
        }
    };
    let (slots, at, errors, focus, notices) = match values {
        Some(v) => v,
        None => {
            let items = current
                .as_ref()
                .map(|c| c.items.as_slice())
                .or(earlier.as_ref().map(|c| c.items.as_slice()))
                .unwrap_or_default();
            let mut slots = Slots::of_items(items);
            // A new brief starts with what the change is for.
            if let Some((_, first)) = slots.0.first_mut()
                && first.is_empty()
            {
                first.push(Default::default());
            }
            (slots, at, Vec::new(), None, Vec::new())
        }
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let places = state.services.brief_diff_places(&m, change).await?;
    let mut res = render(&FormPage {
        places,
        header: RepoHeader::load(state, &a, s, "merge-requests").await,
        heading: if current.is_some() {
            format!("Edit the brief of {name}")
        } else {
            format!("Write a brief for {name}")
        },
        intro: if change.is_some() {
            "What this version of the change is for, as you see it, one item at a time."
        } else {
            "What the merge request’s changes do together, as you see it, one item at a time."
        },
        what: if change.is_some() {
            "version"
        } else {
            "revision"
        },
        action: format!("{page_url}/brief"),
        back: page_url,
        at,
        groups: slots.groups(&format!("/{ns}/{repo}")),
        kinds: slots.kinds(),
        focus,
        errors,
        notices,
        ctx,
    });
    *res.status_mut() = status;
    Ok(res)
}

async fn show_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, change)): Path<(String, String, String, String)>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    form_page(
        &state,
        &s.subject,
        (&ns, &repo, n, Some(&change)),
        ctx,
        None,
    )
    .await
}

async fn show_mr_form(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    form_page(&state, &s.subject, (&ns, &repo, n, None), ctx, None).await
}

/// The form field an error's JSON pointer (`/items/2/text`) names.
fn field_of(pointer: &str, ids: &[String]) -> String {
    let mut parts = pointer.trim_start_matches('/').split('/');
    match (
        parts.next(),
        parts.next().and_then(|i| i.parse::<usize>().ok()),
    ) {
        (Some("items"), Some(i)) if i < ids.len() => {
            let part = parts.next().unwrap_or("text");
            match (part, parts.next(), parts.next()) {
                // The item's images as a whole: at its file field; one
                // image: at its text alternative, or its role.
                ("media", None, _) => format!("{}-files", ids[i]),
                ("media", Some(j), Some("role")) => format!("{}-media-{j}-role", ids[i]),
                ("media", Some(j), _) => format!("{}-media-{j}-alt", ids[i]),
                _ => format!("{}-{part}", ids[i]),
            }
        }
        // No items at all: at the first one, what the change is for.
        (Some("items"), None) => "item-motivation-0-text".to_owned(),
        _ => pointer.trim_start_matches('/').to_owned(),
    }
}

/// An image chosen in the form: the item's field prefix
/// (`item-effect-0`), its file name, and its bytes.
type Upload = (String, String, Vec<u8>);

/// The form's fields, and the images chosen in it (multipart fields
/// `item-<kind>-<n>-files`). The body was bounded by the CSRF check.
async fn read_form(
    state: &AppState,
    req: axum::extract::Request,
) -> Result<(Vec<(String, String)>, Vec<Upload>), AppError> {
    use axum::extract::FromRequest;
    let multipart = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/form-data"));
    if !multipart {
        let Form(fields) = Form::<Vec<(String, String)>>::from_request(req, state)
            .await
            .map_err(|_| AppError::bad_request("The form couldn’t be read."))?;
        return Ok((fields, Vec::new()));
    }
    let mut form = axum::extract::Multipart::from_request(req, state)
        .await
        .map_err(|_| AppError::bad_request("The form couldn’t be read."))?;
    let (mut fields, mut files) = (Vec::new(), Vec::new());
    while let Some(field) = form.next_field().await.map_err(|e| unreadable(&e))? {
        let name = field.name().unwrap_or_default().to_owned();
        if let Some(item) = name.strip_suffix("-files") {
            let filename = field.file_name().unwrap_or("image").to_owned();
            let data = field.bytes().await.map_err(|e| unreadable(&e))?;
            if !data.is_empty() {
                files.push((item.to_owned(), filename, data.to_vec()));
            }
        } else {
            fields.push((name, field.text().await.map_err(|e| unreadable(&e))?));
        }
    }
    Ok((fields, files))
}

async fn write(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n, change)): Path<(String, String, String, String)>,
    req: axum::extract::Request,
) -> Result<Response, AppError> {
    let form = read_form(&state, req).await?;
    save(
        &state,
        ctx,
        &s.subject,
        (&ns, &repo, &n, Some(&change)),
        form,
    )
    .await
}

async fn write_mr(
    State(state): State<AppState>,
    ctx: PageCtx,
    RequireSession(s): RequireSession,
    Path((ns, repo, n)): Path<(String, String, String)>,
    req: axum::extract::Request,
) -> Result<Response, AppError> {
    let form = read_form(&state, req).await?;
    save(&state, ctx, &s.subject, (&ns, &repo, &n, None), form).await
}

/// Stores the images chosen in the form as attachments and adds them to
/// their items: the field to focus (the first new image's text
/// alternative), the errors at each item's file field, and notes about
/// metadata that was removed.
async fn attach_uploads(
    state: &AppState,
    subject: &slath_core::authz::Subject,
    (ns, repo): (&str, &str),
    slots: &mut Slots,
    uploads: Vec<Upload>,
) -> Result<(Option<String>, Vec<FieldError>, Vec<String>), AppError> {
    let a = state
        .services
        .attachment_upload_access(subject, ns, repo)
        .await?;
    let (mut focus, mut errors, mut notices) = (None, Vec::new(), Vec::new());
    for (item, filename, data) in uploads {
        let mut w = state.services.attachment_writer().await?;
        if w.write(&data).await.is_err() {
            errors.push(FieldError::new(
                &format!("{item}-files"),
                "too_large",
                format!("{filename} is too large."),
            ));
            continue;
        }
        let staged = w.finish().await.map_err(|e| AppError::internal(&e))?;
        match state
            .services
            .create_attachment(subject, &a, &filename, staged)
            .await
        {
            Ok((att, warnings)) => {
                let alt = slots.attach(&item, att.id.to_string());
                focus = focus.or(alt);
                notices.extend(warnings.into_iter().map(|w| {
                    format!(
                        "{filename}: its metadata ({}) had what looks like a secret ({}); \
                         it was removed. Check that the picture doesn’t show it.",
                        w.place, w.description
                    )
                }));
            }
            Err(ServiceError::Invalid(e)) => {
                errors.extend(e.into_iter().map(|e| FieldError {
                    field: format!("{item}-files"),
                    message: format!("{filename}: {}", e.message),
                    ..e
                }));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok((focus, errors, notices))
}

/// Saves the form's brief for `change` (the merge request's own without
/// one), or shows it again: with one more empty item after "Add …", or
/// with the errors.
async fn save(
    state: &AppState,
    ctx: PageCtx,
    subject: &slath_core::authz::Subject,
    (ns, repo, n, change): (&str, &str, &str, Option<&str>),
    (fields, uploads): (Vec<(String, String)>, Vec<Upload>),
) -> Result<Response, AppError> {
    let n: i32 = n.parse().map_err(|_| AppError::not_found())?;
    let fields = fields.as_slice();
    let field = |name: &str| {
        fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let at = field("at");
    let mut slots = Slots::of_form(fields);
    // Images chosen show the form again with them, asking for their text
    // alternatives, and save nothing yet.
    if !uploads.is_empty() {
        let (focus, errors, notices) =
            attach_uploads(state, subject, (ns, repo), &mut slots, uploads).await?;
        return form_page(
            state,
            subject,
            (ns, repo, n, change),
            ctx,
            Some((slots, at, errors, focus, notices)),
        )
        .await;
    }
    // Images uploaded by the page's script come as IDs: the form comes
    // back with them, asking what they show.
    let attached = field("attached");
    if !attached.is_empty() {
        let focus = slots.last_image_alt(&attached);
        return form_page(
            state,
            subject,
            (ns, repo, n, change),
            ctx,
            Some((slots, at, Vec::new(), focus, Vec::new())),
        )
        .await;
    }
    // Add shows the form again with one more empty item of the chosen
    // kind, saving nothing.
    if let Some(kind) = (!field("add").is_empty())
        .then(|| Kind::parse(&field("add_kind")))
        .flatten()
    {
        let mut focus = None;
        if let Some((_, items)) = slots.0.iter_mut().find(|(k, _)| *k == kind) {
            focus = Some(format!("item-{}-{}-text", kind.as_str(), items.len()));
            items.push(Default::default());
        }
        return form_page(
            state,
            subject,
            (ns, repo, n, change),
            ctx,
            Some((slots, at, Vec::new(), focus, Vec::new())),
        )
        .await;
    }
    let (items, ids) = slots.items();
    // Opened on a version's commit (or a revision); a form without one
    // writes the latest's.
    let mut body = serde_json::json!({"schema": SCHEMA, "items": items});
    if !at.is_empty() {
        body[if change.is_some() {
            "commit"
        } else {
            "revision"
        }] = match change {
            Some(_) => at.clone().into(),
            None => at.parse::<i32>().unwrap_or(0).into(),
        };
    }
    let body = serde_json::to_vec(&body).map_err(|e| AppError::internal(&e))?;
    let saved = match change {
        Some(c) => {
            state
                .services
                .write_change_brief(subject, (ns, repo, n), c, &body)
                .await
        }
        None => {
            state
                .services
                .write_mr_brief(subject, (ns, repo, n), &body)
                .await
        }
    };
    match saved {
        Ok(_) => Ok(Redirect::to(&match change {
            Some(c) => format!("/{ns}/{repo}/merge-requests/{n}/changes/{c}#brief"),
            None => format!("/{ns}/{repo}/merge-requests/{n}#brief"),
        })
        .into_response()),
        Err(ServiceError::Invalid(errors)) => {
            // The service names fields by JSON pointer; the form by id.
            let errors = errors
                .into_iter()
                .map(|e| FieldError {
                    field: field_of(&e.field, &ids),
                    ..e
                })
                .collect();
            // Keep an empty item where an error points at "no items".
            if let Some((_, first)) = slots.0.first_mut()
                && first.is_empty()
            {
                first.push(Default::default());
            }
            form_page(
                state,
                subject,
                (ns, repo, n, change),
                ctx,
                Some((slots, at, errors, None, Vec::new())),
            )
            .await
        }
        Err(e) => Err(e.into()),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route_as(
            "/{ns}/{repo}/merge-requests/{n}/changes/{change}/brief",
            Access::Resource,
            axum::routing::get(show_form).post(write),
        )
        .route_as(
            "/{ns}/{repo}/merge-requests/{n}/brief",
            Access::Resource,
            axum::routing::get(show_mr_form).post(write_mr),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_fields_become_items_in_kind_order() {
        let f = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let slots = Slots::of_form(&[
            f("item-effect-1-text", "second"),
            f("item-effect-0-text", "first"),
            f("item-effect-0-before", "slow"),
            f("item-motivation-0-text", "why"),
            f("item-risk-0-text", "  "),
            f("item-wish-0-text", "ignored"),
            f("commit", "x"),
        ]);
        let (items, ids) = slots.items();
        let texts: Vec<&str> = items.iter().map(|v| v["text"].as_str().unwrap()).collect();
        assert_eq!(texts, ["why", "first", "second"]);
        assert_eq!(items[1]["before"], "slow");
        assert_eq!(ids, ["item-motivation-0", "item-effect-0", "item-effect-1"]);
        assert_eq!(field_of("/items/2/text", &ids), "item-effect-1-text");
        assert_eq!(field_of("/items/1/before", &ids), "item-effect-0-before");
        assert_eq!(field_of("/items", &ids), "item-motivation-0-text");
        // Only kinds with items have a group (an empty one the form sent
        // still counts, so nothing typed vanishes).
        let groups = slots.groups("/al/re");
        let kinds: Vec<&str> = groups.iter().map(|g| g.kind).collect();
        assert_eq!(kinds, ["motivation", "effect", "risk"]);
        let names: Vec<String> = groups[1].items.iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, ["Effect 1", "Effect 2"]);
        // A kind's only item is labelled "Text": its group names it.
        assert_eq!(groups[0].items[0].label, "Text");
        assert_eq!(groups[1].items[1].label, "Effect 2");
        // The first kind without items is chosen for the next one.
        let choice = slots.kinds();
        assert_eq!(choice.len(), 6);
        assert_eq!(
            choice[1].text,
            "Effect — what behaves differently, with what happened before and after"
        );
        let chosen: Vec<&str> = choice
            .iter()
            .filter(|k| k.chosen)
            .map(|k| k.value)
            .collect();
        assert_eq!(chosen, ["gap"]);
    }
}
