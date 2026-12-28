// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! CI jobs in `authz::check`: with its token, a job reads its own
//! repository, pushes to it, makes releases, and reports statuses there if
//! its workflow allows that, and does nothing else. For any other repository it's nobody,
//! or a reader if it has actions. Checked over every action, visibility, and
//! state.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use slath_core::authz::{
    Action, Decision, RepoState, ResourceCtx, Role, Scope, Subject, Visibility, check,
};
use slath_core::ids::RepoId;

#[test]
fn conf_sec_02_a_job_acts_only_in_its_repository() {
    let (own, other) = (RepoId::new(), RepoId::new());
    let job = |scopes: &[Scope]| Subject::Job {
        id: uuid::Uuid::now_v7(),
        repo_id: own,
        is_trusted: true,
        scopes: scopes.to_vec(),
    };
    let everything = job(Scope::ALL);
    let nothing = job(&[]);
    for &action in Action::ALL {
        for visibility in [
            Visibility::Public,
            Visibility::Internal,
            Visibility::Private,
        ] {
            for state in [
                RepoState::Active,
                RepoState::Archived,
                RepoState::Deleting,
                RepoState::Locked,
            ] {
                let is_there = matches!(state, RepoState::Active | RepoState::Archived);
                let what = format!("{action:?} on a {visibility:?} {state:?} repository");
                for role in [None, Some(Role::Admin)] {
                    let mine = ResourceCtx::new(own, visibility, state, role);
                    let expected = match action {
                        _ if !is_there => Decision::Deny { visible: false },
                        Action::RepoRead => Decision::Allow,
                        Action::StatusWrite
                        | Action::RepoPush
                        | Action::ReleaseWrite
                        | Action::ReleasePublish
                            if state == RepoState::Active =>
                        {
                            Decision::Allow
                        }
                        _ => Decision::Deny { visible: true },
                    };
                    assert_eq!(check(&everything, action, &mine), expected, "{what}");
                    let allowed = check(&nothing, action, &mine);
                    assert_ne!(allowed, Decision::Allow, "{what}, without permissions");
                }
                let elsewhere = ResourceCtx::new(other, visibility, state, None);
                assert_eq!(
                    check(&everything, action, &elsewhere),
                    check(&Subject::Anonymous, action, &elsewhere),
                    "{what}, not its own"
                );
                // However much the role would allow.
                let source = ResourceCtx::new(other, visibility, state, Some(Role::Admin));
                let expected = match action {
                    _ if !is_there => Decision::Deny { visible: false },
                    Action::RepoRead => Decision::Allow,
                    _ => Decision::Deny { visible: true },
                };
                assert_eq!(
                    check(&nothing, action, &source),
                    expected,
                    "{what}, with actions"
                );
            }
        }
    }
}
