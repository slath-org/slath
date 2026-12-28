-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A deleted repository no longer keeps others from having its name. It's
-- restored under it, unless another one has it by then.

ALTER TABLE repositories DROP CONSTRAINT repositories_namespace_id_name_key;
CREATE UNIQUE INDEX repositories_name_key ON repositories (namespace_id, name)
    WHERE state <> 'deleting';

UPDATE schema_info SET version = 252;
