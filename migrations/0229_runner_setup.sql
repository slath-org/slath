-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The page on which somebody sets up a runner finds the one that has used
-- its token. The ID isn't secret, unlike the token. Whoever makes the token
-- also decides whether the runner gets code from outside: a machine that's
-- there for one job can't wait until somebody allows it.
ALTER TABLE runner_registrations
    ADD COLUMN id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    ADD COLUMN accepts_external bool NOT NULL DEFAULT false;
ALTER TABLE runners ADD COLUMN registration_id uuid NULL UNIQUE;

UPDATE schema_info SET version = 229;
