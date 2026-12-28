-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- How an account was made, and what the new ones that nobody has vouched for
-- have made within a day.

-- 'open': a stranger made it, by open registration or through a provider
-- where anybody gets an account. NULL for bots, and for accounts older than
-- this column.
ALTER TABLE users ADD COLUMN made_by text NULL
    CHECK (made_by IN ('admin', 'invite', 'provider', 'open'));

CREATE TABLE new_account_use (
    user_id uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    made    text        NOT NULL CHECK (made IN ('item', 'comment', 'repository')),
    at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX new_account_use_idx ON new_account_use (user_id, made, at);

UPDATE schema_info SET version = 245;
