-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Attachments can be animated (offered only as a download) and can be
-- removed. Removing one releases its blob at once and leaves the row as a
-- tombstone: the digest of the bytes it had, who uploaded it, who removed
-- it, and when.

ALTER TABLE attachments
    ADD COLUMN animated bool NOT NULL DEFAULT false,
    ALTER COLUMN blob_sha256 DROP NOT NULL,
    ADD COLUMN removed_at timestamptz NULL,
    -- NULL once that account is gone.
    ADD COLUMN removed_by uuid NULL REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN removed_sha256 text NULL CHECK (removed_sha256 ~ '^[0-9a-f]{64}$'),
    ADD CONSTRAINT attachments_tombstone CHECK (
        CASE WHEN removed_at IS NULL
             THEN blob_sha256 IS NOT NULL AND removed_sha256 IS NULL AND removed_by IS NULL
             ELSE blob_sha256 IS NULL AND removed_sha256 IS NOT NULL
        END);

CREATE OR REPLACE FUNCTION slath_attachment_blob_ref() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') AND OLD.blob_sha256 IS NOT NULL
       AND (TG_OP = 'DELETE' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(OLD.blob_sha256, -1);
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT') AND NEW.blob_sha256 IS NOT NULL
       AND (TG_OP = 'INSERT' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(NEW.blob_sha256, 1);
    END IF;
    RETURN NULL;
END;
$$;

DROP TRIGGER attachments_blob_ref ON attachments;
CREATE TRIGGER attachments_blob_ref AFTER INSERT OR UPDATE OF blob_sha256 OR DELETE ON attachments
    FOR EACH ROW EXECUTE FUNCTION slath_attachment_blob_ref();

UPDATE schema_info SET version = 177;
