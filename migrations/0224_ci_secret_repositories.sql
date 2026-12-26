-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Which repositories of an organization get a secret: all of them, or the
-- chosen ones. So far it has been all.
ALTER TABLE ci_secrets ADD COLUMN all_repos boolean NOT NULL DEFAULT false;
UPDATE ci_secrets SET all_repos = true WHERE org_id IS NOT NULL;
ALTER TABLE ci_secrets ADD CONSTRAINT ci_secrets_all_repos_check
    CHECK (org_id IS NOT NULL OR NOT all_repos);

CREATE TABLE ci_secret_repos (
    -- A new value has a new ID, and keeps the choice.
    secret_id uuid NOT NULL REFERENCES ci_secrets (id) ON DELETE CASCADE ON UPDATE CASCADE,
    repo_id uuid NOT NULL REFERENCES repositories (id) ON DELETE CASCADE,
    PRIMARY KEY (secret_id, repo_id)
);
CREATE INDEX ci_secret_repos_repo ON ci_secret_repos (repo_id);

-- A repository that leaves the organization isn't chosen when it comes back.
CREATE FUNCTION slath_forget_chosen_secrets() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM ci_secret_repos WHERE repo_id = NEW.id;
    RETURN NULL;
END $$;
CREATE TRIGGER repositories_forget_chosen_secrets AFTER UPDATE OF namespace_id ON repositories
    FOR EACH ROW WHEN (OLD.namespace_id IS DISTINCT FROM NEW.namespace_id)
    EXECUTE FUNCTION slath_forget_chosen_secrets();

UPDATE schema_info SET version = 224;
