-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Accounts that a person or an organization has blocked. In the
-- repositories of the namespace they can only read, whatever roles they
-- have there.

CREATE TABLE blocks (
    namespace_id uuid        NOT NULL REFERENCES namespaces (id) ON DELETE CASCADE,
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    blocked_by   uuid        NULL REFERENCES users (id) ON DELETE SET NULL,
    -- For those who manage the blocks; nobody else sees it.
    note         text        NOT NULL DEFAULT '' CHECK (char_length(note) <= 500),
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (namespace_id, user_id)
);
CREATE INDEX blocks_user_idx ON blocks (user_id);
CREATE INDEX blocks_blocked_by_idx ON blocks (blocked_by);

-- A person's bots are blocked with them.
CREATE FUNCTION slath_is_blocked(ns uuid, who uuid) RETURNS bool
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM blocks b
        WHERE b.namespace_id = ns AND b.user_id IN (
            SELECT who
            UNION ALL
            SELECT u.bot_owner_id FROM users u
            WHERE u.id = who AND u.kind = 'bot' AND u.bot_owner_kind = 'user')
    )
$$;

UPDATE schema_info SET version = 243;
