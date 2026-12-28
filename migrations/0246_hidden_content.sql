-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What an administrator has hidden with a suspended account. The texts move
-- here, and a note takes their place, so that no page, list, search, or API
-- can show them by mistake. Showing them again moves them back.

ALTER TABLE users ADD COLUMN hidden_at timestamptz NULL;

CREATE TABLE hidden_content (
    kind      text  NOT NULL CHECK (kind IN ('account', 'issue', 'merge_request', 'comment',
        'review', 'review_comment', 'brief', 'event', 'report', 'report_comment',
        'report_event', 'repository')),
    target_id uuid  NOT NULL,
    -- With whom it was hidden: a bot's content is with its owner's.
    user_id   uuid  NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content   jsonb NOT NULL,
    PRIMARY KEY (kind, target_id)
);
CREATE INDEX hidden_content_user_idx ON hidden_content (user_id, kind);

-- The namespaces that belong to nobody but this person: their own, and those
-- of organizations without another owner.
CREATE FUNCTION slath_namespaces_of(person uuid) RETURNS SETOF uuid
LANGUAGE sql STABLE AS $$
    SELECT namespace_id FROM users WHERE id = person
    UNION ALL
    SELECT o.namespace_id FROM organizations o
    WHERE EXISTS (SELECT 1 FROM org_members m
                  WHERE m.org_id = o.id AND m.role = 'owner' AND m.user_id = person)
      AND NOT EXISTS (SELECT 1 FROM org_members m
                      WHERE m.org_id = o.id AND m.role = 'owner' AND m.user_id <> person)
$$;

-- Merge requests that never landed are gone as a whole while they're hidden:
-- their commits hold what their author wrote, too.
ALTER TABLE merge_requests ADD COLUMN hidden boolean NOT NULL DEFAULT false;
CREATE INDEX merge_requests_hidden_idx ON merge_requests (repo_id, number) WHERE hidden;

UPDATE schema_info SET version = 246;
