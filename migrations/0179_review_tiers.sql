-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Review tiers: how much review a change needs, chosen from facts about
-- it, listed in branch protection most demanding first. Tiers needing no
-- approvals apply only where the repository allows them.
ALTER TABLE branch_protections
    ADD COLUMN tiers jsonb NOT NULL DEFAULT '[]';

ALTER TABLE repositories
    ADD COLUMN allow_tier_without_review boolean NOT NULL DEFAULT false;

-- Every merge records the review it had: its tier and whether people
-- approved it independently, the accountable person reviewed it, or nobody.
ALTER TABLE mr_ledger DROP CONSTRAINT mr_ledger_kind_check;
ALTER TABLE mr_ledger ADD CONSTRAINT mr_ledger_kind_check
    CHECK (kind IN ('binding', 'approval_carried', 'approval_stale',
        'status_stale', 'target_moved', 'signature_removed', 'one_maintainer_policy',
        'accountable', 'review'));

UPDATE schema_info SET version = 179;
