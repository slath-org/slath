-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What people have reported to the administrators of the instance. The
-- title and text are copies: the reported thing may be changed or deleted
-- afterwards, so nothing here refers to it either.

CREATE TABLE content_reports (
    id          uuid        PRIMARY KEY,
    reporter_id uuid        NULL REFERENCES users (id) ON DELETE SET NULL,
    kind        text        NOT NULL CHECK (kind IN
        ('issue', 'merge_request', 'comment', 'review_comment', 'account', 'repository')),
    target_id   uuid        NOT NULL,
    author_id   uuid        NULL REFERENCES users (id) ON DELETE SET NULL,
    title       text        NOT NULL,
    body        text        NOT NULL,
    -- Where it was, without the address of the instance.
    path        text        NOT NULL CHECK (path LIKE '/%'),
    reason      text        NOT NULL CHECK (reason IN ('spam', 'abuse', 'illegal', 'other')),
    note        text        NOT NULL DEFAULT '' CHECK (char_length(note) <= 2000),
    created_at  timestamptz NOT NULL DEFAULT now(),
    -- When the administrators got an email about it.
    told_at     timestamptz NULL,
    resolved_at timestamptz NULL,
    resolved_by uuid        NULL REFERENCES users (id) ON DELETE SET NULL
);
-- Reporting the same thing again changes the open report.
CREATE UNIQUE INDEX content_reports_open_key
    ON content_reports (reporter_id, kind, target_id) WHERE resolved_at IS NULL;
CREATE INDEX content_reports_open_idx
    ON content_reports (kind, target_id) WHERE resolved_at IS NULL;
CREATE INDEX content_reports_resolved_idx
    ON content_reports (resolved_at) WHERE resolved_at IS NOT NULL;
CREATE INDEX content_reports_reporter_idx ON content_reports (reporter_id, created_at);
CREATE INDEX content_reports_author_idx ON content_reports (author_id);
CREATE INDEX content_reports_resolved_by_idx ON content_reports (resolved_by);

UPDATE schema_info SET version = 244;
