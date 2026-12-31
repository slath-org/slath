-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Whether a job names an image or services. Only a runner that uses
-- containers can run it.
ALTER TABLE ci_jobs ADD COLUMN needs_containers boolean NOT NULL DEFAULT false;

UPDATE schema_info SET version = 254;
