-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Plans before code: a work order can ask its bot for a plan (`optional`)
-- or refuse its pushes until a person approved one (`required`). The
-- repository sets the default for new orders; `none` keeps delegating a
-- one-step affair. Plan versions never change; approving one stamps it.

ALTER TABLE repositories
    ADD COLUMN work_order_plan text NOT NULL DEFAULT 'none'
        CHECK (work_order_plan IN ('none', 'optional', 'required'));

ALTER TABLE work_orders
    ADD COLUMN plan text NOT NULL DEFAULT 'none'
        CHECK (plan IN ('none', 'optional', 'required'));

CREATE TABLE work_order_plans (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES work_orders (id) ON DELETE CASCADE,
    version int NOT NULL CHECK (version > 0),
    author_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    origin text NOT NULL
        CHECK (origin IN ('writer', 'member', 'bot', 'outside_contributor', 'anonymous')),
    approach text NOT NULL CHECK (length(approach) BETWEEN 1 AND 16384),
    paths text[] NOT NULL DEFAULT '{}' CHECK (cardinality(paths) <= 50),
    tests text[] NOT NULL DEFAULT '{}' CHECK (cardinality(tests) <= 50),
    -- [{text, context}], at most 20.
    criteria jsonb NOT NULL DEFAULT '[]'
        CHECK (jsonb_typeof(criteria) = 'array' AND jsonb_array_length(criteria) <= 20),
    questions text NULL CHECK (length(questions) BETWEEN 1 AND 16384),
    approved_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    approved_at timestamptz NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (order_id, version)
);

ALTER TABLE timeline_events DROP CONSTRAINT timeline_events_kind_check;
ALTER TABLE timeline_events ADD CONSTRAINT timeline_events_kind_check
    CHECK (kind IN ('closed', 'reopened', 'labeled', 'unlabeled', 'assigned', 'unassigned',
        'milestoned', 'demilestoned', 'renamed', 'referenced',
        'revision', 'ready', 'draft', 'source_deleted', 'source_restored', 'merged',
        'review_requested', 'review_request_removed', 'change_split', 'change_joined',
        'change_resolved', 'approvals_carried', 'approvals_stale', 'thread_resolved',
        'thread_reopened', 'source_published', 'maintainer_edits_allowed',
        'maintainer_edits_disallowed', 'branch_updated', 'auto_merge_set',
        'auto_merge_cancelled', 'attention_released', 'thread_addressed', 'changes_landed',
        'possibly_landed', 'rest_not_rebased', 'plan_submitted', 'plan_approved'));

UPDATE schema_info SET version = 167;
