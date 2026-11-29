// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git and jj client compatibility suite (`conf_git_*`, `conf_jj_*`).
//! Needs the `slath` binary built and a Git client (`$SLATH_TEST_GIT`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod accountable;
mod auto_merge;
mod change_briefs;
mod change_identity;
mod change_outcomes;
mod change_reviews;
mod change_sources;
mod content_trust;
mod context_records;
mod cross_references;
mod deferring_approvals;
mod deploy_keys;
mod diff_highlighting;
mod fact_rules;
mod facts;
mod findings;
mod flow_parity;
mod fork_merge_requests;
mod fork_mr_branches;
mod forks;
mod git_http;
mod git_ssh;
mod import;
mod instructions;
mod inventory;
mod iteration;
mod jj;
mod jj_conflicts;
mod jj_prediction;
mod landed;
mod ledger;
mod merge;
mod merge_requests;
mod mergeability;
mod mr_groups;
mod oidc_providers;
mod one_maintainer;
mod partial_landing;
mod path_classes;
mod readiness;
mod reserved_refs;
mod reviews;
mod saved_views;
mod suggestions;
mod threads;
mod tool_parity;
mod two_machines;
mod update_branch;
mod user_guide;
mod viewed_hunks;
mod work_order_plans;
mod work_orders;
