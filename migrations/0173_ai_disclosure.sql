-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A merge request's disclosure of AI involvement: its author's claim of
-- how much AI did per area, and with which tools. One per merge request;
-- giving it again replaces it. "none" everywhere is a claim too. A
-- repository can require it from outside contributors or from everyone.

ALTER TABLE repositories
    ADD COLUMN ai_disclosure text NOT NULL DEFAULT 'optional'
        CHECK (ai_disclosure IN ('optional', 'outside', 'everyone'));

CREATE TABLE mr_ai_disclosures (
    mr_id uuid PRIMARY KEY REFERENCES merge_requests (id) ON DELETE CASCADE,
    code text NOT NULL CHECK (code IN ('none', 'assisted', 'generated')),
    tests text NOT NULL CHECK (tests IN ('none', 'assisted', 'generated')),
    docs text NOT NULL CHECK (docs IN ('none', 'assisted', 'generated')),
    review text NOT NULL CHECK (review IN ('none', 'assisted', 'generated')),
    tools text NULL CHECK (length(tools) BETWEEN 1 AND 200),
    author_id uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    origin text NOT NULL
        CHECK (origin IN ('writer', 'member', 'bot', 'outside_contributor', 'anonymous')),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX mr_ai_disclosures_author ON mr_ai_disclosures (author_id) WHERE author_id IS NOT NULL;

-- Both change whether a merge request may merge.
CREATE TRIGGER mr_ai_disclosures_readiness AFTER INSERT OR UPDATE OR DELETE ON mr_ai_disclosures
    FOR EACH ROW EXECUTE FUNCTION slath_readiness_by_mr('mr_id');
DROP TRIGGER repositories_readiness ON repositories;
CREATE TRIGGER repositories_readiness AFTER UPDATE OF sensitive_paths, ai_disclosure ON repositories
    FOR EACH ROW EXECUTE FUNCTION slath_readiness_by_repo('id');

UPDATE schema_info SET version = 173;
