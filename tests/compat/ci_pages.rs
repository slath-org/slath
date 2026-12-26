// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pages of CI runs, as a browser gets them without scripts.

use slath_tests::http::submit;
use slath_tests::server::{GitClient, PASSWORD};

use crate::ci_runs::settled;
use crate::ci_tasks::push;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\nenabled = true\n[limits]\nci_task_wait = \"1s\"\n";

const WORKFLOW: &str = "\
name: Checks
on: push
jobs:
  a:
    runs-on: linux
    steps:
      - {name: Build it, run: make}
      - {name: Test it, run: make test}
  b:
    needs: a
    runs-on: linux
    steps: [{run: make install}]
";

const RUN: &str = "/alice/demo/runs/1";

#[test]
fn conf_ci_04_a_run_is_cancelled_on_its_page() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    push(&w, &git, &tmp.path().join("work"), WORKFLOW);
    let cancel = format!("{RUN}/cancel");
    let state = || w.s.db.query_one("SELECT state FROM workflow_runs");
    // Who can only read has no button, and it wouldn't work.
    let mut carol = w.s.login("carol", PASSWORD);
    assert!(!carol.get(RUN).body.contains(&cancel));
    let r = submit(&mut carol, "/alice/demo", &cancel, &[]);
    assert_eq!((r.status, state().as_str()), (403, "running"));
    let mut bob = w.s.login("bob", PASSWORD);
    assert!(bob.get(RUN).body.contains(&cancel));
    // Nor does a request from another site.
    assert_eq!(
        (bob.post_form(&cancel, &[]).status, state().as_str()),
        (403, "running")
    );
    let r = submit(&mut bob, RUN, &cancel, &[]);
    assert_eq!((r.status, r.header("location")), (303, Some(RUN)));
    settled(&w.s);
    assert_eq!(state(), "cancelled");
    let page = bob.get(RUN).body;
    assert!(
        page.contains("Cancelled") && !page.contains(&cancel),
        "{page}"
    );
}
