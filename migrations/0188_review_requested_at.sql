-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Since when a merge request waits on a reviewer: a review request made
-- again restarts its time, so requested_at is set when a request becomes
-- pending again; NULL means since created_at.
ALTER TABLE mr_reviewers ADD COLUMN requested_at timestamptz NULL;

UPDATE schema_info SET version = 188;
