-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Schema and data of Slath 0.5.0 (schema 254), written by `just schema-fixture`.
-- Users: alice, bob, root-admin (password "slath test password"). Don't edit.

--
-- PostgreSQL database dump
--

\restrict kVM7qCIXwqZUBWv4GKuHhFeblSJbndvIbOEesBohwbCriDg3EVaTBpFZZ21Y9XE

-- Dumped from database version 18.7 (Debian 18.7-1.pgdg13+5)
-- Dumped by pg_dump version 18.7 (Debian 18.7-1.pgdg13+5)

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Name: citext; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public;


--
-- Name: EXTENSION citext; Type: COMMENT; Schema: -; Owner: -
--

COMMENT ON EXTENSION citext IS 'data type for case-insensitive character strings';


--
-- Name: pg_trgm; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;


--
-- Name: EXTENSION pg_trgm; Type: COMMENT; Schema: -; Owner: -
--

COMMENT ON EXTENSION pg_trgm IS 'text similarity measurement and index searching based on trigrams';


--
-- Name: audit_events_append_only(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.audit_events_append_only() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF TG_OP = 'DELETE' AND current_setting('slath.audit_purge', true) = 'on' THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'audit_events is append-only';
END;
$$;


--
-- Name: ci_job_needs_trust(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.ci_job_needs_trust(job uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT coalesce(bool_or(true), false)
        AND NOT coalesce(bool_or(r.accepts_external AND r.mode = 'container'), false)
    FROM ci_jobs j
    JOIN repositories p ON p.id = j.repo_id
    LEFT JOIN organizations o ON o.namespace_id = p.namespace_id
    JOIN runners r ON j.labels <@ r.labels AND NOT r.is_disabled
        AND (r.repo_id IS NULL OR r.repo_id = j.repo_id)
        AND (r.org_id IS NULL OR r.org_id = o.id)
    WHERE j.id = job AND j.state = 'queued' AND j.trust = 'external'
$$;


--
-- Name: slath_attachment_blob_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_attachment_blob_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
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


--
-- Name: slath_avatar_blob_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_avatar_blob_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') AND OLD.avatar_blob_sha256 IS NOT NULL
       AND (TG_OP = 'DELETE' OR OLD.avatar_blob_sha256 IS DISTINCT FROM NEW.avatar_blob_sha256) THEN
        PERFORM slath_blob_ref(OLD.avatar_blob_sha256, -1);
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT') AND NEW.avatar_blob_sha256 IS NOT NULL
       AND (TG_OP = 'INSERT' OR OLD.avatar_blob_sha256 IS DISTINCT FROM NEW.avatar_blob_sha256) THEN
        PERFORM slath_blob_ref(NEW.avatar_blob_sha256, 1);
    END IF;
    RETURN NULL;
END;
$$;


--
-- Name: slath_blob_recount(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_blob_recount() RETURNS void
    LANGUAGE sql
    AS $$
    WITH uses AS (
        SELECT blob_sha256 AS sha, count(*) AS n FROM attachments GROUP BY blob_sha256
        UNION ALL
        SELECT avatar_blob_sha256, count(*) FROM users WHERE avatar_blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT avatar_blob_sha256, count(*) FROM organizations WHERE avatar_blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM instance_logos GROUP BY 1
        UNION ALL
        SELECT payload_sha256, count(*) FROM context_records GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM release_assets WHERE blob_sha256 IS NOT NULL GROUP BY 1
        UNION ALL
        SELECT blob_sha256, count(*) FROM report_files GROUP BY 1
    ), total AS (SELECT sha, sum(n)::int AS n FROM uses GROUP BY sha)
    UPDATE blobs b
       SET refcount = COALESCE(t.n, 0),
           unreferenced_since = CASE WHEN COALESCE(t.n, 0) = 0
                                     THEN COALESCE(b.unreferenced_since, now()) END
      FROM blobs b2 LEFT JOIN total t ON t.sha = b2.sha256
     WHERE b.sha256 = b2.sha256;
$$;


--
-- Name: slath_blob_ref(text, integer); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_blob_ref(sha text, delta integer) RETURNS void
    LANGUAGE sql
    AS $$
    UPDATE blobs
       SET refcount = refcount + delta,
           unreferenced_since = CASE WHEN refcount + delta = 0 THEN now() ELSE NULL END
     WHERE sha256 = sha;
$$;


--
-- Name: slath_bot_frozen(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_bot_frozen(bot uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT EXISTS (
        SELECT 1 FROM users u JOIN bot_freezes f
            ON f.org_id IS NULL OR (u.bot_owner_kind = 'org' AND f.org_id = u.bot_owner_id)
        WHERE u.id = bot AND u.kind = 'bot'
    )
$$;


--
-- Name: slath_can_read(uuid, uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_can_read(repo uuid, viewer uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT slath_can_read_direct(repo, viewer) AND NOT EXISTS (
        SELECT 1 FROM users b JOIN users o ON o.id = b.bot_owner_id
        WHERE b.id = viewer AND b.kind = 'bot' AND b.bot_owner_kind = 'user'
          AND NOT (o.state = 'active' AND (o.is_admin OR slath_can_read_direct(repo, o.id)))
    )
$$;


--
-- Name: slath_can_read_direct(uuid, uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_can_read_direct(repo uuid, viewer uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT viewer IS NOT NULL AND EXISTS (
        SELECT 1 FROM repositories r
        LEFT JOIN organizations o ON o.namespace_id = r.namespace_id
        WHERE r.id = repo
          AND NOT (COALESCE(o.require_mfa, false) AND NOT slath_has_mfa(viewer))
          AND (
               EXISTS (SELECT 1 FROM repo_collaborators c WHERE c.repo_id = r.id AND c.user_id = viewer)
            OR slath_owns_namespace(r.namespace_id, viewer)
            OR EXISTS (SELECT 1 FROM org_members m WHERE m.org_id = o.id AND m.user_id = viewer
                         AND (m.role = 'owner' OR o.default_member_role <> 'none'))
            OR EXISTS (SELECT 1 FROM repo_team_access a JOIN team_members tm ON tm.team_id = a.team_id
                       WHERE a.repo_id = r.id AND tm.user_id = viewer)
          )
    )
$$;


--
-- Name: slath_context_blob_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_context_blob_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE')
       AND (TG_OP = 'DELETE' OR OLD.payload_sha256 IS DISTINCT FROM NEW.payload_sha256) THEN
        PERFORM slath_blob_ref(OLD.payload_sha256, -1);
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT')
       AND (TG_OP = 'INSERT' OR OLD.payload_sha256 IS DISTINCT FROM NEW.payload_sha256) THEN
        PERFORM slath_blob_ref(NEW.payload_sha256, 1);
    END IF;
    RETURN NULL;
END;
$$;


--
-- Name: slath_forget_chosen_secrets(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_forget_chosen_secrets() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    DELETE FROM ci_secret_repos WHERE repo_id = NEW.id;
    RETURN NULL;
END $$;


--
-- Name: slath_has_mfa(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_has_mfa(viewer uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT EXISTS (SELECT 1 FROM totp_credentials WHERE user_id = viewer AND confirmed)
        OR EXISTS (SELECT 1 FROM webauthn_credentials WHERE user_id = viewer)
$$;


--
-- Name: slath_is_blocked(uuid, uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_is_blocked(ns uuid, who uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT EXISTS (
        SELECT 1 FROM blocks b
        WHERE b.namespace_id = ns AND b.user_id IN (
            SELECT who
            UNION ALL
            SELECT u.bot_owner_id FROM users u
            WHERE u.id = who AND u.kind = 'bot' AND u.bot_owner_kind = 'user')
    )
$$;


--
-- Name: slath_logo_blob_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_logo_blob_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE')
       AND (TG_OP = 'DELETE' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(OLD.blob_sha256, -1);
    END IF;
    IF TG_OP IN ('UPDATE', 'INSERT')
       AND (TG_OP = 'INSERT' OR OLD.blob_sha256 IS DISTINCT FROM NEW.blob_sha256) THEN
        PERFORM slath_blob_ref(NEW.blob_sha256, 1);
    END IF;
    RETURN NULL;
END;
$$;


--
-- Name: slath_mr_ai_claimed(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_mr_ai_claimed(mr uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT CASE
        WHEN EXISTS (
            SELECT 1 FROM mr_ai_disclosures d WHERE d.mr_id = mr
              AND 'none' <> ANY (ARRAY[d.code, d.tests, d.docs, d.review]))
        THEN true
        ELSE (SELECT v.claimed_commits > 0 FROM mr_revisions v
              WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1)
    END
$$;


--
-- Name: slath_mr_ai_observed(uuid, boolean); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_mr_ai_observed(mr uuid, with_context boolean) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT CASE
        WHEN with_context AND EXISTS (
            SELECT 1 FROM context_records c WHERE c.mr_id = mr AND c.deleted_at IS NULL)
        THEN true
        ELSE (SELECT v.observed_commits > 0 FROM mr_revisions v
              WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1)
    END
$$;


--
-- Name: slath_mr_touches(uuid, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_mr_touches(mr uuid, root text) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT coalesce((
        SELECT EXISTS (
            SELECT 1 FROM unnest(v.dirs) d
             WHERE lower(d) = root OR starts_with(lower(d), root || '/'))
          FROM mr_revisions v
         WHERE v.mr_id = mr ORDER BY v.seq DESC LIMIT 1), false)
$$;


--
-- Name: slath_namespaces_of(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_namespaces_of(person uuid) RETURNS SETOF uuid
    LANGUAGE sql STABLE
    AS $$
    SELECT namespace_id FROM users WHERE id = person
    UNION ALL
    SELECT o.namespace_id FROM organizations o
    WHERE EXISTS (SELECT 1 FROM org_members m
                  WHERE m.org_id = o.id AND m.role = 'owner' AND m.user_id = person)
      AND NOT EXISTS (SELECT 1 FROM org_members m
                      WHERE m.org_id = o.id AND m.role = 'owner' AND m.user_id <> person)
$$;


--
-- Name: slath_origin_least(text, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_origin_least(a text, b text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT CASE WHEN slath_origin_rank(a) <= slath_origin_rank(b) THEN a ELSE b END
$$;


--
-- Name: slath_origin_rank(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_origin_rank(o text) RETURNS integer
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT CASE o
        WHEN 'anonymous' THEN 0
        WHEN 'outside_contributor' THEN 1
        WHEN 'bot' THEN 2
        WHEN 'member' THEN 3
        WHEN 'writer' THEN 4
    END
$$;


--
-- Name: slath_owns_namespace(uuid, uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_owns_namespace(ns uuid, viewer uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT EXISTS (
        SELECT 1 FROM users u WHERE u.namespace_id = ns AND (
            u.id = viewer
            OR (u.kind = 'bot' AND u.bot_owner_kind = 'user' AND u.bot_owner_id = viewer)
            OR (u.kind = 'bot' AND u.bot_owner_kind = 'org' AND EXISTS (
                SELECT 1 FROM org_members m
                WHERE m.org_id = u.bot_owner_id AND m.user_id = viewer AND m.role = 'owner'))
        )
    )
$$;


--
-- Name: slath_readiness_all(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_all() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    UPDATE mr_readiness SET generation = generation + 1;
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_bump(uuid[]); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_bump(ids uuid[]) RETURNS void
    LANGUAGE sql
    AS $$
    INSERT INTO mr_readiness (mr_id, generation)
    SELECT m.id, 1 FROM merge_requests m WHERE m.id = ANY (ids)
    ON CONFLICT (mr_id) DO UPDATE SET generation = mr_readiness.generation + 1
$$;


--
-- Name: slath_readiness_by_mr(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_mr() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE ids uuid[] := '{}';
BEGIN
    IF TG_OP <> 'INSERT' THEN ids := ids || (to_jsonb(OLD) ->> TG_ARGV[0])::uuid; END IF;
    IF TG_OP <> 'DELETE' THEN ids := ids || (to_jsonb(NEW) ->> TG_ARGV[0])::uuid; END IF;
    PERFORM slath_readiness_bump(ids);
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_by_namespace(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_namespace() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    ns uuid := COALESCE(NEW.namespace_id, OLD.namespace_id);
BEGIN
    PERFORM slath_readiness_bump(ARRAY(
        SELECT m.id FROM merge_requests m JOIN repositories r ON r.id = m.repo_id
        WHERE r.namespace_id = ns AND m.state = 'open'));
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_by_parent(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_parent() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    row jsonb := COALESCE(to_jsonb(NEW), to_jsonb(OLD));
BEGIN
    IF TG_ARGV[0] = 'revision' THEN
        PERFORM slath_readiness_bump(ARRAY(
            SELECT r.mr_id FROM mr_revisions r WHERE r.id = (row ->> 'revision_id')::uuid));
    ELSE
        PERFORM slath_readiness_bump(ARRAY(
            SELECT t.mr_id FROM mr_threads t WHERE t.id = (row ->> 'thread_id')::uuid));
    END IF;
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_by_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    PERFORM slath_readiness_bump(ARRAY(
        SELECT m.id FROM merge_requests m JOIN push_events p ON p.repo_id = m.repo_id
        WHERE p.id = NEW.push_id AND m.state = 'open'
          AND convert_to('refs/heads/' || m.target_branch, 'UTF8') = NEW.name));
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_by_repo(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_repo() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    row jsonb := COALESCE(to_jsonb(NEW), to_jsonb(OLD));
BEGIN
    PERFORM slath_readiness_bump(ARRAY(
        SELECT m.id FROM merge_requests m
        WHERE m.repo_id = (row ->> TG_ARGV[0])::uuid AND m.state = 'open'));
    RETURN NULL;
END;
$$;


--
-- Name: slath_readiness_by_status(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_readiness_by_status() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    row jsonb := COALESCE(to_jsonb(NEW), to_jsonb(OLD));
BEGIN
    PERFORM slath_readiness_bump(ARRAY(
        SELECT m.id FROM merge_requests m JOIN mr_revisions r ON r.mr_id = m.id
        WHERE m.repo_id = (row ->> 'repo_id')::uuid AND r.head_oid = row ->> 'commit_oid'
          AND m.state = 'open'));
    RETURN NULL;
END;
$$;


--
-- Name: slath_release_blob_ref(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_release_blob_ref() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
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


SET default_tablespace = '';

SET default_table_access_method = heap;

--
-- Name: _sqlx_migrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public._sqlx_migrations (
    version bigint NOT NULL,
    description text NOT NULL,
    installed_on timestamp with time zone DEFAULT now() NOT NULL,
    success boolean NOT NULL,
    checksum bytea NOT NULL,
    execution_time bigint NOT NULL
);


--
-- Name: access_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.access_tokens (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    name text NOT NULL,
    token_prefix text NOT NULL,
    token_hash bytea NOT NULL,
    scopes text[] NOT NULL,
    repo_ids uuid[],
    expires_at timestamp with time zone,
    last_used_at timestamp with time zone,
    revoked_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT access_tokens_name_check CHECK (((length(name) >= 1) AND (length(name) <= 100))),
    CONSTRAINT access_tokens_scopes_check CHECK ((cardinality(scopes) > 0)),
    CONSTRAINT access_tokens_token_hash_check CHECK ((length(token_hash) = 32)),
    CONSTRAINT access_tokens_token_prefix_check CHECK ((length(token_prefix) = 8))
);


--
-- Name: attachments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.attachments (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    uploader_id uuid,
    blob_sha256 text,
    filename text NOT NULL,
    content_type text NOT NULL,
    size_bytes bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    animated boolean DEFAULT false NOT NULL,
    removed_at timestamp with time zone,
    removed_by uuid,
    removed_sha256 text,
    CONSTRAINT attachments_filename_check CHECK (((length(filename) >= 1) AND (length(filename) <= 255))),
    CONSTRAINT attachments_removed_sha256_check CHECK ((removed_sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT attachments_size_bytes_check CHECK ((size_bytes >= 0)),
    CONSTRAINT attachments_tombstone CHECK (
CASE
    WHEN (removed_at IS NULL) THEN ((blob_sha256 IS NOT NULL) AND (removed_sha256 IS NULL) AND (removed_by IS NULL))
    ELSE ((blob_sha256 IS NULL) AND (removed_sha256 IS NOT NULL))
END)
);


--
-- Name: audit_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.audit_events (
    id uuid NOT NULL,
    actor_id uuid,
    actor_ip inet,
    action text NOT NULL,
    target_kind text NOT NULL,
    target_id uuid,
    repo_id uuid,
    org_id uuid,
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: background_migrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.background_migrations (
    name text NOT NULL,
    introduced_in text NOT NULL,
    state text DEFAULT 'pending'::text NOT NULL,
    cursor jsonb,
    processed bigint DEFAULT 0 NOT NULL,
    total_estimate bigint,
    last_error text,
    started_at timestamp with time zone,
    finished_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT background_migrations_state_check CHECK ((state = ANY (ARRAY['pending'::text, 'running'::text, 'paused'::text, 'done'::text, 'failed'::text])))
);


--
-- Name: blobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.blobs (
    sha256 text NOT NULL,
    size_bytes bigint NOT NULL,
    refcount integer DEFAULT 0 NOT NULL,
    unreferenced_since timestamp with time zone DEFAULT now(),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT blobs_refcount_check CHECK ((refcount >= 0)),
    CONSTRAINT blobs_sha256_check CHECK ((sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT blobs_size_bytes_check CHECK ((size_bytes >= 0))
);


--
-- Name: blocks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.blocks (
    namespace_id uuid NOT NULL,
    user_id uuid NOT NULL,
    blocked_by uuid,
    note text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT blocks_note_check CHECK ((char_length(note) <= 500))
);


--
-- Name: bot_commits; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.bot_commits (
    network_id uuid NOT NULL,
    oid text NOT NULL,
    bot_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    order_id uuid,
    written_by_slath boolean DEFAULT false NOT NULL,
    CONSTRAINT bot_commits_oid_check CHECK ((oid ~ '^[0-9a-f]{40}$'::text))
);


--
-- Name: bot_freezes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.bot_freezes (
    org_id uuid,
    frozen_by uuid,
    frozen_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: bot_workflows; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.bot_workflows (
    id uuid NOT NULL,
    bot_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    path text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone
);


--
-- Name: branch_protections; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.branch_protections (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    pattern text NOT NULL,
    block_force_push boolean DEFAULT true NOT NULL,
    block_deletion boolean DEFAULT true NOT NULL,
    require_mr boolean DEFAULT false NOT NULL,
    required_approvals integer DEFAULT 1 NOT NULL,
    required_status_contexts text[] DEFAULT '{}'::text[] NOT NULL,
    push_role text DEFAULT 'write'::text NOT NULL,
    dismiss_stale_approvals boolean DEFAULT true NOT NULL,
    statuses_on_head_ok boolean DEFAULT true NOT NULL,
    require_resolved_threads boolean DEFAULT false NOT NULL,
    bots_count_as_approvers boolean DEFAULT false NOT NULL,
    bot_merge_allowlist uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    require_up_to_date boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    status_reporters jsonb DEFAULT '{}'::jsonb NOT NULL,
    dismiss_approvals_on_new_revision boolean DEFAULT false NOT NULL,
    ready_waits_for_checks boolean DEFAULT true NOT NULL,
    single_maintainer boolean DEFAULT false NOT NULL,
    fact_rules text[] DEFAULT '{}'::text[] NOT NULL,
    require_viewed_files boolean DEFAULT false NOT NULL,
    class_rules jsonb DEFAULT '[]'::jsonb NOT NULL,
    tiers jsonb DEFAULT '[]'::jsonb NOT NULL,
    require_owners boolean DEFAULT false NOT NULL,
    owners_override uuid,
    status_applies_to jsonb DEFAULT '{}'::jsonb NOT NULL,
    status_skipped_ok text[] DEFAULT '{}'::text[] NOT NULL,
    merge_queue_minutes integer,
    proposed_tier jsonb,
    merge_queue_lanes boolean DEFAULT false NOT NULL,
    merge_queue_targets jsonb,
    merge_queue_batch integer,
    CONSTRAINT branch_protections_class_rules_check CHECK ((jsonb_typeof(class_rules) = 'array'::text)),
    CONSTRAINT branch_protections_fact_rules_check CHECK ((fact_rules <@ ARRAY['outside_scope'::text, 'dependencies'::text, 'deleted_tests'::text, 'added_binaries'::text, 'mode_changes'::text, 'hidden_characters'::text, 'secrets'::text, 'bot_sign_offs'::text])),
    CONSTRAINT branch_protections_merge_queue_batch_check CHECK (((merge_queue_batch >= 2) AND (merge_queue_batch <= 20))),
    CONSTRAINT branch_protections_merge_queue_minutes_check CHECK (((merge_queue_minutes >= 5) AND (merge_queue_minutes <= 1440))),
    CONSTRAINT branch_protections_pattern_check CHECK (((length(pattern) >= 1) AND (length(pattern) <= 255))),
    CONSTRAINT branch_protections_push_role_check CHECK ((push_role = ANY (ARRAY['write'::text, 'maintain'::text, 'admin'::text, 'nobody'::text]))),
    CONSTRAINT branch_protections_required_approvals_check CHECK (((required_approvals >= 0) AND (required_approvals <= 20)))
);


--
-- Name: change_briefs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.change_briefs (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    change_id uuid,
    commit_oid text NOT NULL,
    author_id uuid,
    origin text NOT NULL,
    schema text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    items jsonb NOT NULL,
    revision_seq integer,
    CONSTRAINT change_briefs_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT change_briefs_items CHECK (((jsonb_typeof(items) = 'array'::text) AND (jsonb_array_length(items) >= 1))),
    CONSTRAINT change_briefs_origin_check CHECK ((origin = ANY (ARRAY['writer'::text, 'member'::text, 'bot'::text, 'outside_contributor'::text, 'anonymous'::text]))),
    CONSTRAINT change_briefs_revision_seq_check CHECK ((revision_seq >= 1)),
    CONSTRAINT change_briefs_schema_check CHECK ((schema = 'slath-brief/2'::text)),
    CONSTRAINT change_briefs_target CHECK (((change_id IS NULL) <> (revision_seq IS NULL)))
);


--
-- Name: ci_artifacts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_artifacts (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    run_id uuid NOT NULL,
    job_id uuid NOT NULL,
    name text NOT NULL,
    file text,
    sha256 text NOT NULL,
    size_bytes bigint NOT NULL,
    preview_sha256 text,
    preview_width integer,
    preview_height integer,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    replaced_in integer,
    CONSTRAINT ci_artifacts_check CHECK ((num_nulls(preview_sha256, preview_width, preview_height) = ANY (ARRAY[0, 3]))),
    CONSTRAINT ci_artifacts_file_check CHECK (((octet_length(file) >= 1) AND (octet_length(file) <= 255))),
    CONSTRAINT ci_artifacts_name_check CHECK (((octet_length(name) >= 1) AND (octet_length(name) <= 255))),
    CONSTRAINT ci_artifacts_preview_height_check CHECK ((preview_height > 0)),
    CONSTRAINT ci_artifacts_preview_sha256_check CHECK ((preview_sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT ci_artifacts_preview_width_check CHECK ((preview_width > 0)),
    CONSTRAINT ci_artifacts_sha256_check CHECK ((sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT ci_artifacts_size_bytes_check CHECK ((size_bytes >= 0))
);


--
-- Name: ci_caches; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_caches (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    trust text NOT NULL,
    ref bytea NOT NULL,
    key text NOT NULL,
    version text NOT NULL,
    sha256 text NOT NULL,
    size_bytes bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    used_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ci_caches_key_check CHECK (((octet_length(key) >= 1) AND (octet_length(key) <= 512))),
    CONSTRAINT ci_caches_sha256_check CHECK ((sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT ci_caches_size_bytes_check CHECK ((size_bytes >= 0)),
    CONSTRAINT ci_caches_trust_check CHECK ((trust = ANY (ARRAY['trusted'::text, 'external'::text]))),
    CONSTRAINT ci_caches_version_check CHECK ((version ~ '^[0-9a-f]{64}$'::text))
);


--
-- Name: ci_identities; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_identities (
    id uuid NOT NULL,
    job_id uuid NOT NULL,
    audience text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: ci_identity_keys; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_identity_keys (
    id uuid NOT NULL,
    public_key jsonb NOT NULL,
    value_enc bytea NOT NULL,
    key_id text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: ci_jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_jobs (
    id uuid NOT NULL,
    run_id uuid NOT NULL,
    key text NOT NULL,
    repo_id uuid NOT NULL,
    trust text NOT NULL,
    "position" integer NOT NULL,
    name text NOT NULL,
    context text NOT NULL,
    labels text[] NOT NULL,
    payload jsonb NOT NULL,
    matrix jsonb,
    strategy jsonb NOT NULL,
    continue_on_error boolean NOT NULL,
    timeout_minutes integer NOT NULL,
    concurrency_group text,
    state text DEFAULT 'queued'::text NOT NULL,
    steps jsonb DEFAULT '[]'::jsonb NOT NULL,
    outputs jsonb DEFAULT '{}'::jsonb NOT NULL,
    queued_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    finished_at timestamp with time zone,
    reported text,
    cancel_requested_at timestamp with time zone,
    cancel_in_progress boolean DEFAULT false NOT NULL,
    attempt integer DEFAULT 0 NOT NULL,
    task_id uuid,
    runner_id uuid,
    token_hash bytea,
    last_report_at timestamp with time zone,
    log_rows bigint DEFAULT 0 NOT NULL,
    log_size bigint DEFAULT 0 NOT NULL,
    message text,
    token_scopes text[] DEFAULT '{}'::text[] NOT NULL,
    step_names text[] DEFAULT '{}'::text[] NOT NULL,
    run_attempt integer DEFAULT 1 NOT NULL,
    replaced_in integer,
    is_isolated boolean DEFAULT false NOT NULL,
    work_order_id uuid,
    wants_identity boolean DEFAULT false NOT NULL,
    identity_token_hash bytea,
    needs_containers boolean DEFAULT false NOT NULL,
    CONSTRAINT ci_jobs_check CHECK (((finished_at IS NOT NULL) = (state = ANY (ARRAY['success'::text, 'failure'::text, 'cancelled'::text, 'error'::text])))),
    CONSTRAINT ci_jobs_check1 CHECK ((replaced_in > run_attempt)),
    CONSTRAINT ci_jobs_context_check CHECK ((context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'::text)),
    CONSTRAINT ci_jobs_labels_check CHECK ((cardinality(labels) > 0)),
    CONSTRAINT ci_jobs_message_check CHECK ((char_length(message) <= 1000)),
    CONSTRAINT ci_jobs_reported_check CHECK ((reported = ANY (ARRAY['pending'::text, 'needs_trust'::text, 'success'::text, 'failure'::text, 'error'::text]))),
    CONSTRAINT ci_jobs_run_attempt_check CHECK ((run_attempt > 0)),
    CONSTRAINT ci_jobs_state_check CHECK ((state = ANY (ARRAY['waiting'::text, 'queued'::text, 'running'::text, 'success'::text, 'failure'::text, 'cancelled'::text, 'error'::text]))),
    CONSTRAINT ci_jobs_timeout_minutes_check CHECK ((timeout_minutes > 0)),
    CONSTRAINT ci_jobs_trust_check CHECK ((trust = ANY (ARRAY['trusted'::text, 'external'::text])))
);


--
-- Name: ci_secret_repos; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_secret_repos (
    secret_id uuid NOT NULL,
    repo_id uuid NOT NULL
);


--
-- Name: ci_secrets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_secrets (
    id uuid NOT NULL,
    repo_id uuid,
    org_id uuid,
    name text NOT NULL,
    value_enc bytea NOT NULL,
    key_id text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    all_repos boolean DEFAULT false NOT NULL,
    CONSTRAINT ci_secrets_all_repos_check CHECK (((org_id IS NOT NULL) OR (NOT all_repos))),
    CONSTRAINT ci_secrets_check CHECK ((num_nonnulls(repo_id, org_id) = 1))
);


--
-- Name: ci_variables; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_variables (
    id uuid NOT NULL,
    repo_id uuid,
    org_id uuid,
    name text NOT NULL,
    value text NOT NULL,
    expose_to_external boolean DEFAULT false NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ci_variables_check CHECK ((num_nonnulls(repo_id, org_id) = 1))
);


--
-- Name: ci_vouches; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ci_vouches (
    mr_id uuid NOT NULL,
    commit_oid text NOT NULL,
    revision integer NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: comments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.comments (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    subject_kind text NOT NULL,
    subject_id uuid NOT NULL,
    author_id uuid,
    body text NOT NULL,
    edited_at timestamp with time zone,
    deleted_at timestamp with time zone,
    hidden_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    search tsvector GENERATED ALWAYS AS (to_tsvector('simple'::regconfig, body)) STORED,
    origin text NOT NULL,
    CONSTRAINT comments_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT comments_subject_kind_check CHECK ((subject_kind = ANY (ARRAY['issue'::text, 'merge_request'::text])))
);


--
-- Name: commit_statuses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.commit_statuses (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    commit_oid text NOT NULL,
    context text NOT NULL,
    state text NOT NULL,
    description text,
    target_url text,
    creator_kind text NOT NULL,
    creator_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    origin text NOT NULL,
    ci_event text,
    ci_run integer,
    ci_job text,
    after_failure boolean DEFAULT false NOT NULL,
    affected_targets text[],
    CONSTRAINT commit_statuses_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT commit_statuses_context_check CHECK ((context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'::text)),
    CONSTRAINT commit_statuses_creator_kind_check CHECK ((creator_kind = ANY (ARRAY['user'::text, 'token'::text, 'ci'::text]))),
    CONSTRAINT commit_statuses_description_check CHECK ((length(description) <= 1000)),
    CONSTRAINT commit_statuses_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT commit_statuses_target_url_check CHECK ((length(target_url) <= 2048))
);


--
-- Name: content_reports; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.content_reports (
    id uuid NOT NULL,
    reporter_id uuid,
    kind text NOT NULL,
    target_id uuid NOT NULL,
    author_id uuid,
    title text NOT NULL,
    body text NOT NULL,
    path text NOT NULL,
    reason text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    told_at timestamp with time zone,
    resolved_at timestamp with time zone,
    resolved_by uuid,
    CONSTRAINT content_reports_kind_check CHECK ((kind = ANY (ARRAY['issue'::text, 'merge_request'::text, 'comment'::text, 'review_comment'::text, 'account'::text, 'repository'::text]))),
    CONSTRAINT content_reports_note_check CHECK ((char_length(note) <= 2000)),
    CONSTRAINT content_reports_path_check CHECK ((path ~~ '/%'::text)),
    CONSTRAINT content_reports_reason_check CHECK ((reason = ANY (ARRAY['spam'::text, 'abuse'::text, 'illegal'::text, 'other'::text])))
);


--
-- Name: context_records; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.context_records (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    uploader_id uuid,
    initiated_by uuid,
    agent_name text,
    agent_model text,
    agent_tool text,
    detail text NOT NULL,
    requested_mr integer,
    requested_change text,
    requested_commit text,
    mr_id uuid,
    change_id uuid,
    binding_state text NOT NULL,
    payload_sha256 text,
    payload_bytes integer NOT NULL,
    transcript_entries integer DEFAULT 0 NOT NULL,
    payload_key_enc bytea,
    key_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    deleted_by uuid,
    deleted_by_retention boolean DEFAULT false NOT NULL,
    deleted_payload_sha256 text,
    CONSTRAINT context_records_agent_model_check CHECK ((length(agent_model) <= 200)),
    CONSTRAINT context_records_agent_name_check CHECK (((length(agent_name) >= 1) AND (length(agent_name) <= 200))),
    CONSTRAINT context_records_agent_tool_check CHECK ((length(agent_tool) <= 200)),
    CONSTRAINT context_records_binding_state_check CHECK ((binding_state = ANY (ARRAY['none'::text, 'bound'::text, 'unlinked'::text]))),
    CONSTRAINT context_records_check CHECK (((change_id IS NULL) OR (mr_id IS NOT NULL))),
    CONSTRAINT context_records_check1 CHECK (((binding_state = 'bound'::text) = (mr_id IS NOT NULL))),
    CONSTRAINT context_records_deleted_payload_sha256_check CHECK ((deleted_payload_sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT context_records_detail_check CHECK ((detail = ANY (ARRAY['summary'::text, 'full'::text]))),
    CONSTRAINT context_records_payload_bytes_check CHECK ((payload_bytes >= 0)),
    CONSTRAINT context_records_requested_change_check CHECK ((requested_change ~ '^[k-z]{32}$'::text)),
    CONSTRAINT context_records_requested_commit_check CHECK ((requested_commit ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT context_records_tombstone CHECK (
CASE
    WHEN (deleted_at IS NULL) THEN ((agent_name IS NOT NULL) AND (payload_sha256 IS NOT NULL) AND (payload_key_enc IS NOT NULL) AND (key_id IS NOT NULL) AND (deleted_by IS NULL) AND (NOT deleted_by_retention) AND (deleted_payload_sha256 IS NULL))
    ELSE ((agent_name IS NULL) AND (agent_model IS NULL) AND (agent_tool IS NULL) AND (payload_sha256 IS NULL) AND (payload_key_enc IS NULL) AND (key_id IS NULL) AND (deleted_payload_sha256 IS NOT NULL))
END),
    CONSTRAINT context_records_transcript_entries_check CHECK ((transcript_entries >= 0))
);


--
-- Name: email_verifications; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.email_verifications (
    token_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    email public.citext NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: encryption_keys; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.encryption_keys (
    key_id text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    retired_at timestamp with time zone,
    CONSTRAINT encryption_keys_key_id_check CHECK ((key_id ~ '^[0-9a-f]{8}$'::text))
);


--
-- Name: git_refs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.git_refs (
    repo_id uuid NOT NULL,
    name bytea NOT NULL,
    oid text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT git_refs_oid_check CHECK ((oid ~ '^[0-9a-f]{40}$'::text))
);


--
-- Name: hidden_content; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.hidden_content (
    kind text NOT NULL,
    target_id uuid NOT NULL,
    user_id uuid NOT NULL,
    content jsonb NOT NULL,
    CONSTRAINT hidden_content_kind_check CHECK ((kind = ANY (ARRAY['account'::text, 'issue'::text, 'merge_request'::text, 'comment'::text, 'review'::text, 'review_comment'::text, 'brief'::text, 'event'::text, 'report'::text, 'report_comment'::text, 'report_event'::text, 'repository'::text])))
);


--
-- Name: idempotency_keys; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.idempotency_keys (
    principal_id uuid NOT NULL,
    key text NOT NULL,
    method text NOT NULL,
    path text NOT NULL,
    request_sha256 bytea NOT NULL,
    status integer,
    response jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT idempotency_keys_key_check CHECK ((key ~ '^[A-Za-z0-9_-]{1,128}$'::text))
);


--
-- Name: instance_logos; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.instance_logos (
    theme text NOT NULL,
    blob_sha256 text NOT NULL,
    content_type text NOT NULL,
    updated_by uuid,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT instance_logos_content_type_check CHECK ((content_type = ANY (ARRAY['image/svg+xml'::text, 'image/png'::text]))),
    CONSTRAINT instance_logos_theme_check CHECK ((theme = ANY (ARRAY['light'::text, 'dark'::text])))
);


--
-- Name: instance_settings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.instance_settings (
    key text NOT NULL,
    value jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: instruction_lessons; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.instruction_lessons (
    mr_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    thread_id uuid NOT NULL,
    path text NOT NULL,
    commit_oid text NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT instruction_lessons_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT instruction_lessons_path_check CHECK (((length(path) >= 1) AND (length(path) <= 4096)))
);


--
-- Name: invitations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.invitations (
    id uuid NOT NULL,
    token_hash bytea NOT NULL,
    created_by uuid,
    email public.citext,
    note text,
    expires_at timestamp with time zone NOT NULL,
    used_at timestamp with time zone,
    used_by uuid,
    revoked_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: issue_assignees; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_assignees (
    issue_id uuid NOT NULL,
    user_id uuid NOT NULL
);


--
-- Name: issue_labels; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issue_labels (
    issue_id uuid NOT NULL,
    label_id uuid NOT NULL
);


--
-- Name: issues; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.issues (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    number integer NOT NULL,
    author_id uuid,
    title text NOT NULL,
    body text DEFAULT ''::text NOT NULL,
    state text DEFAULT 'open'::text NOT NULL,
    state_reason text,
    milestone_id uuid,
    closed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    search tsvector GENERATED ALWAYS AS ((setweight(to_tsvector('simple'::regconfig, title), 'A'::"char") || setweight(to_tsvector('simple'::regconfig, body), 'B'::"char"))) STORED,
    origin text NOT NULL,
    project text,
    CONSTRAINT issues_number_check CHECK ((number > 0)),
    CONSTRAINT issues_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT issues_project_check CHECK (((char_length(project) >= 1) AND (char_length(project) <= 40))),
    CONSTRAINT issues_state_check CHECK ((state = ANY (ARRAY['open'::text, 'closed'::text]))),
    CONSTRAINT issues_state_reason_check CHECK ((state_reason = ANY (ARRAY['completed'::text, 'not_planned'::text, 'duplicate'::text]))),
    CONSTRAINT issues_title_check CHECK (((length(title) >= 1) AND (length(title) <= 256)))
);


--
-- Name: jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.jobs (
    id bigint NOT NULL,
    queue text NOT NULL,
    kind text NOT NULL,
    payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    dedupe_key text,
    state text DEFAULT 'ready'::text NOT NULL,
    run_at timestamp with time zone DEFAULT now() NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    max_attempts integer DEFAULT 8 NOT NULL,
    locked_by text,
    locked_until timestamp with time zone,
    last_error text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT jobs_max_attempts_check CHECK ((max_attempts > 0)),
    CONSTRAINT jobs_state_check CHECK ((state = ANY (ARRAY['ready'::text, 'running'::text, 'done'::text, 'dead'::text])))
);


--
-- Name: jobs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.jobs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: jobs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.jobs_id_seq OWNED BY public.jobs.id;


--
-- Name: labels; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.labels (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    name public.citext NOT NULL,
    color character(6) NOT NULL,
    description text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    origin text NOT NULL,
    CONSTRAINT labels_color_check CHECK ((color ~ '^[0-9a-f]{6}$'::text)),
    CONSTRAINT labels_name_check CHECK (((length((name)::text) >= 1) AND (length((name)::text) <= 50))),
    CONSTRAINT labels_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL))
);


--
-- Name: login_attempts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.login_attempts (
    key text NOT NULL,
    window_start timestamp with time zone NOT NULL,
    count integer DEFAULT 0 NOT NULL,
    CONSTRAINT login_attempts_key_check CHECK ((length(key) <= 200))
);


--
-- Name: login_challenges; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.login_challenges (
    id_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    purpose text NOT NULL,
    first_factor text NOT NULL,
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    failures integer DEFAULT 0 NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT login_challenges_first_factor_check CHECK ((first_factor = ANY (ARRAY['password'::text, 'oidc'::text, 'reset'::text]))),
    CONSTRAINT login_challenges_purpose_check CHECK ((purpose = ANY (ARRAY['login'::text, 'sudo'::text])))
);


--
-- Name: merge_queue_candidates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.merge_queue_candidates (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    target_branch text NOT NULL,
    mr_ids uuid[] NOT NULL,
    head_oids text[] NOT NULL,
    places bigint[] NOT NULL,
    base_oid text NOT NULL,
    commit_oid text NOT NULL,
    built jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    outcome text,
    reason text,
    ended_at timestamp with time zone,
    target_oid text,
    ahead uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    landed_oid text,
    onto_oid text,
    CONSTRAINT merge_queue_candidates_check CHECK ((cardinality(head_oids) = cardinality(mr_ids))),
    CONSTRAINT merge_queue_candidates_check1 CHECK ((cardinality(places) = cardinality(mr_ids))),
    CONSTRAINT merge_queue_candidates_check2 CHECK (((outcome IS NULL) = (ended_at IS NULL))),
    CONSTRAINT merge_queue_candidates_check3 CHECK (((landed_oid IS NULL) = (onto_oid IS NULL))),
    CONSTRAINT merge_queue_candidates_check4 CHECK (((landed_oid IS NULL) OR (outcome = 'landed'::text))),
    CONSTRAINT merge_queue_candidates_mr_ids_check CHECK ((cardinality(mr_ids) > 0)),
    CONSTRAINT merge_queue_candidates_outcome_check CHECK ((outcome = ANY (ARRAY['landed'::text, 'failed'::text, 'dropped'::text])))
);


--
-- Name: merge_queue_entries; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.merge_queue_entries (
    mr_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    target_branch text NOT NULL,
    place bigint NOT NULL,
    added_by uuid NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL,
    head_oid text NOT NULL,
    strategy text NOT NULL,
    commit_message text,
    delete_source boolean,
    upto_change text,
    waits_for text,
    refused_on text,
    folders text[],
    plan jsonb,
    part bigint,
    CONSTRAINT merge_queue_entries_check CHECK (((waits_for IS NULL) = (refused_on IS NULL))),
    CONSTRAINT merge_queue_entries_strategy_check CHECK ((strategy = ANY (ARRAY['fast-forward'::text, 'rebase'::text, 'merge-commit'::text, 'squash'::text])))
);


--
-- Name: merge_queue_entries_place_seq; Type: SEQUENCE; Schema: public; Owner: -
--

ALTER TABLE public.merge_queue_entries ALTER COLUMN place ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME public.merge_queue_entries_place_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);


--
-- Name: merge_requests; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.merge_requests (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    number integer NOT NULL,
    author_id uuid,
    title text NOT NULL,
    description text DEFAULT ''::text NOT NULL,
    draft boolean DEFAULT false NOT NULL,
    target_branch text NOT NULL,
    source_repo_id uuid,
    source_ref bytea NOT NULL,
    allow_maintainer_edits boolean DEFAULT true NOT NULL,
    state text DEFAULT 'open'::text NOT NULL,
    milestone_id uuid,
    auto_merge_strategy text,
    auto_merge_by uuid,
    auto_merge_set_at timestamp with time zone,
    delete_source_on_merge boolean DEFAULT true NOT NULL,
    merged_by uuid,
    merged_at timestamp with time zone,
    merge_strategy text,
    merged_oid text,
    closed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    search tsvector GENERATED ALWAYS AS ((setweight(to_tsvector('simple'::regconfig, title), 'A'::"char") || setweight(to_tsvector('simple'::regconfig, description), 'B'::"char"))) STORED,
    source_findings jsonb,
    attention text DEFAULT 'ready'::text NOT NULL,
    origin text NOT NULL,
    accountable_id uuid,
    accountable_how text,
    accountable_offer_id uuid,
    auto_merge_head_oid text,
    hidden boolean DEFAULT false NOT NULL,
    close_reason text,
    CONSTRAINT merge_requests_auto_merge_strategy_check CHECK ((auto_merge_strategy = ANY (ARRAY['fast-forward'::text, 'rebase'::text, 'merge-commit'::text, 'squash'::text]))),
    CONSTRAINT merge_requests_check CHECK (((state = 'merged'::text) = (merged_at IS NOT NULL))),
    CONSTRAINT merge_requests_close_reason_check CHECK ((close_reason = ANY (ARRAY['policy'::text, 'not_planned'::text, 'duplicate'::text, 'spam'::text]))),
    CONSTRAINT merge_requests_merge_strategy_check CHECK ((merge_strategy = ANY (ARRAY['fast-forward'::text, 'rebase'::text, 'merge-commit'::text, 'squash'::text, 'external'::text]))),
    CONSTRAINT merge_requests_merged_oid_check CHECK ((merged_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT merge_requests_number_check CHECK ((number > 0)),
    CONSTRAINT merge_requests_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT merge_requests_state_check CHECK ((state = ANY (ARRAY['open'::text, 'merged'::text, 'closed'::text]))),
    CONSTRAINT merge_requests_target_branch_check CHECK (((length(target_branch) >= 1) AND (length(target_branch) <= 255))),
    CONSTRAINT merge_requests_title_check CHECK (((length(title) >= 1) AND (length(title) <= 256)))
);


--
-- Name: milestones; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.milestones (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    title public.citext NOT NULL,
    description text,
    due_on date,
    state text DEFAULT 'open'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    origin text NOT NULL,
    CONSTRAINT milestones_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT milestones_state_check CHECK ((state = ANY (ARRAY['open'::text, 'closed'::text]))),
    CONSTRAINT milestones_title_check CHECK (((length((title)::text) >= 1) AND (length((title)::text) <= 100)))
);


--
-- Name: mr_ai_disclosures; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_ai_disclosures (
    mr_id uuid NOT NULL,
    code text NOT NULL,
    tests text NOT NULL,
    docs text NOT NULL,
    review text NOT NULL,
    tools text,
    author_id uuid,
    origin text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT mr_ai_disclosures_code_check CHECK ((code = ANY (ARRAY['none'::text, 'assisted'::text, 'generated'::text]))),
    CONSTRAINT mr_ai_disclosures_docs_check CHECK ((docs = ANY (ARRAY['none'::text, 'assisted'::text, 'generated'::text]))),
    CONSTRAINT mr_ai_disclosures_origin_check CHECK ((origin = ANY (ARRAY['writer'::text, 'member'::text, 'bot'::text, 'outside_contributor'::text, 'anonymous'::text]))),
    CONSTRAINT mr_ai_disclosures_review_check CHECK ((review = ANY (ARRAY['none'::text, 'assisted'::text, 'generated'::text]))),
    CONSTRAINT mr_ai_disclosures_tests_check CHECK ((tests = ANY (ARRAY['none'::text, 'assisted'::text, 'generated'::text]))),
    CONSTRAINT mr_ai_disclosures_tools_check CHECK (((length(tools) >= 1) AND (length(tools) <= 200)))
);


--
-- Name: mr_assignees; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_assignees (
    mr_id uuid NOT NULL,
    user_id uuid NOT NULL
);


--
-- Name: mr_change_aliases; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_change_aliases (
    mr_id uuid NOT NULL,
    kind text NOT NULL,
    value text NOT NULL,
    change_id uuid NOT NULL,
    revision_seq integer NOT NULL,
    bound_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT mr_change_aliases_kind_check CHECK ((kind = ANY (ARRAY['jj'::text, 'gerrit'::text]))),
    CONSTRAINT mr_change_aliases_value_check CHECK ((value ~ '^([k-z]{32}|I[0-9a-f]{40})$'::text))
);


--
-- Name: mr_change_versions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_change_versions (
    id uuid NOT NULL,
    revision_id uuid NOT NULL,
    change_id uuid,
    "position" integer NOT NULL,
    commit_oid text NOT NULL,
    parent_oid text,
    patch_id text,
    state text NOT NULL,
    reason text,
    candidates uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    conflicted boolean DEFAULT false NOT NULL,
    only_rebased boolean,
    CONSTRAINT mr_change_versions_check CHECK (((state = 'unresolved'::text) = (change_id IS NULL))),
    CONSTRAINT mr_change_versions_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_change_versions_parent_oid_check CHECK ((parent_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_change_versions_patch_id_check CHECK ((patch_id ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_change_versions_position_check CHECK (("position" >= 0)),
    CONSTRAINT mr_change_versions_state_check CHECK ((state = ANY (ARRAY['new'::text, 'confirmed'::text, 'inferred'::text, 'unresolved'::text])))
);


--
-- Name: mr_changes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_changes (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    display_id text NOT NULL,
    state text DEFAULT 'active'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT mr_changes_display_id_check CHECK ((display_id ~ '^[k-z]{32}$'::text)),
    CONSTRAINT mr_changes_state_check CHECK ((state = ANY (ARRAY['active'::text, 'removed'::text, 'merged'::text])))
);


--
-- Name: mr_checkouts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_checkouts (
    mr_id uuid NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: mr_group_members; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_group_members (
    group_id uuid NOT NULL,
    mr_id uuid NOT NULL,
    "position" integer NOT NULL,
    CONSTRAINT mr_group_members_position_check CHECK (("position" >= 0))
);


--
-- Name: mr_groups; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_groups (
    id uuid NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_failure jsonb,
    merging_since timestamp with time zone
);


--
-- Name: mr_labels; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_labels (
    mr_id uuid NOT NULL,
    label_id uuid NOT NULL
);


--
-- Name: mr_landings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_landings (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    mr_id uuid NOT NULL,
    number integer NOT NULL,
    revision_seq integer NOT NULL,
    target_branch text NOT NULL,
    before_oid text NOT NULL,
    after_oid text NOT NULL,
    tier text,
    review text NOT NULL,
    reasons text[] NOT NULL,
    landed_by uuid,
    accountable_id uuid,
    landed_at timestamp with time zone DEFAULT now() NOT NULL,
    reviewed_at timestamp with time zone,
    reviewed_by uuid,
    files_total integer,
    files_viewed integer,
    reminded_at timestamp with time zone,
    proposed_tier text,
    undo_digest bytea,
    is_incomplete boolean DEFAULT false NOT NULL,
    outcome text,
    outcome_oid text,
    outcome_mr_id uuid,
    outcome_at timestamp with time zone,
    CONSTRAINT mr_landings_check CHECK (((files_viewed >= 0) AND (files_viewed <= files_total))),
    CONSTRAINT mr_landings_check1 CHECK (((reviewed_at IS NOT NULL) OR ((reviewed_by IS NULL) AND (files_total IS NULL)))),
    CONSTRAINT mr_landings_check2 CHECK (((files_total IS NULL) = (files_viewed IS NULL))),
    CONSTRAINT mr_landings_check3 CHECK (((outcome IS NULL) = (outcome_oid IS NULL))),
    CONSTRAINT mr_landings_check4 CHECK (((outcome IS NULL) = (outcome_at IS NULL))),
    CONSTRAINT mr_landings_check5 CHECK (((outcome IS NOT NULL) OR (outcome_mr_id IS NULL))),
    CONSTRAINT mr_landings_files_total_check CHECK ((files_total >= 0)),
    CONSTRAINT mr_landings_number_check CHECK ((number > 0)),
    CONSTRAINT mr_landings_outcome_check CHECK ((outcome = ANY (ARRAY['reverted'::text, 'changed_again'::text]))),
    CONSTRAINT mr_landings_reasons_check CHECK ((reasons <@ ARRAY['tier'::text, 'accountable'::text, 'one_maintainer'::text])),
    CONSTRAINT mr_landings_review_check CHECK ((review = ANY (ARRAY['independent'::text, 'accountable'::text, 'none'::text]))),
    CONSTRAINT mr_landings_undo_digest_check CHECK ((octet_length(undo_digest) = 32))
);


--
-- Name: mr_ledger; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_ledger (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    revision_seq integer,
    kind text NOT NULL,
    change_id text,
    state text,
    reason text,
    detail jsonb DEFAULT '{}'::jsonb NOT NULL,
    actor_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT mr_ledger_change_id_check CHECK ((change_id ~ '^[k-z]{32}$'::text)),
    CONSTRAINT mr_ledger_kind_check CHECK ((kind = ANY (ARRAY['binding'::text, 'approval_carried'::text, 'approval_stale'::text, 'status_stale'::text, 'target_moved'::text, 'signature_removed'::text, 'one_maintainer_policy'::text, 'accountable'::text, 'review'::text, 'queue_tested'::text])))
);


--
-- Name: mr_readiness; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_readiness (
    mr_id uuid NOT NULL,
    generation bigint DEFAULT 0 NOT NULL,
    built_generation bigint,
    tone text,
    headline text,
    built_at timestamp with time zone,
    built_format smallint DEFAULT 1 NOT NULL,
    checks_tone text,
    checks_text text,
    approvals_tone text,
    approvals_text text,
    CONSTRAINT mr_readiness_approvals_text_check CHECK ((length(approvals_text) <= 300)),
    CONSTRAINT mr_readiness_approvals_tone_check CHECK ((approvals_tone = ANY (ARRAY['done'::text, 'waiting'::text, 'blocking'::text]))),
    CONSTRAINT mr_readiness_checks_text_check CHECK ((length(checks_text) <= 300)),
    CONSTRAINT mr_readiness_checks_tone_check CHECK ((checks_tone = ANY (ARRAY['done'::text, 'waiting'::text, 'blocking'::text]))),
    CONSTRAINT mr_readiness_headline_check CHECK ((length(headline) <= 300)),
    CONSTRAINT mr_readiness_tone_check CHECK ((tone = ANY (ARRAY['done'::text, 'waiting'::text, 'blocking'::text])))
);


--
-- Name: mr_review_reminders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_review_reminders (
    mr_id uuid NOT NULL,
    entry text NOT NULL,
    since timestamp with time zone NOT NULL,
    age_days smallint NOT NULL,
    sent_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: mr_review_viewed_files; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_review_viewed_files (
    review_id uuid NOT NULL,
    path text NOT NULL
);


--
-- Name: mr_reviewers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_reviewers (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    user_id uuid,
    team_id uuid,
    requested_by uuid,
    state text DEFAULT 'requested'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    requested_at timestamp with time zone,
    CONSTRAINT mr_reviewers_check CHECK (((user_id IS NULL) <> (team_id IS NULL))),
    CONSTRAINT mr_reviewers_state_check CHECK ((state = ANY (ARRAY['requested'::text, 'reviewed'::text, 'removed'::text])))
);


--
-- Name: mr_reviews; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_reviews (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    revision_seq integer NOT NULL,
    reviewer_id uuid,
    verdict text NOT NULL,
    body text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    files_total integer,
    origin text NOT NULL,
    change_id uuid,
    deferred boolean DEFAULT false NOT NULL,
    defer_user_id uuid,
    defer_team_id uuid,
    hunks_total integer,
    hunks_viewed integer,
    CONSTRAINT mr_reviews_deferred_check CHECK ((((NOT deferred) AND (defer_user_id IS NULL) AND (defer_team_id IS NULL)) OR (deferred AND (verdict = 'approve'::text) AND ((defer_user_id IS NULL) OR (defer_team_id IS NULL))))),
    CONSTRAINT mr_reviews_files_total_check CHECK ((files_total >= 0)),
    CONSTRAINT mr_reviews_hunks_check CHECK ((((hunks_total IS NULL) AND (hunks_viewed IS NULL)) OR ((hunks_total IS NOT NULL) AND (hunks_viewed IS NOT NULL) AND (hunks_viewed <= hunks_total)))),
    CONSTRAINT mr_reviews_hunks_total_check CHECK ((hunks_total >= 0)),
    CONSTRAINT mr_reviews_hunks_viewed_check CHECK ((hunks_viewed >= 0)),
    CONSTRAINT mr_reviews_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT mr_reviews_revision_seq_check CHECK ((revision_seq > 0)),
    CONSTRAINT mr_reviews_verdict_check CHECK ((verdict = ANY (ARRAY['approve'::text, 'request_changes'::text, 'comment'::text, 'accountable_review'::text])))
);


--
-- Name: mr_revisions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_revisions (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    seq integer NOT NULL,
    base_oid text NOT NULL,
    merge_base_oid text,
    head_oid text NOT NULL,
    pushed_by uuid,
    commit_count integer DEFAULT 0 NOT NULL,
    mode text DEFAULT 'per-change'::text NOT NULL,
    mode_reason text,
    missing_objects boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    same_patches boolean,
    observed_commits integer,
    claimed_commits integer,
    dirs text[],
    CONSTRAINT mr_revisions_base_oid_check CHECK ((base_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_revisions_claimed_commits_check CHECK ((claimed_commits >= 0)),
    CONSTRAINT mr_revisions_commit_count_check CHECK ((commit_count >= 0)),
    CONSTRAINT mr_revisions_head_oid_check CHECK ((head_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_revisions_merge_base_oid_check CHECK ((merge_base_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_revisions_mode_check CHECK ((mode = ANY (ARRAY['per-change'::text, 'whole-only'::text]))),
    CONSTRAINT mr_revisions_observed_commits_check CHECK ((observed_commits >= 0)),
    CONSTRAINT mr_revisions_seq_check CHECK ((seq > 0))
);


--
-- Name: mr_saved_views; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_saved_views (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    name text NOT NULL,
    query text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT mr_saved_views_name_check CHECK (((length(name) >= 1) AND (length(name) <= 60))),
    CONSTRAINT mr_saved_views_query_check CHECK (((length(query) >= 1) AND (length(query) <= 1000)))
);


--
-- Name: mr_thread_comments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_thread_comments (
    id uuid NOT NULL,
    thread_id uuid NOT NULL,
    author_id uuid,
    body text NOT NULL,
    pending boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    edited_at timestamp with time zone,
    deleted_at timestamp with time zone,
    origin text NOT NULL,
    resolves boolean DEFAULT false NOT NULL,
    CONSTRAINT mr_thread_comments_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT mr_thread_comments_resolves_pending CHECK ((pending OR (NOT resolves)))
);


--
-- Name: mr_thread_findings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_thread_findings (
    thread_id uuid NOT NULL,
    mr_id uuid NOT NULL,
    revision_seq integer NOT NULL,
    context text NOT NULL,
    key text NOT NULL,
    severity text NOT NULL,
    category text NOT NULL,
    status_id uuid,
    resolved_by_status uuid,
    CONSTRAINT mr_thread_findings_context_check CHECK ((context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'::text)),
    CONSTRAINT mr_thread_findings_key_check CHECK ((key ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT mr_thread_findings_revision_seq_check CHECK ((revision_seq > 0)),
    CONSTRAINT mr_thread_findings_severity_check CHECK ((severity = ANY (ARRAY['notice'::text, 'warning'::text, 'failure'::text])))
);


--
-- Name: mr_threads; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_threads (
    id uuid NOT NULL,
    mr_id uuid NOT NULL,
    revision_seq integer NOT NULL,
    old_oid text,
    new_oid text,
    path text,
    side text,
    line_start integer,
    line_end integer,
    line_hash text,
    context jsonb DEFAULT '{}'::jsonb NOT NULL,
    author_id uuid,
    resolved_at timestamp with time zone,
    resolved_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    addressed_by uuid,
    addressed_at timestamp with time zone,
    brief_id uuid,
    brief_item integer,
    CONSTRAINT mr_threads_brief CHECK ((((brief_id IS NULL) = (brief_item IS NULL)) AND ((brief_id IS NULL) OR (path IS NULL)))),
    CONSTRAINT mr_threads_brief_item_check CHECK ((brief_item >= 0)),
    CONSTRAINT mr_threads_check CHECK ((((path IS NULL) = (side IS NULL)) AND ((path IS NULL) = (line_start IS NULL)))),
    CONSTRAINT mr_threads_check1 CHECK (((line_end IS NULL) OR (line_end >= line_start))),
    CONSTRAINT mr_threads_line_hash_check CHECK ((line_hash ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT mr_threads_line_start_check CHECK ((line_start > 0)),
    CONSTRAINT mr_threads_new_oid_check CHECK ((new_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_threads_old_oid_check CHECK ((old_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT mr_threads_path_check CHECK (((length(path) >= 1) AND (length(path) <= 4096))),
    CONSTRAINT mr_threads_revision_seq_check CHECK ((revision_seq > 0)),
    CONSTRAINT mr_threads_side_check CHECK ((side = ANY (ARRAY['old'::text, 'new'::text])))
);


--
-- Name: mr_viewed_files; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_viewed_files (
    mr_id uuid NOT NULL,
    user_id uuid NOT NULL,
    path text NOT NULL,
    blob_oid text NOT NULL,
    CONSTRAINT mr_viewed_files_blob_oid_check CHECK ((blob_oid ~ '^[0-9a-f]{40}$'::text))
);


--
-- Name: mr_viewed_hunks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mr_viewed_hunks (
    mr_id uuid NOT NULL,
    user_id uuid NOT NULL,
    path text NOT NULL,
    hunk_key text NOT NULL,
    CONSTRAINT mr_viewed_hunks_hunk_key_check CHECK ((hunk_key ~ '^[0-9a-f]{64}$'::text))
);


--
-- Name: namespaces; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.namespaces (
    id uuid NOT NULL,
    name public.citext NOT NULL,
    kind text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT namespaces_kind_check CHECK ((kind = ANY (ARRAY['user'::text, 'org'::text])))
);


--
-- Name: new_account_use; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.new_account_use (
    user_id uuid NOT NULL,
    made text NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT new_account_use_made_check CHECK ((made = ANY (ARRAY['item'::text, 'comment'::text, 'repository'::text])))
);


--
-- Name: notifications; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.notifications (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    subject_kind text NOT NULL,
    subject_id uuid NOT NULL,
    reason text NOT NULL,
    unread boolean DEFAULT true NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: oidc_identities; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oidc_identities (
    issuer text NOT NULL,
    subject text NOT NULL,
    user_id uuid NOT NULL,
    provider_key text NOT NULL,
    email text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_login_at timestamp with time zone
);


--
-- Name: oidc_pending; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oidc_pending (
    token_hash text NOT NULL,
    provider_key text NOT NULL,
    browser_hash text NOT NULL,
    issuer text NOT NULL,
    subject text NOT NULL,
    email text,
    email_verified boolean NOT NULL,
    preferred_username text,
    display_name text,
    expires_at timestamp with time zone NOT NULL
);


--
-- Name: oidc_states; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oidc_states (
    state_hash text NOT NULL,
    provider_key text NOT NULL,
    browser_hash text NOT NULL,
    nonce text NOT NULL,
    pkce_verifier text NOT NULL,
    purpose text NOT NULL,
    user_id uuid,
    next text,
    expires_at timestamp with time zone NOT NULL,
    CONSTRAINT oidc_states_purpose_check CHECK ((purpose = ANY (ARRAY['login'::text, 'link'::text])))
);


--
-- Name: org_members; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.org_members (
    org_id uuid NOT NULL,
    user_id uuid NOT NULL,
    role text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT org_members_role_check CHECK ((role = ANY (ARRAY['owner'::text, 'member'::text])))
);


--
-- Name: organizations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.organizations (
    id uuid NOT NULL,
    namespace_id uuid NOT NULL,
    display_name text,
    description text,
    default_member_role text DEFAULT 'none'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    require_mfa boolean DEFAULT false NOT NULL,
    avatar_blob_sha256 text,
    stalled_after_days smallint,
    CONSTRAINT organizations_default_member_role_check CHECK ((default_member_role = ANY (ARRAY['none'::text, 'read'::text]))),
    CONSTRAINT organizations_description_check CHECK ((length(description) <= 500)),
    CONSTRAINT organizations_display_name_check CHECK ((length(display_name) <= 100)),
    CONSTRAINT organizations_stalled_after_days_check CHECK (((stalled_after_days >= 1) AND (stalled_after_days <= 365)))
);


--
-- Name: password_resets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.password_resets (
    token_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: project_watches; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.project_watches (
    user_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    project text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT project_watches_project_check CHECK (((char_length(project) >= 1) AND (char_length(project) <= 40)))
);


--
-- Name: push_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.push_events (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    pusher_id uuid,
    transport text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    relayed boolean,
    ci_job_id uuid,
    CONSTRAINT push_events_transport_check CHECK ((transport = ANY (ARRAY['http'::text, 'ssh'::text, 'internal'::text, 'reconcile'::text])))
);


--
-- Name: recovery_codes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.recovery_codes (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    code_hash text NOT NULL,
    used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: ref_updates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ref_updates (
    push_id uuid NOT NULL,
    seq integer NOT NULL,
    name bytea NOT NULL,
    old_oid text,
    new_oid text,
    CONSTRAINT ref_updates_new_oid_check CHECK ((new_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT ref_updates_old_oid_check CHECK ((old_oid ~ '^[0-9a-f]{40}$'::text))
);


--
-- Name: release_assets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.release_assets (
    id uuid NOT NULL,
    release_id uuid NOT NULL,
    name text NOT NULL,
    sha256 text NOT NULL,
    size_bytes bigint NOT NULL,
    blob_sha256 text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT release_assets_check CHECK (((blob_sha256 IS NULL) OR (blob_sha256 = sha256))),
    CONSTRAINT release_assets_name_check CHECK (((length(name) >= 1) AND (length(name) <= 200))),
    CONSTRAINT release_assets_sha256_check CHECK ((sha256 ~ '^[0-9a-f]{64}$'::text)),
    CONSTRAINT release_assets_size_bytes_check CHECK ((size_bytes > 0))
);


--
-- Name: releases; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.releases (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    tag text NOT NULL,
    tag_oid text NOT NULL,
    commit_oid text NOT NULL,
    title text NOT NULL,
    notes text NOT NULL,
    origin text NOT NULL,
    is_prerelease boolean NOT NULL,
    state text NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    author_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    published_at timestamp with time zone,
    published_by uuid,
    published_run integer,
    corrected_at timestamp with time zone,
    corrected_by uuid,
    withdrawn_at timestamp with time zone,
    withdrawn_by uuid,
    withdrawn_reason text,
    CONSTRAINT releases_check CHECK (((state = 'draft'::text) = (published_at IS NULL))),
    CONSTRAINT releases_check1 CHECK (((state = 'withdrawn'::text) = (withdrawn_at IS NOT NULL))),
    CONSTRAINT releases_check2 CHECK (((state = 'withdrawn'::text) = (withdrawn_reason IS NOT NULL))),
    CONSTRAINT releases_state_check CHECK ((state = ANY (ARRAY['draft'::text, 'published'::text, 'withdrawn'::text]))),
    CONSTRAINT releases_tag_check CHECK (((length(tag) >= 1) AND (length(tag) <= 255))),
    CONSTRAINT releases_title_check CHECK (((length(title) >= 1) AND (length(title) <= 255))),
    CONSTRAINT releases_withdrawn_reason_check CHECK (((length(withdrawn_reason) >= 1) AND (length(withdrawn_reason) <= 1000)))
);


--
-- Name: repo_collaborators; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_collaborators (
    repo_id uuid NOT NULL,
    user_id uuid NOT NULL,
    role text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT repo_collaborators_role_check CHECK ((role = ANY (ARRAY['read'::text, 'write'::text, 'maintain'::text, 'admin'::text])))
);


--
-- Name: repo_forks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_forks (
    repo_id uuid NOT NULL,
    parent_id uuid,
    default_branch_only boolean DEFAULT false NOT NULL,
    max_visibility text NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    error text,
    requested_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT repo_forks_error_check CHECK ((length(error) <= 500)),
    CONSTRAINT repo_forks_max_visibility_check CHECK ((max_visibility = ANY (ARRAY['private'::text, 'internal'::text, 'public'::text]))),
    CONSTRAINT repo_forks_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'done'::text, 'failed'::text])))
);


--
-- Name: repo_imports; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_imports (
    repo_id uuid NOT NULL,
    url text NOT NULL,
    requested_by uuid,
    state text DEFAULT 'queued'::text NOT NULL,
    error text,
    branches integer,
    tags integer,
    size_bytes bigint,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    finished_at timestamp with time zone,
    secret_findings integer,
    secret_findings_allowed integer,
    is_mirror boolean DEFAULT false NOT NULL,
    CONSTRAINT repo_imports_secret_findings_allowed_check CHECK ((secret_findings_allowed >= 0)),
    CONSTRAINT repo_imports_secret_findings_check CHECK ((secret_findings >= 0)),
    CONSTRAINT repo_imports_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'done'::text, 'failed'::text])))
);


--
-- Name: repo_redirects; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_redirects (
    namespace_id uuid NOT NULL,
    name public.citext NOT NULL,
    repo_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: repo_team_access; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_team_access (
    repo_id uuid NOT NULL,
    team_id uuid NOT NULL,
    role text NOT NULL,
    CONSTRAINT repo_team_access_role_check CHECK ((role = ANY (ARRAY['read'::text, 'write'::text, 'maintain'::text, 'admin'::text])))
);


--
-- Name: repo_visits; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repo_visits (
    user_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    visited_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: report_comments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.report_comments (
    id uuid NOT NULL,
    report_id uuid NOT NULL,
    author_id uuid,
    body text NOT NULL,
    origin text NOT NULL,
    edited_at timestamp with time zone,
    deleted_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: report_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.report_events (
    id uuid NOT NULL,
    report_id uuid NOT NULL,
    actor_id uuid,
    kind text NOT NULL,
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT report_events_kind_check CHECK ((kind = ANY (ARRAY['closed'::text, 'reopened'::text, 'renamed'::text, 'person_added'::text, 'person_removed'::text])))
);


--
-- Name: report_files; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.report_files (
    id uuid NOT NULL,
    report_id uuid NOT NULL,
    uploader_id uuid,
    blob_sha256 text NOT NULL,
    filename text NOT NULL,
    content_type text NOT NULL,
    size_bytes bigint NOT NULL,
    animated boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT report_files_filename_check CHECK (((length(filename) >= 1) AND (length(filename) <= 255))),
    CONSTRAINT report_files_size_bytes_check CHECK ((size_bytes >= 0))
);


--
-- Name: report_people; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.report_people (
    report_id uuid NOT NULL,
    user_id uuid NOT NULL,
    added_by uuid,
    added_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: reports; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.reports (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    reporter_id uuid,
    title text NOT NULL,
    body text NOT NULL,
    origin text NOT NULL,
    state text DEFAULT 'open'::text NOT NULL,
    state_reason text,
    issue_id uuid,
    edited_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    CONSTRAINT reports_check CHECK (((state = 'closed'::text) = (state_reason IS NOT NULL))),
    CONSTRAINT reports_check1 CHECK (((state = 'published'::text) OR (issue_id IS NULL))),
    CONSTRAINT reports_state_check CHECK ((state = ANY (ARRAY['open'::text, 'closed'::text, 'published'::text]))),
    CONSTRAINT reports_state_reason_check CHECK ((state_reason = ANY (ARRAY['fixed'::text, 'not_a_problem'::text, 'duplicate'::text, 'withdrawn'::text]))),
    CONSTRAINT reports_title_check CHECK (((length(title) >= 1) AND (length(title) <= 256)))
);


--
-- Name: repositories; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.repositories (
    id uuid NOT NULL,
    namespace_id uuid NOT NULL,
    name public.citext NOT NULL,
    description text,
    visibility text NOT NULL,
    default_branch text DEFAULT 'main'::text NOT NULL,
    state text DEFAULT 'active'::text NOT NULL,
    fork_parent_id uuid,
    fork_network_id uuid NOT NULL,
    allow_forking boolean DEFAULT true NOT NULL,
    auto_approve_external_for text DEFAULT 'none'::text NOT NULL,
    issues_enabled boolean DEFAULT true NOT NULL,
    merge_requests_enabled boolean DEFAULT true NOT NULL,
    size_bytes bigint DEFAULT 0 NOT NULL,
    next_item_number integer DEFAULT 1 NOT NULL,
    merge_strategies text[] DEFAULT '{fast-forward,rebase,merge-commit,squash}'::text[] NOT NULL,
    default_merge_strategy text DEFAULT 'rebase'::text NOT NULL,
    delete_source_branch_default boolean DEFAULT true NOT NULL,
    archived_reason text,
    deleted_at timestamp with time zone,
    pushed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    pushes_since_maintenance integer DEFAULT 0 NOT NULL,
    maintained_at timestamp with time zone,
    maintenance_runs integer DEFAULT 0 NOT NULL,
    maintenance_lease_until timestamp with time zone,
    push_protection text DEFAULT 'block'::text NOT NULL,
    secret_allowance_role text DEFAULT 'write'::text NOT NULL,
    sensitive_paths text[] DEFAULT '{}'::text[] NOT NULL,
    description_origin text NOT NULL,
    change_source_prefix text DEFAULT 'push-'::text NOT NULL,
    context_detail text DEFAULT 'summary'::text NOT NULL,
    context_entire_import boolean DEFAULT false NOT NULL,
    context_visibility text DEFAULT 'writers'::text NOT NULL,
    context_retention_days integer,
    next_work_order_number integer DEFAULT 1 NOT NULL,
    work_order_plan text DEFAULT 'none'::text NOT NULL,
    ai_disclosure text DEFAULT 'optional'::text NOT NULL,
    claim_media text DEFAULT 'everyone'::text NOT NULL,
    health jsonb,
    deep_repacked_at timestamp with time zone,
    review_reminder_days smallint[] DEFAULT '{2,7}'::smallint[] NOT NULL,
    next_run_number integer DEFAULT 1 NOT NULL,
    read_github_workflows boolean DEFAULT false NOT NULL,
    has_workflows boolean DEFAULT false NOT NULL,
    trust_bot_runs text DEFAULT 'never'::text CONSTRAINT repositories_bot_runs_not_null NOT NULL,
    private_reports boolean DEFAULT false NOT NULL,
    outside_merge_requests text DEFAULT 'open'::text NOT NULL,
    outside_open_max smallint,
    stalled_after_days smallint,
    CONSTRAINT repositories_ai_disclosure_check CHECK ((ai_disclosure = ANY (ARRAY['optional'::text, 'outside'::text, 'everyone'::text]))),
    CONSTRAINT repositories_archived_reason_check CHECK ((archived_reason = ANY (ARRAY['user'::text, 'lost_parent_access'::text]))),
    CONSTRAINT repositories_change_source_prefix_check CHECK ((change_source_prefix ~ '^([A-Za-z0-9][A-Za-z0-9._/-]{0,30}[-_/])?$'::text)),
    CONSTRAINT repositories_claim_media_check CHECK ((claim_media = ANY (ARRAY['everyone'::text, 'people'::text, 'off'::text]))),
    CONSTRAINT repositories_context_detail_check CHECK ((context_detail = ANY (ARRAY['summary'::text, 'full'::text]))),
    CONSTRAINT repositories_context_retention_days_check CHECK (((context_retention_days >= 1) AND (context_retention_days <= 3650))),
    CONSTRAINT repositories_context_visibility_check CHECK ((context_visibility = ANY (ARRAY['writers'::text, 'readers'::text, 'off'::text]))),
    CONSTRAINT repositories_default_branch_check CHECK (((length(default_branch) >= 1) AND (length(default_branch) <= 255))),
    CONSTRAINT repositories_description_check CHECK ((length(description) <= 500)),
    CONSTRAINT repositories_description_origin_check CHECK ((public.slath_origin_rank(description_origin) IS NOT NULL)),
    CONSTRAINT repositories_outside_merge_requests_check CHECK ((outside_merge_requests = ANY (ARRAY['open'::text, 'triage'::text, 'members'::text]))),
    CONSTRAINT repositories_outside_open_max_check CHECK (((outside_open_max >= 1) AND (outside_open_max <= 100))),
    CONSTRAINT repositories_push_protection_check CHECK ((push_protection = ANY (ARRAY['block'::text, 'warn'::text, 'off'::text]))),
    CONSTRAINT repositories_review_reminder_days_check CHECK (((cardinality(review_reminder_days) <= 3) AND (1 <= ALL (review_reminder_days)) AND (60 >= ALL (review_reminder_days)))),
    CONSTRAINT repositories_secret_allowance_role_check CHECK ((secret_allowance_role = ANY (ARRAY['write'::text, 'admin'::text]))),
    CONSTRAINT repositories_sensitive_paths_check CHECK ((cardinality(sensitive_paths) <= 100)),
    CONSTRAINT repositories_stalled_after_days_check CHECK (((stalled_after_days >= 1) AND (stalled_after_days <= 365))),
    CONSTRAINT repositories_state_check CHECK ((state = ANY (ARRAY['active'::text, 'archived'::text, 'deleting'::text, 'locked'::text]))),
    CONSTRAINT repositories_trust_bot_runs_check CHECK ((trust_bot_runs = ANY (ARRAY['never'::text, 'isolated'::text, 'always'::text]))),
    CONSTRAINT repositories_visibility_check CHECK ((visibility = ANY (ARRAY['public'::text, 'internal'::text, 'private'::text]))),
    CONSTRAINT repositories_work_order_plan_check CHECK ((work_order_plan = ANY (ARRAY['none'::text, 'optional'::text, 'required'::text])))
);


--
-- Name: reserved_names; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.reserved_names (
    name public.citext NOT NULL
);


--
-- Name: runner_registrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.runner_registrations (
    token_hash bytea NOT NULL,
    repo_id uuid,
    org_id uuid,
    created_by uuid NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    accepts_external boolean DEFAULT false NOT NULL,
    CONSTRAINT runner_registrations_check CHECK (((repo_id IS NULL) OR (org_id IS NULL)))
);


--
-- Name: runner_tests; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.runner_tests (
    runner_id uuid NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    task_id uuid,
    started_at timestamp with time zone,
    last_report_at timestamp with time zone,
    finished_at timestamp with time zone,
    message text,
    steps jsonb DEFAULT '[]'::jsonb NOT NULL,
    log_rows bigint DEFAULT 0 NOT NULL,
    log text DEFAULT ''::text NOT NULL,
    CONSTRAINT runner_tests_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'success'::text, 'failure'::text, 'cancelled'::text, 'error'::text])))
);


--
-- Name: runners; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.runners (
    id uuid NOT NULL,
    repo_id uuid,
    org_id uuid,
    name text NOT NULL,
    labels text[] NOT NULL,
    mode text NOT NULL,
    is_ephemeral boolean NOT NULL,
    os text NOT NULL,
    arch text NOT NULL,
    version text NOT NULL,
    credential_hash bytea NOT NULL,
    accepts_external boolean DEFAULT false NOT NULL,
    is_disabled boolean DEFAULT false NOT NULL,
    created_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone,
    about jsonb,
    checks jsonb,
    checked_at timestamp with time zone,
    registration_id uuid,
    is_next_to_server boolean DEFAULT false NOT NULL,
    CONSTRAINT runners_check CHECK (((NOT accepts_external) OR (mode = 'container'::text))),
    CONSTRAINT runners_check1 CHECK (((repo_id IS NULL) OR (org_id IS NULL))),
    CONSTRAINT runners_labels_check CHECK (((cardinality(labels) >= 1) AND (cardinality(labels) <= 50))),
    CONSTRAINT runners_mode_check CHECK ((mode = ANY (ARRAY['container'::text, 'host'::text]))),
    CONSTRAINT runners_name_check CHECK (((char_length(name) >= 1) AND (char_length(name) <= 100)))
);


--
-- Name: schema_info; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.schema_info (
    version integer NOT NULL,
    singleton boolean DEFAULT true NOT NULL,
    CONSTRAINT schema_info_singleton_check CHECK (singleton)
);


--
-- Name: secret_allowances; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.secret_allowances (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    fingerprint text NOT NULL,
    rule text NOT NULL,
    created_by uuid,
    reason text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    description text,
    CONSTRAINT secret_allowances_check CHECK ((expires_at > created_at)),
    CONSTRAINT secret_allowances_description_check CHECK ((char_length(description) <= 200)),
    CONSTRAINT secret_allowances_fingerprint_check CHECK ((fingerprint ~ '^[0-9a-f]{32}$'::text)),
    CONSTRAINT secret_allowances_reason_check CHECK ((length(reason) <= 500)),
    CONSTRAINT secret_allowances_rule_check CHECK (((length(rule) >= 1) AND (length(rule) <= 100)))
);


--
-- Name: secret_rejections; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.secret_rejections (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    findings jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    kind text NOT NULL,
    CONSTRAINT secret_rejections_kind_check CHECK ((kind = ANY (ARRAY['first_push'::text, 'push'::text])))
);


--
-- Name: sessions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.sessions (
    id_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    auth_level text NOT NULL,
    sudo_until timestamp with time zone,
    ip inet,
    user_agent text,
    CONSTRAINT sessions_auth_level_check CHECK ((auth_level = ANY (ARRAY['password'::text, 'mfa'::text, 'passkey'::text, 'oidc'::text]))),
    CONSTRAINT sessions_id_hash_check CHECK ((length(id_hash) = 32)),
    CONSTRAINT sessions_user_agent_check CHECK ((length(user_agent) <= 512))
);


--
-- Name: ssh_keys; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ssh_keys (
    id uuid NOT NULL,
    user_id uuid,
    title text NOT NULL,
    key_type text NOT NULL,
    public_key text NOT NULL,
    fingerprint_sha256 text NOT NULL,
    last_used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    repo_id uuid,
    can_push boolean DEFAULT false NOT NULL,
    added_by uuid,
    CONSTRAINT ssh_keys_fingerprint_sha256_check CHECK ((fingerprint_sha256 ~ '^SHA256:[A-Za-z0-9+/]{43}$'::text)),
    CONSTRAINT ssh_keys_key_type_check CHECK ((key_type ~ '^[A-Za-z0-9.@-]+$'::text)),
    CONSTRAINT ssh_keys_one_owner CHECK (((user_id IS NULL) <> (repo_id IS NULL))),
    CONSTRAINT ssh_keys_public_key_check CHECK ((public_key ~ '^[A-Za-z0-9+/=]+$'::text)),
    CONSTRAINT ssh_keys_push_for_deploy_keys CHECK (((repo_id IS NOT NULL) OR (NOT can_push))),
    CONSTRAINT ssh_keys_title_check CHECK (((length(title) >= 1) AND (length(title) <= 100)))
);


--
-- Name: stars; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.stars (
    user_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: status_annotations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.status_annotations (
    status_id uuid NOT NULL,
    ordinal integer NOT NULL,
    path text NOT NULL,
    line_start integer NOT NULL,
    line_end integer NOT NULL,
    severity text NOT NULL,
    category text NOT NULL,
    message text NOT NULL,
    CONSTRAINT status_annotations_category_check CHECK ((category = ANY (ARRAY['correctness'::text, 'security'::text, 'tests'::text, 'dependencies'::text, 'scope'::text, 'maintainability'::text, 'docs'::text, 'other'::text]))),
    CONSTRAINT status_annotations_check CHECK ((line_end >= line_start)),
    CONSTRAINT status_annotations_line_start_check CHECK ((line_start > 0)),
    CONSTRAINT status_annotations_message_check CHECK ((length(message) >= 1)),
    CONSTRAINT status_annotations_ordinal_check CHECK ((ordinal >= 0)),
    CONSTRAINT status_annotations_path_check CHECK (((length(path) >= 1) AND (length(path) <= 4096))),
    CONSTRAINT status_annotations_severity_check CHECK ((severity = ANY (ARRAY['notice'::text, 'warning'::text, 'failure'::text])))
);


--
-- Name: subscriptions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.subscriptions (
    user_id uuid NOT NULL,
    subject_kind text NOT NULL,
    subject_id uuid NOT NULL,
    repo_id uuid NOT NULL,
    state text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT subscriptions_state_check CHECK ((state = ANY (ARRAY['watching'::text, 'ignoring'::text]))),
    CONSTRAINT subscriptions_subject_kind_check CHECK ((subject_kind = ANY (ARRAY['repo'::text, 'issue'::text, 'merge_request'::text])))
);


--
-- Name: tag_rules; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.tag_rules (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    pattern text NOT NULL,
    create_role text DEFAULT 'write'::text NOT NULL,
    change_role text DEFAULT 'maintain'::text NOT NULL,
    teams uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT tag_rules_change_role_check CHECK ((change_role = ANY (ARRAY['maintain'::text, 'admin'::text, 'nobody'::text]))),
    CONSTRAINT tag_rules_create_role_check CHECK ((create_role = ANY (ARRAY['write'::text, 'maintain'::text, 'admin'::text, 'nobody'::text]))),
    CONSTRAINT tag_rules_pattern_check CHECK (((length(pattern) >= 1) AND (length(pattern) <= 255)))
);


--
-- Name: task_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.task_tokens (
    id uuid NOT NULL,
    order_id uuid NOT NULL,
    token_prefix text NOT NULL,
    token_hash bytea NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone,
    last_used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    ci_job_id uuid,
    CONSTRAINT task_tokens_token_hash_check CHECK ((length(token_hash) = 32)),
    CONSTRAINT task_tokens_token_prefix_check CHECK ((length(token_prefix) = 8))
);


--
-- Name: team_members; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.team_members (
    team_id uuid NOT NULL,
    user_id uuid NOT NULL
);


--
-- Name: teams; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.teams (
    id uuid NOT NULL,
    org_id uuid NOT NULL,
    name public.citext NOT NULL,
    description text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: timeline_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.timeline_events (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    subject_kind text NOT NULL,
    subject_id uuid NOT NULL,
    actor_id uuid,
    kind text NOT NULL,
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT timeline_events_kind_check CHECK ((kind = ANY (ARRAY['closed'::text, 'reopened'::text, 'labeled'::text, 'unlabeled'::text, 'assigned'::text, 'unassigned'::text, 'milestoned'::text, 'demilestoned'::text, 'renamed'::text, 'referenced'::text, 'revision'::text, 'ready'::text, 'draft'::text, 'source_deleted'::text, 'source_restored'::text, 'merged'::text, 'review_requested'::text, 'review_request_removed'::text, 'change_split'::text, 'change_joined'::text, 'change_resolved'::text, 'approvals_carried'::text, 'approvals_stale'::text, 'thread_resolved'::text, 'thread_reopened'::text, 'source_published'::text, 'maintainer_edits_allowed'::text, 'maintainer_edits_disallowed'::text, 'branch_updated'::text, 'auto_merge_set'::text, 'auto_merge_cancelled'::text, 'attention_released'::text, 'thread_addressed'::text, 'changes_landed'::text, 'possibly_landed'::text, 'rest_not_rebased'::text, 'plan_submitted'::text, 'plan_approved'::text, 'accountable_taken'::text, 'accountable_offered'::text, 'accountable_accepted'::text, 'accountable_declined'::text, 'accountable_withdrawn'::text, 'project_changed'::text, 'queued'::text, 'dequeued'::text, 'reviewed_after_landing'::text, 'reverted'::text, 'ci_run_trusted'::text, 'disclosed'::text, 'accepted'::text]))),
    CONSTRAINT timeline_events_subject_kind_check CHECK ((subject_kind = ANY (ARRAY['issue'::text, 'merge_request'::text])))
);


--
-- Name: totp_credentials; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.totp_credentials (
    user_id uuid NOT NULL,
    secret_enc bytea NOT NULL,
    key_id text NOT NULL,
    last_used_step bigint DEFAULT 0 NOT NULL,
    confirmed boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: tree_last_changes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.tree_last_changes (
    repo_id uuid NOT NULL,
    commit_oid text NOT NULL,
    dir bytea NOT NULL,
    entries jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: trusted_contributors; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.trusted_contributors (
    id uuid NOT NULL,
    repo_id uuid,
    namespace_id uuid,
    user_id uuid NOT NULL,
    trusted_by uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT trusted_contributors_check CHECK ((num_nonnulls(repo_id, namespace_id) = 1))
);


--
-- Name: upgrade_history; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.upgrade_history (
    id uuid NOT NULL,
    from_version text,
    to_version text NOT NULL,
    from_schema integer NOT NULL,
    to_schema integer NOT NULL,
    backup_path text,
    preflight jsonb DEFAULT '{}'::jsonb NOT NULL,
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    outcome text,
    error text,
    CONSTRAINT upgrade_history_outcome_check CHECK ((outcome = ANY (ARRAY['success'::text, 'failed'::text, 'aborted'::text])))
);


--
-- Name: user_emails; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.user_emails (
    user_id uuid NOT NULL,
    email public.citext NOT NULL,
    verified boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.users (
    id uuid NOT NULL,
    namespace_id uuid NOT NULL,
    kind text DEFAULT 'human'::text NOT NULL,
    bot_owner_kind text,
    bot_owner_id uuid,
    display_name text,
    email public.citext,
    email_verified boolean DEFAULT false NOT NULL,
    password_hash text,
    is_admin boolean DEFAULT false NOT NULL,
    state text DEFAULT 'active'::text NOT NULL,
    mfa_required boolean DEFAULT false NOT NULL,
    avatar_blob_sha256 text,
    timezone text,
    theme text DEFAULT 'system'::text NOT NULL,
    diff_view text DEFAULT 'unified'::text NOT NULL,
    editor_mode text DEFAULT 'wysiwyg'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    density text DEFAULT 'comfortable'::text NOT NULL,
    code_font_size smallint DEFAULT 14 NOT NULL,
    email_notifications boolean DEFAULT true NOT NULL,
    diff_ignore_whitespace boolean DEFAULT false NOT NULL,
    vcs_tool text,
    pushed_tool text,
    suspended_with_owner boolean DEFAULT false NOT NULL,
    stopped_at timestamp with time zone,
    stopped_by uuid,
    single_key_shortcuts boolean DEFAULT true NOT NULL,
    work_orders_only boolean DEFAULT false NOT NULL,
    made_by text,
    hidden_at timestamp with time zone,
    CONSTRAINT users_bot_owner_kind_check CHECK ((bot_owner_kind = ANY (ARRAY['user'::text, 'org'::text]))),
    CONSTRAINT users_check CHECK (((kind = 'bot'::text) = ((bot_owner_kind IS NOT NULL) AND (bot_owner_id IS NOT NULL)))),
    CONSTRAINT users_check1 CHECK (((kind = 'human'::text) OR (password_hash IS NULL))),
    CONSTRAINT users_code_font_size_check CHECK (((code_font_size >= 12) AND (code_font_size <= 20))),
    CONSTRAINT users_density_check CHECK ((density = ANY (ARRAY['comfortable'::text, 'compact'::text]))),
    CONSTRAINT users_diff_view_check CHECK ((diff_view = ANY (ARRAY['unified'::text, 'split'::text]))),
    CONSTRAINT users_editor_mode_check CHECK ((editor_mode = ANY (ARRAY['wysiwyg'::text, 'source'::text]))),
    CONSTRAINT users_kind_check CHECK ((kind = ANY (ARRAY['human'::text, 'bot'::text]))),
    CONSTRAINT users_made_by_check CHECK ((made_by = ANY (ARRAY['admin'::text, 'invite'::text, 'provider'::text, 'open'::text]))),
    CONSTRAINT users_pushed_tool_check CHECK ((pushed_tool = ANY (ARRAY['git'::text, 'jj'::text]))),
    CONSTRAINT users_state_check CHECK ((state = ANY (ARRAY['active'::text, 'suspended'::text, 'deleted'::text]))),
    CONSTRAINT users_stopped_bots CHECK (((stopped_at IS NULL) OR ((kind = 'bot'::text) AND (state = 'suspended'::text)))),
    CONSTRAINT users_theme_check CHECK ((theme = ANY (ARRAY['system'::text, 'light'::text, 'dark'::text]))),
    CONSTRAINT users_vcs_tool_check CHECK ((vcs_tool = ANY (ARRAY['git'::text, 'jj'::text])))
);


--
-- Name: webauthn_ceremonies; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webauthn_ceremonies (
    id_hash bytea NOT NULL,
    user_id uuid,
    kind text NOT NULL,
    state jsonb NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT webauthn_ceremonies_kind_check CHECK ((kind = ANY (ARRAY['register'::text, 'authenticate'::text, 'discover'::text])))
);


--
-- Name: webauthn_credentials; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webauthn_credentials (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    credential_id bytea NOT NULL,
    passkey jsonb NOT NULL,
    name text NOT NULL,
    last_used_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: webhook_attempts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhook_attempts (
    delivery_id uuid NOT NULL,
    attempt integer NOT NULL,
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    duration_ms integer NOT NULL,
    status integer,
    response text,
    error text,
    CONSTRAINT webhook_attempts_attempt_check CHECK ((attempt > 0)),
    CONSTRAINT webhook_attempts_error_check CHECK ((length(error) <= 500)),
    CONSTRAINT webhook_attempts_response_check CHECK ((length(response) <= 4096))
);


--
-- Name: webhook_deliveries; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhook_deliveries (
    id uuid NOT NULL,
    webhook_id uuid NOT NULL,
    event text NOT NULL,
    action text,
    payload jsonb NOT NULL,
    state text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at timestamp with time zone,
    redelivery_of uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT webhook_deliveries_state_check CHECK ((state = ANY (ARRAY['pending'::text, 'delivered'::text, 'failed'::text])))
);


--
-- Name: webhooks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhooks (
    id uuid NOT NULL,
    repo_id uuid,
    org_id uuid,
    url text NOT NULL,
    secret_enc bytea NOT NULL,
    key_id text NOT NULL,
    events text[] NOT NULL,
    active boolean DEFAULT true NOT NULL,
    disabled_reason text,
    consecutive_failures integer DEFAULT 0 NOT NULL,
    principal_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    payload text DEFAULT 'full'::text NOT NULL,
    CONSTRAINT webhooks_check CHECK (((repo_id IS NULL) <> (org_id IS NULL))),
    CONSTRAINT webhooks_events_check CHECK ((cardinality(events) > 0)),
    CONSTRAINT webhooks_payload_check CHECK ((payload = ANY (ARRAY['full'::text, 'ids'::text]))),
    CONSTRAINT webhooks_url_check CHECK ((length(url) <= 2048))
);


--
-- Name: work_orders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.work_orders (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    number integer NOT NULL,
    issue_id uuid,
    mr_id uuid,
    target_kind text NOT NULL,
    bot_id uuid NOT NULL,
    creator_id uuid,
    origin text NOT NULL,
    goal text NOT NULL,
    instructions text,
    scope text[] DEFAULT '{}'::text[] NOT NULL,
    max_revisions integer NOT NULL,
    max_open_mrs integer NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    required_checks text[] DEFAULT '{}'::text[] NOT NULL,
    reviewer_ids uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    state text DEFAULT 'open'::text NOT NULL,
    end_reason text,
    ended_by uuid,
    ended_at timestamp with time zone,
    claimed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    content_trust text DEFAULT 'members'::text NOT NULL,
    plan text DEFAULT 'none'::text NOT NULL,
    end_cause text,
    max_ci_minutes integer DEFAULT 500 NOT NULL,
    past_ci_seconds bigint DEFAULT 0 NOT NULL,
    CONSTRAINT work_orders_check CHECK (((state = 'ended'::text) = ((end_reason IS NOT NULL) AND (ended_at IS NOT NULL)))),
    CONSTRAINT work_orders_check1 CHECK (((target_kind = 'issue'::text) = (mr_id IS NULL))),
    CONSTRAINT work_orders_content_trust_check CHECK ((content_trust = ANY (ARRAY['all'::text, 'members'::text, 'writers'::text]))),
    CONSTRAINT work_orders_end_cause_check CHECK ((end_cause = ANY (ARRAY['bot'::text, 'creator'::text]))),
    CONSTRAINT work_orders_end_reason_check CHECK ((end_reason = ANY (ARRAY['merged'::text, 'closed'::text, 'expired'::text, 'stopped'::text]))),
    CONSTRAINT work_orders_goal_check CHECK (((length(goal) >= 1) AND (length(goal) <= 16384))),
    CONSTRAINT work_orders_instructions_check CHECK (((length(instructions) >= 1) AND (length(instructions) <= 65536))),
    CONSTRAINT work_orders_max_ci_minutes_check CHECK ((max_ci_minutes >= 1)),
    CONSTRAINT work_orders_max_open_mrs_check CHECK (((max_open_mrs >= 1) AND (max_open_mrs <= 10))),
    CONSTRAINT work_orders_max_revisions_check CHECK ((max_revisions > 0)),
    CONSTRAINT work_orders_number_check CHECK ((number > 0)),
    CONSTRAINT work_orders_origin_check CHECK ((origin = ANY (ARRAY['writer'::text, 'member'::text, 'bot'::text, 'outside_contributor'::text, 'anonymous'::text]))),
    CONSTRAINT work_orders_plan_check CHECK ((plan = ANY (ARRAY['none'::text, 'optional'::text, 'required'::text]))),
    CONSTRAINT work_orders_required_checks_check CHECK ((cardinality(required_checks) <= 20)),
    CONSTRAINT work_orders_reviewer_ids_check CHECK ((cardinality(reviewer_ids) <= 10)),
    CONSTRAINT work_orders_scope_check CHECK ((cardinality(scope) <= 50)),
    CONSTRAINT work_orders_state_check CHECK ((state = ANY (ARRAY['open'::text, 'ended'::text]))),
    CONSTRAINT work_orders_target_kind_check CHECK ((target_kind = ANY (ARRAY['issue'::text, 'merge_request'::text])))
);


--
-- Name: work_order_ci; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.work_order_ci AS
 SELECT o.id,
    o.number,
    o.max_ci_minutes,
    (o.past_ci_seconds + jobs.seconds) AS seconds,
    ((o.past_ci_seconds + jobs.seconds) >= ((o.max_ci_minutes)::bigint * 60)) AS is_used_up
   FROM (public.work_orders o
     CROSS JOIN LATERAL ( SELECT (COALESCE(ceil(EXTRACT(epoch FROM sum((COALESCE(ci_jobs.finished_at, now()) - ci_jobs.started_at)))), (0)::numeric))::bigint AS seconds
           FROM public.ci_jobs
          WHERE (ci_jobs.work_order_id = o.id)) jobs);


--
-- Name: work_order_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.work_order_events (
    id uuid NOT NULL,
    order_id uuid NOT NULL,
    action text NOT NULL,
    decision text NOT NULL,
    policy text,
    target text,
    actor_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    detail jsonb,
    CONSTRAINT work_order_events_action_check CHECK (((length(action) >= 1) AND (length(action) <= 64))),
    CONSTRAINT work_order_events_decision_check CHECK ((decision = ANY (ARRAY['allowed'::text, 'denied'::text]))),
    CONSTRAINT work_order_events_detail_check CHECK (((detail IS NULL) OR (jsonb_typeof(detail) = 'object'::text))),
    CONSTRAINT work_order_events_policy_check CHECK (((length(policy) >= 1) AND (length(policy) <= 64))),
    CONSTRAINT work_order_events_target_check CHECK ((length(target) <= 1024))
);


--
-- Name: work_order_plans; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.work_order_plans (
    id uuid NOT NULL,
    order_id uuid NOT NULL,
    version integer NOT NULL,
    author_id uuid,
    origin text NOT NULL,
    approach text NOT NULL,
    paths text[] DEFAULT '{}'::text[] NOT NULL,
    tests text[] DEFAULT '{}'::text[] NOT NULL,
    criteria jsonb DEFAULT '[]'::jsonb NOT NULL,
    questions text,
    approved_by uuid,
    approved_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT work_order_plans_approach_check CHECK (((length(approach) >= 1) AND (length(approach) <= 16384))),
    CONSTRAINT work_order_plans_criteria_check CHECK (((jsonb_typeof(criteria) = 'array'::text) AND (jsonb_array_length(criteria) <= 20))),
    CONSTRAINT work_order_plans_origin_check CHECK ((origin = ANY (ARRAY['writer'::text, 'member'::text, 'bot'::text, 'outside_contributor'::text, 'anonymous'::text]))),
    CONSTRAINT work_order_plans_paths_check CHECK ((cardinality(paths) <= 50)),
    CONSTRAINT work_order_plans_questions_check CHECK (((length(questions) >= 1) AND (length(questions) <= 16384))),
    CONSTRAINT work_order_plans_tests_check CHECK ((cardinality(tests) <= 50)),
    CONSTRAINT work_order_plans_version_check CHECK ((version > 0))
);


--
-- Name: workflow_jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.workflow_jobs (
    run_id uuid NOT NULL,
    key text NOT NULL,
    "position" integer NOT NULL,
    needs text[] NOT NULL,
    outcome text,
    outputs jsonb DEFAULT '{}'::jsonb NOT NULL,
    fail_fast boolean DEFAULT true NOT NULL,
    max_parallel integer,
    error text,
    context text,
    run_attempt integer DEFAULT 1 NOT NULL,
    replaced_in integer,
    CONSTRAINT workflow_jobs_check CHECK (((error IS NULL) OR (outcome = 'failure'::text))),
    CONSTRAINT workflow_jobs_check1 CHECK ((replaced_in > run_attempt)),
    CONSTRAINT workflow_jobs_context_check CHECK ((context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'::text)),
    CONSTRAINT workflow_jobs_max_parallel_check CHECK ((max_parallel > 0)),
    CONSTRAINT workflow_jobs_outcome_check CHECK ((outcome = ANY (ARRAY['success'::text, 'failure'::text, 'cancelled'::text, 'skipped'::text]))),
    CONSTRAINT workflow_jobs_run_attempt_check CHECK ((run_attempt > 0))
);


--
-- Name: workflow_run_attempts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.workflow_run_attempts (
    run_id uuid NOT NULL,
    attempt integer NOT NULL,
    started_by uuid,
    jobs text,
    trust text NOT NULL,
    state text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    started_at timestamp with time zone,
    finished_at timestamp with time zone NOT NULL,
    CONSTRAINT workflow_run_attempts_attempt_check CHECK ((attempt > 0)),
    CONSTRAINT workflow_run_attempts_jobs_check CHECK ((jobs = ANY (ARRAY['all'::text, 'failed'::text]))),
    CONSTRAINT workflow_run_attempts_state_check CHECK ((state = ANY (ARRAY['success'::text, 'failure'::text, 'cancelled'::text, 'error'::text]))),
    CONSTRAINT workflow_run_attempts_trust_check CHECK ((trust = ANY (ARRAY['trusted'::text, 'external'::text])))
);


--
-- Name: workflow_runs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.workflow_runs (
    id uuid NOT NULL,
    repo_id uuid NOT NULL,
    number integer NOT NULL,
    trigger_key text NOT NULL,
    workflow_path text NOT NULL,
    workflow_name text NOT NULL,
    workflow_blob_oid text NOT NULL,
    commit_oid text NOT NULL,
    ref bytea NOT NULL,
    event text NOT NULL,
    actor_id uuid,
    mr_id uuid,
    revision integer,
    trust text NOT NULL,
    approved_by uuid,
    approved_at timestamp with time zone,
    contexts jsonb NOT NULL,
    concurrency_group text,
    state text NOT NULL,
    error text,
    cancel_requested_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    finished_at timestamp with time zone,
    triggered_at timestamp with time zone DEFAULT now() NOT NULL,
    cancel_requested_by uuid,
    vouched_by uuid[],
    attempt integer DEFAULT 1 NOT NULL,
    attempt_by uuid,
    attempt_at timestamp with time zone,
    attempt_jobs text,
    isolated_for uuid[],
    withheld_secrets text[] DEFAULT '{}'::text[] NOT NULL,
    work_order_id uuid,
    changed_tests integer,
    without_change_of uuid,
    CONSTRAINT workflow_runs_attempt_check CHECK ((attempt > 0)),
    CONSTRAINT workflow_runs_attempt_jobs_check CHECK ((attempt_jobs = ANY (ARRAY['all'::text, 'failed'::text]))),
    CONSTRAINT workflow_runs_changed_tests_check CHECK ((changed_tests >= 0)),
    CONSTRAINT workflow_runs_check CHECK (((mr_id IS NULL) = (revision IS NULL))),
    CONSTRAINT workflow_runs_check1 CHECK (((finished_at IS NOT NULL) = (state = ANY (ARRAY['success'::text, 'failure'::text, 'cancelled'::text, 'error'::text])))),
    CONSTRAINT workflow_runs_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT workflow_runs_concurrency_group_check CHECK (((char_length(concurrency_group) >= 1) AND (char_length(concurrency_group) <= 400))),
    CONSTRAINT workflow_runs_event_check CHECK ((event = ANY (ARRAY['push'::text, 'pull_request'::text, 'merge_group'::text, 'workflow_dispatch'::text, 'schedule'::text]))),
    CONSTRAINT workflow_runs_isolated_is_external CHECK (((isolated_for IS NULL) OR (trust = 'external'::text))),
    CONSTRAINT workflow_runs_number_check CHECK ((number > 0)),
    CONSTRAINT workflow_runs_state_check CHECK ((state = ANY (ARRAY['awaiting_approval'::text, 'waiting'::text, 'running'::text, 'success'::text, 'failure'::text, 'cancelled'::text, 'error'::text]))),
    CONSTRAINT workflow_runs_trust_check CHECK ((trust = ANY (ARRAY['trusted'::text, 'external'::text]))),
    CONSTRAINT workflow_runs_workflow_blob_oid_check CHECK ((workflow_blob_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT workflow_runs_workflow_name_check CHECK ((workflow_name ~ '^[A-Za-z0-9 ._/:-]{1,40}$'::text))
);


--
-- Name: workflow_schedules; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.workflow_schedules (
    repo_id uuid NOT NULL,
    workflow_path text NOT NULL,
    cron text NOT NULL,
    next_at timestamp with time zone NOT NULL
);


--
-- Name: jobs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs ALTER COLUMN id SET DEFAULT nextval('public.jobs_id_seq'::regclass);


--
-- Data for Name: _sqlx_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public._sqlx_migrations (version, description, installed_on, success, checksum, execution_time) FROM stdin;
100	baseline	2027-01-01 17:37:06.246322+00	t	\\x21982106074b838c30a089284f29ef557a0c54c5a2732106e77b2d2da90d0657938e64f7ca57d5796865202fd7c97eab	130461045
101	merge requests	2027-01-01 17:37:06.378593+00	t	\\x161b4fc4267b143a8d2af9e461cae7e0584fd36589bc9baa47e2847606b130c96ba4c281eb50636fd3ff14bb479dfc8e	19852976
102	push protection	2027-01-01 17:37:06.399017+00	t	\\x2012997ef055961e8e714ed20b955c1d8fda1e78e4d3cc89b22e6790c9b6224e0c635be4e8f54e59847eebd642d0d4e1	2147248
103	secret allowances	2027-01-01 17:37:06.40159+00	t	\\x1c993a79e750fde37dbe2ebcbdba84d6089d476608c469abffce4f5d68608f8e662ab270cca72c4138550f457ac42158	6191500
104	secret allowance role	2027-01-01 17:37:06.408187+00	t	\\x6b0b5a549c09e61807f88a2cfd8666b5f1b04d0c5101925931e60688f78a0106e88cfc94907ead7bed9197b3b7b25acd	1984440
105	merge request events	2027-01-01 17:37:06.410562+00	t	\\x5b50c69b4567b502f903ef303334470c77585377cf5a3d817dc8635bc60b9cfdb8cc7d0a5ed27d04d994278f5acb2a47	2053371
106	mr changes	2027-01-01 17:37:06.412805+00	t	\\x030f4c79d0fdad887d5f668ae4b92d3a7c83b2b2224673aa4e1b2791fb6511df95ab5043b38f96ac19fada6a5e4792fd	9697276
107	diff preferences	2027-01-01 17:37:06.422948+00	t	\\x2499930743f4a94d2fae37032af7f54defe7b5de83644efec4725641e8d1a351ab49bd74cebedea5206c1856d5493e78	1598520
108	mr reviews	2027-01-01 17:37:06.424698+00	t	\\x2c9b560e2cde3e624a7bc1e7679e8d0fd869fe3822285fcfd6844503c05d67c334372dfb948ee71de18f471264c260d4	4942820
109	commit statuses	2027-01-01 17:37:06.430073+00	t	\\x8c356f455941d6170f3f48a0167b98e54382939dfbfa44091e4d1c01f42d0202e9d5456c5c2cef45a7dd940fb7235391	4214975
110	mr ledger	2027-01-01 17:37:06.434663+00	t	\\x567a913bc7339ebcf96a5a539dbc5e1bbfbd2d89bb3891c95beb888839b626309475fe75c60b4b79d7dfe6291d798dbc	4113713
111	strict approval dismissal	2027-01-01 17:37:06.439102+00	t	\\xbcd9d1ba0cc84a879a584d3fa42a1ea8f741c385c13be450a70bc08b422e891b9f1bd61a23827cb3f1d6380ebd482f09	1505886
112	mr threads	2027-01-01 17:37:06.440765+00	t	\\xc2830fe455720c5b69ee35fee277f2919e9fe884d94ca4a419495970b4ed092be58dc35d9ec8536682385468c094c099	9976353
113	repo forks	2027-01-01 17:37:06.451045+00	t	\\xa0ca72aa898f305ef689735e0a58cb1077218698642f27e21109a551e6c4fe8e584950bacead977c1e68f1d5649ea553	4371491
114	locked forks	2027-01-01 17:37:06.455676+00	t	\\xac6f3d7171c899042083ec4f7bccaedcb08c44642c4eb17a116541fbccacdd88b5074f2fec5f4cc943064d3b9598cc30	1161936
115	fork merge requests	2027-01-01 17:37:06.457122+00	t	\\xdaa2029dae3bea07d676f935f319fae31ff9e08dd0c290f53ec1f23395557a0d7be8e4fa1e97d780324a63e96e075167	1316177
116	mr source findings	2027-01-01 17:37:06.458609+00	t	\\x27e2d0e45c03b834d69b207a96748f32584973c6e0d75ad5e3051f5a4de20ad162fc9aa8e65746d145dbe6f663c7ba1e	857540
117	maintainer edit events	2027-01-01 17:37:06.459667+00	t	\\xf1501f378037602d2af821ff85e6eb736f0e5d18bee0304fd116e8aa85d4f7173e7e54efc6f3fc371035aac5f7e5b8d0	1128543
118	branch updated events	2027-01-01 17:37:06.461025+00	t	\\x81d988a6ad8718200fbd65d7caae1e5623950891091cc91143c0522f9bf492038894c226d0766d5a4f706a8a049ebe29	1308542
119	auto merge	2027-01-01 17:37:06.462519+00	t	\\x48cc7cbe480becebbfda0aa8a06f393d19dcb1f67a9f19df23439c4c64e8992510f2323cf3572088961297b00ca4606e	1729808
120	deploy keys	2027-01-01 17:37:06.464465+00	t	\\x4c885a31681749434b7d4de02cf623e9e6bbbe474a100d4d7508976be8daa57f5e3d2af4960b242a502ef47ea1d67e70	3363987
121	vcs tool	2027-01-01 17:37:06.468063+00	t	\\x4cb2a798da370ce33626c78f265276409018411e7b7135b5f076126aaca18f2a53d957c36d9fa3e19abfb76650656bd2	1501909
122	mr checkouts	2027-01-01 17:37:06.469792+00	t	\\xbdd967ef9d2ee85e895bd50609825c22fff5aa67896de44a974fbda39d2392b761610fd80684c90e6d96f2f401130c74	2774884
123	approval coverage	2027-01-01 17:37:06.472788+00	t	\\x78e445e21e5f90d12d3f3eac7bb83c50bfe5709e3986d76eadf508bc1bf174b9dd9877f3bf480b1587bef61726ea3316	2666930
124	intentional secrets	2027-01-01 17:37:06.475688+00	t	\\xf793a0c2cdbf4c1804ed1d0dabc6c3f8fea739e3a3d894b16afb01b2d7a7871ecabddc5d59a5cb0d818b43beb383564a	1584765
125	allowance descriptions	2027-01-01 17:37:06.477534+00	t	\\x626389f12c69ee56c0e2af248aba287958e4ee2b9d6cc86f3f7aae7412531ea851bdfec0d1c80b598a9a6fb3075da128	961797
126	webhooks	2027-01-01 17:37:06.478698+00	t	\\x7ad23cef2c2b253618276cb65e1322f7c1fddd3a563a01bb328a30fa86afcc1cad4c50d86b5b7537b9087950bcf13900	10311586
127	bot owners	2027-01-01 17:37:06.489483+00	t	\\x9b31b3bd1e433ce41b5d61703d5ad1efcd3158bff51258ca5bcf8ba007981159b6c1fc845b9af3a3ec96ea8cbd0e2d11	2445702
128	status annotations	2027-01-01 17:37:06.49217+00	t	\\x83a98e735a4630a237ed199bf72df0a77a64d9afcebe7b613b2f347d9e958f7e7319062737fec1356852dfab3f65f46b	3454878
129	finding threads	2027-01-01 17:37:06.495923+00	t	\\x020278e15a99993113c61ec3e67c9124665d09fc88b5c5e0e906c78122690eda60ca929b6728b572c79da105ad49043d	4357244
130	bot stop	2027-01-01 17:37:06.500568+00	t	\\xf77f6753307806c0009ff4a93848e99d585c2f4b5597d49b65a6e00ec978413bd6f2138857f95830ec73d57bdc980666	1969462
131	bot freezes	2027-01-01 17:37:06.502797+00	t	\\x7404d69cd9eb01bf3db1ce5fba5556782efbaaac3a9fa7a73b2374c4a1bb9e819e50d15d08e4f16b08c723ecaa4b0c53	2486809
132	sensitive paths	2027-01-01 17:37:06.505581+00	t	\\x7d0de67c33a0ee626973864f560036964bdac60edc8fd6be2999d53941198214c779ca95617e9b55fe953471324f148a	1740810
133	mr attention	2027-01-01 17:37:06.507612+00	t	\\xfb33783f15d232e6bc5b74bbe561c4aba49220ab0c8c9b6d1bc14f8c28d8da89c60a748adf13ec479459d0a687642b29	2863140
134	text origins	2027-01-01 17:37:06.510653+00	t	\\x908432b78940589a7639bfc7291c6d9d018dde14026a8c34c34c275b50300b392d8c889f36d1b0521d5eca276adcd46d	8715219
135	thread addressed	2027-01-01 17:37:06.519938+00	t	\\x796a18412862040bc167c6c6d7ff34f71f0c86e727e48c77846cedc233b1d8e38a038d2a0d6e9b6fb4e251fa65bb9f45	2585706
136	user emails	2027-01-01 17:37:06.522786+00	t	\\x1c23344341349a11dec751ce88d33daf139eeb8d8e839b0c35d5b2943476a31112847ce01535c3c719a9945e00761a3c	4540660
137	bot commits	2027-01-01 17:37:06.527556+00	t	\\x95f93662bcf02f1997a90f471c7c250a6777ab245a8ed5961cf56c1ca866f9f999dd094a85f16cf9e91c67e5b053ed33	3974591
138	resolving replies	2027-01-01 17:37:06.531789+00	t	\\xe27b0c4860998c401daa9dcde0f5f32702508736ccba1b011970020e16a644ffb533f049d4763990260dd3601092acdf	1721654
139	instance logos	2027-01-01 17:37:06.533848+00	t	\\x18c68ad2e80e93f46d0f8e858e6cadfd9d234bc0b03060859d8c5ebdcaefea0921cd513c0e1ae65aed49ee05b583ee19	5432997
140	landed by push	2027-01-01 17:37:06.539626+00	t	\\xfa3cc576756b762aa8808a2c2cee0e114ae84b70595a2b79da2e424bc769c508b6d77b78e8c197028efb2bb055b6e2d1	1551582
141	changes landed	2027-01-01 17:37:06.541492+00	t	\\x3fb7ecd774b5ecd5f82a7109d0835d69391a791057feae75a7e7e833f2dacd00faa564422e4f315fc8c39f9732c3f76c	1540711
142	change reviews	2027-01-01 17:37:06.543236+00	t	\\x85311c5e8b0ab64055e1debcf5001f262797ff148c7f58b88ba20fd41831dc5f9945001ccaf762f472c0e10537e6c49c	2166664
143	rest not rebased	2027-01-01 17:37:06.545666+00	t	\\xcca5e3987312185869285d87b2c677ed2e24e2f3d76de26a55865af402f84645f402efde613b8c99724f1795d8a9a358	1318261
144	mr readiness	2027-01-01 17:37:06.547235+00	t	\\x64b32ebeaec57051d4e391d4f5231a9f092d07d7bebad4b6981a571beca97192136f889187b5c5621d62ced6e388d0cd	5288294
145	mr readiness rows	2027-01-01 17:37:06.552786+00	t	\\x0c49818448556928b02ad3b9aa936cd3e955df0902a020f2db4ced7b227710ab9d0c8257a64a28c60d4273aa09319edf	2015468
146	mr saved views	2027-01-01 17:37:06.555051+00	t	\\xa55a16822017d0fe207f35c949706493f9620ca1d9ab34293df5374fe388f952de9ea7bd69690d27fd5781ac99caac3a	4408320
147	stalled after days	2027-01-01 17:37:06.559712+00	t	\\x43a3ede39e9b15a94312e5eb098ff261d507081fba16f4a681bac253d7a3fec5027162ac9fe7539b967a7e297ff981ee	1659276
148	change source prefix	2027-01-01 17:37:06.561611+00	t	\\x3300f8da7de2b6b2018c8e04dc7d1cdf8522b2c68d311eddb6f1e0918ca0d4f9bb27ef69b51e6dca9905f99ff53a5ac4	2092815
149	webhook payload	2027-01-01 17:37:06.563923+00	t	\\xd7385b5d70fd84713a5c3eb7573839e5a12b57d23d2d94d039d7856f0b017b37f8f2818922f924c860ece2b8d010f8b1	1390748
150	deferring approvals	2027-01-01 17:37:06.56558+00	t	\\xbc4d689a39f9ee28c4dbb6f38616ea9ef442d34784ae75017c6034846870baa8c3f3dc9d5d5d2f1fdf23ff640c94e611	2424141
151	viewed hunks	2027-01-01 17:37:06.568244+00	t	\\x7972a6081d42f4f35dbc73ef2cc1aad1e8cb5cc24af97d9e77d8dbb162705998736b68bd6022c3095a9ace01ff01f4a7	3249722
152	hunk coverage	2027-01-01 17:37:06.571741+00	t	\\x9a0db3387855560fdecf674ec2b5216a6f70821aa34314c6bf9d5137d0a52759659a46e5c36254a9fd52ded317ea6c01	1348047
153	single key shortcuts	2027-01-01 17:37:06.573328+00	t	\\xb92655571912e4e2291ddcdd5cf72a484311b2a6765fe884dc8e43a5e1f4852f9e0bbc5ada47715b99c7ed6c82c92e8d	1411467
154	mr groups	2027-01-01 17:37:06.574958+00	t	\\x1b7cd5beac6d5cb3922a4dc3d5a2c003c0ce2748db6a23bc0d48e306a7c338c3725ef637cbb145ea295381abf0979979	5157707
155	one maintainer policy	2027-01-01 17:37:06.580368+00	t	\\x9b955341e16a660172bef4ccaeb068336564d699e8024b3e3348748b42f57d84a546feafc8c10b9dc627667eaf38c1cd	1978860
156	context records	2027-01-01 17:37:06.582587+00	t	\\xe831ecbfdd7c5b55bd8d7a5a6bba75d1a9ad658ebd9d33877d595f709fe1a806b6805e456a486f6caa974f603db097ab	9459576
157	context visibility	2027-01-01 17:37:06.592343+00	t	\\xfb90f06fe9a1fdbfa8735af9859c3d4678c66fd20710be27f9d7e98bd743cbc52faed772f0e7bb078620861b63fcff6a	1968350
158	context tombstones	2027-01-01 17:37:06.594546+00	t	\\x111c3a9d67095f142778fd60f1b22104a30bcab46ce8254dd599e7f3afb26d9ad94cbc9c26ad1aafa7552fa442423c89	3007683
159	change briefs	2027-01-01 17:37:06.597803+00	t	\\x676ff8064e6f1bd6bb3d24049eccfdf480f143bb646b7242eb259d8264f9041b7b748bb25636209b1fdf56ae354402dc	4886805
160	brief threads	2027-01-01 17:37:06.602956+00	t	\\x80f1da549f9372e99ae6801b910f7395ecb149e7e08814a8779f4d395773ee13c2d5eb7aee002f054cd2c433302e5246	2258678
161	work orders	2027-01-01 17:37:06.605465+00	t	\\x90e6fd20e548edbe26d0056589819357df137c99aedb9c03a6a8f58ae4f9099fa602335dff4ddb1ad81eebba7d5f8e9b	15186268
162	work order content trust	2027-01-01 17:37:06.620977+00	t	\\x2045b35e6a00045167556e320c0d5bf99a0a74f60f41f99249d6d224cbe65cd73dc6758320a2982f8bedaaa615ac1cd5	1580868
163	protection fact rules	2027-01-01 17:37:06.622777+00	t	\\x33ea89992378fe59aa37623f5c4e94b8aa542045a6202cef0fd7e25f2ad0dd7fde3af32c2497edb37b5174ce346c189e	1874533
164	structured briefs	2027-01-01 17:37:06.62487+00	t	\\x40a80d7a22aea4678e0573c39544b5d67f5069fcd7b0639d6ec602a10fe5d91f638cd0ca1f70d25451af5424ae4cdd48	3456011
165	merge request briefs	2027-01-01 17:37:06.628562+00	t	\\x20547c2f7092c6ee0c0a922a11bd86e92b00af5b5bdb463ac538a680d32e840425a88f3531284790c33c24ef16db7913	2612847
166	protection class rules	2027-01-01 17:37:06.63162+00	t	\\xe96a5f4a932a949c67f704e1569a127a1ded275dba36c06205c8e58b4af2995cc3decc1ec1c64c1e5ce93bb1a5fb469c	2169379
167	work order plans	2027-01-01 17:37:06.634117+00	t	\\x5eecb17a9b02507a472d644c7e6334a8ff11237c366b9ba84656bcb28cb62ba439b4f3408dfd3e0d5ac044f777ca310e	9672128
168	hidden characters fact rule	2027-01-01 17:37:06.644266+00	t	\\x713433af3a85055fdcd2d91ebdd594ff1aa180b11ddf3053f1af94fee51b3d4f23897d846d1bc612a6df62389c28b112	1850427
169	work order event detail	2027-01-01 17:37:06.646839+00	t	\\x6fd2735743124a6d2a239f2c8daa3a3a42359bbf3db86ed412b6f4d209f160ac6cc7314193a66f43faf36f12dbd12c7d	2026609
170	accountable person	2027-01-01 17:37:06.648922+00	t	\\x18dd9a9038f670c52096da366eca7371fe8c5bd83473ef6ee277e1323990559e16571d978536c26e90b7f8ed9ed598f2	3962518
171	bot sign off fact rule	2027-01-01 17:37:06.65315+00	t	\\xc79c54204a91a2ae3e8f7268a35c219a40469ed9e3f5efc690ca5841c83ec8b88eb6dcc4c8dfac5f0e226e99b157885d	1257416
172	ai involvement	2027-01-01 17:37:06.654552+00	t	\\xf37d670d89da084b6ca241d76e90f4d02f83bb26ef83722e54e6b17b324f4d0f04203884efbdae8a1a9aee839a1c1497	2455530
173	ai disclosure	2027-01-01 17:37:06.65739+00	t	\\x8bd386573cf90ac05944523323262dcc7b0c1ded972846acca9dba64f01f603db89411fdadbdde4c3e785389f80edbe7	5376270
174	ai involvement filters	2027-01-01 17:37:06.663068+00	t	\\x39c0ef89f71aeb6f285c53738bdc1ec9b5f4568a98b46f65af39cae0d845981e3085c39fcb3b735b8386e9c6fe7d2db2	1173227
175	instruction lessons	2027-01-01 17:37:06.664356+00	t	\\x0e7a3513a3e6f69cdebb8356f63d077bd48b59ce0dcb8503d30167e0f3ec249e3c96fcaddc5fc11a2da4e1f18f7e5a07	5398802
176	work order end cause	2027-01-01 17:37:06.669992+00	t	\\x8b4926c62b6056f7058b02b8e33c30d689b926de94e04e1395f54ef6aff2bd27cc5ccefce22f650c2f0e630f6d2a67f3	1149433
177	attachment removal	2027-01-01 17:37:06.671371+00	t	\\x5cbf4bb5d8908869365cc34c294e1c8f5635a9fea54c73bcd2ce7de0a84af9c87e123460172402c1a0aec2f315194bca	2968519
178	claim media	2027-01-01 17:37:06.674683+00	t	\\x33909312d1d5759eb0d4e97b49a52540fd89c1c2ee1c904ebe3fe0d963cf4a5cef6002347a60e392fd8355a9554f5d28	1699180
179	review tiers	2027-01-01 17:37:06.676541+00	t	\\xac9b047950dccbcdc44fa6be2c2e1bb52c6153faa7da1334b76b92f0e850d7c546933192453cd750344e7ed8e3871dae	2392461
180	owner protection	2027-01-01 17:37:06.679351+00	t	\\xcb9c306b5e573c6512acd3e3fc3df8bc543d64adff170d1223b05b1e1db58f1a8219c402b2d2ab164891790e51f87374	1842381
181	drop tier setting	2027-01-01 17:37:06.681544+00	t	\\x292fa2e2db39fb002b5a8fec6204844f4819d5523336b4214f0d3abd8d95796fdd3a34019299bb3f94abfe5218bf6823	1229243
182	revision dirs	2027-01-01 17:37:06.682901+00	t	\\x2656202a7dc628df3ee053092709fb96d0d59d0486ed33064b7333be25bf583febfec0736394121c426f5f632485fab7	1133722
183	issue projects	2027-01-01 17:37:06.684286+00	t	\\xfca6a5ea0e9035b797c4a18b2634c4780130119e6ea7e331fa111ac094e4f345a83f8a41e1662ac9ff4d1ad1dc26ee35	2475458
184	project watches	2027-01-01 17:37:06.687079+00	t	\\xfb2ac35d87383165b4693576ca9579b89f75ed79ab87a02e8517918407cdad68b6063e608773637bcc52fb4ddf21811b	4126007
185	status applies to	2027-01-01 17:37:06.69141+00	t	\\x1b7bdfc8942a665060d987bfb9d7db466703435cef252c43396ba948bcfce0e967deabc879b7a71f445a26f2e9c85e97	1151155
186	repo health	2027-01-01 17:37:06.692725+00	t	\\xca3b711abb5e1209108946c313acc68f50772f5ea90f46abc2db21c5a172b2e124933a0ca7dcde50c904b259c4f38ba0	1167958
187	tree last changes	2027-01-01 17:37:06.694077+00	t	\\x0a14fd54a46584ef9d9d0147741e620e938d341633232ac5e59c0899050cd40f6189e5e7dc34b400a1e30bd83ae3b126	2988758
188	review requested at	2027-01-01 17:37:06.697366+00	t	\\x3762843a832b2cca0aa60d3a19231c179f04c8809bd952850a9374b286d426215cbc11a87ae6675ad2fd36c699211b4a	960244
189	review reminders	2027-01-01 17:37:06.698495+00	t	\\x20d7faf90a12388565036a5c97f9b075cf7fd1fc1dd2ef5e360ffed2866caebde45cb648ae4b1a2833dd132b41201fe4	4439168
190	tag rules	2027-01-01 17:37:06.703243+00	t	\\x1bb5ef0c44353db5ff456480dbbf7a0df72c2935461eec2bb24b54ef30621996327ca05ec901e57b1d0c2c173114e98b	4182483
191	stars	2027-01-01 17:37:06.707669+00	t	\\xc80f45b543821833ce938efe0d444289a7d63a661d9ec8561efe676e6da1582a644dbb5cf8b1043e0d33404c0d00d03e	3218943
192	repo visits	2027-01-01 17:37:06.711103+00	t	\\xe48c919afbcf3edcf222eb600490602497c1532faaea06739c61206229d27ac202ec91a537dd2ec2b0ee3baffb43fdc2	3340523
193	only rebased	2027-01-01 17:37:06.714709+00	t	\\x0bd29d865cd1230f58eb9be98a392770d19890207de4aa3cf2abb4b2ec5b0bf080f17d39dae96abdd94dc49902dbf4a3	1022042
194	cut subjects	2027-01-01 17:37:06.715953+00	t	\\xda3df46539892e5a33c158760afd477ead441a706ea67820581d3538338d7dd96b84deb5692bc45fb87fde97ab24fac6	2428309
195	ci runs	2027-01-01 17:37:06.718769+00	t	\\xf857594115fb3a568ca194b02e708248bb59bf0799544902b431dd6ff54ccffe4bdd61e654e92b727836e8f855bbb76f	15427765
196	ci job errors	2027-01-01 17:37:06.734603+00	t	\\x0a4e68cac881ad8e217c139d76467e46e6f38aeb31fa2a9a13318d6e6941374a5ecc9be16e272a0f3921e29516da4273	1231246
197	ci groups	2027-01-01 17:37:06.73603+00	t	\\x4255aec75dafcc8107b41dab0b6bba2df309d6bc0084d237d1f6e494ef5aa4ddc04cd8d7d225dade08cf52adcee2fe3c	2165112
198	ci statuses	2027-01-01 17:37:06.73849+00	t	\\xf9ddaea12bbdd6de89adfb8d4c577f737f960d3b4683b3a5fd95ded76dcb6c6e054203c6bcc4724ef7f19939dca84ff2	1125296
199	ci problems	2027-01-01 17:37:06.739839+00	t	\\x4dc06377781cfd3e743010c51ad2c9fd8e178ef21d4282881b1953c95287a8547a9b5c8357b2f8623af9302e4601b1b3	1015149
200	ci cancelled by	2027-01-01 17:37:06.741124+00	t	\\x5355276e9d3a75c805ae64c5efcc3f7563088d12aca00b9703ee4e4ecba058f37265cac053b60c0a36af1fec525075f9	1780916
201	status ci event	2027-01-01 17:37:06.743104+00	t	\\xac819d125fb00c15e7bf438a0121c8715d32fd7768647c19e471220da214a82e556f674cae5ee3e9a9cdda3980770c37	799341
202	push relayed	2027-01-01 17:37:06.744155+00	t	\\xdee9cf9829889c175723cdf026f9456412502a345895e7c0834812a8a45d5f4836612b12345b96b5c7e18b281bd7521e	718958
203	workflow schedules	2027-01-01 17:37:06.745032+00	t	\\x2bb414f909e44cfe21da7e2fb4f888379dac56047aa605c83eed339faec5b8b55e0dd8eb3e0c2ad0e547e5bf6807ce71	2900611
204	ci job cancel	2027-01-01 17:37:06.74809+00	t	\\xc91189d53d4e295c5426c61fd60a42ef16344fdfb2b295e90bfefaab2258baf616b5c1ba48fb2455c0d022e71eb479e7	679845
205	ci job groups	2027-01-01 17:37:06.748926+00	t	\\x317e504d96a2d4f64310a5dbfdbfb3343496d8e57881ff273b24463971561297ea069afe6895b3b2127708504748c70c	2966466
206	read github workflows	2027-01-01 17:37:06.752127+00	t	\\xf237a440708fe03f68829c9e06068977f85e398de46d7e0249a8e60202236b46edd87b6b03183cfa43eb2d787d961b4e	1649426
207	runners	2027-01-01 17:37:06.753961+00	t	\\x9f76d115350d1ee67ca78f94035ac79f33c01b361316d60f38c5de1a67fe63721a94fb11de647935e8ef6258d3a7bd81	8436573
208	ci tasks	2027-01-01 17:37:06.762844+00	t	\\xa435b4f8191621d34860e7710c19de67fc551423479a9de6f6c159605687e3e456df14dc8b72c490baa9d894d3774bb3	4226316
209	ci reports	2027-01-01 17:37:06.767424+00	t	\\x3d9234b9d47e49f9aa4d8504eaec5488123df4e20a445c12e417870946c2a95e3f70b7a6f400fa19f2bde716ec0cfaec	2004117
210	ci token scopes	2027-01-01 17:37:06.769738+00	t	\\xbd6fbaacc04c09bb0aa1980cba60b734c557bdec14d25c565698850b8a3dee0ee257bc3662eb9b9c1a89da969b10abc4	1246455
211	push by job	2027-01-01 17:37:06.771171+00	t	\\xb4f070f10b8fbb53cc848471f7cbd8c368b62ae54f696714e9d04c922c6ca313d9e0d8b4d464a94ceeef162bdd69488c	732244
212	ci values	2027-01-01 17:37:06.772074+00	t	\\x5ea06ceddc4fdff648c6ad2d753507abf25210855af6f6e0c431bd62339f9007e37a87b2f8d4446ca554656d6badb210	6946818
213	ci step names	2027-01-01 17:37:06.779368+00	t	\\xbb182a5927d6cd8ba6d4905e58348c633a4cbfde18ff2ee06c6385e70762d01101142aa0a5f479102f0362b65717df4e	1391259
214	status runs	2027-01-01 17:37:06.78091+00	t	\\x99b5c308ff5f9c04d4ec9efdb333b8e42b2697afc6ecb23c33fae19fcab09cc7a340b404b6751cb1a9dcc0574e6795a2	856869
215	has workflows	2027-01-01 17:37:06.781964+00	t	\\xf102d557a844f2b1f9c977badcb9f507b1f5a18e20340a7336af13ba5905fd0c44e3f19e2dccb0382d31262ae2cdf161	1448818
216	ci artifacts	2027-01-01 17:37:06.783612+00	t	\\x77286e34202d67032cffa51904e077ab50125bcb0fdf4e64bc2ba7196776e3541caef3f01b21ca897ae46b7d364caed1	6686065
217	ci caches	2027-01-01 17:37:06.790671+00	t	\\x41453b8f5aadf17263672080958fffe089e7268c059a8b0260ac0c2f78d541aab3a892ec6fa194fddf44c3f59b526054	4613098
218	skipped checks	2027-01-01 17:37:06.795624+00	t	\\x3ad657baa9d0b8cb5eaf84ac67e70f103be4a9a29b71c92f909b1f17f0616ada5d66bae908c68cba57f18dd765bdc0bf	1878200
219	status after failure	2027-01-01 17:37:06.797796+00	t	\\xde6fac66d2765a2e59bab245302273519e05252e421ae389f34eba6ebc25e4bae13488d6b2c72f76f1fb89a956630b95	1199597
220	action mirrors	2027-01-01 17:37:06.79928+00	t	\\x891005a2b0739311d88abacf3231b522ccf2c519d591b11af6bd76f50b131b2d26a1981821af8de80fbf0fb9f8ed0f04	1106471
221	times of workflows	2027-01-01 17:37:06.800514+00	t	\\x2cd92f6ca2438df1add62ef9204b44b2d95f7f647ecf65f1d300e3714604747dbe3de71c9088ea59fe6042d340884bed	1538958
222	merge when ready commit	2027-01-01 17:37:06.802366+00	t	\\xc8b8973ca4edae16ac936afab053617176091bbbae7a385765abcb1a7aca2ae4cd5c38117772f5c503d6b1f707e33e09	1846729
223	who vouches for ci runs	2027-01-01 17:37:06.804463+00	t	\\xc149b85f68e03a79ce3b01dca56bf01dcc0775ebaae3522db46add2dd66ebb50789e0cf752dde08e5a0db85c065dc05c	1000551
224	ci secret repositories	2027-01-01 17:37:06.805803+00	t	\\x169aa66826434ee006547ec9ea5b8f95d064ec488385c1e00d3cab2ba39d0529016096691f35416942a62915888b3fde	3966115
225	ci attempts	2027-01-01 17:37:06.810029+00	t	\\x82a40a9dc50ea90675b1a0f2a207d1ec9e75c6c951d072135f4f805afd34c77564740d92beb176701ea5a33ddb76d961	12615059
226	what runners tell	2027-01-01 17:37:06.823144+00	t	\\x41e6dc1f598ac9531678453b92e40e7e9589b5085808a3f787b3a6fab468ba19c107fa281114915b3e05b14b9db46c8a	1151185
227	ci job waits	2027-01-01 17:37:06.824434+00	t	\\xa7a6eb1f66ded441fb1b220d66ff5b9c1852b91e0a834f0e56e662859dc9a44e020baa54cd9603adc387a6bcecc6c368	2302632
228	runner tests	2027-01-01 17:37:06.82718+00	t	\\x55db710955a1e288c620d908d4782a07431854261a517a3f42266e9607964ffd811f18432349e7950b86ec2a743edadc	3612798
229	runner setup	2027-01-01 17:37:06.830996+00	t	\\x8aaabe5d51bf5f7fa056b880836c3c47ebf8b6d69dbb64554542f65db9724bb9f54e10a0d94429044145553e1eebfcb9	4452403
230	isolated bot runs	2027-01-01 17:37:06.835689+00	t	\\x3656f98969c633fd138c4344ee1982103adac6ae164c76b843f87cfb925446dd5644da1a14236622a450e9b9889605e1	4258457
231	work order ci budget	2027-01-01 17:37:06.840319+00	t	\\x096b58baadc4f1b941ca4b7c2cc40154d9a9b46c3aab24ad7bfdac6517a99c32a5329ea403423f9005d45ce814a48c52	4308512
232	merge queue	2027-01-01 17:37:06.844839+00	t	\\x3d753b57a07f8f6352837d77377a525d80ea5fda378c7f990a6bed7a5727c388ce97613f2edeeddadbc2f8147e03a413	10475586
233	run without change	2027-01-01 17:37:06.855674+00	t	\\xfc96a89007ef518052fc4cb2c8879e6d8d820060371efb7c8ea5d8d59bdf66ae243de4799b5909c1ca36eb7ab1d9bc25	1903377
234	review after landing	2027-01-01 17:37:06.857824+00	t	\\x339adea438b22f4093b42c1814bc34d621cbcf202631986d83f8de340e1d4136ab85ed33f471d6b30aac93111e788c22	8734536
235	review outcomes	2027-01-01 17:37:06.866989+00	t	\\x6439d7be4122268984de00edcf8637b606d1034e21661ede1850a40ec159540302c95fc17e2792437cbd12e891030990	6825849
236	identity keys	2027-01-01 17:37:06.874187+00	t	\\x604a6913d244856c81e2f3bfac912b91d72ff4882f824472918efb169bda6d84f912098132ad52392bf97d23cf6a0b75	2708608
237	ci identities	2027-01-01 17:37:06.877072+00	t	\\x044d9701a092e725ec25a321e9497a51d62afb278054553ec804dd932b23f0a438fde450a2f28a98c5a8478e5c9fa1a9	4495435
238	bot workflows	2027-01-01 17:37:06.881879+00	t	\\x2ffcfcddf6b9fa2c0f1b913c5b13cacfa3e216cfe467c4edc98d4d30628260e17049c2bc70fda7ac63d3e92dc97d7de7	5250181
239	ci needs trust	2027-01-01 17:37:06.887507+00	t	\\xbb86779ec2ddfd9be820fa7022560b520b69adbee7af4fe1b5fa34f456a6053206ddfdb4ccfcc3afc2e02a1318e75bc1	1839547
240	ci vouches	2027-01-01 17:37:06.889674+00	t	\\xac90d3eb1129c47681bc80d66ac2a051d7b4b43a2b4dd37631128c1f1468d783c2c0fe747d78861f837fe04e001f3d9a	4440401
241	releases	2027-01-01 17:37:06.894441+00	t	\\xf59040f63c1a5a8a0fc9a5f836a2a5a677e17401493b4a6044d383bc4eb05601d597267fe99d7fb23206a89d32b1f02d	10298160
242	private reports	2027-01-01 17:37:06.904969+00	t	\\xb76246d8547918856d0ea219154646cf2eb912accb1e2012d83eaa78a6900be04243747b3c3acef9a697802b3ba6de55	18568209
243	blocks	2027-01-01 17:37:06.924001+00	t	\\x8ce317d5965038033a8f3ce6011c0309a48d960dd799ffba0c88c268da43e2bd89cb02b1f7f3fbbb3fba651cfdfbe6c3	4846148
244	content reports	2027-01-01 17:37:06.929256+00	t	\\x5aa55ecbfb8452f223b36ac4871b19f9fb2e7043dba86ad6cb10e77f7a05bac07aca2f314577df05d6ac03af472aeea0	7204655
245	new accounts	2027-01-01 17:37:06.936822+00	t	\\x9dca7972a1e00dc37d4c355eac7753119a9074b35808e7101a066cfcbd7244d02f80fe10aa78570b8ee493ec33790a5d	3782698
246	hidden content	2027-01-01 17:37:06.940827+00	t	\\xbb34eda4bdf660e7a844e8c57f63fd9dac1c504714e23985ad2314f6097bb261de17a5410b13cd94cf616a9d73e50fa9	4955244
247	outside contributions	2027-01-01 17:37:06.946119+00	t	\\x5d7d25781b4313b9ee20ee3362a48221b19cdcfeed5f224b36491717f5a8e588de01b4f3bd0fee8c59256a1d4d97bcd8	8333969
248	affected targets	2027-01-01 17:37:06.954911+00	t	\\x96a38fe1b0ffaf90bd2288a9c2c77c1197c2673945c9b0edef04e280ff88eda03cacea3464c8deae70cfc36c32d770e5	1195459
249	queue lanes	2027-01-01 17:37:06.956332+00	t	\\xcefa3e3b54a7096c71df871e08af25ed074fcfc262701657fbeff9a43ef62a662b46880994e784c5e7629724efb1f0e5	3504022
250	queue batches	2027-01-01 17:37:06.960179+00	t	\\xfd652c6d84d44a7855b45875f726ad79fe86ad8740cd1278062af0b1e0b1b196dcd03b28d8c36fd53dc9039cc12df3d4	1549879
251	org stalled time	2027-01-01 17:37:06.961963+00	t	\\xa5e4d74b65138cdc68c78400fe6daf7c8dde32ffb2456196013941e43c4b3cb763915368b0f7ee2824b2617622f8a945	2598230
252	deleted names	2027-01-01 17:37:06.964743+00	t	\\x4052223f0bc01201d2c52fdaa3f6d1e879e09a16ca37a56589eb8bbb504caf916bdc6842f6415a55546ab31da2ecc239	2067858
253	runner next to server	2027-01-01 17:37:06.967072+00	t	\\x4f66cf404ea0c958f197cf6cd1af40d2bfb79b9b857a7311e46dd06b98645340d9c8dc0f0c41d537b975ecb662747220	1102073
254	ci needs containers	2027-01-01 17:37:06.968349+00	t	\\x6d9a9da714c710543eefb87097390adcf6b10f8d67bcc500c92a0a2bd889d84ab8667c6f27847eb4b2976408a59b2470	1298865
\.


--
-- Data for Name: access_tokens; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.access_tokens (id, user_id, name, token_prefix, token_hash, scopes, repo_ids, expires_at, last_used_at, revoked_at, created_at) FROM stdin;
01a2d253-a760-764d-9d76-3bd6ddd74c36	01a2d253-a696-75f2-8116-0bee788f1618	tests	A3XBTBmE	\\xd140db636f633db5339d858c77b6cddd52c757325074d12e6d4b9adcef3d7397	{repo:write,user:read}	\N	2027-01-31 17:37:07.42481+00	2027-01-01 17:37:07.865071+00	\N	2027-01-01 17:37:07.425615+00
01a2d253-aaf3-7347-b0b2-4e6eb76818ac	01a2d253-a812-7362-b529-1f5bd7e1ed3a	ci	h4qBKAYi	\\x5fef29f6a210dfc2f284c84bda844a38bf36da379b12ed224fbff694dcd9280d	{repo:read}	\N	2027-01-31 17:37:08.339078+00	\N	\N	2027-01-01 17:37:08.339732+00
01a2d253-ab97-7101-8385-ed7936e3dec3	01a2d253-a696-75f2-8116-0bee788f1618	fixture	S4VbdFS2	\\xfc5a0be804c9653caaa62fefc95720abbb8b133b184ac1f1d653245b38505034	{repo:read,issues:write}	\N	2027-01-31 17:37:08.503529+00	2027-01-01 17:37:08.514812+00	\N	2027-01-01 17:37:08.504084+00
01a2d253-ac64-727a-82fa-85fea0c776b4	01a2d253-a696-75f2-8116-0bee788f1618	fixture-0.3	mCOnw8vb	\\xc7591896f26c52d7c05a6b6509743f5cdb3f2f16702a14267e401aca3a4263ee	{repo:write,mrs:write,statuses:write,user:write}	\N	2027-01-31 17:37:08.708539+00	2027-01-01 17:37:08.959464+00	\N	2027-01-01 17:37:08.709332+00
01a2d253-ac71-74b2-bb0c-b169f614d40c	01a2d253-a812-7362-b529-1f5bd7e1ed3a	fixture-0.3	feXNo4BN	\\x74372c48fd2ffa78c213d83033317358bff8e56e98223d0c9a9a76fd9f0d0271	{repo:write,mrs:write}	\N	2027-01-31 17:37:08.721344+00	2027-01-01 17:37:09.19684+00	\N	2027-01-01 17:37:08.722143+00
01a2d253-b02a-752e-bc82-e19824a4bb79	01a2d253-aff5-7007-a7b7-1015d6564e14	ci	puDVSTWy	\\xbedf6b1e222af0ae915a79a58ead0f93150874de9b626b4201ce3573f13f4926	{repo:read}	{01a2d253-aa01-7119-ad73-0a516409f3a6}	2027-01-31 17:37:09.674827+00	\N	\N	2027-01-01 17:37:09.675184+00
01a2d253-b114-702f-9b39-30dcb7720f26	01a2d253-b10e-71ab-badd-a025c845497f	created by slath admin create-bot	GOfPCRuG	\\x9a8dc46f7ae8f18faa16a42a9b4d7f69e1664853c31c96e4d2821a6b0124c25c	{repo:read}	{01a2d253-a6f4-74b8-b54b-2be50465dbbe}	2027-01-31 17:37:09.900401+00	\N	\N	2027-01-01 17:37:09.908956+00
01a2d253-b1a2-742b-bfb0-1fba8550fddb	01a2d253-a696-75f2-8116-0bee788f1618	fixture-0.5	WYryEji2	\\x3150a526db7c1b6c90474f20e5cc41bd0959bce215abf37851f6e5b2357d542b	{repo:write,mrs:write,statuses:write,user:write,reports:write}	\N	2027-01-31 17:37:10.050759+00	2027-01-01 17:37:10.062329+00	\N	2027-01-01 17:37:10.051199+00
01a2d253-b632-772d-9af7-c1bf7e127b28	01a2d253-a812-7362-b529-1f5bd7e1ed3a	fixture-0.5	yB0Vg7kX	\\x7e52c9cb39cb0e0dd217e3abc61b283d2a4f76f4196ed74ede70be76c318b300	{repo:write,mrs:write}	\N	2027-01-31 17:37:11.2189+00	2027-01-01 17:37:11.246534+00	\N	2027-01-01 17:37:11.219732+00
\.


--
-- Data for Name: attachments; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.attachments (id, repo_id, uploader_id, blob_sha256, filename, content_type, size_bytes, created_at, animated, removed_at, removed_by, removed_sha256) FROM stdin;
\.


--
-- Data for Name: audit_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.audit_events (id, actor_id, actor_ip, action, target_kind, target_id, repo_id, org_id, data, created_at) FROM stdin;
01a2d253-a69a-7775-b8d7-53a430f39a26	\N	\N	user.create	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	{"admin": false, "username": "alice"}	2027-01-01 17:37:07.227784+00
01a2d253-a6df-7268-87fc-e2e20405a6ff	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	login.success	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	{}	2027-01-01 17:37:07.296953+00
01a2d253-a71b-7061-ba4b-c054abd3713e	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.create	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"name": "alice/demo", "visibility": "private"}	2027-01-01 17:37:07.356796+00
01a2d253-a752-70ac-af9f-afd7834d97f1	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	login.success	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	{}	2027-01-01 17:37:07.410805+00
01a2d253-a762-7602-84ed-239f43b1e4c9	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	token.create	token	01a2d253-a760-764d-9d76-3bd6ddd74c36	\N	\N	{"name": "tests", "user": "01a2d253-a696-75f2-8116-0bee788f1618", "scopes": ["repo:write", "user:read"], "expires_at": 1801417027}	2027-01-01 17:37:07.427368+00
01a2d253-a816-736e-9d69-b4b8e1adf24d	\N	\N	user.create	user	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	\N	{"admin": false, "username": "bob"}	2027-01-01 17:37:07.607612+00
01a2d253-a8cd-73a4-9fdc-9344016c7f59	\N	\N	user.create	user	01a2d253-a8ca-75db-9833-049b94ba1958	\N	\N	{"admin": true, "username": "root-admin"}	2027-01-01 17:37:07.791175+00
01a2d253-a9cf-73b4-b02c-57f043481dce	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	login.success	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	{}	2027-01-01 17:37:08.047558+00
01a2d253-a9de-7727-a55f-d7ce0f4e353a	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	org.create	organization	01a2d253-a9dc-7593-a20d-4b58d2412da5	\N	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"name": "acme"}	2027-01-01 17:37:08.06304+00
01a2d253-a9f0-7379-af50-5c1d2e26a4bf	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	org.member.set	organization	01a2d253-a9dc-7593-a20d-4b58d2412da5	\N	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"role": "member", "username": "bob"}	2027-01-01 17:37:08.080854+00
01a2d253-aa22-7634-93fb-0880a75fc5a9	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.create	repository	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"name": "acme/tools", "visibility": "public"}	2027-01-01 17:37:08.13057+00
01a2d253-aa41-77e2-a85a-ce7692fdab7a	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.collaborator.set	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"role": "write", "username": "bob"}	2027-01-01 17:37:08.161442+00
01a2d253-aa6f-708c-ab51-1327a9d01457	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.create	repository	01a2d253-aa4e-7471-857b-bd8b2b4279d6	01a2d253-aa4e-7471-857b-bd8b2b4279d6	\N	{"name": "alice/renamed", "visibility": "private"}	2027-01-01 17:37:08.207476+00
01a2d253-aa8e-7355-93c7-526d622c384b	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.rename	repository	01a2d253-aa4e-7471-857b-bd8b2b4279d6	01a2d253-aa4e-7471-857b-bd8b2b4279d6	\N	{"to": "new-name", "from": "renamed"}	2027-01-01 17:37:08.238336+00
01a2d253-aab9-7615-a111-5630c9a2a698	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	login.success	user	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	\N	{}	2027-01-01 17:37:08.282047+00
01a2d253-aac4-7798-9c79-063e4f54fa04	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	ssh_key.add	ssh_key	01a2d253-aac3-77d3-aab8-1a7755e03f44	\N	\N	{"title": "test key", "fingerprint": "SHA256:iYmjdpjY3SbBg+JxKCG+0YiHjqHzj2lvtlmgct+SVAQ"}	2027-01-01 17:37:08.293177+00
01a2d253-aae9-71b0-a01e-3060515247bc	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	login.success	user	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	\N	{}	2027-01-01 17:37:08.330158+00
01a2d253-aaf4-7222-a432-96b09cf4ed80	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	token.create	token	01a2d253-aaf3-7347-b0b2-4e6eb76818ac	\N	\N	{"name": "ci", "user": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "scopes": ["repo:read"], "expires_at": 1801417028}	2027-01-01 17:37:08.340559+00
01a2d253-ab1f-77fd-9c84-5fddfa33fa55	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.create	repository	01a2d253-ab00-70e4-9d64-60fae9c000c8	01a2d253-ab00-70e4-9d64-60fae9c000c8	\N	{"name": "alice/inside", "visibility": "internal"}	2027-01-01 17:37:08.383954+00
01a2d253-ab2e-71d3-9241-e72645b965bd	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	team.create	organization	01a2d253-a9dc-7593-a20d-4b58d2412da5	\N	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"team": "core"}	2027-01-01 17:37:08.398958+00
01a2d253-ab44-75d2-a8fc-f23d34bb19df	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	team.member.add	organization	01a2d253-a9dc-7593-a20d-4b58d2412da5	\N	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"team": "core", "username": "bob"}	2027-01-01 17:37:08.421093+00
01a2d253-ab66-763b-91f0-df680331b87b	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.team.set	repository	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"role": "write", "team": "core"}	2027-01-01 17:37:08.454714+00
01a2d253-ab8a-771e-913a-4ad4750cc94b	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	protection.set	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"tiers": [], "pattern": "main", "push_role": "maintain", "fact_rules": [], "require_mr": false, "class_rules": [], "proposed_tier": null, "block_deletion": false, "require_owners": false, "owners_override": null, "block_force_push": true, "status_reporters": {}, "merge_queue_batch": null, "merge_queue_lanes": false, "single_maintainer": false, "status_applies_to": {}, "status_skipped_ok": [], "require_up_to_date": false, "required_approvals": 1, "bot_merge_allowlist": [], "merge_queue_minutes": null, "merge_queue_targets": null, "statuses_on_head_ok": false, "require_viewed_files": false, "ready_waits_for_checks": false, "bots_count_as_approvers": false, "dismiss_stale_approvals": false, "require_resolved_threads": false, "required_status_contexts": [], "dismiss_approvals_on_new_revision": false}	2027-01-01 17:37:08.491332+00
01a2d253-ab98-737e-8435-0c58218a1a4e	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	token.create	token	01a2d253-ab97-7101-8385-ed7936e3dec3	\N	\N	{"name": "fixture", "user": "01a2d253-a696-75f2-8116-0bee788f1618", "scopes": ["repo:read", "issues:write"], "expires_at": 1801417028}	2027-01-01 17:37:08.504898+00
01a2d253-ac66-740d-9ce3-9c770b9aa2ff	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	token.create	token	01a2d253-ac64-727a-82fa-85fea0c776b4	\N	\N	{"name": "fixture-0.3", "user": "01a2d253-a696-75f2-8116-0bee788f1618", "scopes": ["repo:write", "mrs:write", "statuses:write", "user:write"], "expires_at": 1801417028}	2027-01-01 17:37:08.710319+00
01a2d253-ac72-777b-b4e4-e0b0086562ff	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	token.create	token	01a2d253-ac71-74b2-bb0c-b169f614d40c	\N	\N	{"name": "fixture-0.3", "user": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "scopes": ["repo:write", "mrs:write"], "expires_at": 1801417028}	2027-01-01 17:37:08.723045+00
01a2d253-adb9-76a7-8215-4e7fd3686f35	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	mr.create	merge_request	01a2d253-ad69-7273-a8e9-f59424ad8054	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"number": 3, "source_repo": null}	2027-01-01 17:37:09.050056+00
01a2d253-ae26-7282-a07e-b9c30ccbfd05	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	mr.create	merge_request	01a2d253-ade5-722c-8986-5e574b8895c7	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"number": 4, "source_repo": null}	2027-01-01 17:37:09.159313+00
01a2d253-aef7-73d0-9326-0b52dbd69379	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	mr.merge	merge_request	01a2d253-ad69-7273-a8e9-f59424ad8054	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"oid": "28ebb0f67bde0c97ed275404342b26926a41436d", "number": 3, "strategy": "merge-commit"}	2027-01-01 17:37:09.368084+00
01a2d253-afc9-752b-a8a9-c834cc38ad04	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	repo.create	repository	01a2d253-afa9-771d-b0d3-ab589b30e18b	01a2d253-afa9-771d-b0d3-ab589b30e18b	\N	{"name": "bob/tools", "visibility": "public"}	2027-01-01 17:37:09.577594+00
01a2d253-afca-711e-9303-dc29683d4da0	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	repo.fork	repository	01a2d253-afa9-771d-b0d3-ab589b30e18b	01a2d253-afa9-771d-b0d3-ab589b30e18b	\N	{"parent": "acme/tools", "default_branch_only": false}	2027-01-01 17:37:09.578997+00
01a2d253-afd8-77ff-a474-98b86c4e70b8	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	webhook.create	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"url": "http://127.0.0.1:9/hook", "events": ["push", "merge_request"], "payload": "full", "webhook": "01a2d253-afd5-735f-851d-8d42716ae210"}	2027-01-01 17:37:09.592784+00
01a2d253-afe6-704e-803a-05fe54155e86	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	deploy_key.add	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"key": "01a2d253-afe4-752e-9b9d-f6c658e88bd8", "title": "deploy", "can_push": false, "fingerprint": "SHA256:16ff+/1a5mPhz/01pxiPPmIJmv1LFuK7xC8Cr7ycxiY"}	2027-01-01 17:37:09.606365+00
01a2d253-afee-7137-8a01-87928276a176	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.sensitive_paths	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"paths": ["deploy/**"]}	2027-01-01 17:37:09.615142+00
01a2d253-affa-73a0-a7c1-56847f81caf4	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	bot.create	user	01a2d253-aff5-7007-a7b7-1015d6564e14	\N	\N	{"name": "acme-ci", "owner": "acme"}	2027-01-01 17:37:09.626528+00
01a2d253-b02b-7039-83c6-c8608b7d0b3b	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	token.create	token	01a2d253-b02a-752e-bc82-e19824a4bb79	\N	\N	{"name": "ci", "user": "01a2d253-aff5-7007-a7b7-1015d6564e14", "scopes": ["repo:read"], "expires_at": 1801417029}	2027-01-01 17:37:09.675914+00
01a2d253-b047-7140-9033-8fa2d9e02739	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	tag_rule.set	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"teams": [], "pattern": "v*", "change_role": "nobody", "create_role": "write"}	2027-01-01 17:37:09.70424+00
01a2d253-b076-774f-ab27-4d3d578926d2	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	context.create	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"record": "01a2d253-b070-77a0-8e76-fb15b6c3cd0b", "binding": "none"}	2027-01-01 17:37:09.751273+00
01a2d253-b111-709a-8612-16fe92174137	\N	\N	bot.create	user	01a2d253-b10e-71ab-badd-a025c845497f	\N	\N	{"name": "demo-agent", "owner": "alice"}	2027-01-01 17:37:09.907124+00
01a2d253-b115-7107-819e-fc156cb9ca87	\N	\N	token.create	token	01a2d253-b114-702f-9b39-30dcb7720f26	\N	\N	{"name": "created by slath admin create-bot", "user": "01a2d253-b10e-71ab-badd-a025c845497f", "scopes": ["repo:read"], "expires_at": 1801417029}	2027-01-01 17:37:09.909997+00
01a2d253-b1a3-7150-900b-955eb51983b0	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	token.create	token	01a2d253-b1a2-742b-bfb0-1fba8550fddb	\N	\N	{"name": "fixture-0.5", "user": "01a2d253-a696-75f2-8116-0bee788f1618", "scopes": ["repo:write", "mrs:write", "statuses:write", "user:write", "reports:write"], "expires_at": 1801417030}	2027-01-01 17:37:10.052191+00
01a2d253-b5e6-71ab-9368-ae4a605e2b8a	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	protection.set	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"tiers": [], "pattern": "main", "push_role": "write", "fact_rules": [], "require_mr": false, "class_rules": [], "proposed_tier": null, "block_deletion": true, "require_owners": false, "owners_override": null, "block_force_push": true, "status_reporters": {}, "merge_queue_batch": null, "merge_queue_lanes": false, "single_maintainer": false, "status_applies_to": {}, "status_skipped_ok": [], "require_up_to_date": false, "required_approvals": 0, "bot_merge_allowlist": [], "merge_queue_minutes": 60, "merge_queue_targets": null, "statuses_on_head_ok": true, "require_viewed_files": false, "ready_waits_for_checks": true, "bots_count_as_approvers": false, "dismiss_stale_approvals": true, "require_resolved_threads": false, "required_status_contexts": ["ci"], "dismiss_approvals_on_new_revision": false}	2027-01-01 17:37:11.142719+00
01a2d253-b120-75e2-82a4-af58a1b55687	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.collaborator.set	repository	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"role": "write", "username": "demo-agent"}	2027-01-01 17:37:09.920839+00
01a2d253-b198-71fb-aa18-ce502c9be03e	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.create	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"name": "acme/pipeline", "visibility": "public"}	2027-01-01 17:37:10.041002+00
01a2d253-b4d3-7784-ae34-e7326e51f725	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	release.published	release	01a2d253-b4a7-72ca-82dc-7001e09cfb4a	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"run": null, "tag": "v1.0", "files": [{"name": "app.txt", "sha256": "66e93a7c5a2576c34833f10761ca00fadbd40b36eff79f1e0969652f607b0b43"}], "commit": "4ad0b1879fc1f52db9dae710511b559ae0e431e7"}	2027-01-01 17:37:10.86736+00
01a2d253-b5d8-77b2-8eb3-f1926df5bb05	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	block.add	user	01a2d253-b5c1-74b2-823c-949162f49e49	\N	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"username": "mallory"}	2027-01-01 17:37:11.129278+00
01a2d253-b5f5-7081-bcd9-841e818d909d	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	repo.collaborator.set	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"role": "write", "username": "bob"}	2027-01-01 17:37:11.157936+00
01a2d253-b132-77a6-95cd-f79c34d3db27	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	work_order.create	work_order	01a2d253-b12f-7694-9f3e-7cbdf2bdf8ef	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	{"bot": "demo-agent", "number": 1}	2027-01-01 17:37:09.938373+00
01a2d253-b166-71b0-bf13-9ad2bfea2d4b	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	login.success	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	{}	2027-01-01 17:37:09.991138+00
01a2d253-b1b6-749f-aa35-f1860d43b9fc	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	ci.secret_set	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"name": "DEPLOY_KEY"}	2027-01-01 17:37:10.070379+00
01a2d253-b1c2-7537-b1fa-28aee3b389bb	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	ci.variable_set	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"name": "PLACE"}	2027-01-01 17:37:10.082694+00
01a2d253-b1cf-703f-b97b-bd295a4323f9	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	runner.token_create	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{}	2027-01-01 17:37:10.095711+00
01a2d253-b4e0-7618-93ac-ea7897636094	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	reports.enabled	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{}	2027-01-01 17:37:10.880438+00
01a2d253-b511-720d-9278-52c78d442ec5	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	report.person_added	report	01a2d253-b4ed-71e2-8438-81b9d73fac9f	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"user": "01a2d253-a812-7362-b529-1f5bd7e1ed3a"}	2027-01-01 17:37:10.930241+00
01a2d253-b634-7374-976c-cb1e4849f124	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	token.create	token	01a2d253-b632-772d-9af7-c1bf7e127b28	\N	\N	{"name": "fixture-0.5", "user": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "scopes": ["repo:write", "mrs:write"], "expires_at": 1801417031}	2027-01-01 17:37:11.220534+00
01a2d253-b701-77c5-9d9f-57110bc5bd7d	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	mr.create	merge_request	01a2d253-b6b7-7180-bfc3-892ed5b92cea	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"number": 1, "source_repo": null}	2027-01-01 17:37:11.425745+00
01a2d253-b1db-732e-be46-d26361aa54cc	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	runner.register	repository	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"mode": "container", "name": "build-1", "runner": "01a2d253-b1d9-77d7-9fd6-8e5ca828809f"}	2027-01-01 17:37:10.107764+00
01a2d253-b5c5-729f-a9db-32a173690dd2	\N	\N	user.create	user	01a2d253-b5c1-74b2-823c-949162f49e49	\N	\N	{"admin": false, "username": "mallory"}	2027-01-01 17:37:11.110926+00
01a2d253-b628-7286-9864-c5e0b6e0202f	01a2d253-a812-7362-b529-1f5bd7e1ed3a	127.0.0.1	login.success	user	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	\N	{}	2027-01-01 17:37:11.208514+00
01a2d253-b784-71e9-9736-62979d7cea49	01a2d253-a696-75f2-8116-0bee788f1618	127.0.0.1	mr.queue	merge_request	01a2d253-b6b7-7180-bfc3-892ed5b92cea	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b58d2412da5	{"number": 1, "head_oid": "5b0b19cc9424ba28692be933b7d09d8f480d422d", "strategy": "merge-commit", "upto_change": null}	2027-01-01 17:37:11.556838+00
\.


--
-- Data for Name: background_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.background_migrations (name, introduced_in, state, cursor, processed, total_estimate, last_error, started_at, finished_at, updated_at) FROM stdin;
repo_config_v2	0.2.0	done	\N	0	0	\N	2027-01-01 17:37:07.087947+00	2027-01-01 17:37:07.087947+00	2027-01-01 17:37:07.087947+00
mr_revision_dirs	0.4.0	done	\N	0	0	\N	2027-01-01 17:37:07.091607+00	2027-01-01 17:37:07.091607+00	2027-01-01 17:37:07.091607+00
mr_only_rebased	0.4.1	done	\N	0	0	\N	2027-01-01 17:37:07.095019+00	2027-01-01 17:37:07.198724+00	2027-01-01 17:37:07.198724+00
\.


--
-- Data for Name: blobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.blobs (sha256, size_bytes, refcount, unreferenced_since, created_at) FROM stdin;
0a192b0ecb0adcd94734748e80718c26e3a8cb88d1b5a13cdf2a811234777e5e	68	1	\N	2027-01-01 17:37:09.745556+00
66e93a7c5a2576c34833f10761ca00fadbd40b36eff79f1e0969652f607b0b43	6	1	\N	2027-01-01 17:37:10.841743+00
\.


--
-- Data for Name: blocks; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.blocks (namespace_id, user_id, blocked_by, note, created_at) FROM stdin;
01a2d253-a9dc-7593-a20d-4b57a3b465fe	01a2d253-b5c1-74b2-823c-949162f49e49	01a2d253-a696-75f2-8116-0bee788f1618		2027-01-01 17:37:11.127614+00
\.


--
-- Data for Name: bot_commits; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.bot_commits (network_id, oid, bot_id, created_at, order_id, written_by_slath) FROM stdin;
\.


--
-- Data for Name: bot_freezes; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.bot_freezes (org_id, frozen_by, frozen_at) FROM stdin;
\.


--
-- Data for Name: bot_workflows; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.bot_workflows (id, bot_id, repo_id, path, created_at, last_used_at) FROM stdin;
\.


--
-- Data for Name: branch_protections; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.branch_protections (id, repo_id, pattern, block_force_push, block_deletion, require_mr, required_approvals, required_status_contexts, push_role, dismiss_stale_approvals, statuses_on_head_ok, require_resolved_threads, bots_count_as_approvers, bot_merge_allowlist, require_up_to_date, created_at, status_reporters, dismiss_approvals_on_new_revision, ready_waits_for_checks, single_maintainer, fact_rules, require_viewed_files, class_rules, tiers, require_owners, owners_override, status_applies_to, status_skipped_ok, merge_queue_minutes, proposed_tier, merge_queue_lanes, merge_queue_targets, merge_queue_batch) FROM stdin;
01a2d253-ab88-73f1-a2ee-def0e00bb1ab	01a2d253-a6f4-74b8-b54b-2be50465dbbe	main	t	f	f	1	{}	maintain	f	f	f	f	{}	f	2027-01-01 17:37:08.489192+00	{}	f	f	f	{}	f	[]	[]	f	\N	{}	{}	\N	\N	f	\N	\N
01a2d253-b5e4-75d2-b036-5f6ef2604a23	01a2d253-b175-7481-92e2-5390f58448a2	main	t	t	f	0	{ci}	write	t	t	f	f	{}	f	2027-01-01 17:37:11.141256+00	{}	f	t	f	{}	f	[]	[]	f	\N	{}	{}	60	\N	f	\N	\N
\.


--
-- Data for Name: change_briefs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.change_briefs (id, mr_id, change_id, commit_oid, author_id, origin, schema, created_at, items, revision_seq) FROM stdin;
01a2d253-b053-737f-981b-6ed540d5ec2b	01a2d253-ade5-722c-8986-5e574b8895c7	01a2d253-ae0c-73e3-81e7-e0679f665968	ffea95b2024ccbb2de44389908dcb548852bb4dc	01a2d253-a696-75f2-8116-0bee788f1618	writer	slath-brief/2	2027-01-01 17:37:09.716411+00	[{"kind": "motivation", "text": "The tests count to three."}]	\N
01a2d253-b05d-734e-a32a-de61c1d519ea	01a2d253-ade5-722c-8986-5e574b8895c7	\N	ffea95b2024ccbb2de44389908dcb548852bb4dc	01a2d253-a696-75f2-8116-0bee788f1618	writer	slath-brief/2	2027-01-01 17:37:09.726438+00	[{"kind": "motivation", "text": "The tests count to three."}]	1
\.


--
-- Data for Name: ci_artifacts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_artifacts (id, repo_id, run_id, job_id, name, file, sha256, size_bytes, preview_sha256, preview_width, preview_height, created_at, expires_at, replaced_in) FROM stdin;
01a2d253-b2c1-75a0-9185-cdeab66a9d6d	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b26a-73fc-bfed-38cd02816b7e	01a2d253-b273-71de-9028-a4a94c660552	app	\N	2ca9aca6b7f9b320c10d4300c9d59871fd90abec91a3326622462e33fd2880bb	9	\N	\N	\N	2027-01-01 17:37:10.333265+00	2027-01-31 17:37:10.333265+00	\N
01a2d253-b3d1-7706-985d-57589f8548aa	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b39e-7275-8af6-343401891857	01a2d253-b3a2-7242-8c01-47cb0dae8e24	app	\N	2ca9aca6b7f9b320c10d4300c9d59871fd90abec91a3326622462e33fd2880bb	9	\N	\N	\N	2027-01-01 17:37:10.605164+00	2027-01-31 17:37:10.605164+00	\N
\.


--
-- Data for Name: ci_caches; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_caches (id, repo_id, trust, ref, key, version, sha256, size_bytes, created_at, used_at) FROM stdin;
\.


--
-- Data for Name: ci_identities; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_identities (id, job_id, audience, created_at) FROM stdin;
\.


--
-- Data for Name: ci_identity_keys; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_identity_keys (id, public_key, value_enc, key_id, created_at) FROM stdin;
\.


--
-- Data for Name: ci_jobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_jobs (id, run_id, key, repo_id, trust, "position", name, context, labels, payload, matrix, strategy, continue_on_error, timeout_minutes, concurrency_group, state, steps, outputs, queued_at, started_at, finished_at, reported, cancel_requested_at, cancel_in_progress, attempt, task_id, runner_id, token_hash, last_report_at, log_rows, log_size, message, token_scopes, step_names, run_attempt, replaced_in, is_isolated, work_order_id, wants_identity, identity_token_hash, needs_containers) FROM stdin;
01a2d253-b273-71de-9028-a4a94c660552	01a2d253-b26a-73fc-bfed-38cd02816b7e	build	01a2d253-b175-7481-92e2-5390f58448a2	trusted	0	build	ci/Checks/build	{linux}	{"id": "build", "env": [], "name": "build", "steps": [{"id": null, "env": [], "name": "Build", "action": {"run": {"shell": null, "script": "make", "working_directory": null}}, "condition": null, "timeout_minutes": null, "continue_on_error": null}], "outputs": [], "services": [], "container": null}	\N	{"fail-fast": true, "job-index": 0, "job-total": 1, "max-parallel": 1}	f	360	\N	success	[{"finished": {"outcome": "success", "took_ms": 800, "started_ms": 0}}]	{}	2027-01-01 17:37:10.25013+00	2027-01-01 17:37:10.314114+00	2027-01-01 17:37:10.347128+00	success	\N	f	1	01a2d253-b2a2-7692-b7fe-7d74a33f8080	01a2d253-b1d9-77d7-9fd6-8e5ca828809f	\N	2027-01-01 17:37:10.347128+00	1	9	\N	{repo:read,statuses:write}	{Build}	1	\N	f	\N	f	\N	f
01a2d253-b2da-7464-93a2-a75a3c305a37	01a2d253-b26a-73fc-bfed-38cd02816b7e	test	01a2d253-b175-7481-92e2-5390f58448a2	trusted	0	test	ci/Checks/test	{linux}	{"id": "test", "env": [], "name": "test", "steps": [{"id": null, "env": [], "name": "Test", "action": {"run": {"shell": null, "script": "make test", "working_directory": null}}, "condition": null, "timeout_minutes": null, "continue_on_error": null}], "outputs": [], "services": [], "container": null}	\N	{"fail-fast": true, "job-index": 0, "job-total": 1, "max-parallel": 1}	f	360	\N	success	[{"finished": {"outcome": "success", "took_ms": 400, "started_ms": 0}}]	{}	2027-01-01 17:37:10.357453+00	2027-01-01 17:37:10.407047+00	2027-01-01 17:37:10.422204+00	success	\N	f	1	01a2d253-b301-71c4-9468-4a72e1e91890	01a2d253-b1d9-77d7-9fd6-8e5ca828809f	\N	2027-01-01 17:37:10.422204+00	1	7	\N	{repo:read,statuses:write}	{Test}	1	\N	f	\N	f	\N	f
01a2d253-b3a2-7242-8c01-47cb0dae8e24	01a2d253-b39e-7275-8af6-343401891857	build	01a2d253-b175-7481-92e2-5390f58448a2	trusted	0	build	ci/Checks/build	{linux}	{"id": "build", "env": [], "name": "build", "steps": [{"id": null, "env": [], "name": "Build", "action": {"run": {"shell": null, "script": "make", "working_directory": null}}, "condition": null, "timeout_minutes": null, "continue_on_error": null}], "outputs": [], "services": [], "container": null}	\N	{"fail-fast": true, "job-index": 0, "job-total": 1, "max-parallel": 1}	f	360	\N	success	[{"finished": {"outcome": "success", "took_ms": 800, "started_ms": 0}}]	{}	2027-01-01 17:37:10.557999+00	2027-01-01 17:37:10.592176+00	2027-01-01 17:37:10.61868+00	success	\N	f	1	01a2d253-b3bb-73b8-920e-5e61e1a9d047	01a2d253-b1d9-77d7-9fd6-8e5ca828809f	\N	2027-01-01 17:37:10.61868+00	1	9	\N	{repo:read,statuses:write}	{Build}	1	\N	f	\N	f	\N	f
01a2d253-b3e9-71b0-ad2e-a50a63a95772	01a2d253-b39e-7275-8af6-343401891857	test	01a2d253-b175-7481-92e2-5390f58448a2	trusted	0	test	ci/Checks/test	{linux}	{"id": "test", "env": [], "name": "test", "steps": [{"id": null, "env": [], "name": "Test", "action": {"run": {"shell": null, "script": "make test", "working_directory": null}}, "condition": null, "timeout_minutes": null, "continue_on_error": null}], "outputs": [], "services": [], "container": null}	\N	{"fail-fast": true, "job-index": 0, "job-total": 1, "max-parallel": 1}	f	360	\N	failure	[{"finished": {"outcome": "failure", "took_ms": 400, "started_ms": 0}}]	{}	2027-01-01 17:37:10.62702+00	2027-01-01 17:37:10.698401+00	2027-01-01 17:37:10.710148+00	failure	\N	f	1	01a2d253-b425-7639-8034-5ae4df0a9f82	01a2d253-b1d9-77d7-9fd6-8e5ca828809f	\N	2027-01-01 17:37:10.710148+00	1	7	\N	{repo:read,statuses:write}	{Test}	1	\N	f	\N	f	\N	f
\.


--
-- Data for Name: ci_secret_repos; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_secret_repos (secret_id, repo_id) FROM stdin;
\.


--
-- Data for Name: ci_secrets; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_secrets (id, repo_id, org_id, name, value_enc, key_id, updated_at, all_repos) FROM stdin;
01a2d253-b1b1-7274-8928-7664564939e9	01a2d253-b175-7481-92e2-5390f58448a2	\N	DEPLOY_KEY	\\x015a7336002a2ac1ee615f66a30e4bf6d7171963ce41f5d129b07c7899d56f332bb4ed423b	ee43defb	2027-01-01 17:37:10.067311+00	f
\.


--
-- Data for Name: ci_variables; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_variables (id, repo_id, org_id, name, value, expose_to_external, updated_at) FROM stdin;
01a2d253-b1c0-73d5-af41-df51c401d378	01a2d253-b175-7481-92e2-5390f58448a2	\N	PLACE	here	f	2027-01-01 17:37:10.081472+00
\.


--
-- Data for Name: ci_vouches; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ci_vouches (mr_id, commit_oid, revision, user_id, created_at) FROM stdin;
\.


--
-- Data for Name: comments; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.comments (id, repo_id, subject_kind, subject_id, author_id, body, edited_at, deleted_at, hidden_at, created_at, origin) FROM stdin;
01a2d253-ac4f-70a1-84f8-67da87c15ca8	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a812-7362-b529-1f5bd7e1ed3a	On it, thanks @alice. See #2.	\N	\N	\N	2027-01-01 17:37:08.68835+00	writer
\.


--
-- Data for Name: commit_statuses; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.commit_statuses (id, repo_id, commit_oid, context, state, description, target_url, creator_kind, creator_id, created_at, origin, ci_event, ci_run, ci_job, after_failure, affected_targets) FROM stdin;
01a2d253-af94-73d8-b51e-c3ea7cd2e2f4	01a2d253-a6f4-74b8-b54b-2be50465dbbe	ffea95b2024ccbb2de44389908dcb548852bb4dc	ci/build	success	Build passed	\N	user	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.524297+00	writer	\N	\N	\N	f	\N
01a2d253-b279-73ff-975c-7790996a35bb	01a2d253-b175-7481-92e2-5390f58448a2	926e667c07f5db8703440362d079599a8f20d514	ci/Checks/build	pending	\N	\N	ci	\N	2027-01-01 17:37:10.266184+00	bot	push	1	build	f	\N
01a2d253-b2de-72bd-9d71-0e7534839fcb	01a2d253-b175-7481-92e2-5390f58448a2	926e667c07f5db8703440362d079599a8f20d514	ci/Checks/build	success	\N	\N	ci	\N	2027-01-01 17:37:10.366446+00	bot	push	1	build	f	\N
01a2d253-b2de-72bd-9d71-0e76296dc9d7	01a2d253-b175-7481-92e2-5390f58448a2	926e667c07f5db8703440362d079599a8f20d514	ci/Checks/test	pending	\N	\N	ci	\N	2027-01-01 17:37:10.366582+00	bot	push	1	test	f	\N
01a2d253-b327-7549-a223-eb0456706600	01a2d253-b175-7481-92e2-5390f58448a2	926e667c07f5db8703440362d079599a8f20d514	ci/Checks/test	success	\N	\N	ci	\N	2027-01-01 17:37:10.440572+00	bot	push	1	test	f	\N
01a2d253-b3a5-7213-9b99-d18d256bc075	01a2d253-b175-7481-92e2-5390f58448a2	4ad0b1879fc1f52db9dae710511b559ae0e431e7	ci/Checks/build	pending	\N	\N	ci	\N	2027-01-01 17:37:10.565653+00	bot	push	2	build	f	\N
01a2d253-b3ef-776e-a6e8-54ba14295f33	01a2d253-b175-7481-92e2-5390f58448a2	4ad0b1879fc1f52db9dae710511b559ae0e431e7	ci/Checks/build	success	\N	\N	ci	\N	2027-01-01 17:37:10.640405+00	bot	push	2	build	f	\N
01a2d253-b3ef-776e-a6e8-54bb7199731d	01a2d253-b175-7481-92e2-5390f58448a2	4ad0b1879fc1f52db9dae710511b559ae0e431e7	ci/Checks/test	pending	\N	\N	ci	\N	2027-01-01 17:37:10.640576+00	bot	push	2	test	f	\N
01a2d253-b444-76d6-a814-a5eb2eef95e7	01a2d253-b175-7481-92e2-5390f58448a2	4ad0b1879fc1f52db9dae710511b559ae0e431e7	ci/Checks/test	failure	\N	\N	ci	\N	2027-01-01 17:37:10.725198+00	bot	push	2	test	f	\N
01a2d253-b72e-76fd-ad25-0ad9002ec447	01a2d253-b175-7481-92e2-5390f58448a2	5b0b19cc9424ba28692be933b7d09d8f480d422d	ci	success	\N	\N	user	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:11.470677+00	writer	\N	\N	\N	f	\N
\.


--
-- Data for Name: content_reports; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.content_reports (id, reporter_id, kind, target_id, author_id, title, body, path, reason, note, created_at, told_at, resolved_at, resolved_by) FROM stdin;
\.


--
-- Data for Name: context_records; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.context_records (id, repo_id, uploader_id, initiated_by, agent_name, agent_model, agent_tool, detail, requested_mr, requested_change, requested_commit, mr_id, change_id, binding_state, payload_sha256, payload_bytes, transcript_entries, payload_key_enc, key_id, created_at, deleted_at, deleted_by, deleted_by_retention, deleted_payload_sha256) FROM stdin;
01a2d253-b070-77a0-8e76-fb15b6c3cd0b	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	\N	coder	\N	\N	summary	\N	\N	\N	\N	\N	none	0a192b0ecb0adcd94734748e80718c26e3a8cb88d1b5a13cdf2a811234777e5e	68	0	\\x01de1052758963f248461206003f67e15b60d82af49468f09367d58fc6e7756212eef55692b6ce9ddbec275c4eddf6573719c25a87b414bd6c7112aeaa	ee43defb	2027-01-01 17:37:09.745556+00	\N	\N	f	\N
\.


--
-- Data for Name: email_verifications; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.email_verifications (token_hash, user_id, email, expires_at, used_at, created_at) FROM stdin;
\.


--
-- Data for Name: encryption_keys; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.encryption_keys (key_id, created_at, retired_at) FROM stdin;
ee43defb	2027-01-01 17:37:06.975592+00	\N
\.


--
-- Data for Name: git_refs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.git_refs (repo_id, name, oid, updated_at) FROM stdin;
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f746167732f72656c656173652f322e30	822b6c5fab6d985b4dbf8caccf6ca5db811ab916	2027-01-01 17:37:07.97819+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f746167732f747265652d746167	b952f8c74fe4b4f428492d75c1e227657be2bf48	2027-01-01 17:37:07.97819+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f746167732f76312e30	032aee9a437815204df8a21bbc7371dcec2bd0e3	2027-01-01 17:37:07.97819+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f746167732f76312e302d6c69676874	3f3ec41f7a4fefa97602911c0258528cc2ad3d25	2027-01-01 17:37:07.97819+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f746167732f76322e302d6d657461	e1e0b1fbb57d0584f431150d048088a9e1508dbe	2027-01-01 17:37:07.97819+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f68656164732f6669782d61	ffea95b2024ccbb2de44389908dcb548852bb4dc	2027-01-01 17:37:08.938297+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f68656164732f6d61696e	28ebb0f67bde0c97ed275404342b26926a41436d	2027-01-01 17:37:09.3476+00
01a2d253-b175-7481-92e2-5390f58448a2	\\x726566732f68656164732f6d61696e	4ad0b1879fc1f52db9dae710511b559ae0e431e7	2027-01-01 17:37:10.519116+00
01a2d253-b175-7481-92e2-5390f58448a2	\\x726566732f746167732f76312e30	4ad0b1879fc1f52db9dae710511b559ae0e431e7	2027-01-01 17:37:10.794618+00
01a2d253-b175-7481-92e2-5390f58448a2	\\x726566732f68656164732f7468726565	5b0b19cc9424ba28692be933b7d09d8f480d422d	2027-01-01 17:37:11.315308+00
\.


--
-- Data for Name: hidden_content; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.hidden_content (kind, target_id, user_id, content) FROM stdin;
\.


--
-- Data for Name: idempotency_keys; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.idempotency_keys (principal_id, key, method, path, request_sha256, status, response, created_at) FROM stdin;
\.


--
-- Data for Name: instance_logos; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.instance_logos (theme, blob_sha256, content_type, updated_by, updated_at) FROM stdin;
\.


--
-- Data for Name: instance_settings; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.instance_settings (key, value, updated_at) FROM stdin;
served_by_version	"0.5.0"	2027-01-01 17:37:07.033782+00
\.


--
-- Data for Name: instruction_lessons; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.instruction_lessons (mr_id, repo_id, thread_id, path, commit_oid, created_by, created_at) FROM stdin;
\.


--
-- Data for Name: invitations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.invitations (id, token_hash, created_by, email, note, expires_at, used_at, used_by, revoked_at, created_at) FROM stdin;
\.


--
-- Data for Name: issue_assignees; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.issue_assignees (issue_id, user_id) FROM stdin;
01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a812-7362-b529-1f5bd7e1ed3a
\.


--
-- Data for Name: issue_labels; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.issue_labels (issue_id, label_id) FROM stdin;
01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a6f8-726c-8a6c-909d9b64f635
01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a6fb-7787-a18a-a31806668515
\.


--
-- Data for Name: issues; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.issues (id, repo_id, number, author_id, title, body, state, state_reason, milestone_id, closed_at, created_at, updated_at, origin, project) FROM stdin;
01a2d253-abfd-7132-80ff-1a584c7c3246	01a2d253-a6f4-74b8-b54b-2be50465dbbe	2	01a2d253-a696-75f2-8116-0bee788f1618	Document the config file		closed	completed	\N	2027-01-01 17:37:08.623545+00	2027-01-01 17:37:08.604867+00	2027-01-01 17:37:08.623545+00	writer	\N
01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a6f4-74b8-b54b-2be50465dbbe	1	01a2d253-a696-75f2-8116-0bee788f1618	Crash when the config is empty	Steps:\n\n1. Start with an empty file.\n\n@bob, can you look?	open	\N	01a2d253-aba7-7791-9ab4-787717f62821	\N	2027-01-01 17:37:08.532005+00	2027-01-01 17:37:08.689689+00	writer	\N
\.


--
-- Data for Name: jobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.jobs (id, queue, kind, payload, dedupe_key, state, run_at, attempts, max_attempts, locked_by, locked_until, last_error, created_at, finished_at) FROM stdin;
4	default	workflow.trigger	{"update": 2, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:2	done	2027-01-01 17:37:08.006869+00	1	8	\N	\N	\N	2027-01-01 17:37:08.006869+00	2027-01-01 17:37:08.015045+00
1	default	ref.updated	{"push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	ref.updated:01a2d253-a98a-72c1-ab82-1112a8d1eb93	done	2027-01-01 17:37:07.97819+00	1	8	\N	\N	\N	2027-01-01 17:37:07.97819+00	2027-01-01 17:37:08.015948+00
2	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:0	done	2027-01-01 17:37:08.004431+00	1	8	\N	\N	\N	2027-01-01 17:37:08.004431+00	2027-01-01 17:37:08.016092+00
3	default	workflow.trigger	{"update": 1, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:1	done	2027-01-01 17:37:08.005776+00	1	8	\N	\N	\N	2027-01-01 17:37:08.005776+00	2027-01-01 17:37:08.016585+00
5	default	workflow.trigger	{"update": 3, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:3	done	2027-01-01 17:37:08.007744+00	1	8	\N	\N	\N	2027-01-01 17:37:08.007744+00	2027-01-01 17:37:08.02521+00
7	default	workflow.trigger	{"update": 5, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:5	done	2027-01-01 17:37:08.009555+00	1	8	\N	\N	\N	2027-01-01 17:37:08.009555+00	2027-01-01 17:37:08.026205+00
6	default	workflow.trigger	{"update": 4, "push_id": "01a2d253-a98a-72c1-ab82-1112a8d1eb93", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-a98a-72c1-ab82-1112a8d1eb93:4	done	2027-01-01 17:37:08.008538+00	1	8	\N	\N	\N	2027-01-01 17:37:08.008538+00	2027-01-01 17:37:08.028179+00
8	default	fork.access_review	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	fork.access_review:01a2d253-a6f4-74b8-b54b-2be50465dbbe:01a2d253-aa41-77e2-a85a-ce778939b955	done	2027-01-01 17:37:08.162275+00	1	8	\N	\N	\N	2027-01-01 17:37:08.162275+00	2027-01-01 17:37:08.167061+00
9	default	fork.access_review	{"repo_id": "01a2d253-aa01-7119-ad73-0a516409f3a6"}	fork.access_review:01a2d253-aa01-7119-ad73-0a516409f3a6:01a2d253-ab67-757f-b35f-4fe7c91c9e8d	done	2027-01-01 17:37:08.455327+00	1	8	\N	\N	\N	2027-01-01 17:37:08.455327+00	2027-01-01 17:37:08.460195+00
10	default	notify.fanout	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "assigned": [], "issue_id": "01a2d253-abb5-72a7-834b-e717386ba8d4", "comment_id": null}	notify.fanout:01a2d253-abba-74a4-90c7-99b67a8880ac	done	2027-01-01 17:37:08.539111+00	1	8	\N	\N	\N	2027-01-01 17:37:08.539111+00	2027-01-01 17:37:08.560961+00
11	default	notify.fanout	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "assigned", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "assigned": ["01a2d253-a812-7362-b529-1f5bd7e1ed3a"], "issue_id": "01a2d253-abb5-72a7-834b-e717386ba8d4", "comment_id": null}	notify.fanout:01a2d253-abe3-75eb-8448-7f6cedca84ff	done	2027-01-01 17:37:08.580521+00	1	8	\N	\N	\N	2027-01-01 17:37:08.580521+00	2027-01-01 17:37:08.598444+00
12	default	notify.fanout	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "assigned": [], "issue_id": "01a2d253-abfd-7132-80ff-1a584c7c3246", "comment_id": null}	notify.fanout:01a2d253-ac02-77b1-a58d-6c9fd71601ae	done	2027-01-01 17:37:08.610707+00	1	8	\N	\N	\N	2027-01-01 17:37:08.610707+00	2027-01-01 17:37:08.623877+00
13	default	notify.fanout	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "closed", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "assigned": [], "issue_id": "01a2d253-abfd-7132-80ff-1a584c7c3246", "comment_id": null}	notify.fanout:01a2d253-ac13-7589-b5f8-4d8766b9a01a	done	2027-01-01 17:37:08.62789+00	1	8	\N	\N	\N	2027-01-01 17:37:08.62789+00	2027-01-01 17:37:08.64143+00
14	default	notify.fanout	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "commented", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "assigned": [], "issue_id": "01a2d253-abb5-72a7-834b-e717386ba8d4", "comment_id": "01a2d253-ac4f-70a1-84f8-67da87c15ca8"}	notify.fanout:01a2d253-ac59-77da-8fd8-3b33de997ffe	done	2027-01-01 17:37:08.697412+00	1	8	\N	\N	\N	2027-01-01 17:37:08.697412+00	2027-01-01 17:37:08.722005+00
15	default	ref.updated	{"push_id": "01a2d253-acd5-7560-a5d4-d698daa16c4a", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	ref.updated:01a2d253-acd5-7560-a5d4-d698daa16c4a	done	2027-01-01 17:37:08.821888+00	1	8	\N	\N	\N	2027-01-01 17:37:08.821888+00	2027-01-01 17:37:08.847437+00
16	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-acd5-7560-a5d4-d698daa16c4a", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-acd5-7560-a5d4-d698daa16c4a:0	done	2027-01-01 17:37:08.838624+00	1	8	\N	\N	\N	2027-01-01 17:37:08.838624+00	2027-01-01 17:37:08.847352+00
18	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-ad4a-7170-8a13-063d4ca99168", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-ad4a-7170-8a13-063d4ca99168:0	done	2027-01-01 17:37:08.949543+00	1	8	\N	\N	\N	2027-01-01 17:37:08.949543+00	2027-01-01 17:37:08.95794+00
17	default	ref.updated	{"push_id": "01a2d253-ad4a-7170-8a13-063d4ca99168", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	ref.updated:01a2d253-ad4a-7170-8a13-063d4ca99168	done	2027-01-01 17:37:08.938297+00	1	8	\N	\N	\N	2027-01-01 17:37:08.938297+00	2027-01-01 17:37:08.957987+00
22	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "users": [], "item_id": null, "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": null}	notify.fanout:01a2d253-ae30-773a-9312-b5c049141989	done	2027-01-01 17:37:09.168725+00	1	8	\N	\N	\N	2027-01-01 17:37:09.168725+00	2027-01-01 17:37:09.185183+00
23	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ad69-7273-a8e9-f59424ad8054", "users": [], "item_id": "01a2d253-ae64-747c-9ea7-f974e363cfb9", "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "reviewed", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "revision": null}	notify.fanout:01a2d253-ae73-7444-97c8-245377ae246f	done	2027-01-01 17:37:09.235773+00	1	8	\N	\N	\N	2027-01-01 17:37:09.235773+00	2027-01-01 17:37:09.260912+00
27	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ad69-7273-a8e9-f59424ad8054", "users": [], "item_id": null, "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "merged", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": null}	notify.fanout:01a2d253-aef6-71b3-a153-45e68399d8c3	done	2027-01-01 17:37:09.366772+00	1	8	\N	\N	\N	2027-01-01 17:37:09.366772+00	2027-01-01 17:37:09.395573+00
28	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-aee3-7383-87f0-05377510b90f", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	workflow.trigger:01a2d253-aee3-7383-87f0-05377510b90f:0	done	2027-01-01 17:37:09.396128+00	1	8	\N	\N	\N	2027-01-01 17:37:09.396128+00	2027-01-01 17:37:09.408625+00
34	default	fork.access_review	{"repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	fork.access_review:01a2d253-a6f4-74b8-b54b-2be50465dbbe:01a2d253-b121-729f-8dd7-fccaf8d6e1f9	done	2027-01-01 17:37:09.921518+00	1	8	\N	\N	\N	2027-01-01 17:37:09.921518+00	2027-01-01 17:37:09.926651+00
20	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ad69-7273-a8e9-f59424ad8054", "users": [], "item_id": null, "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": null}	notify.fanout:01a2d253-adc3-70c0-9197-bcfd1058dce3	done	2027-01-01 17:37:09.060212+00	1	8	\N	\N	\N	2027-01-01 17:37:09.060212+00	2027-01-01 17:37:09.075171+00
25	default	ref.updated	{"push_id": "01a2d253-aeec-7610-bed2-5fec0cea4cf2", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	ref.updated:01a2d253-aeec-7610-bed2-5fec0cea4cf2	done	2027-01-01 17:37:09.356862+00	1	8	\N	\N	\N	2027-01-01 17:37:09.356862+00	2027-01-01 17:37:09.370279+00
26	default	workflow.trigger	{"at": "1798825029363716892", "key": "mr:01a2d253-ad69-7273-a8e9-f59424ad8054:1:closed:01a2d253-aef3-7042-b5df-5a26a7c4261a", "mr_id": "01a2d253-ad69-7273-a8e9-f59424ad8054", "activity": "closed", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": 1}	workflow.trigger:mr:01a2d253-ad69-7273-a8e9-f59424ad8054:1:closed:01a2d253-aef3-7042-b5df-5a26a7c4261a	done	2027-01-01 17:37:09.364019+00	1	8	\N	\N	\N	2027-01-01 17:37:09.364019+00	2027-01-01 17:37:09.375+00
29	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "users": [], "item_id": "01a2d253-af16-70d7-b9cd-84d5696b0f9d", "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "thread_comment", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "revision": null}	notify.fanout:01a2d253-af1d-7468-8dc0-229128e220e6	done	2027-01-01 17:37:09.406186+00	1	8	\N	\N	\N	2027-01-01 17:37:09.406186+00	2027-01-01 17:37:09.427393+00
33	default	repo.fork	{"repo_id": "01a2d253-afa9-771d-b0d3-ab589b30e18b"}	repo.fork:01a2d253-afa9-771d-b0d3-ab589b30e18b	done	2027-01-01 17:37:09.545882+00	1	8	\N	\N	\N	2027-01-01 17:37:09.545882+00	2027-01-01 17:37:09.630899+00
37	default	workflow.continue	{"run_id": "01a2d253-b26a-73fc-bfed-38cd02816b7e"}	\N	done	2027-01-01 17:37:10.347128+00	1	8	\N	\N	\N	2027-01-01 17:37:10.347128+00	2027-01-01 17:37:10.37167+00
38	default	workflow.continue	{"run_id": "01a2d253-b26a-73fc-bfed-38cd02816b7e"}	\N	done	2027-01-01 17:37:10.422204+00	1	8	\N	\N	\N	2027-01-01 17:37:10.422204+00	2027-01-01 17:37:10.44441+00
41	default	workflow.continue	{"run_id": "01a2d253-b39e-7275-8af6-343401891857"}	\N	done	2027-01-01 17:37:10.61868+00	1	8	\N	\N	\N	2027-01-01 17:37:10.61868+00	2027-01-01 17:37:10.645983+00
45	default	notify.fanout	{"kind": "report", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "report_id": "01a2d253-b4ed-71e2-8438-81b9d73fac9f"}	notify.fanout:01a2d253-b4f1-740d-a6bf-9e1a7b1cb5b9	done	2027-01-01 17:37:10.897335+00	1	8	\N	\N	\N	2027-01-01 17:37:10.897335+00	2027-01-01 17:37:10.907097+00
46	default	notify.fanout	{"kind": "report", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "report_id": "01a2d253-b4ed-71e2-8438-81b9d73fac9f"}	notify.fanout:01a2d253-b500-748e-afc8-40aa67fc627e	done	2027-01-01 17:37:10.913185+00	1	8	\N	\N	\N	2027-01-01 17:37:10.913185+00	2027-01-01 17:37:10.923309+00
48	default	fork.access_review	{"repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	fork.access_review:01a2d253-b175-7481-92e2-5390f58448a2:01a2d253-b5f6-7657-849f-dc9245f8be43	done	2027-01-01 17:37:11.158647+00	1	8	\N	\N	\N	2027-01-01 17:37:11.158647+00	2027-01-01 17:37:11.162169+00
19	default	workflow.trigger	{"at": "1798825029059327071", "key": "mr:01a2d253-ad69-7273-a8e9-f59424ad8054:1:opened:00000000-0000-0000-0000-000000000000", "mr_id": "01a2d253-ad69-7273-a8e9-f59424ad8054", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": 1}	workflow.trigger:mr:01a2d253-ad69-7273-a8e9-f59424ad8054:1:opened:00000000-0000-0000-0000-000000000000	done	2027-01-01 17:37:09.059579+00	1	8	\N	\N	\N	2027-01-01 17:37:09.059579+00	2027-01-01 17:37:09.072496+00
21	default	workflow.trigger	{"at": "1798825029167469089", "key": "mr:01a2d253-ade5-722c-8986-5e574b8895c7:1:opened:00000000-0000-0000-0000-000000000000", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "activity": "opened", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": 1}	workflow.trigger:mr:01a2d253-ade5-722c-8986-5e574b8895c7:1:opened:00000000-0000-0000-0000-000000000000	done	2027-01-01 17:37:09.167861+00	1	8	\N	\N	\N	2027-01-01 17:37:09.167861+00	2027-01-01 17:37:09.18016+00
24	default	ref.updated	{"push_id": "01a2d253-aee3-7383-87f0-05377510b90f", "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	ref.updated:01a2d253-aee3-7383-87f0-05377510b90f	done	2027-01-01 17:37:09.3476+00	1	8	\N	\N	\N	2027-01-01 17:37:09.3476+00	2027-01-01 17:37:09.400251+00
30	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "users": [], "item_id": "01a2d253-af38-7112-b6f1-416f10a6c60c", "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "thread_comment", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": null}	notify.fanout:01a2d253-af3e-718b-973b-4600581585be	done	2027-01-01 17:37:09.438861+00	1	8	\N	\N	\N	2027-01-01 17:37:09.438861+00	2027-01-01 17:37:09.461404+00
31	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "users": ["01a2d253-a812-7362-b529-1f5bd7e1ed3a"], "item_id": null, "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "review_requested", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "revision": null}	notify.fanout:01a2d253-af50-76e4-830e-dbe9ad424330	done	2027-01-01 17:37:09.456748+00	1	8	\N	\N	\N	2027-01-01 17:37:09.456748+00	2027-01-01 17:37:09.47095+00
32	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-ade5-722c-8986-5e574b8895c7", "users": [], "item_id": "01a2d253-af70-7503-9dfc-24cc6e98dbaa", "outcome": null, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe", "activity": "reviewed", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "revision": null}	notify.fanout:01a2d253-af7e-722a-be1d-d91fc244d9f8	done	2027-01-01 17:37:09.50279+00	1	8	\N	\N	\N	2027-01-01 17:37:09.50279+00	2027-01-01 17:37:09.52501+00
36	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-b240-708a-b3d0-543bce049a80", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	workflow.trigger:01a2d253-b240-708a-b3d0-543bce049a80:0	done	2027-01-01 17:37:10.227478+00	1	8	\N	\N	\N	2027-01-01 17:37:10.227478+00	2027-01-01 17:37:10.270946+00
40	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-b377-748d-a9e3-96362e4448ce", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	workflow.trigger:01a2d253-b377-748d-a9e3-96362e4448ce:0	done	2027-01-01 17:37:10.537392+00	1	8	\N	\N	\N	2027-01-01 17:37:10.537392+00	2027-01-01 17:37:10.57009+00
42	default	workflow.continue	{"run_id": "01a2d253-b39e-7275-8af6-343401891857"}	\N	done	2027-01-01 17:37:10.710148+00	1	8	\N	\N	\N	2027-01-01 17:37:10.710148+00	2027-01-01 17:37:10.727553+00
44	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-b48a-717e-8d04-ff2fe8e0a7a1", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	workflow.trigger:01a2d253-b48a-717e-8d04-ff2fe8e0a7a1:0	done	2027-01-01 17:37:10.802927+00	1	8	\N	\N	\N	2027-01-01 17:37:10.802927+00	2027-01-01 17:37:10.820259+00
51	default	workflow.trigger	{"at": "1798825031430601807", "key": "mr:01a2d253-b6b7-7180-bfc3-892ed5b92cea:1:opened:00000000-0000-0000-0000-000000000000", "mr_id": "01a2d253-b6b7-7180-bfc3-892ed5b92cea", "activity": "opened", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "revision": 1}	workflow.trigger:mr:01a2d253-b6b7-7180-bfc3-892ed5b92cea:1:opened:00000000-0000-0000-0000-000000000000	done	2027-01-01 17:37:11.430967+00	1	8	\N	\N	\N	2027-01-01 17:37:11.430967+00	2027-01-01 17:37:11.450948+00
54	default	workflow.trigger	{"at": "1798825031587119392", "people": ["01a2d253-a696-75f2-8116-0bee788f1618"], "candidate": "01a2d253-b7a1-778c-8a15-28ae6d0466e9"}	workflow.trigger:queue:01a2d253-b7a1-778c-8a15-28ae6d0466e9	done	2027-01-01 17:37:11.584196+00	1	8	\N	\N	\N	2027-01-01 17:37:11.584196+00	2027-01-01 17:37:11.601785+00
53	default	merge_queue.advance	{"branch": "main", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	\N	done	2027-01-01 17:37:11.557482+00	1	8	\N	\N	\N	2027-01-01 17:37:11.557482+00	2027-01-01 17:37:11.646919+00
35	default	ref.updated	{"push_id": "01a2d253-b240-708a-b3d0-543bce049a80", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	ref.updated:01a2d253-b240-708a-b3d0-543bce049a80	done	2027-01-01 17:37:10.20874+00	1	8	\N	\N	\N	2027-01-01 17:37:10.20874+00	2027-01-01 17:37:10.23519+00
39	default	ref.updated	{"push_id": "01a2d253-b377-748d-a9e3-96362e4448ce", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	ref.updated:01a2d253-b377-748d-a9e3-96362e4448ce	done	2027-01-01 17:37:10.519116+00	1	8	\N	\N	\N	2027-01-01 17:37:10.519116+00	2027-01-01 17:37:10.546068+00
43	default	ref.updated	{"push_id": "01a2d253-b48a-717e-8d04-ff2fe8e0a7a1", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	ref.updated:01a2d253-b48a-717e-8d04-ff2fe8e0a7a1	done	2027-01-01 17:37:10.794618+00	1	8	\N	\N	\N	2027-01-01 17:37:10.794618+00	2027-01-01 17:37:10.806365+00
47	default	notify.fanout	{"kind": "report", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2", "actor_id": "01a2d253-a696-75f2-8116-0bee788f1618", "report_id": "01a2d253-b4ed-71e2-8438-81b9d73fac9f"}	notify.fanout:01a2d253-b512-7597-ae42-df350975eb0c	done	2027-01-01 17:37:10.930838+00	1	8	\N	\N	\N	2027-01-01 17:37:10.930838+00	2027-01-01 17:37:10.944728+00
49	default	ref.updated	{"push_id": "01a2d253-b693-7775-908a-e9eee735369e", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	ref.updated:01a2d253-b693-7775-908a-e9eee735369e	done	2027-01-01 17:37:11.315308+00	1	8	\N	\N	\N	2027-01-01 17:37:11.315308+00	2027-01-01 17:37:11.335926+00
50	default	workflow.trigger	{"update": 0, "push_id": "01a2d253-b693-7775-908a-e9eee735369e", "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2"}	workflow.trigger:01a2d253-b693-7775-908a-e9eee735369e:0	done	2027-01-01 17:37:11.326835+00	1	8	\N	\N	\N	2027-01-01 17:37:11.326835+00	2027-01-01 17:37:11.347151+00
52	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a2d253-b6b7-7180-bfc3-892ed5b92cea", "users": [], "item_id": null, "outcome": null, "repo_id": "01a2d253-b175-7481-92e2-5390f58448a2", "activity": "opened", "actor_id": "01a2d253-a812-7362-b529-1f5bd7e1ed3a", "revision": null}	notify.fanout:01a2d253-b707-747f-b6c3-d8b135d7e52c	done	2027-01-01 17:37:11.431824+00	1	8	\N	\N	\N	2027-01-01 17:37:11.431824+00	2027-01-01 17:37:11.463516+00
\.


--
-- Data for Name: labels; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.labels (id, repo_id, name, color, description, created_at, origin) FROM stdin;
01a2d253-a6f8-726c-8a6c-909d9b64f635	01a2d253-a6f4-74b8-b54b-2be50465dbbe	bug	d73a4a	Something isn’t working	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fa-7066-8543-fba5f2379b8b	01a2d253-a6f4-74b8-b54b-2be50465dbbe	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fa-7066-8543-fba629ade56f	01a2d253-a6f4-74b8-b54b-2be50465dbbe	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fb-7787-a18a-a3172c51dd5f	01a2d253-a6f4-74b8-b54b-2be50465dbbe	question	d876e3	Needs more information	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fb-7787-a18a-a31806668515	01a2d253-a6f4-74b8-b54b-2be50465dbbe	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fc-75a3-aa8c-9e89cb2cfd39	01a2d253-a6f4-74b8-b54b-2be50465dbbe	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fc-75a3-aa8c-9e8afd8fa16e	01a2d253-a6f4-74b8-b54b-2be50465dbbe	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:07.316741+00	writer
01a2d253-a6fc-75a3-aa8c-9e8bb4eb9d37	01a2d253-a6f4-74b8-b54b-2be50465dbbe	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:07.316741+00	writer
01a2d253-aa05-7693-b9ca-7256a4d23f1c	01a2d253-aa01-7119-ad73-0a516409f3a6	bug	d73a4a	Something isn’t working	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa05-7693-b9ca-725786d17c77	01a2d253-aa01-7119-ad73-0a516409f3a6	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa06-7020-a878-b3482fd262c9	01a2d253-aa01-7119-ad73-0a516409f3a6	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa06-7020-a878-b349a8d03a8b	01a2d253-aa01-7119-ad73-0a516409f3a6	question	d876e3	Needs more information	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa06-7020-a878-b34a1acbc68f	01a2d253-aa01-7119-ad73-0a516409f3a6	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa06-7020-a878-b34b39de70ce	01a2d253-aa01-7119-ad73-0a516409f3a6	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa07-7018-b379-166cbf0d5d2f	01a2d253-aa01-7119-ad73-0a516409f3a6	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa07-7018-b379-166d91542c79	01a2d253-aa01-7119-ad73-0a516409f3a6	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:08.097884+00	writer
01a2d253-aa50-7362-80d9-128b9c894d48	01a2d253-aa4e-7471-857b-bd8b2b4279d6	bug	d73a4a	Something isn’t working	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa51-77ec-ad47-2a859b50824b	01a2d253-aa4e-7471-857b-bd8b2b4279d6	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa51-77ec-ad47-2a86501c1998	01a2d253-aa4e-7471-857b-bd8b2b4279d6	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa52-7054-89c3-2f91bbda6925	01a2d253-aa4e-7471-857b-bd8b2b4279d6	question	d876e3	Needs more information	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa52-7054-89c3-2f92b693e373	01a2d253-aa4e-7471-857b-bd8b2b4279d6	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa52-7054-89c3-2f93cc895032	01a2d253-aa4e-7471-857b-bd8b2b4279d6	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa53-744c-8efc-ae2c45539737	01a2d253-aa4e-7471-857b-bd8b2b4279d6	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:08.174862+00	writer
01a2d253-aa53-744c-8efc-ae2d480ae6d5	01a2d253-aa4e-7471-857b-bd8b2b4279d6	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:08.174862+00	writer
01a2d253-ab02-72ca-b9db-78ee407491e8	01a2d253-ab00-70e4-9d64-60fae9c000c8	bug	d73a4a	Something isn’t working	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab02-72ca-b9db-78efddbd492c	01a2d253-ab00-70e4-9d64-60fae9c000c8	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab03-74ea-be2e-aba48198df33	01a2d253-ab00-70e4-9d64-60fae9c000c8	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab03-74ea-be2e-aba550c5a3b6	01a2d253-ab00-70e4-9d64-60fae9c000c8	question	d876e3	Needs more information	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab03-74ea-be2e-aba66adaccc0	01a2d253-ab00-70e4-9d64-60fae9c000c8	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab04-763f-b7d6-4dfab95b6534	01a2d253-ab00-70e4-9d64-60fae9c000c8	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab04-763f-b7d6-4dfb18e66e71	01a2d253-ab00-70e4-9d64-60fae9c000c8	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:08.353124+00	writer
01a2d253-ab04-763f-b7d6-4dfccec964c8	01a2d253-ab00-70e4-9d64-60fae9c000c8	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:08.353124+00	writer
01a2d253-afaa-73a7-a3a0-241e51d15aa5	01a2d253-afa9-771d-b0d3-ab589b30e18b	bug	d73a4a	Something isn’t working	2027-01-01 17:37:09.545882+00	writer
01a2d253-afab-73f5-9bee-a67e2364c0db	01a2d253-afa9-771d-b0d3-ab589b30e18b	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:09.545882+00	writer
01a2d253-afab-73f5-9bee-a67f80cec9bc	01a2d253-afa9-771d-b0d3-ab589b30e18b	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:09.545882+00	writer
01a2d253-afab-73f5-9bee-a68052c02c1f	01a2d253-afa9-771d-b0d3-ab589b30e18b	question	d876e3	Needs more information	2027-01-01 17:37:09.545882+00	writer
01a2d253-afab-73f5-9bee-a681a5f23556	01a2d253-afa9-771d-b0d3-ab589b30e18b	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:09.545882+00	writer
01a2d253-afac-71f1-bd4d-0c1bb3e5dbae	01a2d253-afa9-771d-b0d3-ab589b30e18b	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:09.545882+00	writer
01a2d253-afac-71f1-bd4d-0c1c42a8302b	01a2d253-afa9-771d-b0d3-ab589b30e18b	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:09.545882+00	writer
01a2d253-afac-71f1-bd4d-0c1dfefd7692	01a2d253-afa9-771d-b0d3-ab589b30e18b	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:09.545882+00	writer
01a2d253-b178-76ae-9b0a-f203f58cb56d	01a2d253-b175-7481-92e2-5390f58448a2	bug	d73a4a	Something isn’t working	2027-01-01 17:37:10.005525+00	writer
01a2d253-b178-76ae-9b0a-f20492bde3ea	01a2d253-b175-7481-92e2-5390f58448a2	enhancement	a2eeef	A new feature or an improvement	2027-01-01 17:37:10.005525+00	writer
01a2d253-b179-776f-9dde-8b7f1c4f6578	01a2d253-b175-7481-92e2-5390f58448a2	documentation	0075ca	Changes to the documentation	2027-01-01 17:37:10.005525+00	writer
01a2d253-b179-776f-9dde-8b806292cb80	01a2d253-b175-7481-92e2-5390f58448a2	question	d876e3	Needs more information	2027-01-01 17:37:10.005525+00	writer
01a2d253-b17a-71ec-8439-ff29cda50539	01a2d253-b175-7481-92e2-5390f58448a2	good first issue	7057ff	Good for newcomers	2027-01-01 17:37:10.005525+00	writer
01a2d253-b17a-71ec-8439-ff2af6705cf0	01a2d253-b175-7481-92e2-5390f58448a2	help wanted	008672	Extra attention is welcome	2027-01-01 17:37:10.005525+00	writer
01a2d253-b17a-71ec-8439-ff2b3ccc38d8	01a2d253-b175-7481-92e2-5390f58448a2	duplicate	cfd3d7	This issue already exists	2027-01-01 17:37:10.005525+00	writer
01a2d253-b17b-775b-9eb4-d2d72442de0b	01a2d253-b175-7481-92e2-5390f58448a2	wontfix	ffffff	This will not be worked on	2027-01-01 17:37:10.005525+00	writer
\.


--
-- Data for Name: login_attempts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.login_attempts (key, window_start, count) FROM stdin;
account:alice	2027-01-01 17:30:00+00	0
account:bob	2027-01-01 17:30:00+00	0
ip:127.0.0.1	2027-01-01 17:30:00+00	0
\.


--
-- Data for Name: login_challenges; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.login_challenges (id_hash, user_id, purpose, first_factor, data, failures, expires_at, created_at) FROM stdin;
\.


--
-- Data for Name: merge_queue_candidates; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.merge_queue_candidates (id, repo_id, target_branch, mr_ids, head_oids, places, base_oid, commit_oid, built, created_at, outcome, reason, ended_at, target_oid, ahead, landed_oid, onto_oid) FROM stdin;
01a2d253-b7a1-778c-8a15-28ae6d0466e9	01a2d253-b175-7481-92e2-5390f58448a2	main	{01a2d253-b6b7-7180-bfc3-892ed5b92cea}	{5b0b19cc9424ba28692be933b7d09d8f480d422d}	{1}	4ad0b1879fc1f52db9dae710511b559ae0e431e7	202c20da20eb2551ad58844c8efce91fb631c626	[{"commit": "202c20da20eb2551ad58844c8efce91fb631c626"}]	2027-01-01 17:37:11.584196+00	\N	\N	\N	4ad0b1879fc1f52db9dae710511b559ae0e431e7	{}	\N	\N
\.


--
-- Data for Name: merge_queue_entries; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.merge_queue_entries (mr_id, repo_id, target_branch, place, added_by, added_at, head_oid, strategy, commit_message, delete_source, upto_change, waits_for, refused_on, folders, plan, part) FROM stdin;
01a2d253-b6b7-7180-bfc3-892ed5b92cea	01a2d253-b175-7481-92e2-5390f58448a2	main	1	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:11.552012+00	5b0b19cc9424ba28692be933b7d09d8f480d422d	merge-commit	\N	\N	\N	\N	\N	{""}	\N	\N
\.


--
-- Data for Name: merge_requests; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.merge_requests (id, repo_id, number, author_id, title, description, draft, target_branch, source_repo_id, source_ref, allow_maintainer_edits, state, milestone_id, auto_merge_strategy, auto_merge_by, auto_merge_set_at, delete_source_on_merge, merged_by, merged_at, merge_strategy, merged_oid, closed_at, created_at, updated_at, source_findings, attention, origin, accountable_id, accountable_how, accountable_offer_id, auto_merge_head_oid, hidden, close_reason) FROM stdin;
01a2d253-ad69-7273-a8e9-f59424ad8054	01a2d253-a6f4-74b8-b54b-2be50465dbbe	3	01a2d253-a696-75f2-8116-0bee788f1618	Add a README	Fixes #2.	f	main	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f68656164732f646f6373	t	merged	\N	\N	\N	\N	t	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.328256+00	merge-commit	28ebb0f67bde0c97ed275404342b26926a41436d	\N	2027-01-01 17:37:08.96854+00	2027-01-01 17:37:09.328256+00	\N	ready	writer	\N	\N	\N	\N	f	\N
01a2d253-ade5-722c-8986-5e574b8895c7	01a2d253-a6f4-74b8-b54b-2be50465dbbe	4	01a2d253-a696-75f2-8116-0bee788f1618	Count to three	Fixes #2.	f	main	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\\x726566732f68656164732f6669782d61	t	open	\N	\N	\N	\N	t	\N	\N	\N	\N	\N	2027-01-01 17:37:09.093265+00	2027-01-01 17:37:09.488291+00	\N	ready	writer	\N	\N	\N	\N	f	\N
01a2d253-b6b7-7180-bfc3-892ed5b92cea	01a2d253-b175-7481-92e2-5390f58448a2	1	01a2d253-a812-7362-b529-1f5bd7e1ed3a	Add three.txt		f	main	01a2d253-b175-7481-92e2-5390f58448a2	\\x726566732f68656164732f7468726565	t	open	\N	\N	\N	\N	t	\N	\N	\N	\N	\N	2027-01-01 17:37:11.350396+00	2027-01-01 17:37:11.378266+00	\N	ready	writer	\N	\N	\N	\N	f	\N
\.


--
-- Data for Name: milestones; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.milestones (id, repo_id, title, description, due_on, state, created_at, updated_at, origin) FROM stdin;
01a2d253-aba7-7791-9ab4-787717f62821	01a2d253-a6f4-74b8-b54b-2be50465dbbe	v1.0	\N	2027-01-31	open	2027-01-01 17:37:08.52014+00	2027-01-01 17:37:08.52014+00	writer
\.


--
-- Data for Name: mr_ai_disclosures; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_ai_disclosures (mr_id, code, tests, docs, review, tools, author_id, origin, updated_at) FROM stdin;
01a2d253-ade5-722c-8986-5e574b8895c7	assisted	none	none	none	an editor plugin	01a2d253-a696-75f2-8116-0bee788f1618	writer	2027-01-01 17:37:09.736808+00
\.


--
-- Data for Name: mr_assignees; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_assignees (mr_id, user_id) FROM stdin;
\.


--
-- Data for Name: mr_change_aliases; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_change_aliases (mr_id, kind, value, change_id, revision_seq, bound_by, created_at) FROM stdin;
01a2d253-ad69-7273-a8e9-f59424ad8054	jj	ypmqvlqsywrvmvokroxsznznsuptxqpl	01a2d253-ad96-7379-a99e-794a626aee61	1	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.000658+00
01a2d253-ade5-722c-8986-5e574b8895c7	jj	woxmmvpyyxpmwoyzqqynxxsovmmwwxvz	01a2d253-ae0c-73e3-81e7-e0679f665968	1	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.121802+00
01a2d253-b6b7-7180-bfc3-892ed5b92cea	jj	ovvxozyxkyoqzolmnnqsmvqtyvumxvxq	01a2d253-b6df-77c9-a567-e1416ef063ae	1	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:11.378266+00
\.


--
-- Data for Name: mr_change_versions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_change_versions (id, revision_id, change_id, "position", commit_oid, parent_oid, patch_id, state, reason, candidates, conflicted, only_rebased) FROM stdin;
01a2d253-ad99-70e3-8523-b31e4cbe2dbb	01a2d253-ad93-7380-b153-ebfddbce720e	01a2d253-ad96-7379-a99e-794a626aee61	0	0eea1710759465ae3030e4d1fd2b21c8e9729b58	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	6ad69f7b329fade4f3d645423ac425a02b578c53	new	\N	{}	f	f
01a2d253-ae0e-7382-8440-e7e9b64da179	01a2d253-ae0b-77b9-bc08-0ee61a3b7784	01a2d253-ae0c-73e3-81e7-e0679f665968	0	ffea95b2024ccbb2de44389908dcb548852bb4dc	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	5f674b0296a9b737bb50b33ea5a1fb66a0d5cf2a	new	\N	{}	f	f
01a2d253-b6e2-74c0-b86c-f42bca3b1975	01a2d253-b6dc-7206-9f9d-962b09528e7d	01a2d253-b6df-77c9-a567-e1416ef063ae	0	5b0b19cc9424ba28692be933b7d09d8f480d422d	4ad0b1879fc1f52db9dae710511b559ae0e431e7	c7378bcabaaa9b9757bcfe8c0e159662eeb0dadd	new	\N	{}	f	f
\.


--
-- Data for Name: mr_changes; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_changes (id, mr_id, display_id, state, created_at) FROM stdin;
01a2d253-ae0c-73e3-81e7-e0679f665968	01a2d253-ade5-722c-8986-5e574b8895c7	woxmmvpyyxpmwoyzqqynxxsovmmwwxvz	active	2027-01-01 17:37:09.121802+00
01a2d253-ad96-7379-a99e-794a626aee61	01a2d253-ad69-7273-a8e9-f59424ad8054	ypmqvlqsywrvmvokroxsznznsuptxqpl	merged	2027-01-01 17:37:09.000658+00
01a2d253-b6df-77c9-a567-e1416ef063ae	01a2d253-b6b7-7180-bfc3-892ed5b92cea	ovvxozyxkyoqzolmnnqsmvqtyvumxvxq	active	2027-01-01 17:37:11.378266+00
\.


--
-- Data for Name: mr_checkouts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_checkouts (mr_id, user_id, created_at) FROM stdin;
\.


--
-- Data for Name: mr_group_members; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_group_members (group_id, mr_id, "position") FROM stdin;
\.


--
-- Data for Name: mr_groups; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_groups (id, created_by, created_at, last_failure, merging_since) FROM stdin;
\.


--
-- Data for Name: mr_labels; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_labels (mr_id, label_id) FROM stdin;
\.


--
-- Data for Name: mr_landings; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_landings (id, repo_id, mr_id, number, revision_seq, target_branch, before_oid, after_oid, tier, review, reasons, landed_by, accountable_id, landed_at, reviewed_at, reviewed_by, files_total, files_viewed, reminded_at, proposed_tier, undo_digest, is_incomplete, outcome, outcome_oid, outcome_mr_id, outcome_at) FROM stdin;
\.


--
-- Data for Name: mr_ledger; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_ledger (id, mr_id, revision_seq, kind, change_id, state, reason, detail, actor_id, created_at) FROM stdin;
01a2d253-ad9b-75cc-b286-12ab5a99ecb2	01a2d253-ad69-7273-a8e9-f59424ad8054	1	binding	ypmqvlqsywrvmvokroxsznznsuptxqpl	new	\N	{"by": null, "commit": "0eea1710759465ae3030e4d1fd2b21c8e9729b58", "candidates": []}	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.000658+00
01a2d253-ae0f-7623-8d1c-affa5c9b7b89	01a2d253-ade5-722c-8986-5e574b8895c7	1	binding	woxmmvpyyxpmwoyzqqynxxsovmmwwxvz	new	\N	{"by": null, "commit": "ffea95b2024ccbb2de44389908dcb548852bb4dc", "candidates": []}	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.121802+00
01a2d253-aee1-71f6-b49f-202b832263d6	01a2d253-ad69-7273-a8e9-f59424ad8054	1	accountable	\N	\N	author	{"user": "01a2d253-a696-75f2-8116-0bee788f1618", "accountable": {"how": "author", "name": "alice", "offered_to": null, "work_order": null}}	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.328256+00
01a2d253-aee2-7313-877b-83fee6d2be68	01a2d253-ad69-7273-a8e9-f59424ad8054	1	review	\N	\N	independent	{"tier": null, "tiers": null, "review": "independent", "owners_override": null}	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.328256+00
01a2d253-af06-7321-a265-d90d097588ae	01a2d253-ade5-722c-8986-5e574b8895c7	\N	target_moved	\N	\N	\N	{"new": "28ebb0f67bde0c97ed275404342b26926a41436d", "old": "e31a2bdcfa4366d63eec483681f2e7bef2528dd9"}	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.383116+00
01a2d253-b6e3-7511-9e37-9f6bd6e39057	01a2d253-b6b7-7180-bfc3-892ed5b92cea	1	binding	ovvxozyxkyoqzolmnnqsmvqtyvumxvxq	new	\N	{"by": null, "commit": "5b0b19cc9424ba28692be933b7d09d8f480d422d", "candidates": []}	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:11.378266+00
\.


--
-- Data for Name: mr_readiness; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_readiness (mr_id, generation, built_generation, tone, headline, built_at, built_format, checks_tone, checks_text, approvals_tone, approvals_text) FROM stdin;
01a2d253-ad69-7273-a8e9-f59424ad8054	12	\N	\N	\N	\N	1	\N	\N	\N	\N
01a2d253-ade5-722c-8986-5e574b8895c7	20	\N	\N	\N	\N	1	\N	\N	\N	\N
01a2d253-b6b7-7180-bfc3-892ed5b92cea	9	\N	\N	\N	\N	1	\N	\N	\N	\N
\.


--
-- Data for Name: mr_review_reminders; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_review_reminders (mr_id, entry, since, age_days, sent_at) FROM stdin;
\.


--
-- Data for Name: mr_review_viewed_files; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_review_viewed_files (review_id, path) FROM stdin;
\.


--
-- Data for Name: mr_reviewers; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_reviewers (id, mr_id, user_id, team_id, requested_by, state, created_at, requested_at) FROM stdin;
01a2d253-af4c-70e0-a2fb-cf06319c97cc	01a2d253-ade5-722c-8986-5e574b8895c7	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	01a2d253-a696-75f2-8116-0bee788f1618	reviewed	2027-01-01 17:37:09.452461+00	\N
\.


--
-- Data for Name: mr_reviews; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_reviews (id, mr_id, revision_seq, reviewer_id, verdict, body, created_at, files_total, origin, change_id, deferred, defer_user_id, defer_team_id, hunks_total, hunks_viewed) FROM stdin;
01a2d253-ae64-747c-9ea7-f974e363cfb9	01a2d253-ad69-7273-a8e9-f59424ad8054	1	01a2d253-a812-7362-b529-1f5bd7e1ed3a	approve		2027-01-01 17:37:09.220599+00	1	writer	\N	f	\N	\N	1	0
01a2d253-af70-7503-9dfc-24cc6e98dbaa	01a2d253-ade5-722c-8986-5e574b8895c7	1	01a2d253-a812-7362-b529-1f5bd7e1ed3a	approve	Looks good.	2027-01-01 17:37:09.488291+00	1	writer	\N	f	\N	\N	1	0
\.


--
-- Data for Name: mr_revisions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_revisions (id, mr_id, seq, base_oid, merge_base_oid, head_oid, pushed_by, commit_count, mode, mode_reason, missing_objects, created_at, same_patches, observed_commits, claimed_commits, dirs) FROM stdin;
01a2d253-ad93-7380-b153-ebfddbce720e	01a2d253-ad69-7273-a8e9-f59424ad8054	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	0eea1710759465ae3030e4d1fd2b21c8e9729b58	01a2d253-a696-75f2-8116-0bee788f1618	1	per-change	\N	f	2027-01-01 17:37:09.000658+00	f	0	0	{}
01a2d253-ae0b-77b9-bc08-0ee61a3b7784	01a2d253-ade5-722c-8986-5e574b8895c7	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	ffea95b2024ccbb2de44389908dcb548852bb4dc	01a2d253-a696-75f2-8116-0bee788f1618	1	per-change	\N	f	2027-01-01 17:37:09.121802+00	f	0	0	{}
01a2d253-b6dc-7206-9f9d-962b09528e7d	01a2d253-b6b7-7180-bfc3-892ed5b92cea	1	4ad0b1879fc1f52db9dae710511b559ae0e431e7	4ad0b1879fc1f52db9dae710511b559ae0e431e7	5b0b19cc9424ba28692be933b7d09d8f480d422d	01a2d253-a812-7362-b529-1f5bd7e1ed3a	1	per-change	\N	f	2027-01-01 17:37:11.378266+00	f	0	0	{}
\.


--
-- Data for Name: mr_saved_views; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_saved_views (id, user_id, repo_id, name, query, created_at) FROM stdin;
\.


--
-- Data for Name: mr_thread_comments; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_thread_comments (id, thread_id, author_id, body, pending, created_at, edited_at, deleted_at, origin, resolves) FROM stdin;
01a2d253-af16-70d7-b9cd-84d5696b0f9d	01a2d253-af14-70b3-b68f-6bd504679dbf	01a2d253-a812-7362-b529-1f5bd7e1ed3a	Why three?	f	2027-01-01 17:37:09.395963+00	\N	\N	writer	f
01a2d253-af38-7112-b6f1-416f10a6c60c	01a2d253-af14-70b3-b68f-6bd504679dbf	01a2d253-a696-75f2-8116-0bee788f1618	The tests count to three.	f	2027-01-01 17:37:09.432417+00	\N	\N	writer	f
\.


--
-- Data for Name: mr_thread_findings; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_thread_findings (thread_id, mr_id, revision_seq, context, key, severity, category, status_id, resolved_by_status) FROM stdin;
\.


--
-- Data for Name: mr_threads; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_threads (id, mr_id, revision_seq, old_oid, new_oid, path, side, line_start, line_end, line_hash, context, author_id, resolved_at, resolved_by, created_at, addressed_by, addressed_at, brief_id, brief_item) FROM stdin;
01a2d253-af14-70b3-b68f-6bd504679dbf	01a2d253-ade5-722c-8986-5e574b8895c7	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	ffea95b2024ccbb2de44389908dcb548852bb4dc	a.txt	new	1	1	4e07408562bedb8b60ce05c1decfe3ad16b72230967de01f640b7e4729b49fce	{"after": [], "lines": ["3"], "before": []}	01a2d253-a812-7362-b529-1f5bd7e1ed3a	\N	\N	2027-01-01 17:37:09.395963+00	\N	\N	\N	\N
\.


--
-- Data for Name: mr_viewed_files; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_viewed_files (mr_id, user_id, path, blob_oid) FROM stdin;
\.


--
-- Data for Name: mr_viewed_hunks; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_viewed_hunks (mr_id, user_id, path, hunk_key) FROM stdin;
\.


--
-- Data for Name: namespaces; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.namespaces (id, name, kind, created_at) FROM stdin;
01a2d253-a696-75f2-8116-0bed4218f3e8	alice	user	2027-01-01 17:37:07.221117+00
01a2d253-a812-7362-b529-1f5a0cfc34db	bob	user	2027-01-01 17:37:07.60103+00
01a2d253-a8ca-75db-9833-049affec3326	root-admin	user	2027-01-01 17:37:07.784651+00
01a2d253-a9dc-7593-a20d-4b57a3b465fe	acme	org	2027-01-01 17:37:08.059331+00
01a2d253-aff5-7007-a7b7-101437be93b7	acme-ci	user	2027-01-01 17:37:09.620764+00
01a2d253-b10e-71ab-badd-a02484634a67	demo-agent	user	2027-01-01 17:37:09.900764+00
01a2d253-b5c1-74b2-823c-949020139e29	mallory	user	2027-01-01 17:37:11.104173+00
\.


--
-- Data for Name: new_account_use; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.new_account_use (user_id, made, at) FROM stdin;
\.


--
-- Data for Name: notifications; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.notifications (id, user_id, repo_id, subject_kind, subject_id, reason, unread, updated_at) FROM stdin;
01a2d253-abcf-71df-8add-6a4ba03ae926	01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	assigned	f	2027-01-01 17:37:08.59736+00
01a2d253-ac6f-764c-8c64-438ede8df17c	01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	mentioned	t	2027-01-01 17:37:08.720506+00
01a2d253-ae8a-775a-82f6-a92b22e539fd	01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ad69-7273-a8e9-f59424ad8054	author	t	2027-01-01 17:37:09.259799+00
01a2d253-af12-7006-a8c1-cfa5c0542c93	01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ad69-7273-a8e9-f59424ad8054	commented	t	2027-01-01 17:37:09.394766+00
01a2d253-af54-76d7-aac3-926fee138bdd	01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ade5-722c-8986-5e574b8895c7	review_requested	t	2027-01-01 17:37:09.470226+00
01a2d253-af32-7469-abe7-ea4cf4110be3	01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ade5-722c-8986-5e574b8895c7	author	t	2027-01-01 17:37:09.524281+00
01a2d253-b51f-7731-9616-5d6ce26303a9	01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-b175-7481-92e2-5390f58448a2	report	01a2d253-b4ed-71e2-8438-81b9d73fac9f	security_report	t	2027-01-01 17:37:10.943844+00
01a2d253-b726-713a-87da-de8df2d39878	01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-b175-7481-92e2-5390f58448a2	merge_request	01a2d253-b6b7-7180-bfc3-892ed5b92cea	watching	t	2027-01-01 17:37:11.462726+00
\.


--
-- Data for Name: oidc_identities; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.oidc_identities (issuer, subject, user_id, provider_key, email, created_at, last_login_at) FROM stdin;
\.


--
-- Data for Name: oidc_pending; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.oidc_pending (token_hash, provider_key, browser_hash, issuer, subject, email, email_verified, preferred_username, display_name, expires_at) FROM stdin;
\.


--
-- Data for Name: oidc_states; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.oidc_states (state_hash, provider_key, browser_hash, nonce, pkce_verifier, purpose, user_id, next, expires_at) FROM stdin;
\.


--
-- Data for Name: org_members; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.org_members (org_id, user_id, role, created_at) FROM stdin;
01a2d253-a9dc-7593-a20d-4b58d2412da5	01a2d253-a696-75f2-8116-0bee788f1618	owner	2027-01-01 17:37:08.059331+00
01a2d253-a9dc-7593-a20d-4b58d2412da5	01a2d253-a812-7362-b529-1f5bd7e1ed3a	member	2027-01-01 17:37:08.079203+00
\.


--
-- Data for Name: organizations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.organizations (id, namespace_id, display_name, description, default_member_role, created_at, updated_at, require_mfa, avatar_blob_sha256, stalled_after_days) FROM stdin;
01a2d253-a9dc-7593-a20d-4b58d2412da5	01a2d253-a9dc-7593-a20d-4b57a3b465fe	Acme	\N	none	2027-01-01 17:37:08.059331+00	2027-01-01 17:37:08.059331+00	f	\N	\N
\.


--
-- Data for Name: password_resets; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.password_resets (token_hash, user_id, expires_at, used_at, created_at) FROM stdin;
\.


--
-- Data for Name: project_watches; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.project_watches (user_id, repo_id, project, created_at) FROM stdin;
\.


--
-- Data for Name: push_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.push_events (id, repo_id, pusher_id, transport, created_at, relayed, ci_job_id) FROM stdin;
01a2d253-a98a-72c1-ab82-1112a8d1eb93	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:07.97819+00	\N	\N
01a2d253-acd5-7560-a5d4-d698daa16c4a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:08.821888+00	\N	\N
01a2d253-ad4a-7170-8a13-063d4ca99168	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:08.938297+00	\N	\N
01a2d253-aee3-7383-87f0-05377510b90f	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	internal	2027-01-01 17:37:09.3476+00	f	\N
01a2d253-aeec-7610-bed2-5fec0cea4cf2	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bee788f1618	internal	2027-01-01 17:37:09.356862+00	f	\N
01a2d253-b240-708a-b3d0-543bce049a80	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:10.20874+00	\N	\N
01a2d253-b377-748d-a9e3-96362e4448ce	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:10.519116+00	\N	\N
01a2d253-b48a-717e-8d04-ff2fe8e0a7a1	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a696-75f2-8116-0bee788f1618	http	2027-01-01 17:37:10.794618+00	\N	\N
01a2d253-b693-7775-908a-e9eee735369e	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a812-7362-b529-1f5bd7e1ed3a	http	2027-01-01 17:37:11.315308+00	\N	\N
\.


--
-- Data for Name: recovery_codes; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.recovery_codes (id, user_id, code_hash, used_at, created_at) FROM stdin;
\.


--
-- Data for Name: ref_updates; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ref_updates (push_id, seq, name, old_oid, new_oid) FROM stdin;
01a2d253-a98a-72c1-ab82-1112a8d1eb93	0	\\x726566732f68656164732f6d61696e	\N	e31a2bdcfa4366d63eec483681f2e7bef2528dd9
01a2d253-a98a-72c1-ab82-1112a8d1eb93	1	\\x726566732f746167732f72656c656173652f322e30	\N	822b6c5fab6d985b4dbf8caccf6ca5db811ab916
01a2d253-a98a-72c1-ab82-1112a8d1eb93	2	\\x726566732f746167732f747265652d746167	\N	b952f8c74fe4b4f428492d75c1e227657be2bf48
01a2d253-a98a-72c1-ab82-1112a8d1eb93	3	\\x726566732f746167732f76312e30	\N	032aee9a437815204df8a21bbc7371dcec2bd0e3
01a2d253-a98a-72c1-ab82-1112a8d1eb93	4	\\x726566732f746167732f76312e302d6c69676874	\N	3f3ec41f7a4fefa97602911c0258528cc2ad3d25
01a2d253-a98a-72c1-ab82-1112a8d1eb93	5	\\x726566732f746167732f76322e302d6d657461	\N	e1e0b1fbb57d0584f431150d048088a9e1508dbe
01a2d253-acd5-7560-a5d4-d698daa16c4a	0	\\x726566732f68656164732f646f6373	\N	0eea1710759465ae3030e4d1fd2b21c8e9729b58
01a2d253-ad4a-7170-8a13-063d4ca99168	0	\\x726566732f68656164732f6669782d61	\N	ffea95b2024ccbb2de44389908dcb548852bb4dc
01a2d253-aee3-7383-87f0-05377510b90f	0	\\x726566732f68656164732f6d61696e	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	28ebb0f67bde0c97ed275404342b26926a41436d
01a2d253-aeec-7610-bed2-5fec0cea4cf2	0	\\x726566732f68656164732f646f6373	0eea1710759465ae3030e4d1fd2b21c8e9729b58	\N
01a2d253-b240-708a-b3d0-543bce049a80	0	\\x726566732f68656164732f6d61696e	\N	926e667c07f5db8703440362d079599a8f20d514
01a2d253-b377-748d-a9e3-96362e4448ce	0	\\x726566732f68656164732f6d61696e	926e667c07f5db8703440362d079599a8f20d514	4ad0b1879fc1f52db9dae710511b559ae0e431e7
01a2d253-b48a-717e-8d04-ff2fe8e0a7a1	0	\\x726566732f746167732f76312e30	\N	4ad0b1879fc1f52db9dae710511b559ae0e431e7
01a2d253-b693-7775-908a-e9eee735369e	0	\\x726566732f68656164732f7468726565	\N	5b0b19cc9424ba28692be933b7d09d8f480d422d
\.


--
-- Data for Name: release_assets; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.release_assets (id, release_id, name, sha256, size_bytes, blob_sha256, created_at) FROM stdin;
01a2d253-b4bb-7371-921b-28127cf818f8	01a2d253-b4a7-72ca-82dc-7001e09cfb4a	app.txt	66e93a7c5a2576c34833f10761ca00fadbd40b36eff79f1e0969652f607b0b43	6	66e93a7c5a2576c34833f10761ca00fadbd40b36eff79f1e0969652f607b0b43	2027-01-01 17:37:10.841743+00
\.


--
-- Data for Name: releases; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.releases (id, repo_id, tag, tag_oid, commit_oid, title, notes, origin, is_prerelease, state, version, author_id, created_at, published_at, published_by, published_run, corrected_at, corrected_by, withdrawn_at, withdrawn_by, withdrawn_reason) FROM stdin;
01a2d253-b4a7-72ca-82dc-7001e09cfb4a	01a2d253-b175-7481-92e2-5390f58448a2	v1.0	4ad0b1879fc1f52db9dae710511b559ae0e431e7	4ad0b1879fc1f52db9dae710511b559ae0e431e7	1.0	The **first** release.	writer	f	published	2	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:10.825066+00	2027-01-01 17:37:10.862305+00	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	\N	\N	\N	\N
\.


--
-- Data for Name: repo_collaborators; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_collaborators (repo_id, user_id, role, created_at) FROM stdin;
01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-a696-75f2-8116-0bee788f1618	admin	2027-01-01 17:37:08.097884+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a812-7362-b529-1f5bd7e1ed3a	write	2027-01-01 17:37:08.159111+00
01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-b10e-71ab-badd-a025c845497f	write	2027-01-01 17:37:09.919661+00
01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a696-75f2-8116-0bee788f1618	admin	2027-01-01 17:37:10.005525+00
01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a812-7362-b529-1f5bd7e1ed3a	write	2027-01-01 17:37:11.156491+00
\.


--
-- Data for Name: repo_forks; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_forks (repo_id, parent_id, default_branch_only, max_visibility, state, error, requested_by, created_at, finished_at) FROM stdin;
01a2d253-afa9-771d-b0d3-ab589b30e18b	01a2d253-aa01-7119-ad73-0a516409f3a6	f	public	done	\N	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:09.545882+00	2027-01-01 17:37:09.628804+00
\.


--
-- Data for Name: repo_imports; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_imports (repo_id, url, requested_by, state, error, branches, tags, size_bytes, created_at, started_at, finished_at, secret_findings, secret_findings_allowed, is_mirror) FROM stdin;
\.


--
-- Data for Name: repo_redirects; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_redirects (namespace_id, name, repo_id, created_at) FROM stdin;
01a2d253-a696-75f2-8116-0bed4218f3e8	renamed	01a2d253-aa4e-7471-857b-bd8b2b4279d6	2027-01-01 17:37:08.234645+00
\.


--
-- Data for Name: repo_team_access; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_team_access (repo_id, team_id, role) FROM stdin;
01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-ab2d-73e0-9ba8-1d83f60b740f	write
\.


--
-- Data for Name: repo_visits; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_visits (user_id, repo_id, visited_at) FROM stdin;
01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a6f4-74b8-b54b-2be50465dbbe	2027-01-01 17:37:08.147178+00
01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-aa4e-7471-857b-bd8b2b4279d6	2027-01-01 17:37:08.224559+00
01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-aa01-7119-ad73-0a516409f3a6	2027-01-01 17:37:08.440068+00
01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	2027-01-01 17:37:08.677984+00
\.


--
-- Data for Name: report_comments; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.report_comments (id, report_id, author_id, body, origin, edited_at, deleted_at, created_at) FROM stdin;
01a2d253-b4ff-700b-b6d8-f4f9c7e1db30	01a2d253-b4ed-71e2-8438-81b9d73fac9f	01a2d253-a696-75f2-8116-0bee788f1618	Thanks, we can see it, too.	writer	\N	\N	2027-01-01 17:37:10.910497+00
\.


--
-- Data for Name: report_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.report_events (id, report_id, actor_id, kind, data, created_at) FROM stdin;
01a2d253-b510-71ff-bd1b-f2cf9e552d4e	01a2d253-b4ed-71e2-8438-81b9d73fac9f	01a2d253-a696-75f2-8116-0bee788f1618	person_added	{"name": "bob"}	2027-01-01 17:37:10.926832+00
\.


--
-- Data for Name: report_files; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.report_files (id, report_id, uploader_id, blob_sha256, filename, content_type, size_bytes, animated, created_at) FROM stdin;
\.


--
-- Data for Name: report_people; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.report_people (report_id, user_id, added_by, added_at) FROM stdin;
01a2d253-b4ed-71e2-8438-81b9d73fac9f	01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:10.926832+00
\.


--
-- Data for Name: reports; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.reports (id, repo_id, reporter_id, title, body, origin, state, state_reason, issue_id, edited_at, created_at, updated_at, version) FROM stdin;
01a2d253-b4ed-71e2-8438-81b9d73fac9f	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a696-75f2-8116-0bee788f1618	The app runs what it reads	Try a long name.	writer	open	\N	\N	\N	2027-01-01 17:37:10.892352+00	2027-01-01 17:37:10.910497+00	2
\.


--
-- Data for Name: repositories; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repositories (id, namespace_id, name, description, visibility, default_branch, state, fork_parent_id, fork_network_id, allow_forking, auto_approve_external_for, issues_enabled, merge_requests_enabled, size_bytes, next_item_number, merge_strategies, default_merge_strategy, delete_source_branch_default, archived_reason, deleted_at, pushed_at, created_at, updated_at, pushes_since_maintenance, maintained_at, maintenance_runs, maintenance_lease_until, push_protection, secret_allowance_role, sensitive_paths, description_origin, change_source_prefix, context_detail, context_entire_import, context_visibility, context_retention_days, next_work_order_number, work_order_plan, ai_disclosure, claim_media, health, deep_repacked_at, review_reminder_days, next_run_number, read_github_workflows, has_workflows, trust_bot_runs, private_reports, outside_merge_requests, outside_open_max, stalled_after_days) FROM stdin;
01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-a9dc-7593-a20d-4b57a3b465fe	tools	\N	public	main	active	\N	01a2d253-aa01-7119-ad73-0a516409f3a6	t	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2027-01-01 17:37:08.097884+00	2027-01-01 17:37:08.097884+00	0	\N	0	\N	block	write	{}	writer	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}	1	f	f	never	f	open	\N	\N
01a2d253-aa4e-7471-857b-bd8b2b4279d6	01a2d253-a696-75f2-8116-0bed4218f3e8	new-name	\N	private	main	active	\N	01a2d253-aa4e-7471-857b-bd8b2b4279d6	t	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2027-01-01 17:37:08.174862+00	2027-01-01 17:37:08.234645+00	0	\N	0	\N	block	write	{}	writer	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}	1	f	f	never	f	open	\N	\N
01a2d253-ab00-70e4-9d64-60fae9c000c8	01a2d253-a696-75f2-8116-0bed4218f3e8	inside	\N	internal	main	active	\N	01a2d253-ab00-70e4-9d64-60fae9c000c8	t	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2027-01-01 17:37:08.353124+00	2027-01-01 17:37:08.353124+00	0	\N	0	\N	block	write	{}	writer	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}	1	f	f	never	f	open	\N	\N
01a2d253-afa9-771d-b0d3-ab589b30e18b	01a2d253-a812-7362-b529-1f5a0cfc34db	tools	\N	public	main	active	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-aa01-7119-ad73-0a516409f3a6	t	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2027-01-01 17:37:09.545882+00	2027-01-01 17:37:09.545882+00	0	\N	0	\N	block	write	{}	writer	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}	1	f	f	never	f	open	\N	\N
01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a696-75f2-8116-0bed4218f3e8	demo	\N	private	main	active	\N	01a2d253-a6f4-74b8-b54b-2be50465dbbe	t	none	t	t	65536	5	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	2027-01-01 17:37:09.356862+00	2027-01-01 17:37:07.316741+00	2027-01-01 17:37:09.613639+00	5	\N	0	\N	block	write	{deploy/**}	writer	push-	summary	f	writers	\N	2	none	optional	everyone	\N	\N	{2,7}	1	f	f	never	f	open	\N	\N
01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-a9dc-7593-a20d-4b57a3b465fe	pipeline	\N	public	main	active	\N	01a2d253-b175-7481-92e2-5390f58448a2	t	none	t	t	49152	2	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	2027-01-01 17:37:11.315308+00	2027-01-01 17:37:10.005525+00	2027-01-01 17:37:10.879566+00	4	\N	0	\N	block	write	{}	writer	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}	3	f	t	never	t	open	\N	\N
\.


--
-- Data for Name: reserved_names; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.reserved_names (name) FROM stdin;
-
about
admin
api
assets
explore
favicon.ico
ghost
git
help
login
logout
new
notifications
org
orgs
robots.txt
root
search
settings
signup
slath
static
system
user
users
\.


--
-- Data for Name: runner_registrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.runner_registrations (token_hash, repo_id, org_id, created_by, expires_at, id, accepts_external) FROM stdin;
\.


--
-- Data for Name: runner_tests; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.runner_tests (runner_id, state, created_at, task_id, started_at, last_report_at, finished_at, message, steps, log_rows, log) FROM stdin;
\.


--
-- Data for Name: runners; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.runners (id, repo_id, org_id, name, labels, mode, is_ephemeral, os, arch, version, credential_hash, accepts_external, is_disabled, created_by, created_at, last_seen_at, about, checks, checked_at, registration_id, is_next_to_server) FROM stdin;
01a2d253-b1d9-77d7-9fd6-8e5ca828809f	01a2d253-b175-7481-92e2-5390f58448a2	\N	build-1	{linux}	container	f	linux	x86_64	0.5.0	\\x013a0003998bedc11701ff11ee2f1e7e9ff20c4e9a43f5a26d5909dbdbc3381c	f	f	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:10.10515+00	2027-01-01 17:37:10.630064+00	\N	\N	\N	01a2d253-b1cd-754b-9d76-f2e2dac5443f	f
\.


--
-- Data for Name: schema_info; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.schema_info (version, singleton) FROM stdin;
254	t
\.


--
-- Data for Name: secret_allowances; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.secret_allowances (id, repo_id, fingerprint, rule, created_by, reason, created_at, expires_at, description) FROM stdin;
\.


--
-- Data for Name: secret_rejections; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.secret_rejections (id, repo_id, findings, created_at, expires_at, kind) FROM stdin;
\.


--
-- Data for Name: sessions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.sessions (id_hash, user_id, created_at, last_seen_at, expires_at, auth_level, sudo_until, ip, user_agent) FROM stdin;
\\x61c0cc23e170cb083f3c1737ef73e960bc8c83e946cbf8c4be054c86fb4adfd2	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:07.294096+00	2027-01-01 17:37:07.294096+00	2027-01-31 17:37:07.293291+00	password	2027-01-01 17:52:07.293291+00	127.0.0.1	ureq/3.6.1
\\x67be5cca04400249e38b506079eded044db7fda39f682bd48780289764591b76	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:07.409741+00	2027-01-01 17:37:07.409741+00	2027-01-31 17:37:07.408923+00	password	2027-01-01 17:52:07.408923+00	127.0.0.1	ureq/3.6.1
\\x9024710126fe2de72be2a528251f12e55d0e9ef7a75930109aab3de3824715bc	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:08.046887+00	2027-01-01 17:37:08.046887+00	2027-01-31 17:37:08.046542+00	password	2027-01-01 17:52:08.046542+00	127.0.0.1	ureq/3.6.1
\\x7ed7929ffe7cd28c2449da90e6f6bc3c7bdfba8893cd5859b7801ced90ad4d86	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:08.281138+00	2027-01-01 17:37:08.281138+00	2027-01-31 17:37:08.280488+00	password	2027-01-01 17:52:08.280488+00	127.0.0.1	ureq/3.6.1
\\x55f6b7c4441aa7393dbf46e778da4106fefafc154e2e63152800df9d762e794c	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:08.329155+00	2027-01-01 17:37:08.329155+00	2027-01-31 17:37:08.328738+00	password	2027-01-01 17:52:08.328738+00	127.0.0.1	ureq/3.6.1
\\x897ee99eaa9b2e95b8f2d2cc5afa12a19eff1f7f0a2864bb119a41f3036c88e2	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.990413+00	2027-01-01 17:37:09.990413+00	2027-01-31 17:37:09.989738+00	password	2027-01-01 17:52:09.989738+00	127.0.0.1	ureq/3.6.1
\\x6388787f79215bd3fd987846d98a0263d6798feba46b7995a7b0d34cc28872ea	01a2d253-a812-7362-b529-1f5bd7e1ed3a	2027-01-01 17:37:11.207763+00	2027-01-01 17:37:11.207763+00	2027-01-31 17:37:11.20734+00	password	2027-01-01 17:52:11.20734+00	127.0.0.1	ureq/3.6.1
\.


--
-- Data for Name: ssh_keys; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ssh_keys (id, user_id, title, key_type, public_key, fingerprint_sha256, last_used_at, created_at, repo_id, can_push, added_by) FROM stdin;
01a2d253-aac3-77d3-aab8-1a7755e03f44	01a2d253-a812-7362-b529-1f5bd7e1ed3a	test key	ssh-ed25519	AAAAC3NzaC1lZDI1NTE5AAAAIIKjaDK3qC56P4dn5pxLKCFLK1W+3Z0G+Vho8daPQ9Wv	SHA256:iYmjdpjY3SbBg+JxKCG+0YiHjqHzj2lvtlmgct+SVAQ	\N	2027-01-01 17:37:08.291741+00	\N	f	\N
01a2d253-afe4-752e-9b9d-f6c658e88bd8	\N	deploy	ssh-ed25519	AAAAC3NzaC1lZDI1NTE5AAAAIMb+PVgjfqvKkJ6N9VHPpfv2TcbNq3hejWeYVz0JoqBy	SHA256:16ff+/1a5mPhz/01pxiPPmIJmv1LFuK7xC8Cr7ycxiY	\N	2027-01-01 17:37:09.60501+00	01a2d253-a6f4-74b8-b54b-2be50465dbbe	f	01a2d253-a696-75f2-8116-0bee788f1618
\.


--
-- Data for Name: stars; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.stars (user_id, repo_id, created_at) FROM stdin;
01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a6f4-74b8-b54b-2be50465dbbe	2027-01-01 17:37:09.698354+00
\.


--
-- Data for Name: status_annotations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.status_annotations (status_id, ordinal, path, line_start, line_end, severity, category, message) FROM stdin;
\.


--
-- Data for Name: subscriptions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.subscriptions (user_id, subject_kind, subject_id, repo_id, state, created_at) FROM stdin;
01a2d253-a696-75f2-8116-0bee788f1618	repo	01a2d253-a6f4-74b8-b54b-2be50465dbbe	01a2d253-a6f4-74b8-b54b-2be50465dbbe	watching	2027-01-01 17:37:07.316741+00
01a2d253-a696-75f2-8116-0bee788f1618	repo	01a2d253-aa01-7119-ad73-0a516409f3a6	01a2d253-aa01-7119-ad73-0a516409f3a6	watching	2027-01-01 17:37:08.097884+00
01a2d253-a696-75f2-8116-0bee788f1618	repo	01a2d253-aa4e-7471-857b-bd8b2b4279d6	01a2d253-aa4e-7471-857b-bd8b2b4279d6	watching	2027-01-01 17:37:08.174862+00
01a2d253-a696-75f2-8116-0bee788f1618	repo	01a2d253-ab00-70e4-9d64-60fae9c000c8	01a2d253-ab00-70e4-9d64-60fae9c000c8	watching	2027-01-01 17:37:08.353124+00
01a2d253-a812-7362-b529-1f5bd7e1ed3a	repo	01a2d253-afa9-771d-b0d3-ab589b30e18b	01a2d253-afa9-771d-b0d3-ab589b30e18b	watching	2027-01-01 17:37:09.545882+00
01a2d253-a696-75f2-8116-0bee788f1618	repo	01a2d253-b175-7481-92e2-5390f58448a2	01a2d253-b175-7481-92e2-5390f58448a2	watching	2027-01-01 17:37:10.005525+00
\.


--
-- Data for Name: tag_rules; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.tag_rules (id, repo_id, pattern, create_role, change_role, teams, created_at) FROM stdin;
01a2d253-b046-76b2-98f8-6efe46d724dd	01a2d253-a6f4-74b8-b54b-2be50465dbbe	v*	write	nobody	{}	2027-01-01 17:37:09.70322+00
\.


--
-- Data for Name: task_tokens; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.task_tokens (id, order_id, token_prefix, token_hash, expires_at, revoked_at, last_used_at, created_at, ci_job_id) FROM stdin;
\.


--
-- Data for Name: team_members; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.team_members (team_id, user_id) FROM stdin;
01a2d253-ab2d-73e0-9ba8-1d83f60b740f	01a2d253-a812-7362-b529-1f5bd7e1ed3a
\.


--
-- Data for Name: teams; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.teams (id, org_id, name, description, created_at) FROM stdin;
01a2d253-ab2d-73e0-9ba8-1d83f60b740f	01a2d253-a9dc-7593-a20d-4b58d2412da5	core	Core team	2027-01-01 17:37:08.398+00
\.


--
-- Data for Name: timeline_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.timeline_events (id, repo_id, subject_kind, subject_id, actor_id, kind, data, created_at) FROM stdin;
01a2d253-abd0-7732-9c22-b767cddfc60a	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a696-75f2-8116-0bee788f1618	labeled	{"label": "bug"}	2027-01-01 17:37:08.561146+00
01a2d253-abd3-716c-85cb-ddc2a55fff88	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a696-75f2-8116-0bee788f1618	labeled	{"label": "good first issue"}	2027-01-01 17:37:08.564417+00
01a2d253-abe0-779d-99f8-be20f77c80a2	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a696-75f2-8116-0bee788f1618	assigned	{"user": "bob"}	2027-01-01 17:37:08.577115+00
01a2d253-abec-7578-a525-f7e340e4b3fd	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abb5-72a7-834b-e717386ba8d4	01a2d253-a696-75f2-8116-0bee788f1618	milestoned	{"milestone": "v1.0"}	2027-01-01 17:37:08.58883+00
01a2d253-ac10-720c-ae8f-954ce7585b8c	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abfd-7132-80ff-1a584c7c3246	01a2d253-a696-75f2-8116-0bee788f1618	closed	{"reason": "completed"}	2027-01-01 17:37:08.623545+00
01a2d253-ac55-73dc-803f-7698fbeb8333	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abfd-7132-80ff-1a584c7c3246	01a2d253-a812-7362-b529-1f5bd7e1ed3a	referenced	{"kind": "issue", "number": 1, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	2027-01-01 17:37:08.694444+00
01a2d253-adc0-75da-a859-e2745b7eb6bc	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abfd-7132-80ff-1a584c7c3246	01a2d253-a696-75f2-8116-0bee788f1618	referenced	{"kind": "merge_request", "number": 3, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	2027-01-01 17:37:09.056535+00
01a2d253-ae2c-7612-866b-a58e999c6841	01a2d253-a6f4-74b8-b54b-2be50465dbbe	issue	01a2d253-abfd-7132-80ff-1a584c7c3246	01a2d253-a696-75f2-8116-0bee788f1618	referenced	{"kind": "merge_request", "number": 4, "repo_id": "01a2d253-a6f4-74b8-b54b-2be50465dbbe"}	2027-01-01 17:37:09.164376+00
01a2d253-aee2-7313-877b-83ffe57182e8	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ad69-7273-a8e9-f59424ad8054	01a2d253-a696-75f2-8116-0bee788f1618	merged	{"oid": "28ebb0f67bde0c97ed275404342b26926a41436d", "tier": null, "review": "independent", "target": "main", "strategy": "merge-commit", "accountable": {"how": "author", "name": "alice", "offered_to": null, "work_order": null}}	2027-01-01 17:37:09.328256+00
01a2d253-af4e-7363-998e-2ecb9e923e50	01a2d253-a6f4-74b8-b54b-2be50465dbbe	merge_request	01a2d253-ade5-722c-8986-5e574b8895c7	01a2d253-a696-75f2-8116-0bee788f1618	review_requested	{"user": "bob"}	2027-01-01 17:37:09.452461+00
01a2d253-b783-7020-a999-63a2d9d32b04	01a2d253-b175-7481-92e2-5390f58448a2	merge_request	01a2d253-b6b7-7180-bfc3-892ed5b92cea	01a2d253-a696-75f2-8116-0bee788f1618	queued	{"target": "main", "strategy": "merge-commit"}	2027-01-01 17:37:11.552012+00
\.


--
-- Data for Name: totp_credentials; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.totp_credentials (user_id, secret_enc, key_id, last_used_step, confirmed, created_at) FROM stdin;
\.


--
-- Data for Name: tree_last_changes; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.tree_last_changes (repo_id, commit_oid, dir, entries, created_at) FROM stdin;
\.


--
-- Data for Name: trusted_contributors; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.trusted_contributors (id, repo_id, namespace_id, user_id, trusted_by, created_at) FROM stdin;
\.


--
-- Data for Name: upgrade_history; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.upgrade_history (id, from_version, to_version, from_schema, to_schema, backup_path, preflight, started_at, finished_at, outcome, error) FROM stdin;
\.


--
-- Data for Name: user_emails; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.user_emails (user_id, email, verified, created_at) FROM stdin;
\.


--
-- Data for Name: users; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.users (id, namespace_id, kind, bot_owner_kind, bot_owner_id, display_name, email, email_verified, password_hash, is_admin, state, mfa_required, avatar_blob_sha256, timezone, theme, diff_view, editor_mode, created_at, updated_at, density, code_font_size, email_notifications, diff_ignore_whitespace, vcs_tool, pushed_tool, suspended_with_owner, stopped_at, stopped_by, single_key_shortcuts, work_orders_only, made_by, hidden_at) FROM stdin;
01a2d253-a8ca-75db-9833-049b94ba1958	01a2d253-a8ca-75db-9833-049affec3326	human	\N	\N	\N	root-admin@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$YG8opuk0IGy83FE5gsMglg$WZ+xjrivOlVcffMQz1qxoSQ7Hv6AtBUOFD2iwYAYClc	t	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:07.784651+00	2027-01-01 17:37:07.784651+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f	admin	\N
01a2d253-a696-75f2-8116-0bee788f1618	01a2d253-a696-75f2-8116-0bed4218f3e8	human	\N	\N	\N	alice@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$9/IYLUrWUfmu0s0MGtzxbQ$7QoIXqlqmd4pP5en5JbVH9wcwOWLtnim6YvEwgVav/A	f	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:07.221117+00	2027-01-01 17:37:07.221117+00	comfortable	14	t	f	\N	git	f	\N	\N	t	f	admin	\N
01a2d253-aff5-7007-a7b7-1015d6564e14	01a2d253-aff5-7007-a7b7-101437be93b7	bot	org	01a2d253-a9dc-7593-a20d-4b58d2412da5	Acme CI	\N	f	\N	f	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:09.620764+00	2027-01-01 17:37:09.620764+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f	\N	\N
01a2d253-b10e-71ab-badd-a025c845497f	01a2d253-b10e-71ab-badd-a02484634a67	bot	user	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	f	\N	f	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:09.900764+00	2027-01-01 17:37:09.900764+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f	\N	\N
01a2d253-b5c1-74b2-823c-949162f49e49	01a2d253-b5c1-74b2-823c-949020139e29	human	\N	\N	\N	mallory@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$PqjvTtP8cXdf3wS3/OrnYQ$PP98kR7mNJY5ejl29RIBl1pzRNDMscwZF6G33YgasTA	f	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:11.104173+00	2027-01-01 17:37:11.104173+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f	admin	\N
01a2d253-a812-7362-b529-1f5bd7e1ed3a	01a2d253-a812-7362-b529-1f5a0cfc34db	human	\N	\N	\N	bob@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$i9mEHjoDVvzaHyI5VKejKg$Pk/eXKB2SBfRkCtzcUJr+uihRi4xJ/nEFWz+xV1tHyE	f	active	f	\N	\N	system	unified	wysiwyg	2027-01-01 17:37:07.60103+00	2027-01-01 17:37:07.60103+00	comfortable	14	t	f	\N	git	f	\N	\N	t	f	admin	\N
\.


--
-- Data for Name: webauthn_ceremonies; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.webauthn_ceremonies (id_hash, user_id, kind, state, expires_at, created_at) FROM stdin;
\.


--
-- Data for Name: webauthn_credentials; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.webauthn_credentials (id, user_id, credential_id, passkey, name, last_used_at, created_at) FROM stdin;
\.


--
-- Data for Name: webhook_attempts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.webhook_attempts (delivery_id, attempt, started_at, duration_ms, status, response, error) FROM stdin;
\.


--
-- Data for Name: webhook_deliveries; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.webhook_deliveries (id, webhook_id, event, action, payload, state, attempts, next_attempt_at, redelivery_of, created_at, finished_at) FROM stdin;
\.


--
-- Data for Name: webhooks; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.webhooks (id, repo_id, org_id, url, secret_enc, key_id, events, active, disabled_reason, consecutive_failures, principal_id, created_at, updated_at, payload) FROM stdin;
01a2d253-afd5-735f-851d-8d42716ae210	01a2d253-a6f4-74b8-b54b-2be50465dbbe	\N	http://127.0.0.1:9/hook	\\x01c7fb3fe710ff970944b9ba34e91c1cd36b1b63efc118f6941b45339501b0fb77a8e804a7d1371ac81cbc5710aef0f91f8af1cc67d830f9eb3412	ee43defb	{push,merge_request}	t	\N	0	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.591157+00	2027-01-01 17:37:09.591157+00	full
\.


--
-- Data for Name: work_order_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_order_events (id, order_id, action, decision, policy, target, actor_id, created_at, detail) FROM stdin;
01a2d253-b130-76ff-aab9-3a607c912de8	01a2d253-b12f-7694-9f3e-7cbdf2bdf8ef	work_order.create	allowed	\N	\N	01a2d253-a696-75f2-8116-0bee788f1618	2027-01-01 17:37:09.934021+00	\N
\.


--
-- Data for Name: work_order_plans; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_order_plans (id, order_id, version, author_id, origin, approach, paths, tests, criteria, questions, approved_by, approved_at, created_at) FROM stdin;
\.


--
-- Data for Name: work_orders; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_orders (id, repo_id, number, issue_id, mr_id, target_kind, bot_id, creator_id, origin, goal, instructions, scope, max_revisions, max_open_mrs, expires_at, required_checks, reviewer_ids, state, end_reason, ended_by, ended_at, claimed_at, created_at, content_trust, plan, end_cause, max_ci_minutes, past_ci_seconds) FROM stdin;
01a2d253-b12f-7694-9f3e-7cbdf2bdf8ef	01a2d253-a6f4-74b8-b54b-2be50465dbbe	1	01a2d253-abb5-72a7-834b-e717386ba8d4	\N	issue	01a2d253-b10e-71ab-badd-a025c845497f	01a2d253-a696-75f2-8116-0bee788f1618	writer	Fix the crash	\N	{}	20	1	2027-01-08 17:37:09.93288+00	{}	{}	open	\N	\N	\N	\N	2027-01-01 17:37:09.934021+00	members	optional	\N	500	0
\.


--
-- Data for Name: workflow_jobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.workflow_jobs (run_id, key, "position", needs, outcome, outputs, fail_fast, max_parallel, error, context, run_attempt, replaced_in) FROM stdin;
01a2d253-b26a-73fc-bfed-38cd02816b7e	build	0	{}	success	{}	t	\N	\N	\N	1	\N
01a2d253-b26a-73fc-bfed-38cd02816b7e	test	1	{build}	success	{}	t	\N	\N	\N	1	\N
01a2d253-b39e-7275-8af6-343401891857	build	0	{}	success	{}	t	\N	\N	\N	1	\N
01a2d253-b39e-7275-8af6-343401891857	test	1	{build}	failure	{}	t	\N	\N	\N	1	\N
\.


--
-- Data for Name: workflow_run_attempts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.workflow_run_attempts (run_id, attempt, started_by, jobs, trust, state, created_at, started_at, finished_at) FROM stdin;
\.


--
-- Data for Name: workflow_runs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.workflow_runs (id, repo_id, number, trigger_key, workflow_path, workflow_name, workflow_blob_oid, commit_oid, ref, event, actor_id, mr_id, revision, trust, approved_by, approved_at, contexts, concurrency_group, state, error, cancel_requested_at, created_at, started_at, finished_at, triggered_at, cancel_requested_by, vouched_by, attempt, attempt_by, attempt_at, attempt_jobs, isolated_for, withheld_secrets, work_order_id, changed_tests, without_change_of) FROM stdin;
01a2d253-b26a-73fc-bfed-38cd02816b7e	01a2d253-b175-7481-92e2-5390f58448a2	1	push:01a2d253-b240-708a-b3d0-543bce049a80:0	.slath/workflows/checks.yml	Checks	28f851e329779a285adf4d1ceec66bae8d4bb211	926e667c07f5db8703440362d079599a8f20d514	\\x726566732f68656164732f6d61696e	push	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	trusted	\N	\N	{"vars": {"PLACE": "here"}, "slath": {"changed_tests": [], "without_change": false}, "github": {"ref": "refs/heads/main", "sha": "926e667c07f5db8703440362d079599a8f20d514", "actor": "alice", "event": {"ref": "refs/heads/main", "after": "926e667c07f5db8703440362d079599a8f20d514", "before": "0000000000000000000000000000000000000000", "pusher": {"name": "alice"}, "sender": {"login": "alice"}, "created": true, "deleted": false, "repository": {"name": "pipeline", "owner": {"login": "acme"}, "full_name": "acme/pipeline", "default_branch": "main"}, "head_commit": {"id": "926e667c07f5db8703440362d079599a8f20d514", "url": "http://127.0.0.1:19691/acme/pipeline/commit/926e667c07f5db8703440362d079599a8f20d514", "author": {"name": "Test", "email": "test@example.org"}, "message": "Add one.txt", "timestamp": "2027-01-01T18:37:10+01:00"}}, "api_url": "http://127.0.0.1:19691/api/v1", "base_ref": "", "head_ref": "", "ref_name": "main", "ref_type": "branch", "event_name": "push", "repository": "acme/pipeline", "server_url": "http://127.0.0.1:19691", "repository_id": "01a2d253-b175-7481-92e2-5390f58448a2", "repository_owner": "acme", "triggering_actor": "alice"}, "inputs": {}}	\N	success	\N	\N	2027-01-01 17:37:10.25013+00	2027-01-01 17:37:10.25013+00	2027-01-01 17:37:10.431818+00	2027-01-01 17:37:10.20874+00	\N	{01a2d253-a696-75f2-8116-0bee788f1618}	1	\N	\N	\N	\N	{}	\N	\N	\N
01a2d253-b39e-7275-8af6-343401891857	01a2d253-b175-7481-92e2-5390f58448a2	2	push:01a2d253-b377-748d-a9e3-96362e4448ce:0	.slath/workflows/checks.yml	Checks	28f851e329779a285adf4d1ceec66bae8d4bb211	4ad0b1879fc1f52db9dae710511b559ae0e431e7	\\x726566732f68656164732f6d61696e	push	01a2d253-a696-75f2-8116-0bee788f1618	\N	\N	trusted	\N	\N	{"vars": {"PLACE": "here"}, "slath": {"changed_tests": [], "without_change": false}, "github": {"ref": "refs/heads/main", "sha": "4ad0b1879fc1f52db9dae710511b559ae0e431e7", "actor": "alice", "event": {"ref": "refs/heads/main", "after": "4ad0b1879fc1f52db9dae710511b559ae0e431e7", "before": "926e667c07f5db8703440362d079599a8f20d514", "pusher": {"name": "alice"}, "sender": {"login": "alice"}, "created": false, "deleted": false, "repository": {"name": "pipeline", "owner": {"login": "acme"}, "full_name": "acme/pipeline", "default_branch": "main"}, "head_commit": {"id": "4ad0b1879fc1f52db9dae710511b559ae0e431e7", "url": "http://127.0.0.1:19691/acme/pipeline/commit/4ad0b1879fc1f52db9dae710511b559ae0e431e7", "author": {"name": "Test", "email": "test@example.org"}, "message": "Add two.txt", "timestamp": "2027-01-01T18:37:10+01:00"}}, "api_url": "http://127.0.0.1:19691/api/v1", "base_ref": "", "head_ref": "", "ref_name": "main", "ref_type": "branch", "event_name": "push", "repository": "acme/pipeline", "server_url": "http://127.0.0.1:19691", "repository_id": "01a2d253-b175-7481-92e2-5390f58448a2", "repository_owner": "acme", "triggering_actor": "alice"}, "inputs": {}}	\N	failure	\N	\N	2027-01-01 17:37:10.557999+00	2027-01-01 17:37:10.557999+00	2027-01-01 17:37:10.719659+00	2027-01-01 17:37:10.519116+00	\N	{01a2d253-a696-75f2-8116-0bee788f1618}	1	\N	\N	\N	\N	{}	\N	\N	\N
\.


--
-- Data for Name: workflow_schedules; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.workflow_schedules (repo_id, workflow_path, cron, next_at) FROM stdin;
\.


--
-- Name: jobs_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.jobs_id_seq', 54, true);


--
-- Name: merge_queue_entries_place_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.merge_queue_entries_place_seq', 1, true);


--
-- Name: _sqlx_migrations _sqlx_migrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public._sqlx_migrations
    ADD CONSTRAINT _sqlx_migrations_pkey PRIMARY KEY (version);


--
-- Name: access_tokens access_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens
    ADD CONSTRAINT access_tokens_pkey PRIMARY KEY (id);


--
-- Name: access_tokens access_tokens_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens
    ADD CONSTRAINT access_tokens_token_hash_key UNIQUE (token_hash);


--
-- Name: attachments attachments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_pkey PRIMARY KEY (id);


--
-- Name: audit_events audit_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.audit_events
    ADD CONSTRAINT audit_events_pkey PRIMARY KEY (id);


--
-- Name: background_migrations background_migrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.background_migrations
    ADD CONSTRAINT background_migrations_pkey PRIMARY KEY (name);


--
-- Name: blobs blobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.blobs
    ADD CONSTRAINT blobs_pkey PRIMARY KEY (sha256);


--
-- Name: blocks blocks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.blocks
    ADD CONSTRAINT blocks_pkey PRIMARY KEY (namespace_id, user_id);


--
-- Name: bot_commits bot_commits_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_commits
    ADD CONSTRAINT bot_commits_pkey PRIMARY KEY (network_id, oid);


--
-- Name: bot_freezes bot_freezes_org_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_freezes
    ADD CONSTRAINT bot_freezes_org_id_key UNIQUE NULLS NOT DISTINCT (org_id);


--
-- Name: bot_workflows bot_workflows_bot_id_repo_id_path_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_workflows
    ADD CONSTRAINT bot_workflows_bot_id_repo_id_path_key UNIQUE (bot_id, repo_id, path);


--
-- Name: bot_workflows bot_workflows_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_workflows
    ADD CONSTRAINT bot_workflows_pkey PRIMARY KEY (id);


--
-- Name: branch_protections branch_protections_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.branch_protections
    ADD CONSTRAINT branch_protections_pkey PRIMARY KEY (id);


--
-- Name: branch_protections branch_protections_repo_id_pattern_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.branch_protections
    ADD CONSTRAINT branch_protections_repo_id_pattern_key UNIQUE (repo_id, pattern);


--
-- Name: change_briefs change_briefs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.change_briefs
    ADD CONSTRAINT change_briefs_pkey PRIMARY KEY (id);


--
-- Name: ci_artifacts ci_artifacts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_artifacts
    ADD CONSTRAINT ci_artifacts_pkey PRIMARY KEY (id);


--
-- Name: ci_caches ci_caches_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_caches
    ADD CONSTRAINT ci_caches_pkey PRIMARY KEY (id);


--
-- Name: ci_caches ci_caches_repo_id_trust_ref_version_key_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_caches
    ADD CONSTRAINT ci_caches_repo_id_trust_ref_version_key_key UNIQUE (repo_id, trust, ref, version, key);


--
-- Name: ci_identities ci_identities_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_identities
    ADD CONSTRAINT ci_identities_pkey PRIMARY KEY (id);


--
-- Name: ci_identity_keys ci_identity_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_identity_keys
    ADD CONSTRAINT ci_identity_keys_pkey PRIMARY KEY (id);


--
-- Name: ci_jobs ci_jobs_identity_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_identity_token_hash_key UNIQUE (identity_token_hash);


--
-- Name: ci_jobs ci_jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_pkey PRIMARY KEY (id);


--
-- Name: ci_jobs ci_jobs_run_id_key_position_run_attempt_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_run_id_key_position_run_attempt_key UNIQUE (run_id, key, "position", run_attempt);


--
-- Name: ci_jobs ci_jobs_task_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_task_id_key UNIQUE (task_id);


--
-- Name: ci_jobs ci_jobs_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_token_hash_key UNIQUE (token_hash);


--
-- Name: ci_secret_repos ci_secret_repos_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secret_repos
    ADD CONSTRAINT ci_secret_repos_pkey PRIMARY KEY (secret_id, repo_id);


--
-- Name: ci_secrets ci_secrets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secrets
    ADD CONSTRAINT ci_secrets_pkey PRIMARY KEY (id);


--
-- Name: ci_secrets ci_secrets_repo_id_org_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secrets
    ADD CONSTRAINT ci_secrets_repo_id_org_id_name_key UNIQUE NULLS NOT DISTINCT (repo_id, org_id, name);


--
-- Name: ci_variables ci_variables_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_variables
    ADD CONSTRAINT ci_variables_pkey PRIMARY KEY (id);


--
-- Name: ci_variables ci_variables_repo_id_org_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_variables
    ADD CONSTRAINT ci_variables_repo_id_org_id_name_key UNIQUE NULLS NOT DISTINCT (repo_id, org_id, name);


--
-- Name: ci_vouches ci_vouches_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_vouches
    ADD CONSTRAINT ci_vouches_pkey PRIMARY KEY (mr_id, commit_oid);


--
-- Name: comments comments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_pkey PRIMARY KEY (id);


--
-- Name: commit_statuses commit_statuses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.commit_statuses
    ADD CONSTRAINT commit_statuses_pkey PRIMARY KEY (id);


--
-- Name: commit_statuses commit_statuses_state_check; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.commit_statuses
    ADD CONSTRAINT commit_statuses_state_check CHECK ((state = ANY (ARRAY['pending'::text, 'success'::text, 'failure'::text, 'error'::text, 'skipped'::text, 'neutral'::text]))) NOT VALID;


--
-- Name: content_reports content_reports_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.content_reports
    ADD CONSTRAINT content_reports_pkey PRIMARY KEY (id);


--
-- Name: context_records context_records_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_pkey PRIMARY KEY (id);


--
-- Name: email_verifications email_verifications_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_verifications
    ADD CONSTRAINT email_verifications_pkey PRIMARY KEY (token_hash);


--
-- Name: encryption_keys encryption_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encryption_keys
    ADD CONSTRAINT encryption_keys_pkey PRIMARY KEY (key_id);


--
-- Name: git_refs git_refs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.git_refs
    ADD CONSTRAINT git_refs_pkey PRIMARY KEY (repo_id, name);


--
-- Name: hidden_content hidden_content_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.hidden_content
    ADD CONSTRAINT hidden_content_pkey PRIMARY KEY (kind, target_id);


--
-- Name: idempotency_keys idempotency_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.idempotency_keys
    ADD CONSTRAINT idempotency_keys_pkey PRIMARY KEY (principal_id, key);


--
-- Name: instance_logos instance_logos_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_logos
    ADD CONSTRAINT instance_logos_pkey PRIMARY KEY (theme);


--
-- Name: instance_settings instance_settings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_settings
    ADD CONSTRAINT instance_settings_pkey PRIMARY KEY (key);


--
-- Name: instruction_lessons instruction_lessons_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instruction_lessons
    ADD CONSTRAINT instruction_lessons_pkey PRIMARY KEY (mr_id);


--
-- Name: invitations invitations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_pkey PRIMARY KEY (id);


--
-- Name: invitations invitations_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_token_hash_key UNIQUE (token_hash);


--
-- Name: issue_assignees issue_assignees_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_assignees
    ADD CONSTRAINT issue_assignees_pkey PRIMARY KEY (issue_id, user_id);


--
-- Name: issue_labels issue_labels_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT issue_labels_pkey PRIMARY KEY (issue_id, label_id);


--
-- Name: issues issues_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_pkey PRIMARY KEY (id);


--
-- Name: issues issues_repo_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_repo_id_number_key UNIQUE (repo_id, number);


--
-- Name: jobs jobs_dedupe_key_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_dedupe_key_key UNIQUE (dedupe_key);


--
-- Name: jobs jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (id);


--
-- Name: labels labels_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.labels
    ADD CONSTRAINT labels_pkey PRIMARY KEY (id);


--
-- Name: labels labels_repo_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.labels
    ADD CONSTRAINT labels_repo_id_name_key UNIQUE (repo_id, name);


--
-- Name: login_attempts login_attempts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.login_attempts
    ADD CONSTRAINT login_attempts_pkey PRIMARY KEY (key, window_start);


--
-- Name: login_challenges login_challenges_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.login_challenges
    ADD CONSTRAINT login_challenges_pkey PRIMARY KEY (id_hash);


--
-- Name: merge_queue_candidates merge_queue_candidates_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_candidates
    ADD CONSTRAINT merge_queue_candidates_pkey PRIMARY KEY (id);


--
-- Name: merge_queue_entries merge_queue_entries_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_entries
    ADD CONSTRAINT merge_queue_entries_pkey PRIMARY KEY (mr_id);


--
-- Name: merge_requests merge_requests_accountable_how; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.merge_requests
    ADD CONSTRAINT merge_requests_accountable_how CHECK ((accountable_how = ANY (ARRAY['taken'::text, 'accepted'::text]))) NOT VALID;


--
-- Name: merge_requests merge_requests_attention_check; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.merge_requests
    ADD CONSTRAINT merge_requests_attention_check CHECK ((attention = ANY (ARRAY['triage'::text, 'iterating'::text, 'waiting_for_checks'::text, 'ready'::text]))) NOT VALID;


--
-- Name: merge_requests merge_requests_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_pkey PRIMARY KEY (id);


--
-- Name: merge_requests merge_requests_repo_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_repo_id_number_key UNIQUE (repo_id, number);


--
-- Name: milestones milestones_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT milestones_pkey PRIMARY KEY (id);


--
-- Name: milestones milestones_repo_id_title_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT milestones_repo_id_title_key UNIQUE (repo_id, title);


--
-- Name: mr_ai_disclosures mr_ai_disclosures_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ai_disclosures
    ADD CONSTRAINT mr_ai_disclosures_pkey PRIMARY KEY (mr_id);


--
-- Name: mr_assignees mr_assignees_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_assignees
    ADD CONSTRAINT mr_assignees_pkey PRIMARY KEY (mr_id, user_id);


--
-- Name: mr_change_aliases mr_change_aliases_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_aliases
    ADD CONSTRAINT mr_change_aliases_pkey PRIMARY KEY (mr_id, kind, value);


--
-- Name: mr_change_versions mr_change_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_versions
    ADD CONSTRAINT mr_change_versions_pkey PRIMARY KEY (id);


--
-- Name: mr_change_versions mr_change_versions_revision_id_position_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_versions
    ADD CONSTRAINT mr_change_versions_revision_id_position_key UNIQUE (revision_id, "position");


--
-- Name: mr_changes mr_changes_mr_id_display_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_changes
    ADD CONSTRAINT mr_changes_mr_id_display_id_key UNIQUE (mr_id, display_id);


--
-- Name: mr_changes mr_changes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_changes
    ADD CONSTRAINT mr_changes_pkey PRIMARY KEY (id);


--
-- Name: mr_checkouts mr_checkouts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_checkouts
    ADD CONSTRAINT mr_checkouts_pkey PRIMARY KEY (mr_id, user_id);


--
-- Name: mr_group_members mr_group_members_group_id_position_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_group_members
    ADD CONSTRAINT mr_group_members_group_id_position_key UNIQUE (group_id, "position") DEFERRABLE INITIALLY DEFERRED;


--
-- Name: mr_group_members mr_group_members_mr_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_group_members
    ADD CONSTRAINT mr_group_members_mr_id_key UNIQUE (mr_id);


--
-- Name: mr_group_members mr_group_members_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_group_members
    ADD CONSTRAINT mr_group_members_pkey PRIMARY KEY (group_id, mr_id);


--
-- Name: mr_groups mr_groups_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_groups
    ADD CONSTRAINT mr_groups_pkey PRIMARY KEY (id);


--
-- Name: mr_labels mr_labels_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_labels
    ADD CONSTRAINT mr_labels_pkey PRIMARY KEY (mr_id, label_id);


--
-- Name: mr_landings mr_landings_mr_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_mr_id_number_key UNIQUE (mr_id, number);


--
-- Name: mr_landings mr_landings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_pkey PRIMARY KEY (id);


--
-- Name: mr_ledger mr_ledger_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ledger
    ADD CONSTRAINT mr_ledger_pkey PRIMARY KEY (id);


--
-- Name: mr_readiness mr_readiness_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_readiness
    ADD CONSTRAINT mr_readiness_pkey PRIMARY KEY (mr_id);


--
-- Name: mr_review_reminders mr_review_reminders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_review_reminders
    ADD CONSTRAINT mr_review_reminders_pkey PRIMARY KEY (mr_id, entry, since, age_days);


--
-- Name: mr_review_viewed_files mr_review_viewed_files_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_review_viewed_files
    ADD CONSTRAINT mr_review_viewed_files_pkey PRIMARY KEY (review_id, path);


--
-- Name: mr_reviewers mr_reviewers_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviewers
    ADD CONSTRAINT mr_reviewers_pkey PRIMARY KEY (id);


--
-- Name: mr_reviews mr_reviews_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_pkey PRIMARY KEY (id);


--
-- Name: mr_revisions mr_revisions_mr_id_seq_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_revisions
    ADD CONSTRAINT mr_revisions_mr_id_seq_key UNIQUE (mr_id, seq);


--
-- Name: mr_revisions mr_revisions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_revisions
    ADD CONSTRAINT mr_revisions_pkey PRIMARY KEY (id);


--
-- Name: mr_saved_views mr_saved_views_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_saved_views
    ADD CONSTRAINT mr_saved_views_pkey PRIMARY KEY (id);


--
-- Name: mr_saved_views mr_saved_views_user_id_repo_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_saved_views
    ADD CONSTRAINT mr_saved_views_user_id_repo_id_name_key UNIQUE (user_id, repo_id, name);


--
-- Name: mr_thread_comments mr_thread_comments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_comments
    ADD CONSTRAINT mr_thread_comments_pkey PRIMARY KEY (id);


--
-- Name: mr_thread_findings mr_thread_findings_mr_id_revision_seq_context_key_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_mr_id_revision_seq_context_key_key UNIQUE (mr_id, revision_seq, context, key);


--
-- Name: mr_thread_findings mr_thread_findings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_pkey PRIMARY KEY (thread_id);


--
-- Name: mr_threads mr_threads_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_pkey PRIMARY KEY (id);


--
-- Name: mr_viewed_files mr_viewed_files_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_files
    ADD CONSTRAINT mr_viewed_files_pkey PRIMARY KEY (mr_id, user_id, path);


--
-- Name: mr_viewed_hunks mr_viewed_hunks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_hunks
    ADD CONSTRAINT mr_viewed_hunks_pkey PRIMARY KEY (mr_id, user_id, path, hunk_key);


--
-- Name: namespaces namespaces_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.namespaces
    ADD CONSTRAINT namespaces_name_key UNIQUE (name);


--
-- Name: namespaces namespaces_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.namespaces
    ADD CONSTRAINT namespaces_pkey PRIMARY KEY (id);


--
-- Name: notifications notifications_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_pkey PRIMARY KEY (id);


--
-- Name: notifications notifications_reason_check; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.notifications
    ADD CONSTRAINT notifications_reason_check CHECK ((reason = ANY (ARRAY['author'::text, 'assigned'::text, 'mentioned'::text, 'review_requested'::text, 'review_reminder'::text, 'mr_ready'::text, 'auto_merge_result'::text, 'commented'::text, 'watching'::text, 'state_change'::text, 'ci_failed'::text, 'security_report'::text]))) NOT VALID;


--
-- Name: notifications notifications_subject_kind_check; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.notifications
    ADD CONSTRAINT notifications_subject_kind_check CHECK ((subject_kind = ANY (ARRAY['issue'::text, 'merge_request'::text, 'report'::text]))) NOT VALID;


--
-- Name: notifications notifications_user_id_subject_kind_subject_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_user_id_subject_kind_subject_id_key UNIQUE (user_id, subject_kind, subject_id);


--
-- Name: oidc_identities oidc_identities_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_identities
    ADD CONSTRAINT oidc_identities_pkey PRIMARY KEY (issuer, subject);


--
-- Name: oidc_pending oidc_pending_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_pending
    ADD CONSTRAINT oidc_pending_pkey PRIMARY KEY (token_hash);


--
-- Name: oidc_states oidc_states_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_states
    ADD CONSTRAINT oidc_states_pkey PRIMARY KEY (state_hash);


--
-- Name: org_members org_members_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.org_members
    ADD CONSTRAINT org_members_pkey PRIMARY KEY (org_id, user_id);


--
-- Name: organizations organizations_namespace_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.organizations
    ADD CONSTRAINT organizations_namespace_id_key UNIQUE (namespace_id);


--
-- Name: organizations organizations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.organizations
    ADD CONSTRAINT organizations_pkey PRIMARY KEY (id);


--
-- Name: password_resets password_resets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.password_resets
    ADD CONSTRAINT password_resets_pkey PRIMARY KEY (token_hash);


--
-- Name: project_watches project_watches_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_watches
    ADD CONSTRAINT project_watches_pkey PRIMARY KEY (user_id, repo_id, project);


--
-- Name: push_events push_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.push_events
    ADD CONSTRAINT push_events_pkey PRIMARY KEY (id);


--
-- Name: recovery_codes recovery_codes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.recovery_codes
    ADD CONSTRAINT recovery_codes_pkey PRIMARY KEY (id);


--
-- Name: ref_updates ref_updates_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ref_updates
    ADD CONSTRAINT ref_updates_pkey PRIMARY KEY (push_id, seq);


--
-- Name: release_assets release_assets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.release_assets
    ADD CONSTRAINT release_assets_pkey PRIMARY KEY (id);


--
-- Name: releases releases_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_pkey PRIMARY KEY (id);


--
-- Name: releases releases_repo_id_tag_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_repo_id_tag_key UNIQUE (repo_id, tag);


--
-- Name: repo_collaborators repo_collaborators_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_collaborators
    ADD CONSTRAINT repo_collaborators_pkey PRIMARY KEY (repo_id, user_id);


--
-- Name: repo_forks repo_forks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_forks
    ADD CONSTRAINT repo_forks_pkey PRIMARY KEY (repo_id);


--
-- Name: repo_imports repo_imports_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_imports
    ADD CONSTRAINT repo_imports_pkey PRIMARY KEY (repo_id);


--
-- Name: repo_redirects repo_redirects_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_redirects
    ADD CONSTRAINT repo_redirects_pkey PRIMARY KEY (namespace_id, name);


--
-- Name: repo_team_access repo_team_access_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_team_access
    ADD CONSTRAINT repo_team_access_pkey PRIMARY KEY (repo_id, team_id);


--
-- Name: repo_visits repo_visits_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_visits
    ADD CONSTRAINT repo_visits_pkey PRIMARY KEY (user_id, repo_id);


--
-- Name: report_comments report_comments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_comments
    ADD CONSTRAINT report_comments_pkey PRIMARY KEY (id);


--
-- Name: report_events report_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_events
    ADD CONSTRAINT report_events_pkey PRIMARY KEY (id);


--
-- Name: report_files report_files_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_files
    ADD CONSTRAINT report_files_pkey PRIMARY KEY (id);


--
-- Name: report_people report_people_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_people
    ADD CONSTRAINT report_people_pkey PRIMARY KEY (report_id, user_id);


--
-- Name: reports reports_issue_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reports
    ADD CONSTRAINT reports_issue_id_key UNIQUE (issue_id);


--
-- Name: reports reports_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reports
    ADD CONSTRAINT reports_pkey PRIMARY KEY (id);


--
-- Name: repositories repositories_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repositories
    ADD CONSTRAINT repositories_pkey PRIMARY KEY (id);


--
-- Name: reserved_names reserved_names_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reserved_names
    ADD CONSTRAINT reserved_names_pkey PRIMARY KEY (name);


--
-- Name: runner_registrations runner_registrations_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_registrations
    ADD CONSTRAINT runner_registrations_id_key UNIQUE (id);


--
-- Name: runner_registrations runner_registrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_registrations
    ADD CONSTRAINT runner_registrations_pkey PRIMARY KEY (token_hash);


--
-- Name: runner_tests runner_tests_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_tests
    ADD CONSTRAINT runner_tests_pkey PRIMARY KEY (runner_id);


--
-- Name: runner_tests runner_tests_task_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_tests
    ADD CONSTRAINT runner_tests_task_id_key UNIQUE (task_id);


--
-- Name: runners runners_credential_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_credential_hash_key UNIQUE (credential_hash);


--
-- Name: runners runners_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_pkey PRIMARY KEY (id);


--
-- Name: runners runners_registration_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_registration_id_key UNIQUE (registration_id);


--
-- Name: schema_info schema_info_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.schema_info
    ADD CONSTRAINT schema_info_pkey PRIMARY KEY (singleton);


--
-- Name: secret_allowances secret_allowances_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.secret_allowances
    ADD CONSTRAINT secret_allowances_pkey PRIMARY KEY (id);


--
-- Name: secret_rejections secret_rejections_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.secret_rejections
    ADD CONSTRAINT secret_rejections_pkey PRIMARY KEY (id);


--
-- Name: sessions sessions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (id_hash);


--
-- Name: ssh_keys ssh_keys_fingerprint_sha256_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ssh_keys
    ADD CONSTRAINT ssh_keys_fingerprint_sha256_key UNIQUE (fingerprint_sha256);


--
-- Name: ssh_keys ssh_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ssh_keys
    ADD CONSTRAINT ssh_keys_pkey PRIMARY KEY (id);


--
-- Name: stars stars_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.stars
    ADD CONSTRAINT stars_pkey PRIMARY KEY (user_id, repo_id);


--
-- Name: status_annotations status_annotations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.status_annotations
    ADD CONSTRAINT status_annotations_pkey PRIMARY KEY (status_id, ordinal);


--
-- Name: subscriptions subscriptions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT subscriptions_pkey PRIMARY KEY (user_id, subject_kind, subject_id);


--
-- Name: tag_rules tag_rules_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tag_rules
    ADD CONSTRAINT tag_rules_pkey PRIMARY KEY (id);


--
-- Name: tag_rules tag_rules_repo_id_pattern_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tag_rules
    ADD CONSTRAINT tag_rules_repo_id_pattern_key UNIQUE (repo_id, pattern);


--
-- Name: task_tokens task_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.task_tokens
    ADD CONSTRAINT task_tokens_pkey PRIMARY KEY (id);


--
-- Name: task_tokens task_tokens_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.task_tokens
    ADD CONSTRAINT task_tokens_token_hash_key UNIQUE (token_hash);


--
-- Name: team_members team_members_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_pkey PRIMARY KEY (team_id, user_id);


--
-- Name: teams teams_org_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_org_id_name_key UNIQUE (org_id, name);


--
-- Name: teams teams_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_pkey PRIMARY KEY (id);


--
-- Name: timeline_events timeline_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.timeline_events
    ADD CONSTRAINT timeline_events_pkey PRIMARY KEY (id);


--
-- Name: totp_credentials totp_credentials_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.totp_credentials
    ADD CONSTRAINT totp_credentials_pkey PRIMARY KEY (user_id);


--
-- Name: tree_last_changes tree_last_changes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tree_last_changes
    ADD CONSTRAINT tree_last_changes_pkey PRIMARY KEY (repo_id, commit_oid, dir);


--
-- Name: trusted_contributors trusted_contributors_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.trusted_contributors
    ADD CONSTRAINT trusted_contributors_pkey PRIMARY KEY (id);


--
-- Name: upgrade_history upgrade_history_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.upgrade_history
    ADD CONSTRAINT upgrade_history_pkey PRIMARY KEY (id);


--
-- Name: user_emails user_emails_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.user_emails
    ADD CONSTRAINT user_emails_pkey PRIMARY KEY (user_id, email);


--
-- Name: users users_namespace_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_namespace_id_key UNIQUE (namespace_id);


--
-- Name: users users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);


--
-- Name: users users_work_orders_only_bot; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.users
    ADD CONSTRAINT users_work_orders_only_bot CHECK (((NOT work_orders_only) OR (kind = 'bot'::text))) NOT VALID;


--
-- Name: webauthn_ceremonies webauthn_ceremonies_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webauthn_ceremonies
    ADD CONSTRAINT webauthn_ceremonies_pkey PRIMARY KEY (id_hash);


--
-- Name: webauthn_credentials webauthn_credentials_credential_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webauthn_credentials
    ADD CONSTRAINT webauthn_credentials_credential_id_key UNIQUE (credential_id);


--
-- Name: webauthn_credentials webauthn_credentials_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webauthn_credentials
    ADD CONSTRAINT webauthn_credentials_pkey PRIMARY KEY (id);


--
-- Name: webhook_attempts webhook_attempts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_attempts
    ADD CONSTRAINT webhook_attempts_pkey PRIMARY KEY (delivery_id, attempt);


--
-- Name: webhook_deliveries webhook_deliveries_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_deliveries
    ADD CONSTRAINT webhook_deliveries_pkey PRIMARY KEY (id);


--
-- Name: webhooks webhooks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhooks
    ADD CONSTRAINT webhooks_pkey PRIMARY KEY (id);


--
-- Name: work_order_events work_order_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_events
    ADD CONSTRAINT work_order_events_pkey PRIMARY KEY (id);


--
-- Name: work_order_plans work_order_plans_order_id_version_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_plans
    ADD CONSTRAINT work_order_plans_order_id_version_key UNIQUE (order_id, version);


--
-- Name: work_order_plans work_order_plans_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_plans
    ADD CONSTRAINT work_order_plans_pkey PRIMARY KEY (id);


--
-- Name: work_orders work_orders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_pkey PRIMARY KEY (id);


--
-- Name: work_orders work_orders_repo_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_repo_id_number_key UNIQUE (repo_id, number);


--
-- Name: workflow_jobs workflow_jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_jobs
    ADD CONSTRAINT workflow_jobs_pkey PRIMARY KEY (run_id, key, run_attempt);


--
-- Name: workflow_run_attempts workflow_run_attempts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_run_attempts
    ADD CONSTRAINT workflow_run_attempts_pkey PRIMARY KEY (run_id, attempt);


--
-- Name: workflow_runs workflow_runs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_pkey PRIMARY KEY (id);


--
-- Name: workflow_runs workflow_runs_repo_id_number_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_repo_id_number_key UNIQUE (repo_id, number);


--
-- Name: workflow_runs workflow_runs_repo_id_trigger_key_workflow_path_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_repo_id_trigger_key_workflow_path_key UNIQUE (repo_id, trigger_key, workflow_path);


--
-- Name: workflow_schedules workflow_schedules_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_schedules
    ADD CONSTRAINT workflow_schedules_pkey PRIMARY KEY (repo_id, workflow_path, cron);


--
-- Name: access_tokens_user_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX access_tokens_user_id_idx ON public.access_tokens USING btree (user_id);


--
-- Name: attachments_blob; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX attachments_blob ON public.attachments USING btree (blob_sha256);


--
-- Name: attachments_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX attachments_repo ON public.attachments USING btree (repo_id, created_at);


--
-- Name: audit_events_created_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX audit_events_created_at_idx ON public.audit_events USING btree (created_at);


--
-- Name: blobs_unreferenced; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX blobs_unreferenced ON public.blobs USING btree (unreferenced_since) WHERE (refcount = 0);


--
-- Name: blocks_blocked_by_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX blocks_blocked_by_idx ON public.blocks USING btree (blocked_by);


--
-- Name: blocks_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX blocks_user_idx ON public.blocks USING btree (user_id);


--
-- Name: bot_commits_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX bot_commits_order ON public.bot_commits USING btree (order_id) WHERE (order_id IS NOT NULL);


--
-- Name: bot_workflows_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX bot_workflows_repo ON public.bot_workflows USING btree (repo_id);


--
-- Name: change_briefs_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX change_briefs_change ON public.change_briefs USING btree (change_id, created_at DESC, id DESC);


--
-- Name: change_briefs_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX change_briefs_mr ON public.change_briefs USING btree (mr_id);


--
-- Name: change_briefs_revision; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX change_briefs_revision ON public.change_briefs USING btree (mr_id, revision_seq, created_at DESC, id DESC) WHERE (revision_seq IS NOT NULL);


--
-- Name: ci_artifacts_expires; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_artifacts_expires ON public.ci_artifacts USING btree (expires_at);


--
-- Name: ci_artifacts_file; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_artifacts_file ON public.ci_artifacts USING btree (sha256);


--
-- Name: ci_artifacts_job; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_artifacts_job ON public.ci_artifacts USING btree (job_id);


--
-- Name: ci_artifacts_newest; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX ci_artifacts_newest ON public.ci_artifacts USING btree (run_id, name) WHERE (replaced_in IS NULL);


--
-- Name: ci_artifacts_preview; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_artifacts_preview ON public.ci_artifacts USING btree (preview_sha256) WHERE (preview_sha256 IS NOT NULL);


--
-- Name: ci_artifacts_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_artifacts_repo ON public.ci_artifacts USING btree (repo_id, created_at);


--
-- Name: ci_caches_file; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_caches_file ON public.ci_caches USING btree (sha256);


--
-- Name: ci_caches_used; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_caches_used ON public.ci_caches USING btree (used_at);


--
-- Name: ci_identities_job; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_identities_job ON public.ci_identities USING btree (job_id);


--
-- Name: ci_jobs_group; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_group ON public.ci_jobs USING btree (repo_id, concurrency_group) WHERE ((concurrency_group IS NOT NULL) AND (finished_at IS NULL));


--
-- Name: ci_jobs_newest_context; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX ci_jobs_newest_context ON public.ci_jobs USING btree (run_id, context) WHERE (replaced_in IS NULL);


--
-- Name: ci_jobs_newest_name; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX ci_jobs_newest_name ON public.ci_jobs USING btree (run_id, name) WHERE (replaced_in IS NULL);


--
-- Name: ci_jobs_open_work_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_open_work_order ON public.ci_jobs USING btree (work_order_id) WHERE ((work_order_id IS NOT NULL) AND (finished_at IS NULL));


--
-- Name: ci_jobs_queued; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_queued ON public.ci_jobs USING btree (repo_id, queued_at, "position", id) WHERE (state = 'queued'::text);


--
-- Name: ci_jobs_replaced; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_replaced ON public.ci_jobs USING btree (run_id, context) WHERE (replaced_in IS NOT NULL);


--
-- Name: ci_jobs_runner; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_runner ON public.ci_jobs USING btree (runner_id, started_at DESC) WHERE (runner_id IS NOT NULL);


--
-- Name: ci_jobs_running; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_running ON public.ci_jobs USING btree (repo_id) WHERE (state = 'running'::text);


--
-- Name: ci_jobs_started; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_started ON public.ci_jobs USING btree (started_at) INCLUDE (repo_id, queued_at) WHERE (started_at IS NOT NULL);


--
-- Name: ci_jobs_work_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_jobs_work_order ON public.ci_jobs USING btree (work_order_id) WHERE (work_order_id IS NOT NULL);


--
-- Name: ci_secret_repos_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_secret_repos_repo ON public.ci_secret_repos USING btree (repo_id);


--
-- Name: ci_secrets_org; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_secrets_org ON public.ci_secrets USING btree (org_id) WHERE (org_id IS NOT NULL);


--
-- Name: ci_variables_org; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_variables_org ON public.ci_variables USING btree (org_id) WHERE (org_id IS NOT NULL);


--
-- Name: ci_vouches_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ci_vouches_user ON public.ci_vouches USING btree (user_id);


--
-- Name: comments_search; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX comments_search ON public.comments USING gin (search);


--
-- Name: comments_subject; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX comments_subject ON public.comments USING btree (subject_kind, subject_id, created_at);


--
-- Name: commit_statuses_lookup; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX commit_statuses_lookup ON public.commit_statuses USING btree (repo_id, commit_oid, context, created_at DESC);


--
-- Name: content_reports_author_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX content_reports_author_idx ON public.content_reports USING btree (author_id);


--
-- Name: content_reports_open_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX content_reports_open_idx ON public.content_reports USING btree (kind, target_id) WHERE (resolved_at IS NULL);


--
-- Name: content_reports_open_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX content_reports_open_key ON public.content_reports USING btree (reporter_id, kind, target_id) WHERE (resolved_at IS NULL);


--
-- Name: content_reports_reporter_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX content_reports_reporter_idx ON public.content_reports USING btree (reporter_id, created_at);


--
-- Name: content_reports_resolved_by_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX content_reports_resolved_by_idx ON public.content_reports USING btree (resolved_by);


--
-- Name: content_reports_resolved_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX content_reports_resolved_idx ON public.content_reports USING btree (resolved_at) WHERE (resolved_at IS NOT NULL);


--
-- Name: context_records_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX context_records_change ON public.context_records USING btree (change_id) WHERE (change_id IS NOT NULL);


--
-- Name: context_records_key_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX context_records_key_id ON public.context_records USING btree (key_id);


--
-- Name: context_records_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX context_records_mr ON public.context_records USING btree (mr_id) WHERE (mr_id IS NOT NULL);


--
-- Name: context_records_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX context_records_repo ON public.context_records USING btree (repo_id, created_at DESC, id DESC);


--
-- Name: email_verifications_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX email_verifications_user ON public.email_verifications USING btree (user_id);


--
-- Name: hidden_content_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX hidden_content_user_idx ON public.hidden_content USING btree (user_id, kind);


--
-- Name: idempotency_keys_created_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX idempotency_keys_created_at_idx ON public.idempotency_keys USING btree (created_at);


--
-- Name: instruction_lessons_created_by; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX instruction_lessons_created_by ON public.instruction_lessons USING btree (created_by) WHERE (created_by IS NOT NULL);


--
-- Name: instruction_lessons_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX instruction_lessons_repo ON public.instruction_lessons USING btree (repo_id);


--
-- Name: instruction_lessons_thread; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX instruction_lessons_thread ON public.instruction_lessons USING btree (thread_id);


--
-- Name: issue_assignees_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_assignees_user ON public.issue_assignees USING btree (user_id);


--
-- Name: issue_labels_label; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issue_labels_label ON public.issue_labels USING btree (label_id);


--
-- Name: issues_author; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_author ON public.issues USING btree (author_id);


--
-- Name: issues_project; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_project ON public.issues USING btree (repo_id, project) WHERE (project IS NOT NULL);


--
-- Name: issues_repo_state; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_repo_state ON public.issues USING btree (repo_id, state, updated_at DESC);


--
-- Name: issues_search; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX issues_search ON public.issues USING gin (search);


--
-- Name: jobs_queue_state_run_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX jobs_queue_state_run_at_idx ON public.jobs USING btree (queue, state, run_at);


--
-- Name: jobs_running_locked_until_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX jobs_running_locked_until_idx ON public.jobs USING btree (locked_until) WHERE (state = 'running'::text);


--
-- Name: login_attempts_window_start_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX login_attempts_window_start_idx ON public.login_attempts USING btree (window_start);


--
-- Name: login_challenges_expiry; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX login_challenges_expiry ON public.login_challenges USING btree (expires_at);


--
-- Name: merge_queue_candidates_commit; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_queue_candidates_commit ON public.merge_queue_candidates USING btree (repo_id, commit_oid);


--
-- Name: merge_queue_candidates_landed; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_queue_candidates_landed ON public.merge_queue_candidates USING btree (repo_id, target_branch, ended_at DESC) WHERE (landed_oid IS NOT NULL);


--
-- Name: merge_queue_candidates_mrs; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_queue_candidates_mrs ON public.merge_queue_candidates USING gin (mr_ids);


--
-- Name: merge_queue_candidates_open; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX merge_queue_candidates_open ON public.merge_queue_candidates USING btree (repo_id, target_branch, base_oid, places) WHERE (ended_at IS NULL);


--
-- Name: merge_queue_entries_added_by; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_queue_entries_added_by ON public.merge_queue_entries USING btree (added_by);


--
-- Name: merge_queue_entries_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_queue_entries_order ON public.merge_queue_entries USING btree (repo_id, target_branch, place);


--
-- Name: merge_requests_author; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_author ON public.merge_requests USING btree (author_id);


--
-- Name: merge_requests_auto_merge; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_auto_merge ON public.merge_requests USING btree (repo_id) WHERE (auto_merge_strategy IS NOT NULL);


--
-- Name: merge_requests_hidden_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_hidden_idx ON public.merge_requests USING btree (repo_id, number) WHERE hidden;


--
-- Name: merge_requests_open_pair; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX merge_requests_open_pair ON public.merge_requests USING btree (source_repo_id, source_ref, repo_id, target_branch) WHERE (state = 'open'::text);


--
-- Name: merge_requests_repo_state; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_repo_state ON public.merge_requests USING btree (repo_id, state, updated_at DESC);


--
-- Name: merge_requests_search; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_search ON public.merge_requests USING gin (search);


--
-- Name: merge_requests_source; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_source ON public.merge_requests USING btree (source_repo_id, source_ref) WHERE (state = 'open'::text);


--
-- Name: merge_requests_triage_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_triage_idx ON public.merge_requests USING btree (repo_id) WHERE ((attention = 'triage'::text) AND (state = 'open'::text));


--
-- Name: merge_requests_waiting_for_checks; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_waiting_for_checks ON public.merge_requests USING btree (repo_id) WHERE ((attention = 'waiting_for_checks'::text) AND (state = 'open'::text));


--
-- Name: mr_ai_disclosures_author; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_ai_disclosures_author ON public.mr_ai_disclosures USING btree (author_id) WHERE (author_id IS NOT NULL);


--
-- Name: mr_assignees_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_assignees_user ON public.mr_assignees USING btree (user_id);


--
-- Name: mr_change_aliases_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_change_aliases_change ON public.mr_change_aliases USING btree (change_id);


--
-- Name: mr_change_versions_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_change_versions_change ON public.mr_change_versions USING btree (change_id);


--
-- Name: mr_changes_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_changes_mr ON public.mr_changes USING btree (mr_id);


--
-- Name: mr_checkouts_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_checkouts_user ON public.mr_checkouts USING btree (user_id);


--
-- Name: mr_labels_label; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_labels_label ON public.mr_labels USING btree (label_id);


--
-- Name: mr_landings_accountable; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_accountable ON public.mr_landings USING btree (accountable_id);


--
-- Name: mr_landings_branch; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_branch ON public.mr_landings USING btree (repo_id, target_branch, landed_at);


--
-- Name: mr_landings_landed_by; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_landed_by ON public.mr_landings USING btree (landed_by);


--
-- Name: mr_landings_open; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_open ON public.mr_landings USING btree (repo_id, landed_at) WHERE ((reviewed_at IS NULL) AND (cardinality(reasons) > 0) AND (outcome IS DISTINCT FROM 'reverted'::text));


--
-- Name: mr_landings_outcome_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_outcome_mr ON public.mr_landings USING btree (outcome_mr_id) WHERE (outcome_mr_id IS NOT NULL);


--
-- Name: mr_landings_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_repo ON public.mr_landings USING btree (repo_id, landed_at);


--
-- Name: mr_landings_reviewed_by; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_reviewed_by ON public.mr_landings USING btree (reviewed_by);


--
-- Name: mr_landings_to_remind; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_to_remind ON public.mr_landings USING btree (landed_at) WHERE ((reviewed_at IS NULL) AND (reminded_at IS NULL) AND (cardinality(reasons) > 0) AND (outcome IS DISTINCT FROM 'reverted'::text));


--
-- Name: mr_landings_undo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_landings_undo ON public.mr_landings USING btree (repo_id, target_branch, undo_digest) WHERE (undo_digest IS NOT NULL);


--
-- Name: mr_ledger_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_ledger_mr ON public.mr_ledger USING btree (mr_id, created_at, id);


--
-- Name: mr_reviewers_requested; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_reviewers_requested ON public.mr_reviewers USING btree (user_id) WHERE (state = 'requested'::text);


--
-- Name: mr_reviewers_team; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX mr_reviewers_team ON public.mr_reviewers USING btree (mr_id, team_id) WHERE (team_id IS NOT NULL);


--
-- Name: mr_reviewers_user; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX mr_reviewers_user ON public.mr_reviewers USING btree (mr_id, user_id) WHERE (user_id IS NOT NULL);


--
-- Name: mr_reviews_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_reviews_change ON public.mr_reviews USING btree (change_id) WHERE (change_id IS NOT NULL);


--
-- Name: mr_reviews_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_reviews_mr ON public.mr_reviews USING btree (mr_id, created_at);


--
-- Name: mr_reviews_reviewer; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_reviews_reviewer ON public.mr_reviews USING btree (reviewer_id);


--
-- Name: mr_revisions_head; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_revisions_head ON public.mr_revisions USING btree (head_oid);


--
-- Name: mr_revisions_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_revisions_mr ON public.mr_revisions USING btree (mr_id, seq DESC);


--
-- Name: mr_saved_views_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_saved_views_repo ON public.mr_saved_views USING btree (repo_id);


--
-- Name: mr_thread_comments_pending; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_thread_comments_pending ON public.mr_thread_comments USING btree (author_id) WHERE pending;


--
-- Name: mr_thread_comments_thread; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_thread_comments_thread ON public.mr_thread_comments USING btree (thread_id, created_at);


--
-- Name: mr_threads_brief; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_threads_brief ON public.mr_threads USING btree (brief_id) WHERE (brief_id IS NOT NULL);


--
-- Name: mr_threads_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX mr_threads_mr ON public.mr_threads USING btree (mr_id, created_at);


--
-- Name: new_account_use_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX new_account_use_idx ON public.new_account_use USING btree (user_id, made, at);


--
-- Name: notifications_inbox; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX notifications_inbox ON public.notifications USING btree (user_id, updated_at DESC);


--
-- Name: notifications_unread; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX notifications_unread ON public.notifications USING btree (user_id) WHERE unread;


--
-- Name: oidc_identities_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX oidc_identities_user ON public.oidc_identities USING btree (user_id);


--
-- Name: org_members_user_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX org_members_user_id_idx ON public.org_members USING btree (user_id);


--
-- Name: password_resets_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX password_resets_user ON public.password_resets USING btree (user_id);


--
-- Name: project_watches_project; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX project_watches_project ON public.project_watches USING btree (repo_id, project);


--
-- Name: push_events_repo_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX push_events_repo_id_idx ON public.push_events USING btree (repo_id, created_at DESC);


--
-- Name: recovery_codes_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX recovery_codes_user ON public.recovery_codes USING btree (user_id) WHERE (used_at IS NULL);


--
-- Name: release_assets_blob; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX release_assets_blob ON public.release_assets USING btree (blob_sha256);


--
-- Name: release_assets_name; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX release_assets_name ON public.release_assets USING btree (release_id, lower(name));


--
-- Name: releases_newest; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX releases_newest ON public.releases USING btree (repo_id, ((state = 'draft'::text)), COALESCE(published_at, created_at) DESC, id DESC);


--
-- Name: repo_collaborators_user_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repo_collaborators_user_id_idx ON public.repo_collaborators USING btree (user_id);


--
-- Name: repo_forks_parent; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repo_forks_parent ON public.repo_forks USING btree (parent_id);


--
-- Name: repo_imports_unfinished; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repo_imports_unfinished ON public.repo_imports USING btree (state) WHERE (state = ANY (ARRAY['queued'::text, 'running'::text]));


--
-- Name: repo_team_access_team; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repo_team_access_team ON public.repo_team_access USING btree (team_id);


--
-- Name: repo_visits_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repo_visits_repo ON public.repo_visits USING btree (repo_id);


--
-- Name: report_comments_report; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX report_comments_report ON public.report_comments USING btree (report_id, created_at, id);


--
-- Name: report_events_report; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX report_events_report ON public.report_events USING btree (report_id, created_at, id);


--
-- Name: report_files_blob; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX report_files_blob ON public.report_files USING btree (blob_sha256);


--
-- Name: report_files_report; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX report_files_report ON public.report_files USING btree (report_id, created_at);


--
-- Name: report_people_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX report_people_user ON public.report_people USING btree (user_id);


--
-- Name: reports_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX reports_repo ON public.reports USING btree (repo_id, state, updated_at DESC, id);


--
-- Name: reports_reporter; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX reports_reporter ON public.reports USING btree (reporter_id, created_at);


--
-- Name: repositories_description_trgm; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_description_trgm ON public.repositories USING gin (description public.gin_trgm_ops);


--
-- Name: repositories_fork_network_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_fork_network_id_idx ON public.repositories USING btree (fork_network_id);


--
-- Name: repositories_fork_parent_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_fork_parent_id_idx ON public.repositories USING btree (fork_parent_id);


--
-- Name: repositories_maintenance_due_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_maintenance_due_idx ON public.repositories USING btree (maintained_at) WHERE ((pushes_since_maintenance > 0) AND (state <> 'deleting'::text));


--
-- Name: repositories_name_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX repositories_name_key ON public.repositories USING btree (namespace_id, name) WHERE (state <> 'deleting'::text);


--
-- Name: repositories_name_trgm; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_name_trgm ON public.repositories USING gin (((name)::text) public.gin_trgm_ops);


--
-- Name: repositories_public_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_public_idx ON public.repositories USING btree (updated_at DESC) WHERE ((visibility = 'public'::text) AND (state <> 'deleting'::text));


--
-- Name: runner_registrations_expiry; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX runner_registrations_expiry ON public.runner_registrations USING btree (expires_at);


--
-- Name: runners_org; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX runners_org ON public.runners USING btree (org_id) WHERE (org_id IS NOT NULL);


--
-- Name: runners_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX runners_repo ON public.runners USING btree (repo_id) WHERE (repo_id IS NOT NULL);


--
-- Name: secret_allowances_active; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX secret_allowances_active ON public.secret_allowances USING btree (repo_id, fingerprint, expires_at);


--
-- Name: secret_rejections_expiry; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX secret_rejections_expiry ON public.secret_rejections USING btree (expires_at);


--
-- Name: sessions_expires_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sessions_expires_at_idx ON public.sessions USING btree (expires_at);


--
-- Name: sessions_user_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX sessions_user_id_idx ON public.sessions USING btree (user_id);


--
-- Name: ssh_keys_repo_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ssh_keys_repo_id_idx ON public.ssh_keys USING btree (repo_id) WHERE (repo_id IS NOT NULL);


--
-- Name: ssh_keys_user_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX ssh_keys_user_id_idx ON public.ssh_keys USING btree (user_id);


--
-- Name: stars_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX stars_repo ON public.stars USING btree (repo_id);


--
-- Name: subscriptions_subject; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX subscriptions_subject ON public.subscriptions USING btree (subject_kind, subject_id, state);


--
-- Name: task_tokens_job; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX task_tokens_job ON public.task_tokens USING btree (ci_job_id) WHERE (ci_job_id IS NOT NULL);


--
-- Name: task_tokens_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX task_tokens_order ON public.task_tokens USING btree (order_id);


--
-- Name: team_members_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX team_members_user ON public.team_members USING btree (user_id);


--
-- Name: timeline_events_subject; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX timeline_events_subject ON public.timeline_events USING btree (subject_kind, subject_id, created_at);


--
-- Name: totp_credentials_key_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX totp_credentials_key_id ON public.totp_credentials USING btree (key_id);


--
-- Name: tree_last_changes_age; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX tree_last_changes_age ON public.tree_last_changes USING btree (repo_id, created_at);


--
-- Name: trusted_contributors_namespace_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX trusted_contributors_namespace_key ON public.trusted_contributors USING btree (namespace_id, user_id) WHERE (namespace_id IS NOT NULL);


--
-- Name: trusted_contributors_repo_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX trusted_contributors_repo_key ON public.trusted_contributors USING btree (repo_id, user_id) WHERE (repo_id IS NOT NULL);


--
-- Name: trusted_contributors_trusted_by_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX trusted_contributors_trusted_by_idx ON public.trusted_contributors USING btree (trusted_by);


--
-- Name: trusted_contributors_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX trusted_contributors_user_idx ON public.trusted_contributors USING btree (user_id);


--
-- Name: user_emails_verified_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX user_emails_verified_key ON public.user_emails USING btree (email) WHERE verified;


--
-- Name: users_verified_email_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX users_verified_email_key ON public.users USING btree (email) WHERE email_verified;


--
-- Name: webauthn_ceremonies_expiry; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webauthn_ceremonies_expiry ON public.webauthn_ceremonies USING btree (expires_at);


--
-- Name: webauthn_credentials_user; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webauthn_credentials_user ON public.webauthn_credentials USING btree (user_id);


--
-- Name: webhook_deliveries_created; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webhook_deliveries_created ON public.webhook_deliveries USING btree (created_at);


--
-- Name: webhook_deliveries_hook; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webhook_deliveries_hook ON public.webhook_deliveries USING btree (webhook_id, created_at DESC);


--
-- Name: webhooks_key_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webhooks_key_id ON public.webhooks USING btree (key_id);


--
-- Name: webhooks_org; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webhooks_org ON public.webhooks USING btree (org_id) WHERE (org_id IS NOT NULL);


--
-- Name: webhooks_repo; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX webhooks_repo ON public.webhooks USING btree (repo_id) WHERE (repo_id IS NOT NULL);


--
-- Name: work_order_events_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX work_order_events_order ON public.work_order_events USING btree (order_id, created_at, id);


--
-- Name: work_orders_bot_open; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX work_orders_bot_open ON public.work_orders USING btree (bot_id) WHERE (state = 'open'::text);


--
-- Name: work_orders_expiry; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX work_orders_expiry ON public.work_orders USING btree (expires_at) WHERE (state = 'open'::text);


--
-- Name: work_orders_open_issue; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX work_orders_open_issue ON public.work_orders USING btree (issue_id) WHERE ((state = 'open'::text) AND (issue_id IS NOT NULL));


--
-- Name: work_orders_open_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX work_orders_open_mr ON public.work_orders USING btree (mr_id) WHERE ((state = 'open'::text) AND (mr_id IS NOT NULL));


--
-- Name: workflow_jobs_newest; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX workflow_jobs_newest ON public.workflow_jobs USING btree (run_id, key) WHERE (replaced_in IS NULL);


--
-- Name: workflow_runs_commit; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_commit ON public.workflow_runs USING btree (repo_id, commit_oid);


--
-- Name: workflow_runs_finished; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_finished ON public.workflow_runs USING btree (finished_at) WHERE (finished_at IS NOT NULL);


--
-- Name: workflow_runs_group; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX workflow_runs_group ON public.workflow_runs USING btree (repo_id, trust, concurrency_group, state) WHERE ((concurrency_group IS NOT NULL) AND (finished_at IS NULL));


--
-- Name: workflow_runs_mr; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_mr ON public.workflow_runs USING btree (mr_id) WHERE (mr_id IS NOT NULL);


--
-- Name: workflow_runs_open; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_open ON public.workflow_runs USING btree (repo_id, created_at) WHERE (finished_at IS NULL);


--
-- Name: workflow_runs_without_change; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_without_change ON public.workflow_runs USING btree (without_change_of) WHERE (without_change_of IS NOT NULL);


--
-- Name: workflow_runs_workflow; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_runs_workflow ON public.workflow_runs USING btree (repo_id, workflow_path, number DESC) WHERE (finished_at IS NOT NULL);


--
-- Name: workflow_schedules_next; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX workflow_schedules_next ON public.workflow_schedules USING btree (next_at);


--
-- Name: attachments attachments_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER attachments_blob_ref AFTER INSERT OR DELETE OR UPDATE OF blob_sha256 ON public.attachments FOR EACH ROW EXECUTE FUNCTION public.slath_attachment_blob_ref();


--
-- Name: audit_events audit_events_append_only; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER audit_events_append_only BEFORE DELETE OR UPDATE ON public.audit_events FOR EACH ROW EXECUTE FUNCTION public.audit_events_append_only();


--
-- Name: blocks blocks_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER blocks_readiness AFTER INSERT OR DELETE ON public.blocks FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_namespace();


--
-- Name: branch_protections branch_protections_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER branch_protections_readiness AFTER INSERT OR DELETE OR UPDATE ON public.branch_protections FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('repo_id');


--
-- Name: commit_statuses commit_statuses_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER commit_statuses_readiness AFTER INSERT OR DELETE OR UPDATE ON public.commit_statuses FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_status();


--
-- Name: context_records context_records_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER context_records_blob_ref AFTER INSERT OR DELETE OR UPDATE OF payload_sha256 ON public.context_records FOR EACH ROW EXECUTE FUNCTION public.slath_context_blob_ref();


--
-- Name: instance_logos instance_logos_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER instance_logos_blob_ref AFTER INSERT OR DELETE OR UPDATE OF blob_sha256 ON public.instance_logos FOR EACH ROW EXECUTE FUNCTION public.slath_logo_blob_ref();


--
-- Name: merge_queue_entries merge_queue_entries_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER merge_queue_entries_readiness AFTER INSERT OR DELETE ON public.merge_queue_entries FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: merge_requests merge_requests_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER merge_requests_readiness AFTER INSERT OR UPDATE ON public.merge_requests FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('id');


--
-- Name: mr_ai_disclosures mr_ai_disclosures_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_ai_disclosures_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_ai_disclosures FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: mr_change_versions mr_change_versions_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_change_versions_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_change_versions FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_parent('revision');


--
-- Name: mr_changes mr_changes_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_changes_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_changes FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: mr_reviews mr_reviews_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_reviews_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_reviews FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: mr_revisions mr_revisions_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_revisions_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_revisions FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: mr_thread_comments mr_thread_comments_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_thread_comments_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_thread_comments FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_parent('thread');


--
-- Name: mr_threads mr_threads_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER mr_threads_readiness AFTER INSERT OR DELETE OR UPDATE ON public.mr_threads FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_mr('mr_id');


--
-- Name: org_members org_members_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER org_members_readiness AFTER INSERT OR DELETE OR UPDATE ON public.org_members FOR EACH STATEMENT EXECUTE FUNCTION public.slath_readiness_all();


--
-- Name: organizations organizations_avatar_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER organizations_avatar_blob_ref AFTER INSERT OR DELETE OR UPDATE OF avatar_blob_sha256 ON public.organizations FOR EACH ROW EXECUTE FUNCTION public.slath_avatar_blob_ref();


--
-- Name: ref_updates ref_updates_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER ref_updates_readiness AFTER INSERT ON public.ref_updates FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_ref();


--
-- Name: release_assets release_assets_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER release_assets_blob_ref AFTER INSERT OR DELETE OR UPDATE OF blob_sha256 ON public.release_assets FOR EACH ROW EXECUTE FUNCTION public.slath_release_blob_ref();


--
-- Name: repo_collaborators repo_collaborators_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repo_collaborators_readiness AFTER INSERT OR DELETE OR UPDATE ON public.repo_collaborators FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('repo_id');


--
-- Name: repo_team_access repo_team_access_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repo_team_access_readiness AFTER INSERT OR DELETE OR UPDATE ON public.repo_team_access FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('repo_id');


--
-- Name: report_files report_files_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER report_files_blob_ref AFTER INSERT OR DELETE OR UPDATE OF blob_sha256 ON public.report_files FOR EACH ROW EXECUTE FUNCTION public.slath_release_blob_ref();


--
-- Name: repositories repositories_forget_chosen_secrets; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repositories_forget_chosen_secrets AFTER UPDATE OF namespace_id ON public.repositories FOR EACH ROW WHEN ((old.namespace_id IS DISTINCT FROM new.namespace_id)) EXECUTE FUNCTION public.slath_forget_chosen_secrets();


--
-- Name: repositories repositories_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repositories_readiness AFTER UPDATE OF sensitive_paths, ai_disclosure ON public.repositories FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('id');


--
-- Name: team_members team_members_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER team_members_readiness AFTER INSERT OR DELETE OR UPDATE ON public.team_members FOR EACH STATEMENT EXECUTE FUNCTION public.slath_readiness_all();


--
-- Name: users users_avatar_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER users_avatar_blob_ref AFTER INSERT OR DELETE OR UPDATE OF avatar_blob_sha256 ON public.users FOR EACH ROW EXECUTE FUNCTION public.slath_avatar_blob_ref();


--
-- Name: access_tokens access_tokens_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens
    ADD CONSTRAINT access_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: attachments attachments_blob_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_blob_sha256_fkey FOREIGN KEY (blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: attachments attachments_removed_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_removed_by_fkey FOREIGN KEY (removed_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: attachments attachments_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: attachments attachments_uploader_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.attachments
    ADD CONSTRAINT attachments_uploader_id_fkey FOREIGN KEY (uploader_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: blocks blocks_blocked_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.blocks
    ADD CONSTRAINT blocks_blocked_by_fkey FOREIGN KEY (blocked_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: blocks blocks_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.blocks
    ADD CONSTRAINT blocks_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id) ON DELETE CASCADE;


--
-- Name: blocks blocks_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.blocks
    ADD CONSTRAINT blocks_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: bot_commits bot_commits_bot_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_commits
    ADD CONSTRAINT bot_commits_bot_id_fkey FOREIGN KEY (bot_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: bot_commits bot_commits_order_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_commits
    ADD CONSTRAINT bot_commits_order_id_fkey FOREIGN KEY (order_id) REFERENCES public.work_orders(id) ON DELETE SET NULL;


--
-- Name: bot_freezes bot_freezes_frozen_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_freezes
    ADD CONSTRAINT bot_freezes_frozen_by_fkey FOREIGN KEY (frozen_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: bot_freezes bot_freezes_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_freezes
    ADD CONSTRAINT bot_freezes_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: bot_workflows bot_workflows_bot_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_workflows
    ADD CONSTRAINT bot_workflows_bot_id_fkey FOREIGN KEY (bot_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: bot_workflows bot_workflows_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.bot_workflows
    ADD CONSTRAINT bot_workflows_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: branch_protections branch_protections_owners_override_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.branch_protections
    ADD CONSTRAINT branch_protections_owners_override_fkey FOREIGN KEY (owners_override) REFERENCES public.teams(id) ON DELETE SET NULL;


--
-- Name: branch_protections branch_protections_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.branch_protections
    ADD CONSTRAINT branch_protections_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: change_briefs change_briefs_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.change_briefs
    ADD CONSTRAINT change_briefs_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: change_briefs change_briefs_change_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.change_briefs
    ADD CONSTRAINT change_briefs_change_id_fkey FOREIGN KEY (change_id) REFERENCES public.mr_changes(id) ON DELETE CASCADE;


--
-- Name: change_briefs change_briefs_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.change_briefs
    ADD CONSTRAINT change_briefs_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: ci_artifacts ci_artifacts_job_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_artifacts
    ADD CONSTRAINT ci_artifacts_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.ci_jobs(id) ON DELETE CASCADE;


--
-- Name: ci_artifacts ci_artifacts_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_artifacts
    ADD CONSTRAINT ci_artifacts_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_artifacts ci_artifacts_run_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_artifacts
    ADD CONSTRAINT ci_artifacts_run_id_fkey FOREIGN KEY (run_id) REFERENCES public.workflow_runs(id) ON DELETE CASCADE;


--
-- Name: ci_caches ci_caches_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_caches
    ADD CONSTRAINT ci_caches_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_identities ci_identities_job_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_identities
    ADD CONSTRAINT ci_identities_job_id_fkey FOREIGN KEY (job_id) REFERENCES public.ci_jobs(id) ON DELETE CASCADE;


--
-- Name: ci_identity_keys ci_identity_keys_key_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_identity_keys
    ADD CONSTRAINT ci_identity_keys_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.encryption_keys(key_id);


--
-- Name: ci_jobs ci_jobs_file_job_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_file_job_fkey FOREIGN KEY (run_id, key, run_attempt) REFERENCES public.workflow_jobs(run_id, key, run_attempt) ON DELETE CASCADE;


--
-- Name: ci_jobs ci_jobs_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_jobs ci_jobs_runner_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_jobs
    ADD CONSTRAINT ci_jobs_runner_id_fkey FOREIGN KEY (runner_id) REFERENCES public.runners(id) ON DELETE SET NULL;


--
-- Name: ci_secret_repos ci_secret_repos_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secret_repos
    ADD CONSTRAINT ci_secret_repos_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_secret_repos ci_secret_repos_secret_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secret_repos
    ADD CONSTRAINT ci_secret_repos_secret_id_fkey FOREIGN KEY (secret_id) REFERENCES public.ci_secrets(id) ON UPDATE CASCADE ON DELETE CASCADE;


--
-- Name: ci_secrets ci_secrets_key_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secrets
    ADD CONSTRAINT ci_secrets_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.encryption_keys(key_id);


--
-- Name: ci_secrets ci_secrets_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secrets
    ADD CONSTRAINT ci_secrets_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: ci_secrets ci_secrets_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_secrets
    ADD CONSTRAINT ci_secrets_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_variables ci_variables_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_variables
    ADD CONSTRAINT ci_variables_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: ci_variables ci_variables_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_variables
    ADD CONSTRAINT ci_variables_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ci_vouches ci_vouches_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_vouches
    ADD CONSTRAINT ci_vouches_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: ci_vouches ci_vouches_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ci_vouches
    ADD CONSTRAINT ci_vouches_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: comments comments_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: comments comments_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: commit_statuses commit_statuses_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.commit_statuses
    ADD CONSTRAINT commit_statuses_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: content_reports content_reports_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.content_reports
    ADD CONSTRAINT content_reports_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: content_reports content_reports_reporter_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.content_reports
    ADD CONSTRAINT content_reports_reporter_id_fkey FOREIGN KEY (reporter_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: content_reports content_reports_resolved_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.content_reports
    ADD CONSTRAINT content_reports_resolved_by_fkey FOREIGN KEY (resolved_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: context_records context_records_change_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_change_id_fkey FOREIGN KEY (change_id) REFERENCES public.mr_changes(id) ON DELETE SET NULL;


--
-- Name: context_records context_records_deleted_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_deleted_by_fkey FOREIGN KEY (deleted_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: context_records context_records_initiated_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_initiated_by_fkey FOREIGN KEY (initiated_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: context_records context_records_key_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.encryption_keys(key_id);


--
-- Name: context_records context_records_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE SET NULL;


--
-- Name: context_records context_records_payload_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_payload_sha256_fkey FOREIGN KEY (payload_sha256) REFERENCES public.blobs(sha256);


--
-- Name: context_records context_records_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: context_records context_records_uploader_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.context_records
    ADD CONSTRAINT context_records_uploader_id_fkey FOREIGN KEY (uploader_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: email_verifications email_verifications_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_verifications
    ADD CONSTRAINT email_verifications_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: git_refs git_refs_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.git_refs
    ADD CONSTRAINT git_refs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: hidden_content hidden_content_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.hidden_content
    ADD CONSTRAINT hidden_content_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: instance_logos instance_logos_blob_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_logos
    ADD CONSTRAINT instance_logos_blob_sha256_fkey FOREIGN KEY (blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: instance_logos instance_logos_updated_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instance_logos
    ADD CONSTRAINT instance_logos_updated_by_fkey FOREIGN KEY (updated_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: instruction_lessons instruction_lessons_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instruction_lessons
    ADD CONSTRAINT instruction_lessons_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: instruction_lessons instruction_lessons_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instruction_lessons
    ADD CONSTRAINT instruction_lessons_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: instruction_lessons instruction_lessons_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instruction_lessons
    ADD CONSTRAINT instruction_lessons_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: instruction_lessons instruction_lessons_thread_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.instruction_lessons
    ADD CONSTRAINT instruction_lessons_thread_id_fkey FOREIGN KEY (thread_id) REFERENCES public.mr_threads(id) ON DELETE CASCADE;


--
-- Name: invitations invitations_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: invitations invitations_used_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_used_by_fkey FOREIGN KEY (used_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: issue_assignees issue_assignees_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_assignees
    ADD CONSTRAINT issue_assignees_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_assignees issue_assignees_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_assignees
    ADD CONSTRAINT issue_assignees_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: issue_labels issue_labels_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT issue_labels_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE CASCADE;


--
-- Name: issue_labels issue_labels_label_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT issue_labels_label_id_fkey FOREIGN KEY (label_id) REFERENCES public.labels(id) ON DELETE CASCADE;


--
-- Name: issues issues_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: issues issues_milestone_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_milestone_id_fkey FOREIGN KEY (milestone_id) REFERENCES public.milestones(id) ON DELETE SET NULL;


--
-- Name: issues issues_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: labels labels_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.labels
    ADD CONSTRAINT labels_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: login_challenges login_challenges_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.login_challenges
    ADD CONSTRAINT login_challenges_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: merge_queue_candidates merge_queue_candidates_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_candidates
    ADD CONSTRAINT merge_queue_candidates_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: merge_queue_entries merge_queue_entries_added_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_entries
    ADD CONSTRAINT merge_queue_entries_added_by_fkey FOREIGN KEY (added_by) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: merge_queue_entries merge_queue_entries_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_entries
    ADD CONSTRAINT merge_queue_entries_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: merge_queue_entries merge_queue_entries_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_queue_entries
    ADD CONSTRAINT merge_queue_entries_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: merge_requests merge_requests_accountable_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_accountable_id_fkey FOREIGN KEY (accountable_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_accountable_offer_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_accountable_offer_id_fkey FOREIGN KEY (accountable_offer_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_auto_merge_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_auto_merge_by_fkey FOREIGN KEY (auto_merge_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_merged_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_merged_by_fkey FOREIGN KEY (merged_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_milestone_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_milestone_id_fkey FOREIGN KEY (milestone_id) REFERENCES public.milestones(id) ON DELETE SET NULL;


--
-- Name: merge_requests merge_requests_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: merge_requests merge_requests_source_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.merge_requests
    ADD CONSTRAINT merge_requests_source_repo_id_fkey FOREIGN KEY (source_repo_id) REFERENCES public.repositories(id) ON DELETE SET NULL;


--
-- Name: milestones milestones_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT milestones_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: mr_ai_disclosures mr_ai_disclosures_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ai_disclosures
    ADD CONSTRAINT mr_ai_disclosures_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_ai_disclosures mr_ai_disclosures_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ai_disclosures
    ADD CONSTRAINT mr_ai_disclosures_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_assignees mr_assignees_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_assignees
    ADD CONSTRAINT mr_assignees_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_assignees mr_assignees_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_assignees
    ADD CONSTRAINT mr_assignees_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: mr_change_aliases mr_change_aliases_bound_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_aliases
    ADD CONSTRAINT mr_change_aliases_bound_by_fkey FOREIGN KEY (bound_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_change_aliases mr_change_aliases_change_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_aliases
    ADD CONSTRAINT mr_change_aliases_change_id_fkey FOREIGN KEY (change_id) REFERENCES public.mr_changes(id) ON DELETE CASCADE;


--
-- Name: mr_change_aliases mr_change_aliases_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_aliases
    ADD CONSTRAINT mr_change_aliases_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_change_versions mr_change_versions_change_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_versions
    ADD CONSTRAINT mr_change_versions_change_id_fkey FOREIGN KEY (change_id) REFERENCES public.mr_changes(id) ON DELETE CASCADE;


--
-- Name: mr_change_versions mr_change_versions_revision_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_change_versions
    ADD CONSTRAINT mr_change_versions_revision_id_fkey FOREIGN KEY (revision_id) REFERENCES public.mr_revisions(id) ON DELETE CASCADE;


--
-- Name: mr_changes mr_changes_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_changes
    ADD CONSTRAINT mr_changes_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_checkouts mr_checkouts_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_checkouts
    ADD CONSTRAINT mr_checkouts_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_checkouts mr_checkouts_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_checkouts
    ADD CONSTRAINT mr_checkouts_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: mr_group_members mr_group_members_group_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_group_members
    ADD CONSTRAINT mr_group_members_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.mr_groups(id) ON DELETE CASCADE;


--
-- Name: mr_group_members mr_group_members_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_group_members
    ADD CONSTRAINT mr_group_members_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_groups mr_groups_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_groups
    ADD CONSTRAINT mr_groups_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_labels mr_labels_label_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_labels
    ADD CONSTRAINT mr_labels_label_id_fkey FOREIGN KEY (label_id) REFERENCES public.labels(id) ON DELETE CASCADE;


--
-- Name: mr_labels mr_labels_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_labels
    ADD CONSTRAINT mr_labels_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_landings mr_landings_accountable_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_accountable_id_fkey FOREIGN KEY (accountable_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_landings mr_landings_landed_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_landed_by_fkey FOREIGN KEY (landed_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_landings mr_landings_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_landings mr_landings_outcome_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_outcome_mr_id_fkey FOREIGN KEY (outcome_mr_id) REFERENCES public.merge_requests(id) ON DELETE SET NULL;


--
-- Name: mr_landings mr_landings_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: mr_landings mr_landings_reviewed_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_landings
    ADD CONSTRAINT mr_landings_reviewed_by_fkey FOREIGN KEY (reviewed_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_ledger mr_ledger_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ledger
    ADD CONSTRAINT mr_ledger_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_ledger mr_ledger_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_ledger
    ADD CONSTRAINT mr_ledger_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_readiness mr_readiness_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_readiness
    ADD CONSTRAINT mr_readiness_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_review_reminders mr_review_reminders_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_review_reminders
    ADD CONSTRAINT mr_review_reminders_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_review_viewed_files mr_review_viewed_files_review_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_review_viewed_files
    ADD CONSTRAINT mr_review_viewed_files_review_id_fkey FOREIGN KEY (review_id) REFERENCES public.mr_reviews(id) ON DELETE CASCADE;


--
-- Name: mr_reviewers mr_reviewers_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviewers
    ADD CONSTRAINT mr_reviewers_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_reviewers mr_reviewers_requested_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviewers
    ADD CONSTRAINT mr_reviewers_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_reviewers mr_reviewers_team_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviewers
    ADD CONSTRAINT mr_reviewers_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;


--
-- Name: mr_reviewers mr_reviewers_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviewers
    ADD CONSTRAINT mr_reviewers_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: mr_reviews mr_reviews_change_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_change_id_fkey FOREIGN KEY (change_id) REFERENCES public.mr_changes(id) ON DELETE CASCADE;


--
-- Name: mr_reviews mr_reviews_defer_team_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_defer_team_id_fkey FOREIGN KEY (defer_team_id) REFERENCES public.teams(id) ON DELETE SET NULL;


--
-- Name: mr_reviews mr_reviews_defer_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_defer_user_id_fkey FOREIGN KEY (defer_user_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_reviews mr_reviews_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_reviews mr_reviews_reviewer_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_reviews
    ADD CONSTRAINT mr_reviews_reviewer_id_fkey FOREIGN KEY (reviewer_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_revisions mr_revisions_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_revisions
    ADD CONSTRAINT mr_revisions_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_revisions mr_revisions_pushed_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_revisions
    ADD CONSTRAINT mr_revisions_pushed_by_fkey FOREIGN KEY (pushed_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_saved_views mr_saved_views_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_saved_views
    ADD CONSTRAINT mr_saved_views_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: mr_saved_views mr_saved_views_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_saved_views
    ADD CONSTRAINT mr_saved_views_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: mr_thread_comments mr_thread_comments_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_comments
    ADD CONSTRAINT mr_thread_comments_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_thread_comments mr_thread_comments_thread_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_comments
    ADD CONSTRAINT mr_thread_comments_thread_id_fkey FOREIGN KEY (thread_id) REFERENCES public.mr_threads(id) ON DELETE CASCADE;


--
-- Name: mr_thread_findings mr_thread_findings_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_thread_findings mr_thread_findings_resolved_by_status_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_resolved_by_status_fkey FOREIGN KEY (resolved_by_status) REFERENCES public.commit_statuses(id) ON DELETE SET NULL;


--
-- Name: mr_thread_findings mr_thread_findings_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_status_id_fkey FOREIGN KEY (status_id) REFERENCES public.commit_statuses(id) ON DELETE SET NULL;


--
-- Name: mr_thread_findings mr_thread_findings_thread_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_thread_findings
    ADD CONSTRAINT mr_thread_findings_thread_id_fkey FOREIGN KEY (thread_id) REFERENCES public.mr_threads(id) ON DELETE CASCADE;


--
-- Name: mr_threads mr_threads_addressed_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_addressed_by_fkey FOREIGN KEY (addressed_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_threads mr_threads_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_threads mr_threads_brief_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_brief_id_fkey FOREIGN KEY (brief_id) REFERENCES public.change_briefs(id) ON DELETE CASCADE;


--
-- Name: mr_threads mr_threads_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_threads mr_threads_resolved_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_threads
    ADD CONSTRAINT mr_threads_resolved_by_fkey FOREIGN KEY (resolved_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: mr_viewed_files mr_viewed_files_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_files
    ADD CONSTRAINT mr_viewed_files_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_viewed_files mr_viewed_files_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_files
    ADD CONSTRAINT mr_viewed_files_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: mr_viewed_hunks mr_viewed_hunks_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_hunks
    ADD CONSTRAINT mr_viewed_hunks_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: mr_viewed_hunks mr_viewed_hunks_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mr_viewed_hunks
    ADD CONSTRAINT mr_viewed_hunks_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: new_account_use new_account_use_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.new_account_use
    ADD CONSTRAINT new_account_use_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: notifications notifications_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: notifications notifications_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: oidc_identities oidc_identities_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_identities
    ADD CONSTRAINT oidc_identities_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: oidc_states oidc_states_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oidc_states
    ADD CONSTRAINT oidc_states_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: org_members org_members_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.org_members
    ADD CONSTRAINT org_members_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: org_members org_members_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.org_members
    ADD CONSTRAINT org_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: organizations organizations_avatar_blob_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.organizations
    ADD CONSTRAINT organizations_avatar_blob_sha256_fkey FOREIGN KEY (avatar_blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: organizations organizations_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.organizations
    ADD CONSTRAINT organizations_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id);


--
-- Name: password_resets password_resets_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.password_resets
    ADD CONSTRAINT password_resets_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: project_watches project_watches_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_watches
    ADD CONSTRAINT project_watches_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: project_watches project_watches_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.project_watches
    ADD CONSTRAINT project_watches_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: push_events push_events_pusher_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.push_events
    ADD CONSTRAINT push_events_pusher_id_fkey FOREIGN KEY (pusher_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: push_events push_events_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.push_events
    ADD CONSTRAINT push_events_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: recovery_codes recovery_codes_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.recovery_codes
    ADD CONSTRAINT recovery_codes_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: ref_updates ref_updates_push_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ref_updates
    ADD CONSTRAINT ref_updates_push_id_fkey FOREIGN KEY (push_id) REFERENCES public.push_events(id) ON DELETE CASCADE;


--
-- Name: release_assets release_assets_blob_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.release_assets
    ADD CONSTRAINT release_assets_blob_sha256_fkey FOREIGN KEY (blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: release_assets release_assets_release_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.release_assets
    ADD CONSTRAINT release_assets_release_id_fkey FOREIGN KEY (release_id) REFERENCES public.releases(id) ON DELETE CASCADE;


--
-- Name: releases releases_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: releases releases_corrected_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_corrected_by_fkey FOREIGN KEY (corrected_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: releases releases_published_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_published_by_fkey FOREIGN KEY (published_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: releases releases_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: releases releases_withdrawn_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.releases
    ADD CONSTRAINT releases_withdrawn_by_fkey FOREIGN KEY (withdrawn_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: repo_collaborators repo_collaborators_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_collaborators
    ADD CONSTRAINT repo_collaborators_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_collaborators repo_collaborators_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_collaborators
    ADD CONSTRAINT repo_collaborators_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: repo_forks repo_forks_parent_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_forks
    ADD CONSTRAINT repo_forks_parent_id_fkey FOREIGN KEY (parent_id) REFERENCES public.repositories(id) ON DELETE SET NULL;


--
-- Name: repo_forks repo_forks_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_forks
    ADD CONSTRAINT repo_forks_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_forks repo_forks_requested_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_forks
    ADD CONSTRAINT repo_forks_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: repo_imports repo_imports_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_imports
    ADD CONSTRAINT repo_imports_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_imports repo_imports_requested_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_imports
    ADD CONSTRAINT repo_imports_requested_by_fkey FOREIGN KEY (requested_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: repo_redirects repo_redirects_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_redirects
    ADD CONSTRAINT repo_redirects_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id);


--
-- Name: repo_redirects repo_redirects_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_redirects
    ADD CONSTRAINT repo_redirects_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_team_access repo_team_access_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_team_access
    ADD CONSTRAINT repo_team_access_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_team_access repo_team_access_team_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_team_access
    ADD CONSTRAINT repo_team_access_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;


--
-- Name: repo_visits repo_visits_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_visits
    ADD CONSTRAINT repo_visits_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: repo_visits repo_visits_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repo_visits
    ADD CONSTRAINT repo_visits_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: report_comments report_comments_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_comments
    ADD CONSTRAINT report_comments_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: report_comments report_comments_report_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_comments
    ADD CONSTRAINT report_comments_report_id_fkey FOREIGN KEY (report_id) REFERENCES public.reports(id) ON DELETE CASCADE;


--
-- Name: report_events report_events_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_events
    ADD CONSTRAINT report_events_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: report_events report_events_report_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_events
    ADD CONSTRAINT report_events_report_id_fkey FOREIGN KEY (report_id) REFERENCES public.reports(id) ON DELETE CASCADE;


--
-- Name: report_files report_files_blob_sha256_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_files
    ADD CONSTRAINT report_files_blob_sha256_fkey FOREIGN KEY (blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: report_files report_files_report_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_files
    ADD CONSTRAINT report_files_report_id_fkey FOREIGN KEY (report_id) REFERENCES public.reports(id) ON DELETE CASCADE;


--
-- Name: report_files report_files_uploader_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_files
    ADD CONSTRAINT report_files_uploader_id_fkey FOREIGN KEY (uploader_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: report_people report_people_added_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_people
    ADD CONSTRAINT report_people_added_by_fkey FOREIGN KEY (added_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: report_people report_people_report_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_people
    ADD CONSTRAINT report_people_report_id_fkey FOREIGN KEY (report_id) REFERENCES public.reports(id) ON DELETE CASCADE;


--
-- Name: report_people report_people_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.report_people
    ADD CONSTRAINT report_people_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: reports reports_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reports
    ADD CONSTRAINT reports_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE SET NULL;


--
-- Name: reports reports_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reports
    ADD CONSTRAINT reports_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: reports reports_reporter_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.reports
    ADD CONSTRAINT reports_reporter_id_fkey FOREIGN KEY (reporter_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: repositories repositories_fork_parent_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repositories
    ADD CONSTRAINT repositories_fork_parent_id_fkey FOREIGN KEY (fork_parent_id) REFERENCES public.repositories(id) ON DELETE SET NULL;


--
-- Name: repositories repositories_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repositories
    ADD CONSTRAINT repositories_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id);


--
-- Name: runner_registrations runner_registrations_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_registrations
    ADD CONSTRAINT runner_registrations_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: runner_registrations runner_registrations_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_registrations
    ADD CONSTRAINT runner_registrations_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: runner_registrations runner_registrations_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_registrations
    ADD CONSTRAINT runner_registrations_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: runner_tests runner_tests_runner_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runner_tests
    ADD CONSTRAINT runner_tests_runner_id_fkey FOREIGN KEY (runner_id) REFERENCES public.runners(id) ON DELETE CASCADE;


--
-- Name: runners runners_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: runners runners_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: runners runners_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.runners
    ADD CONSTRAINT runners_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: secret_allowances secret_allowances_created_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.secret_allowances
    ADD CONSTRAINT secret_allowances_created_by_fkey FOREIGN KEY (created_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: secret_allowances secret_allowances_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.secret_allowances
    ADD CONSTRAINT secret_allowances_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: secret_rejections secret_rejections_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.secret_rejections
    ADD CONSTRAINT secret_rejections_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: sessions sessions_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: ssh_keys ssh_keys_added_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ssh_keys
    ADD CONSTRAINT ssh_keys_added_by_fkey FOREIGN KEY (added_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: ssh_keys ssh_keys_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ssh_keys
    ADD CONSTRAINT ssh_keys_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: ssh_keys ssh_keys_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ssh_keys
    ADD CONSTRAINT ssh_keys_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: stars stars_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.stars
    ADD CONSTRAINT stars_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: stars stars_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.stars
    ADD CONSTRAINT stars_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: status_annotations status_annotations_status_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.status_annotations
    ADD CONSTRAINT status_annotations_status_id_fkey FOREIGN KEY (status_id) REFERENCES public.commit_statuses(id) ON DELETE CASCADE;


--
-- Name: subscriptions subscriptions_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT subscriptions_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: subscriptions subscriptions_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT subscriptions_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: tag_rules tag_rules_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tag_rules
    ADD CONSTRAINT tag_rules_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: task_tokens task_tokens_ci_job_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.task_tokens
    ADD CONSTRAINT task_tokens_ci_job_id_fkey FOREIGN KEY (ci_job_id) REFERENCES public.ci_jobs(id) ON DELETE CASCADE;


--
-- Name: task_tokens task_tokens_order_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.task_tokens
    ADD CONSTRAINT task_tokens_order_id_fkey FOREIGN KEY (order_id) REFERENCES public.work_orders(id) ON DELETE CASCADE;


--
-- Name: team_members team_members_team_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_team_id_fkey FOREIGN KEY (team_id) REFERENCES public.teams(id) ON DELETE CASCADE;


--
-- Name: team_members team_members_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.team_members
    ADD CONSTRAINT team_members_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: teams teams_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: timeline_events timeline_events_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.timeline_events
    ADD CONSTRAINT timeline_events_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: timeline_events timeline_events_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.timeline_events
    ADD CONSTRAINT timeline_events_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: totp_credentials totp_credentials_key_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.totp_credentials
    ADD CONSTRAINT totp_credentials_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.encryption_keys(key_id);


--
-- Name: totp_credentials totp_credentials_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.totp_credentials
    ADD CONSTRAINT totp_credentials_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: tree_last_changes tree_last_changes_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tree_last_changes
    ADD CONSTRAINT tree_last_changes_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: trusted_contributors trusted_contributors_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.trusted_contributors
    ADD CONSTRAINT trusted_contributors_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id) ON DELETE CASCADE;


--
-- Name: trusted_contributors trusted_contributors_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.trusted_contributors
    ADD CONSTRAINT trusted_contributors_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: trusted_contributors trusted_contributors_trusted_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.trusted_contributors
    ADD CONSTRAINT trusted_contributors_trusted_by_fkey FOREIGN KEY (trusted_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: trusted_contributors trusted_contributors_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.trusted_contributors
    ADD CONSTRAINT trusted_contributors_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: user_emails user_emails_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.user_emails
    ADD CONSTRAINT user_emails_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: users users_avatar_blob_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_avatar_blob_fkey FOREIGN KEY (avatar_blob_sha256) REFERENCES public.blobs(sha256);


--
-- Name: users users_namespace_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_namespace_id_fkey FOREIGN KEY (namespace_id) REFERENCES public.namespaces(id);


--
-- Name: users users_stopped_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_stopped_by_fkey FOREIGN KEY (stopped_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: webauthn_ceremonies webauthn_ceremonies_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webauthn_ceremonies
    ADD CONSTRAINT webauthn_ceremonies_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: webauthn_credentials webauthn_credentials_user_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webauthn_credentials
    ADD CONSTRAINT webauthn_credentials_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: webhook_attempts webhook_attempts_delivery_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_attempts
    ADD CONSTRAINT webhook_attempts_delivery_id_fkey FOREIGN KEY (delivery_id) REFERENCES public.webhook_deliveries(id) ON DELETE CASCADE;


--
-- Name: webhook_deliveries webhook_deliveries_redelivery_of_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_deliveries
    ADD CONSTRAINT webhook_deliveries_redelivery_of_fkey FOREIGN KEY (redelivery_of) REFERENCES public.webhook_deliveries(id) ON DELETE SET NULL;


--
-- Name: webhook_deliveries webhook_deliveries_webhook_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_deliveries
    ADD CONSTRAINT webhook_deliveries_webhook_id_fkey FOREIGN KEY (webhook_id) REFERENCES public.webhooks(id) ON DELETE CASCADE;


--
-- Name: webhooks webhooks_key_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhooks
    ADD CONSTRAINT webhooks_key_id_fkey FOREIGN KEY (key_id) REFERENCES public.encryption_keys(key_id);


--
-- Name: webhooks webhooks_org_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhooks
    ADD CONSTRAINT webhooks_org_id_fkey FOREIGN KEY (org_id) REFERENCES public.organizations(id) ON DELETE CASCADE;


--
-- Name: webhooks webhooks_principal_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhooks
    ADD CONSTRAINT webhooks_principal_id_fkey FOREIGN KEY (principal_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: webhooks webhooks_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhooks
    ADD CONSTRAINT webhooks_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: work_order_events work_order_events_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_events
    ADD CONSTRAINT work_order_events_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: work_order_events work_order_events_order_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_events
    ADD CONSTRAINT work_order_events_order_id_fkey FOREIGN KEY (order_id) REFERENCES public.work_orders(id) ON DELETE CASCADE;


--
-- Name: work_order_plans work_order_plans_approved_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_plans
    ADD CONSTRAINT work_order_plans_approved_by_fkey FOREIGN KEY (approved_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: work_order_plans work_order_plans_author_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_plans
    ADD CONSTRAINT work_order_plans_author_id_fkey FOREIGN KEY (author_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: work_order_plans work_order_plans_order_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_order_plans
    ADD CONSTRAINT work_order_plans_order_id_fkey FOREIGN KEY (order_id) REFERENCES public.work_orders(id) ON DELETE CASCADE;


--
-- Name: work_orders work_orders_bot_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_bot_id_fkey FOREIGN KEY (bot_id) REFERENCES public.users(id) ON DELETE CASCADE;


--
-- Name: work_orders work_orders_creator_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_creator_id_fkey FOREIGN KEY (creator_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: work_orders work_orders_ended_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_ended_by_fkey FOREIGN KEY (ended_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: work_orders work_orders_issue_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_issue_id_fkey FOREIGN KEY (issue_id) REFERENCES public.issues(id) ON DELETE SET NULL;


--
-- Name: work_orders work_orders_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE SET NULL;


--
-- Name: work_orders work_orders_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.work_orders
    ADD CONSTRAINT work_orders_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: workflow_jobs workflow_jobs_run_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_jobs
    ADD CONSTRAINT workflow_jobs_run_id_fkey FOREIGN KEY (run_id) REFERENCES public.workflow_runs(id) ON DELETE CASCADE;


--
-- Name: workflow_run_attempts workflow_run_attempts_run_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_run_attempts
    ADD CONSTRAINT workflow_run_attempts_run_id_fkey FOREIGN KEY (run_id) REFERENCES public.workflow_runs(id) ON DELETE CASCADE;


--
-- Name: workflow_run_attempts workflow_run_attempts_started_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_run_attempts
    ADD CONSTRAINT workflow_run_attempts_started_by_fkey FOREIGN KEY (started_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: workflow_runs workflow_runs_actor_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: workflow_runs workflow_runs_approved_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_approved_by_fkey FOREIGN KEY (approved_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: workflow_runs workflow_runs_attempt_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_attempt_by_fkey FOREIGN KEY (attempt_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: workflow_runs workflow_runs_cancel_requested_by_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_cancel_requested_by_fkey FOREIGN KEY (cancel_requested_by) REFERENCES public.users(id) ON DELETE SET NULL;


--
-- Name: workflow_runs workflow_runs_mr_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_mr_id_fkey FOREIGN KEY (mr_id) REFERENCES public.merge_requests(id) ON DELETE CASCADE;


--
-- Name: workflow_runs workflow_runs_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_runs
    ADD CONSTRAINT workflow_runs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- Name: workflow_schedules workflow_schedules_repo_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.workflow_schedules
    ADD CONSTRAINT workflow_schedules_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES public.repositories(id) ON DELETE CASCADE;


--
-- PostgreSQL database dump complete
--

\unrestrict kVM7qCIXwqZUBWv4GKuHhFeblSJbndvIbOEesBohwbCriDg3EVaTBpFZZ21Y9XE

