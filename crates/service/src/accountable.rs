// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The accountable person of a merge request: the one person who answers
//! for it. By default that's its author, the person who delegated its work
//! order, or its bot's owning user; an organization's bot has nobody until
//! a person with write access takes responsibility. The accountable person
//! can hand it to another writer, who has to accept. Like the author's,
//! their approval never counts for it, so a bot's work always needs
//! someone else's review.

use slath_core::authz::{UserKind, UserState};
use slath_core::ids::UserId;
use slath_db::merge_requests::MergeRequest;

use crate::Services;
use crate::error::Result;

/// Who is accountable, and how they came to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: UserId,
    pub name: String,
    /// `author`, `work_order`, `bot_owner`, `taken`, or `accepted`.
    pub how: &'static str,
    /// The work order's number, for `work_order`.
    pub order: Option<i32>,
}

/// A merge request's accountable person and a pending handover.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Accountable {
    /// `None`: nobody is, so it can't be marked ready or land.
    pub person: Option<Person>,
    /// The person a handover waits for, by ID and name.
    pub offered_to: Option<(UserId, String)>,
}

impl Accountable {
    /// The accountable person's ID, if any.
    #[must_use]
    pub fn id(&self) -> Option<UserId> {
        self.person.as_ref().map(|p| p.id)
    }

    /// `{name, how, order, offered_to}`, or `null` with nobody.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        match &self.person {
            Some(p) => serde_json::json!({
                "name": p.name,
                "how": p.how,
                "work_order": p.order,
                "offered_to": self.offered_to.as_ref().map(|(_, n)| n),
            }),
            None => serde_json::Value::Null,
        }
    }
}

impl Services {
    /// A person, not deleted, by ID with their name.
    async fn living_person(&self, id: UserId) -> Result<Option<String>> {
        Ok(slath_db::users::get(&self.pool, id)
            .await?
            .filter(|u| u.kind == UserKind::Human && u.state != UserState::Deleted)
            .map(|u| u.name))
    }

    /// The accountable person of `m`, computed on every read.
    pub async fn accountable(&self, m: &MergeRequest) -> Result<Accountable> {
        let offered_to = match m.accountable_offer_id {
            Some(u) => self.living_person(u).await?.map(|n| (u, n)),
            None => None,
        };
        let person = |id, name, how, order| {
            Some(Person {
                id,
                name,
                how,
                order,
            })
        };
        // Taken or accepted: stored, and replaces the default.
        if let Some(u) = m.accountable_id {
            let how = if m.accountable_how.as_deref() == Some("accepted") {
                "accepted"
            } else {
                "taken"
            };
            return Ok(Accountable {
                person: match self.living_person(u).await? {
                    Some(n) => person(u, n, how, None),
                    None => None,
                },
                offered_to,
            });
        }
        let Some(author) = m.author_id else {
            return Ok(Accountable::default());
        };
        let Some(a) = slath_db::users::get(&self.pool, author).await? else {
            return Ok(Accountable::default());
        };
        if a.state == UserState::Deleted {
            return Ok(Accountable::default());
        }
        let found = if a.kind == UserKind::Human {
            person(author, a.name, "author", None)
        } else if let Some(o) = self.order_of_mr(m).await?.filter(|o| o.bot_id == author) {
            match o.creator_id {
                Some(c) => match self.living_person(c).await? {
                    Some(n) => person(c, n, "work_order", Some(o.number)),
                    None => None,
                },
                None => None,
            }
        } else {
            match slath_db::users::bot_owner_user(&self.pool, author).await? {
                Some(c) => match self.living_person(c).await? {
                    Some(n) => person(c, n, "bot_owner", None),
                    None => None,
                },
                None => None,
            }
        };
        Ok(Accountable {
            person: found,
            offered_to,
        })
    }
}

/// The merge box's row: unmet while nobody is accountable, and met with
/// the name when it isn't the author (a person's own merge request reads
/// as before, without a row).
#[must_use]
pub fn requirement(a: &Accountable) -> Option<crate::mr_reviews::Requirement> {
    let Some(p) = &a.person else {
        return Some(crate::mr_reviews::unmet(
            "accountable",
            "No one is accountable for it.",
            "Take responsibility",
        ));
    };
    let mut reason = match (p.how, p.order) {
        ("author", _) if a.offered_to.is_none() => return None,
        ("author", _) => format!("{} is accountable for it, as its author.", p.name),
        ("work_order", n) => format!(
            "{} is accountable for it, having delegated work order {}.",
            p.name,
            n.unwrap_or_default()
        ),
        ("bot_owner", _) => format!("{} is accountable for it, as the bot's owner.", p.name),
        ("taken", _) => format!("{} took responsibility for it.", p.name),
        (_, _) => format!("{} accepted responsibility for it.", p.name),
    };
    if let Some((_, to)) = &a.offered_to {
        reason.push_str(&format!(" Offered to {to}, who hasn't accepted yet."));
    }
    Some(crate::mr_reviews::met("accountable", reason))
}
