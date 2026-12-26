-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What the steps of a job are called, so that a page or the API can list
-- them without reading the scripts in the payload.
ALTER TABLE ci_jobs ADD COLUMN step_names text[] NOT NULL DEFAULT '{}';

UPDATE schema_info SET version = 213;
