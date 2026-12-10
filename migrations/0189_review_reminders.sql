-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Review reminders: the ages, in days, at which a waiting reviewer and
-- the author hear about it once (empty turns them off), and the
-- reminders sent: each waiting-on entry (`user:<id>`, `team:<id>`, or
-- `author`) of a merge request, for the time it started waiting, at most
-- once per age.
ALTER TABLE repositories
    ADD COLUMN review_reminder_days smallint[] NOT NULL DEFAULT '{2,7}'
        CHECK (cardinality(review_reminder_days) <= 3
               AND 1 <= ALL (review_reminder_days)
               AND 60 >= ALL (review_reminder_days));

CREATE TABLE mr_review_reminders (
    mr_id uuid NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    entry text NOT NULL,
    since timestamptz NOT NULL,
    age_days smallint NOT NULL,
    sent_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (mr_id, entry, since, age_days)
);

ALTER TABLE notifications DROP CONSTRAINT notifications_reason_check;
ALTER TABLE notifications ADD CONSTRAINT notifications_reason_check
    CHECK (reason IN ('author', 'assigned', 'mentioned', 'review_requested', 'review_reminder',
        'mr_ready', 'auto_merge_result', 'commented', 'watching', 'state_change', 'ci_failed'))
    NOT VALID;

UPDATE schema_info SET version = 189;
