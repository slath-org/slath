-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Whether a runner was on the server's own machine when it last asked for
-- work. It then gets no code from outside, and nothing without containers.
ALTER TABLE runners ADD COLUMN is_next_to_server boolean NOT NULL DEFAULT false;

UPDATE schema_info SET version = 253;
