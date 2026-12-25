-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Whether CI also reads .github/workflows. Off, so that a repository that
-- comes from GitHub doesn't suddenly run what was written for GitHub.
ALTER TABLE repositories ADD COLUMN read_github_workflows bool NOT NULL DEFAULT false;

UPDATE schema_info SET version = 206;
