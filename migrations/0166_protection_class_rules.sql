-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Protection rules on path classes: changes to a class's files need an
-- approval by one of the rule's users or team members. A list of
-- {"class": name, "users": [user id], "teams": [team id]}; empty by default.

ALTER TABLE branch_protections
    ADD COLUMN class_rules jsonb NOT NULL DEFAULT '[]'
        CHECK (jsonb_typeof(class_rules) = 'array');

UPDATE schema_info SET version = 166;
