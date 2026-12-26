-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Merge when ready merges only the commit that whoever set it has seen.
-- Settings that exist are bound to the commit their merge request has now.
ALTER TABLE merge_requests ADD COLUMN auto_merge_head_oid text NULL;

UPDATE merge_requests m SET auto_merge_head_oid =
    (SELECT v.head_oid FROM mr_revisions v WHERE v.mr_id = m.id ORDER BY v.seq DESC LIMIT 1)
WHERE m.auto_merge_strategy IS NOT NULL;

UPDATE schema_info SET version = 222;
