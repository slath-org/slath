-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Protection rules on facts can name commits signed off by a bot, since
-- agents can't certify the Developer Certificate of Origin.

ALTER TABLE branch_protections
    DROP CONSTRAINT branch_protections_fact_rules_check,
    ADD CONSTRAINT branch_protections_fact_rules_check
        CHECK (fact_rules <@ ARRAY['outside_scope', 'dependencies', 'deleted_tests',
                                   'added_binaries', 'mode_changes', 'hidden_characters',
                                   'secrets', 'bot_sign_offs']::text[]);

UPDATE schema_info SET version = 171;
