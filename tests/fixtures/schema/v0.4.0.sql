-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Schema and data of Slath 0.4.0 (schema 192), written by `just schema-fixture`.
-- Users: alice, bob, root-admin (password "slath test password"). Don't edit.

--
-- PostgreSQL database dump
--

\restrict ziwbdbSNS4tGr4dX7MR5Qbkzhxoeqpe1lIzwUtiTJ6sFcWhp5mlVK9vLF8N2j1J

-- Dumped from database version 18.7 (Debian 18.7-1.pgdg13+2)
-- Dumped by pg_dump version 18.7 (Debian 18.7-1.pgdg13+2)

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
-- Name: slath_has_mfa(uuid); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.slath_has_mfa(viewer uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    SELECT EXISTS (SELECT 1 FROM totp_credentials WHERE user_id = viewer AND confirmed)
        OR EXISTS (SELECT 1 FROM webauthn_credentials WHERE user_id = viewer)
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
    CONSTRAINT branch_protections_class_rules_check CHECK ((jsonb_typeof(class_rules) = 'array'::text)),
    CONSTRAINT branch_protections_fact_rules_check CHECK ((fact_rules <@ ARRAY['outside_scope'::text, 'dependencies'::text, 'deleted_tests'::text, 'added_binaries'::text, 'mode_changes'::text, 'hidden_characters'::text, 'secrets'::text, 'bot_sign_offs'::text])),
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
    CONSTRAINT commit_statuses_commit_oid_check CHECK ((commit_oid ~ '^[0-9a-f]{40}$'::text)),
    CONSTRAINT commit_statuses_context_check CHECK ((context ~ '^[A-Za-z0-9 ._/:-]{1,100}$'::text)),
    CONSTRAINT commit_statuses_creator_kind_check CHECK ((creator_kind = ANY (ARRAY['user'::text, 'token'::text, 'ci'::text]))),
    CONSTRAINT commit_statuses_description_check CHECK ((length(description) <= 1000)),
    CONSTRAINT commit_statuses_origin_check CHECK ((public.slath_origin_rank(origin) IS NOT NULL)),
    CONSTRAINT commit_statuses_state_check CHECK ((state = ANY (ARRAY['pending'::text, 'success'::text, 'failure'::text, 'error'::text]))),
    CONSTRAINT commit_statuses_target_url_check CHECK ((length(target_url) <= 2048))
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
    CONSTRAINT merge_requests_attention_check CHECK ((attention = ANY (ARRAY['iterating'::text, 'waiting_for_checks'::text, 'ready'::text]))),
    CONSTRAINT merge_requests_auto_merge_strategy_check CHECK ((auto_merge_strategy = ANY (ARRAY['fast-forward'::text, 'rebase'::text, 'merge-commit'::text, 'squash'::text]))),
    CONSTRAINT merge_requests_check CHECK (((state = 'merged'::text) = (merged_at IS NOT NULL))),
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
    CONSTRAINT mr_ledger_kind_check CHECK ((kind = ANY (ARRAY['binding'::text, 'approval_carried'::text, 'approval_stale'::text, 'status_stale'::text, 'target_moved'::text, 'signature_removed'::text, 'one_maintainer_policy'::text, 'accountable'::text, 'review'::text])))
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
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT notifications_subject_kind_check CHECK ((subject_kind = ANY (ARRAY['issue'::text, 'merge_request'::text])))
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
    CONSTRAINT organizations_default_member_role_check CHECK ((default_member_role = ANY (ARRAY['none'::text, 'read'::text]))),
    CONSTRAINT organizations_description_check CHECK ((length(description) <= 500)),
    CONSTRAINT organizations_display_name_check CHECK ((length(display_name) <= 100))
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
    trust_bot_runs boolean DEFAULT false NOT NULL,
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
    stalled_after_days smallint DEFAULT 14 NOT NULL,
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
    CONSTRAINT repositories_push_protection_check CHECK ((push_protection = ANY (ARRAY['block'::text, 'warn'::text, 'off'::text]))),
    CONSTRAINT repositories_review_reminder_days_check CHECK (((cardinality(review_reminder_days) <= 3) AND (1 <= ALL (review_reminder_days)) AND (60 >= ALL (review_reminder_days)))),
    CONSTRAINT repositories_secret_allowance_role_check CHECK ((secret_allowance_role = ANY (ARRAY['write'::text, 'admin'::text]))),
    CONSTRAINT repositories_sensitive_paths_check CHECK ((cardinality(sensitive_paths) <= 100)),
    CONSTRAINT repositories_stalled_after_days_check CHECK (((stalled_after_days >= 1) AND (stalled_after_days <= 365))),
    CONSTRAINT repositories_state_check CHECK ((state = ANY (ARRAY['active'::text, 'archived'::text, 'deleting'::text, 'locked'::text]))),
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
    CONSTRAINT timeline_events_kind_check CHECK ((kind = ANY (ARRAY['closed'::text, 'reopened'::text, 'labeled'::text, 'unlabeled'::text, 'assigned'::text, 'unassigned'::text, 'milestoned'::text, 'demilestoned'::text, 'renamed'::text, 'referenced'::text, 'revision'::text, 'ready'::text, 'draft'::text, 'source_deleted'::text, 'source_restored'::text, 'merged'::text, 'review_requested'::text, 'review_request_removed'::text, 'change_split'::text, 'change_joined'::text, 'change_resolved'::text, 'approvals_carried'::text, 'approvals_stale'::text, 'thread_resolved'::text, 'thread_reopened'::text, 'source_published'::text, 'maintainer_edits_allowed'::text, 'maintainer_edits_disallowed'::text, 'branch_updated'::text, 'auto_merge_set'::text, 'auto_merge_cancelled'::text, 'attention_released'::text, 'thread_addressed'::text, 'changes_landed'::text, 'possibly_landed'::text, 'rest_not_rebased'::text, 'plan_submitted'::text, 'plan_approved'::text, 'accountable_taken'::text, 'accountable_offered'::text, 'accountable_accepted'::text, 'accountable_declined'::text, 'accountable_withdrawn'::text, 'project_changed'::text]))),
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
    CONSTRAINT users_bot_owner_kind_check CHECK ((bot_owner_kind = ANY (ARRAY['user'::text, 'org'::text]))),
    CONSTRAINT users_check CHECK (((kind = 'bot'::text) = ((bot_owner_kind IS NOT NULL) AND (bot_owner_id IS NOT NULL)))),
    CONSTRAINT users_check1 CHECK (((kind = 'human'::text) OR (password_hash IS NULL))),
    CONSTRAINT users_code_font_size_check CHECK (((code_font_size >= 12) AND (code_font_size <= 20))),
    CONSTRAINT users_density_check CHECK ((density = ANY (ARRAY['comfortable'::text, 'compact'::text]))),
    CONSTRAINT users_diff_view_check CHECK ((diff_view = ANY (ARRAY['unified'::text, 'split'::text]))),
    CONSTRAINT users_editor_mode_check CHECK ((editor_mode = ANY (ARRAY['wysiwyg'::text, 'source'::text]))),
    CONSTRAINT users_kind_check CHECK ((kind = ANY (ARRAY['human'::text, 'bot'::text]))),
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
    CONSTRAINT work_orders_check CHECK (((state = 'ended'::text) = ((end_reason IS NOT NULL) AND (ended_at IS NOT NULL)))),
    CONSTRAINT work_orders_check1 CHECK (((target_kind = 'issue'::text) = (mr_id IS NULL))),
    CONSTRAINT work_orders_content_trust_check CHECK ((content_trust = ANY (ARRAY['all'::text, 'members'::text, 'writers'::text]))),
    CONSTRAINT work_orders_end_cause_check CHECK ((end_cause = ANY (ARRAY['bot'::text, 'creator'::text]))),
    CONSTRAINT work_orders_end_reason_check CHECK ((end_reason = ANY (ARRAY['merged'::text, 'closed'::text, 'expired'::text, 'stopped'::text]))),
    CONSTRAINT work_orders_goal_check CHECK (((length(goal) >= 1) AND (length(goal) <= 16384))),
    CONSTRAINT work_orders_instructions_check CHECK (((length(instructions) >= 1) AND (length(instructions) <= 65536))),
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
-- Name: jobs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.jobs ALTER COLUMN id SET DEFAULT nextval('public.jobs_id_seq'::regclass);


--
-- Data for Name: _sqlx_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public._sqlx_migrations (version, description, installed_on, success, checksum, execution_time) FROM stdin;
100	baseline	2026-12-20 01:47:35.396263+00	t	\\x21982106074b838c30a089284f29ef557a0c54c5a2732106e77b2d2da90d0657938e64f7ca57d5796865202fd7c97eab	133816166
101	merge requests	2026-12-20 01:47:35.532113+00	t	\\x161b4fc4267b143a8d2af9e461cae7e0584fd36589bc9baa47e2847606b130c96ba4c281eb50636fd3ff14bb479dfc8e	20200595
102	push protection	2026-12-20 01:47:35.552689+00	t	\\x2012997ef055961e8e714ed20b955c1d8fda1e78e4d3cc89b22e6790c9b6224e0c635be4e8f54e59847eebd642d0d4e1	1995161
103	secret allowances	2026-12-20 01:47:35.555028+00	t	\\x1c993a79e750fde37dbe2ebcbdba84d6089d476608c469abffce4f5d68608f8e662ab270cca72c4138550f457ac42158	5603269
104	secret allowance role	2026-12-20 01:47:35.561055+00	t	\\x6b0b5a549c09e61807f88a2cfd8666b5f1b04d0c5101925931e60688f78a0106e88cfc94907ead7bed9197b3b7b25acd	2232200
105	merge request events	2026-12-20 01:47:35.563563+00	t	\\x5b50c69b4567b502f903ef303334470c77585377cf5a3d817dc8635bc60b9cfdb8cc7d0a5ed27d04d994278f5acb2a47	1893007
106	mr changes	2026-12-20 01:47:35.56569+00	t	\\x030f4c79d0fdad887d5f668ae4b92d3a7c83b2b2224673aa4e1b2791fb6511df95ab5043b38f96ac19fada6a5e4792fd	9758746
107	diff preferences	2026-12-20 01:47:35.575781+00	t	\\x2499930743f4a94d2fae37032af7f54defe7b5de83644efec4725641e8d1a351ab49bd74cebedea5206c1856d5493e78	1519600
108	mr reviews	2026-12-20 01:47:35.577702+00	t	\\x2c9b560e2cde3e624a7bc1e7679e8d0fd869fe3822285fcfd6844503c05d67c334372dfb948ee71de18f471264c260d4	5168725
109	commit statuses	2026-12-20 01:47:35.583229+00	t	\\x8c356f455941d6170f3f48a0167b98e54382939dfbfa44091e4d1c01f42d0202e9d5456c5c2cef45a7dd940fb7235391	4441358
110	mr ledger	2026-12-20 01:47:35.587966+00	t	\\x567a913bc7339ebcf96a5a539dbc5e1bbfbd2d89bb3891c95beb888839b626309475fe75c60b4b79d7dfe6291d798dbc	3752943
111	strict approval dismissal	2026-12-20 01:47:35.591909+00	t	\\xbcd9d1ba0cc84a879a584d3fa42a1ea8f741c385c13be450a70bc08b422e891b9f1bd61a23827cb3f1d6380ebd482f09	1118711
112	mr threads	2026-12-20 01:47:35.59327+00	t	\\xc2830fe455720c5b69ee35fee277f2919e9fe884d94ca4a419495970b4ed092be58dc35d9ec8536682385468c094c099	9839318
113	repo forks	2026-12-20 01:47:35.60348+00	t	\\xa0ca72aa898f305ef689735e0a58cb1077218698642f27e21109a551e6c4fe8e584950bacead977c1e68f1d5649ea553	4624044
114	locked forks	2026-12-20 01:47:35.60834+00	t	\\xac6f3d7171c899042083ec4f7bccaedcb08c44642c4eb17a116541fbccacdd88b5074f2fec5f4cc943064d3b9598cc30	1173976
115	fork merge requests	2026-12-20 01:47:35.609696+00	t	\\xdaa2029dae3bea07d676f935f319fae31ff9e08dd0c290f53ec1f23395557a0d7be8e4fa1e97d780324a63e96e075167	1537725
116	mr source findings	2026-12-20 01:47:35.611546+00	t	\\x27e2d0e45c03b834d69b207a96748f32584973c6e0d75ad5e3051f5a4de20ad162fc9aa8e65746d145dbe6f663c7ba1e	842557
117	maintainer edit events	2026-12-20 01:47:35.612563+00	t	\\xf1501f378037602d2af821ff85e6eb736f0e5d18bee0304fd116e8aa85d4f7173e7e54efc6f3fc371035aac5f7e5b8d0	1134129
118	branch updated events	2026-12-20 01:47:35.61389+00	t	\\x81d988a6ad8718200fbd65d7caae1e5623950891091cc91143c0522f9bf492038894c226d0766d5a4f706a8a049ebe29	1320794
119	auto merge	2026-12-20 01:47:35.615479+00	t	\\x48cc7cbe480becebbfda0aa8a06f393d19dcb1f67a9f19df23439c4c64e8992510f2323cf3572088961297b00ca4606e	2085442
120	deploy keys	2026-12-20 01:47:35.617874+00	t	\\x4c885a31681749434b7d4de02cf623e9e6bbbe474a100d4d7508976be8daa57f5e3d2af4960b242a502ef47ea1d67e70	3136243
121	vcs tool	2026-12-20 01:47:35.621309+00	t	\\x4cb2a798da370ce33626c78f265276409018411e7b7135b5f076126aaca18f2a53d957c36d9fa3e19abfb76650656bd2	1402678
122	mr checkouts	2026-12-20 01:47:35.622899+00	t	\\xbdd967ef9d2ee85e895bd50609825c22fff5aa67896de44a974fbda39d2392b761610fd80684c90e6d96f2f401130c74	2705358
123	approval coverage	2026-12-20 01:47:35.625817+00	t	\\x78e445e21e5f90d12d3f3eac7bb83c50bfe5709e3986d76eadf508bc1bf174b9dd9877f3bf480b1587bef61726ea3316	2858447
124	intentional secrets	2026-12-20 01:47:35.628922+00	t	\\xf793a0c2cdbf4c1804ed1d0dabc6c3f8fea739e3a3d894b16afb01b2d7a7871ecabddc5d59a5cb0d818b43beb383564a	1518127
125	allowance descriptions	2026-12-20 01:47:35.630602+00	t	\\x626389f12c69ee56c0e2af248aba287958e4ee2b9d6cc86f3f7aae7412531ea851bdfec0d1c80b598a9a6fb3075da128	871963
126	webhooks	2026-12-20 01:47:35.631659+00	t	\\x7ad23cef2c2b253618276cb65e1322f7c1fddd3a563a01bb328a30fa86afcc1cad4c50d86b5b7537b9087950bcf13900	10084092
127	bot owners	2026-12-20 01:47:35.64208+00	t	\\x9b31b3bd1e433ce41b5d61703d5ad1efcd3158bff51258ca5bcf8ba007981159b6c1fc845b9af3a3ec96ea8cbd0e2d11	2311300
128	status annotations	2026-12-20 01:47:35.644634+00	t	\\x83a98e735a4630a237ed199bf72df0a77a64d9afcebe7b613b2f347d9e958f7e7319062737fec1356852dfab3f65f46b	3111397
129	finding threads	2026-12-20 01:47:35.647919+00	t	\\x020278e15a99993113c61ec3e67c9124665d09fc88b5c5e0e906c78122690eda60ca929b6728b572c79da105ad49043d	4767086
130	bot stop	2026-12-20 01:47:35.653044+00	t	\\xf77f6753307806c0009ff4a93848e99d585c2f4b5597d49b65a6e00ec978413bd6f2138857f95830ec73d57bdc980666	2444273
131	bot freezes	2026-12-20 01:47:35.655892+00	t	\\x7404d69cd9eb01bf3db1ce5fba5556782efbaaac3a9fa7a73b2374c4a1bb9e819e50d15d08e4f16b08c723ecaa4b0c53	3454908
132	sensitive paths	2026-12-20 01:47:35.659751+00	t	\\x7d0de67c33a0ee626973864f560036964bdac60edc8fd6be2999d53941198214c779ca95617e9b55fe953471324f148a	2509276
133	mr attention	2026-12-20 01:47:35.662656+00	t	\\xfb33783f15d232e6bc5b74bbe561c4aba49220ab0c8c9b6d1bc14f8c28d8da89c60a748adf13ec479459d0a687642b29	3556650
134	text origins	2026-12-20 01:47:35.666424+00	t	\\x908432b78940589a7639bfc7291c6d9d018dde14026a8c34c34c275b50300b392d8c889f36d1b0521d5eca276adcd46d	9183395
135	thread addressed	2026-12-20 01:47:35.675995+00	t	\\x796a18412862040bc167c6c6d7ff34f71f0c86e727e48c77846cedc233b1d8e38a038d2a0d6e9b6fb4e251fa65bb9f45	2614485
136	user emails	2026-12-20 01:47:35.678899+00	t	\\x1c23344341349a11dec751ce88d33daf139eeb8d8e839b0c35d5b2943476a31112847ce01535c3c719a9945e00761a3c	3461580
137	bot commits	2026-12-20 01:47:35.682574+00	t	\\x95f93662bcf02f1997a90f471c7c250a6777ab245a8ed5961cf56c1ca866f9f999dd094a85f16cf9e91c67e5b053ed33	2938008
138	resolving replies	2026-12-20 01:47:35.685734+00	t	\\xe27b0c4860998c401daa9dcde0f5f32702508736ccba1b011970020e16a644ffb533f049d4763990260dd3601092acdf	1248747
139	instance logos	2026-12-20 01:47:35.687178+00	t	\\x18c68ad2e80e93f46d0f8e858e6cadfd9d234bc0b03060859d8c5ebdcaefea0921cd513c0e1ae65aed49ee05b583ee19	4220298
140	landed by push	2026-12-20 01:47:35.691775+00	t	\\xfa3cc576756b762aa8808a2c2cee0e114ae84b70595a2b79da2e424bc769c508b6d77b78e8c197028efb2bb055b6e2d1	1334049
141	changes landed	2026-12-20 01:47:35.693365+00	t	\\x3fb7ecd774b5ecd5f82a7109d0835d69391a791057feae75a7e7e833f2dacd00faa564422e4f315fc8c39f9732c3f76c	1658293
142	change reviews	2026-12-20 01:47:35.69524+00	t	\\x85311c5e8b0ab64055e1debcf5001f262797ff148c7f58b88ba20fd41831dc5f9945001ccaf762f472c0e10537e6c49c	1966427
143	rest not rebased	2026-12-20 01:47:35.697441+00	t	\\xcca5e3987312185869285d87b2c677ed2e24e2f3d76de26a55865af402f84645f402efde613b8c99724f1795d8a9a358	1161221
144	mr readiness	2026-12-20 01:47:35.698783+00	t	\\x64b32ebeaec57051d4e391d4f5231a9f092d07d7bebad4b6981a571beca97192136f889187b5c5621d62ced6e388d0cd	5140343
145	mr readiness rows	2026-12-20 01:47:35.70414+00	t	\\x0c49818448556928b02ad3b9aa936cd3e955df0902a020f2db4ced7b227710ab9d0c8257a64a28c60d4273aa09319edf	1870495
146	mr saved views	2026-12-20 01:47:35.706194+00	t	\\xa55a16822017d0fe207f35c949706493f9620ca1d9ab34293df5374fe388f952de9ea7bd69690d27fd5781ac99caac3a	5366901
147	stalled after days	2026-12-20 01:47:35.711879+00	t	\\x43a3ede39e9b15a94312e5eb098ff261d507081fba16f4a681bac253d7a3fec5027162ac9fe7539b967a7e297ff981ee	2032622
148	change source prefix	2026-12-20 01:47:35.714132+00	t	\\x3300f8da7de2b6b2018c8e04dc7d1cdf8522b2c68d311eddb6f1e0918ca0d4f9bb27ef69b51e6dca9905f99ff53a5ac4	2065806
149	webhook payload	2026-12-20 01:47:35.716376+00	t	\\xd7385b5d70fd84713a5c3eb7573839e5a12b57d23d2d94d039d7856f0b017b37f8f2818922f924c860ece2b8d010f8b1	1285646
150	deferring approvals	2026-12-20 01:47:35.717885+00	t	\\xbc4d689a39f9ee28c4dbb6f38616ea9ef442d34784ae75017c6034846870baa8c3f3dc9d5d5d2f1fdf23ff640c94e611	2616238
151	viewed hunks	2026-12-20 01:47:35.720823+00	t	\\x7972a6081d42f4f35dbc73ef2cc1aad1e8cb5cc24af97d9e77d8dbb162705998736b68bd6022c3095a9ace01ff01f4a7	3690174
152	hunk coverage	2026-12-20 01:47:35.724771+00	t	\\x9a0db3387855560fdecf674ec2b5216a6f70821aa34314c6bf9d5137d0a52759659a46e5c36254a9fd52ded317ea6c01	1502107
153	single key shortcuts	2026-12-20 01:47:35.726494+00	t	\\xb92655571912e4e2291ddcdd5cf72a484311b2a6765fe884dc8e43a5e1f4852f9e0bbc5ada47715b99c7ed6c82c92e8d	1935218
154	mr groups	2026-12-20 01:47:35.72872+00	t	\\x1b7cd5beac6d5cb3922a4dc3d5a2c003c0ce2748db6a23bc0d48e306a7c338c3725ef637cbb145ea295381abf0979979	5258045
155	one maintainer policy	2026-12-20 01:47:35.734251+00	t	\\x9b955341e16a660172bef4ccaeb068336564d699e8024b3e3348748b42f57d84a546feafc8c10b9dc627667eaf38c1cd	2142090
156	context records	2026-12-20 01:47:35.736613+00	t	\\xe831ecbfdd7c5b55bd8d7a5a6bba75d1a9ad658ebd9d33877d595f709fe1a806b6805e456a486f6caa974f603db097ab	12422154
157	context visibility	2026-12-20 01:47:35.749552+00	t	\\xfb90f06fe9a1fdbfa8735af9859c3d4678c66fd20710be27f9d7e98bd743cbc52faed772f0e7bb078620861b63fcff6a	2512101
158	context tombstones	2026-12-20 01:47:35.752261+00	t	\\x111c3a9d67095f142778fd60f1b22104a30bcab46ce8254dd599e7f3afb26d9ad94cbc9c26ad1aafa7552fa442423c89	4145948
159	change briefs	2026-12-20 01:47:35.756752+00	t	\\x676ff8064e6f1bd6bb3d24049eccfdf480f143bb646b7242eb259d8264f9041b7b748bb25636209b1fdf56ae354402dc	6717853
160	brief threads	2026-12-20 01:47:35.763734+00	t	\\x80f1da549f9372e99ae6801b910f7395ecb149e7e08814a8779f4d395773ee13c2d5eb7aee002f054cd2c433302e5246	2820225
161	work orders	2026-12-20 01:47:35.766783+00	t	\\x90e6fd20e548edbe26d0056589819357df137c99aedb9c03a6a8f58ae4f9099fa602335dff4ddb1ad81eebba7d5f8e9b	18450999
162	work order content trust	2026-12-20 01:47:35.785644+00	t	\\x2045b35e6a00045167556e320c0d5bf99a0a74f60f41f99249d6d224cbe65cd73dc6758320a2982f8bedaaa615ac1cd5	1881737
163	protection fact rules	2026-12-20 01:47:35.787724+00	t	\\x33ea89992378fe59aa37623f5c4e94b8aa542045a6202cef0fd7e25f2ad0dd7fde3af32c2497edb37b5174ce346c189e	2051939
164	structured briefs	2026-12-20 01:47:35.790017+00	t	\\x40a80d7a22aea4678e0573c39544b5d67f5069fcd7b0639d6ec602a10fe5d91f638cd0ca1f70d25451af5424ae4cdd48	3661550
165	merge request briefs	2026-12-20 01:47:35.794042+00	t	\\x20547c2f7092c6ee0c0a922a11bd86e92b00af5b5bdb463ac538a680d32e840425a88f3531284790c33c24ef16db7913	2220298
166	protection class rules	2026-12-20 01:47:35.79647+00	t	\\xe96a5f4a932a949c67f704e1569a127a1ded275dba36c06205c8e58b4af2995cc3decc1ec1c64c1e5ce93bb1a5fb469c	1758983
167	work order plans	2026-12-20 01:47:35.798447+00	t	\\x5eecb17a9b02507a472d644c7e6334a8ff11237c366b9ba84656bcb28cb62ba439b4f3408dfd3e0d5ac044f777ca310e	6928121
168	hidden characters fact rule	2026-12-20 01:47:35.805712+00	t	\\x713433af3a85055fdcd2d91ebdd594ff1aa180b11ddf3053f1af94fee51b3d4f23897d846d1bc612a6df62389c28b112	1197359
169	work order event detail	2026-12-20 01:47:35.807116+00	t	\\x6fd2735743124a6d2a239f2c8daa3a3a42359bbf3db86ed412b6f4d209f160ac6cc7314193a66f43faf36f12dbd12c7d	1025945
170	accountable person	2026-12-20 01:47:35.808458+00	t	\\x18dd9a9038f670c52096da366eca7371fe8c5bd83473ef6ee277e1323990559e16571d978536c26e90b7f8ed9ed598f2	4162960
171	bot sign off fact rule	2026-12-20 01:47:35.812868+00	t	\\xc79c54204a91a2ae3e8f7268a35c219a40469ed9e3f5efc690ca5841c83ec8b88eb6dcc4c8dfac5f0e226e99b157885d	1508368
172	ai involvement	2026-12-20 01:47:35.814626+00	t	\\xf37d670d89da084b6ca241d76e90f4d02f83bb26ef83722e54e6b17b324f4d0f04203884efbdae8a1a9aee839a1c1497	2901139
173	ai disclosure	2026-12-20 01:47:35.817836+00	t	\\x8bd386573cf90ac05944523323262dcc7b0c1ded972846acca9dba64f01f603db89411fdadbdde4c3e785389f80edbe7	7064359
174	ai involvement filters	2026-12-20 01:47:35.825193+00	t	\\x39c0ef89f71aeb6f285c53738bdc1ec9b5f4568a98b46f65af39cae0d845981e3085c39fcb3b735b8386e9c6fe7d2db2	1243667
175	instruction lessons	2026-12-20 01:47:35.8266+00	t	\\x0e7a3513a3e6f69cdebb8356f63d077bd48b59ce0dcb8503d30167e0f3ec249e3c96fcaddc5fc11a2da4e1f18f7e5a07	5866518
176	work order end cause	2026-12-20 01:47:35.832691+00	t	\\x8b4926c62b6056f7058b02b8e33c30d689b926de94e04e1395f54ef6aff2bd27cc5ccefce22f650c2f0e630f6d2a67f3	1056492
177	attachment removal	2026-12-20 01:47:35.833926+00	t	\\x5cbf4bb5d8908869365cc34c294e1c8f5635a9fea54c73bcd2ce7de0a84af9c87e123460172402c1a0aec2f315194bca	2662246
178	claim media	2026-12-20 01:47:35.836797+00	t	\\x33909312d1d5759eb0d4e97b49a52540fd89c1c2ee1c904ebe3fe0d963cf4a5cef6002347a60e392fd8355a9554f5d28	1639387
179	review tiers	2026-12-20 01:47:35.838612+00	t	\\xac9b047950dccbcdc44fa6be2c2e1bb52c6153faa7da1334b76b92f0e850d7c546933192453cd750344e7ed8e3871dae	2264852
180	owner protection	2026-12-20 01:47:35.841151+00	t	\\xcb9c306b5e573c6512acd3e3fc3df8bc543d64adff170d1223b05b1e1db58f1a8219c402b2d2ab164891790e51f87374	1715391
181	drop tier setting	2026-12-20 01:47:35.843093+00	t	\\x292fa2e2db39fb002b5a8fec6204844f4819d5523336b4214f0d3abd8d95796fdd3a34019299bb3f94abfe5218bf6823	1218930
182	revision dirs	2026-12-20 01:47:35.844584+00	t	\\x2656202a7dc628df3ee053092709fb96d0d59d0486ed33064b7333be25bf583febfec0736394121c426f5f632485fab7	1057744
183	issue projects	2026-12-20 01:47:35.845823+00	t	\\xfca6a5ea0e9035b797c4a18b2634c4780130119e6ea7e331fa111ac094e4f345a83f8a41e1662ac9ff4d1ad1dc26ee35	2008056
184	project watches	2026-12-20 01:47:35.848025+00	t	\\xfb2ac35d87383165b4693576ca9579b89f75ed79ab87a02e8517918407cdad68b6063e608773637bcc52fb4ddf21811b	3923997
185	status applies to	2026-12-20 01:47:35.85217+00	t	\\x1b7bdfc8942a665060d987bfb9d7db466703435cef252c43396ba948bcfce0e967deabc879b7a71f445a26f2e9c85e97	1347244
186	repo health	2026-12-20 01:47:35.853713+00	t	\\xca3b711abb5e1209108946c313acc68f50772f5ea90f46abc2db21c5a172b2e124933a0ca7dcde50c904b259c4f38ba0	1088553
187	tree last changes	2026-12-20 01:47:35.85498+00	t	\\x0a14fd54a46584ef9d9d0147741e620e938d341633232ac5e59c0899050cd40f6189e5e7dc34b400a1e30bd83ae3b126	3159958
188	review requested at	2026-12-20 01:47:35.858358+00	t	\\x3762843a832b2cca0aa60d3a19231c179f04c8809bd952850a9374b286d426215cbc11a87ae6675ad2fd36c699211b4a	746024
189	review reminders	2026-12-20 01:47:35.859268+00	t	\\x20d7faf90a12388565036a5c97f9b075cf7fd1fc1dd2ef5e360ffed2866caebde45cb648ae4b1a2833dd132b41201fe4	4561876
190	tag rules	2026-12-20 01:47:35.864061+00	t	\\x1bb5ef0c44353db5ff456480dbbf7a0df72c2935461eec2bb24b54ef30621996327ca05ec901e57b1d0c2c173114e98b	3717045
191	stars	2026-12-20 01:47:35.868146+00	t	\\xc80f45b543821833ce938efe0d444289a7d63a661d9ec8561efe676e6da1582a644dbb5cf8b1043e0d33404c0d00d03e	4031430
192	repo visits	2026-12-20 01:47:35.872415+00	t	\\xe48c919afbcf3edcf222eb600490602497c1532faaea06739c61206229d27ac202ec91a537dd2ec2b0ee3baffb43fdc2	3322186
\.


--
-- Data for Name: access_tokens; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.access_tokens (id, user_id, name, token_prefix, token_hash, scopes, repo_ids, expires_at, last_used_at, revoked_at, created_at) FROM stdin;
01a29122-0877-7228-889f-1aa1ee8f803a	01a29122-07ae-7387-a362-672f9342272c	tests	qZ7MaUgP	\\x80bd29bc78a7300571fd317349ee40b15757131c5aa688b1d620f8669d5c6991	{repo:write,user:read}	\N	2027-01-19 01:47:36.439142+00	2026-12-20 01:47:36.915331+00	\N	2026-12-20 01:47:36.439823+00
01a29122-0c42-7098-9a74-f7ca927bfef0	01a29122-093a-75cf-a9f7-e417153be52a	ci	MkFGg6pH	\\xc877da27222d3255966f95004d944d9da31ff3b5852b691c43dff2d211927546	{repo:read}	\N	2027-01-19 01:47:37.410559+00	\N	\N	2026-12-20 01:47:37.411371+00
01a29122-0ce7-726a-b0e5-943a64f1619d	01a29122-07ae-7387-a362-672f9342272c	fixture	y0ur2pgV	\\xa773956076b420da82154b859287a4a32fcc444107f8a8660233ebd0747f16f2	{repo:read,issues:write}	\N	2027-01-19 01:47:37.57513+00	2026-12-20 01:47:37.58453+00	\N	2026-12-20 01:47:37.575558+00
01a29122-0dcc-77a2-abbf-97bef969e0db	01a29122-07ae-7387-a362-672f9342272c	fixture-0.3	LGJTIsFQ	\\xe442b967aa77b726621196ab0de20abf4d9941e8b55761f8350d28359d664f07	{repo:write,mrs:write,statuses:write,user:write}	\N	2027-01-19 01:47:37.804232+00	2026-12-20 01:47:38.057368+00	\N	2026-12-20 01:47:37.804672+00
01a29122-0dd8-76fb-99d1-fb277f8c72b1	01a29122-093a-75cf-a9f7-e417153be52a	fixture-0.3	NIny1SgM	\\x5cc4db63c4a15d3f25877e92fdda1fa58e94c1c90c7ac175de7d1f7a2e918cfe	{repo:write,mrs:write}	\N	2027-01-19 01:47:37.81658+00	2026-12-20 01:47:38.292801+00	\N	2026-12-20 01:47:37.817304+00
01a29122-11a8-76a2-bbfb-e844fd427f51	01a29122-1171-7484-ac4c-054a9034183f	ci	isCtyXP5	\\xcb2eca8d10c551dc56fdbf741a4b09bf9ec5d0ebf3528f5f4a59c4cd71fe3ad1	{repo:read}	{01a29122-0b3f-771e-83e9-ba102e07e57b}	2027-01-19 01:47:38.792659+00	\N	\N	2026-12-20 01:47:38.79314+00
01a29122-12aa-7655-af5b-96270a8627e5	01a29122-12a5-739d-aa39-fb2d4bc1ac0c	created by slath admin create-bot	HKqa7Nyn	\\x077dc9c0b1f5481ed44d434edaa757fd1856896639968a266ab0bb0b83d28b21	{repo:read}	{01a29122-0808-74df-8174-e245544d3fae}	2027-01-19 01:47:39.043824+00	\N	\N	2026-12-20 01:47:39.05144+00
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
01a29122-07b1-76d7-b473-8de302cffabc	\N	\N	user.create	user	01a29122-07ae-7387-a362-672f9342272c	\N	\N	{"admin": false, "username": "alice"}	2026-12-20 01:47:36.242799+00
01a29122-07f3-7791-9a0e-912f232a12f4	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	login.success	user	01a29122-07ae-7387-a362-672f9342272c	\N	\N	{}	2026-12-20 01:47:36.308114+00
01a29122-0834-70e5-a757-602f2bba5d43	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.create	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"name": "alice/demo", "visibility": "private"}	2026-12-20 01:47:36.372461+00
01a29122-0867-774e-95fb-f66b64aa084e	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	login.success	user	01a29122-07ae-7387-a362-672f9342272c	\N	\N	{}	2026-12-20 01:47:36.42425+00
01a29122-0878-74d3-a5c5-46b1afbd88f2	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	token.create	token	01a29122-0877-7228-889f-1aa1ee8f803a	\N	\N	{"name": "tests", "user": "01a29122-07ae-7387-a362-672f9342272c", "scopes": ["repo:write", "user:read"], "expires_at": 1800323256}	2026-12-20 01:47:36.441537+00
01a29122-093d-7149-9425-b14974bdcbc4	\N	\N	user.create	user	01a29122-093a-75cf-a9f7-e417153be52a	\N	\N	{"admin": false, "username": "bob"}	2026-12-20 01:47:36.638721+00
01a29122-0a05-7197-baf1-8284d177bf54	\N	\N	user.create	user	01a29122-0a01-76dc-b62b-97fd6cb945e2	\N	\N	{"admin": true, "username": "root-admin"}	2026-12-20 01:47:36.838383+00
01a29122-0b05-7057-af76-03a04bb07191	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	login.success	user	01a29122-07ae-7387-a362-672f9342272c	\N	\N	{}	2026-12-20 01:47:37.093974+00
01a29122-0b19-776a-b4c5-83dbee33e368	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	org.create	organization	01a29122-0b15-733c-ba32-6e2aec6da2c6	\N	01a29122-0b15-733c-ba32-6e2aec6da2c6	{"name": "acme"}	2026-12-20 01:47:37.113659+00
01a29122-0b2f-74ca-87ff-a72c27951d40	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	org.member.set	organization	01a29122-0b15-733c-ba32-6e2aec6da2c6	\N	01a29122-0b15-733c-ba32-6e2aec6da2c6	{"role": "member", "username": "bob"}	2026-12-20 01:47:37.135388+00
01a29122-0b68-70e1-ab31-b400e0e7f830	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.create	repository	01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b15-733c-ba32-6e2aec6da2c6	{"name": "acme/tools", "visibility": "public"}	2026-12-20 01:47:37.192926+00
01a29122-0b86-7427-906e-d5804a265d2f	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.collaborator.set	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"role": "write", "username": "bob"}	2026-12-20 01:47:37.222603+00
01a29122-0bba-70de-92e3-0a240f0441e8	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.create	repository	01a29122-0b94-70be-b121-2ce1763d27b7	01a29122-0b94-70be-b121-2ce1763d27b7	\N	{"name": "alice/renamed", "visibility": "private"}	2026-12-20 01:47:37.274425+00
01a29122-0bda-743b-b1dc-3eb7b117a7b5	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.rename	repository	01a29122-0b94-70be-b121-2ce1763d27b7	01a29122-0b94-70be-b121-2ce1763d27b7	\N	{"to": "new-name", "from": "renamed"}	2026-12-20 01:47:37.307047+00
01a29122-0c05-7011-ba3e-77b45262a38e	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	login.success	user	01a29122-093a-75cf-a9f7-e417153be52a	\N	\N	{}	2026-12-20 01:47:37.349639+00
01a29122-0c11-7325-832c-6c0a421c50c1	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	ssh_key.add	ssh_key	01a29122-0c0f-73e5-a633-66d59dcf2047	\N	\N	{"title": "test key", "fingerprint": "SHA256:JTok8raSfN6Z6PWvwKXeb+k5XaLAaHpkep1xNSJkBVE"}	2026-12-20 01:47:37.362301+00
01a29122-0c38-72c4-b1ba-2249a10038a5	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	login.success	user	01a29122-093a-75cf-a9f7-e417153be52a	\N	\N	{}	2026-12-20 01:47:37.400884+00
01a29122-0c44-7306-8399-10c59c86c9d5	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	token.create	token	01a29122-0c42-7098-9a74-f7ca927bfef0	\N	\N	{"name": "ci", "user": "01a29122-093a-75cf-a9f7-e417153be52a", "scopes": ["repo:read"], "expires_at": 1800323257}	2026-12-20 01:47:37.412479+00
01a29122-0c74-7462-a9ea-5f3376ea91e9	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.create	repository	01a29122-0c52-77a5-b958-aaf913da5076	01a29122-0c52-77a5-b958-aaf913da5076	\N	{"name": "alice/inside", "visibility": "internal"}	2026-12-20 01:47:37.460615+00
01a29122-0c83-758e-8451-20eb99848973	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	team.create	organization	01a29122-0b15-733c-ba32-6e2aec6da2c6	\N	01a29122-0b15-733c-ba32-6e2aec6da2c6	{"team": "core"}	2026-12-20 01:47:37.475922+00
01a29122-0c99-73f6-9257-fb08879596b7	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	team.member.add	organization	01a29122-0b15-733c-ba32-6e2aec6da2c6	\N	01a29122-0b15-733c-ba32-6e2aec6da2c6	{"team": "core", "username": "bob"}	2026-12-20 01:47:37.498087+00
01a29122-0cbc-7434-91d1-2af13b607950	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.team.set	repository	01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b3f-771e-83e9-ba102e07e57b	\N	{"role": "write", "team": "core"}	2026-12-20 01:47:37.532477+00
01a29122-0cdd-7065-b87a-ec79cda76773	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	protection.set	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"tiers": [], "pattern": "main", "push_role": "maintain", "fact_rules": [], "require_mr": false, "class_rules": [], "block_deletion": false, "require_owners": false, "owners_override": null, "block_force_push": true, "status_reporters": {}, "single_maintainer": false, "status_applies_to": {}, "require_up_to_date": false, "required_approvals": 1, "bot_merge_allowlist": [], "statuses_on_head_ok": false, "require_viewed_files": false, "ready_waits_for_checks": false, "bots_count_as_approvers": false, "dismiss_stale_approvals": false, "require_resolved_threads": false, "required_status_contexts": [], "dismiss_approvals_on_new_revision": false}	2026-12-20 01:47:37.566209+00
01a29122-0ce8-7030-ae98-858de1a5908f	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	token.create	token	01a29122-0ce7-726a-b0e5-943a64f1619d	\N	\N	{"name": "fixture", "user": "01a29122-07ae-7387-a362-672f9342272c", "scopes": ["repo:read", "issues:write"], "expires_at": 1800323257}	2026-12-20 01:47:37.5765+00
01a29122-0dcd-73ce-84ba-0b328f1e2ee4	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	token.create	token	01a29122-0dcc-77a2-abbf-97bef969e0db	\N	\N	{"name": "fixture-0.3", "user": "01a29122-07ae-7387-a362-672f9342272c", "scopes": ["repo:write", "mrs:write", "statuses:write", "user:write"], "expires_at": 1800323257}	2026-12-20 01:47:37.805683+00
01a29122-0dda-75d8-b1e5-84085ae919a9	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	token.create	token	01a29122-0dd8-76fb-99d1-fb277f8c72b1	\N	\N	{"name": "fixture-0.3", "user": "01a29122-093a-75cf-a9f7-e417153be52a", "scopes": ["repo:write", "mrs:write"], "expires_at": 1800323257}	2026-12-20 01:47:37.818661+00
01a29122-0f21-77d3-bbe6-fda65077f67c	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	mr.create	merge_request	01a29122-0ed3-7166-9826-423b5406c970	01a29122-0808-74df-8174-e245544d3fae	\N	{"number": 3, "source_repo": null}	2026-12-20 01:47:38.145652+00
01a29122-0f8f-73f6-be2a-9d65705d9a45	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	mr.create	merge_request	01a29122-0f53-75d2-b2d4-de0d450c74d7	01a29122-0808-74df-8174-e245544d3fae	\N	{"number": 4, "source_repo": null}	2026-12-20 01:47:38.256216+00
01a29122-105f-72bd-8510-880ea2cdd2a6	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	mr.merge	merge_request	01a29122-0ed3-7166-9826-423b5406c970	01a29122-0808-74df-8174-e245544d3fae	\N	{"oid": "e79fb77f4b266e77f44b3484462e3c565e5a3e0a", "number": 3, "strategy": "merge-commit"}	2026-12-20 01:47:38.463862+00
01a29122-1141-7607-9614-94fce4171ebc	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	repo.create	repository	01a29122-111c-77f1-958b-aa33fcb06b85	01a29122-111c-77f1-958b-aa33fcb06b85	\N	{"name": "bob/tools", "visibility": "public"}	2026-12-20 01:47:38.690187+00
01a29122-1143-74d4-81bc-26fdff08f524	01a29122-093a-75cf-a9f7-e417153be52a	127.0.0.1	repo.fork	repository	01a29122-111c-77f1-958b-aa33fcb06b85	01a29122-111c-77f1-958b-aa33fcb06b85	\N	{"parent": "acme/tools", "default_branch_only": false}	2026-12-20 01:47:38.691812+00
01a29122-1151-70e3-8f64-a76699b3d91d	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	webhook.create	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"url": "http://127.0.0.1:9/hook", "events": ["push", "merge_request"], "payload": "full", "webhook": "01a29122-114e-77c0-9b38-ba3cc7b27134"}	2026-12-20 01:47:38.70623+00
01a29122-1160-76a3-85c2-d829c1ac2dc7	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	deploy_key.add	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"key": "01a29122-115e-75db-9b91-fd28d51c10d2", "title": "deploy", "can_push": false, "fingerprint": "SHA256:FY48p+zXhkIeYeajukD2ZSKS3xabQ7ymxBh0sSPZ2AM"}	2026-12-20 01:47:38.721305+00
01a29122-116b-7451-a87e-86d28da214a7	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.sensitive_paths	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"paths": ["deploy/**"]}	2026-12-20 01:47:38.731412+00
01a29122-1175-74b1-9c6e-fe3e5d297ae7	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	bot.create	user	01a29122-1171-7484-ac4c-054a9034183f	\N	\N	{"name": "acme-ci", "owner": "acme"}	2026-12-20 01:47:38.742546+00
01a29122-11a9-745e-9143-abff9516a549	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	token.create	token	01a29122-11a8-76a2-bbfb-e844fd427f51	\N	\N	{"name": "ci", "user": "01a29122-1171-7484-ac4c-054a9034183f", "scopes": ["repo:read"], "expires_at": 1800323258}	2026-12-20 01:47:38.794063+00
01a29122-11c9-7706-aab4-f99bd3d9c6ee	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	tag_rule.set	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"teams": [], "pattern": "v*", "change_role": "nobody", "create_role": "write"}	2026-12-20 01:47:38.825483+00
01a29122-1203-7087-a948-9f802ae6ef95	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	context.create	repository	01a29122-0808-74df-8174-e245544d3fae	\N	\N	{"record": "01a29122-11fc-7530-ba3d-7172c529ae92", "binding": "none"}	2026-12-20 01:47:38.883944+00
01a29122-12a9-74a0-869d-f4363475cba3	\N	\N	bot.create	user	01a29122-12a5-739d-aa39-fb2d4bc1ac0c	\N	\N	{"name": "demo-agent", "owner": "alice"}	2026-12-20 01:47:39.049938+00
01a29122-12ac-7597-a3ae-a78554d4b782	\N	\N	token.create	token	01a29122-12aa-7655-af5b-96270a8627e5	\N	\N	{"name": "created by slath admin create-bot", "user": "01a29122-12a5-739d-aa39-fb2d4bc1ac0c", "scopes": ["repo:read"], "expires_at": 1800323259}	2026-12-20 01:47:39.052492+00
01a29122-12b7-76b9-992a-473b6b03ca07	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	repo.collaborator.set	repository	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	\N	{"role": "write", "username": "demo-agent"}	2026-12-20 01:47:39.063688+00
01a29122-12cb-75cd-b9c0-9091f67a1816	01a29122-07ae-7387-a362-672f9342272c	127.0.0.1	work_order.create	work_order	01a29122-12c7-76cf-afcb-353617553c36	01a29122-0808-74df-8174-e245544d3fae	\N	{"bot": "demo-agent", "number": 1}	2026-12-20 01:47:39.08374+00
\.


--
-- Data for Name: background_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.background_migrations (name, introduced_in, state, cursor, processed, total_estimate, last_error, started_at, finished_at, updated_at) FROM stdin;
repo_config_v2	0.2.0	done	\N	0	0	\N	2026-12-20 01:47:36.049817+00	2026-12-20 01:47:36.049817+00	2026-12-20 01:47:36.049817+00
mr_revision_dirs	0.4.0	done	\N	0	0	\N	2026-12-20 01:47:36.053508+00	2026-12-20 01:47:36.053508+00	2026-12-20 01:47:36.053508+00
\.


--
-- Data for Name: blobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.blobs (sha256, size_bytes, refcount, unreferenced_since, created_at) FROM stdin;
9260ca63ce200019199619e1f8e28ae90218a71cb3e183894ef355472b72bf30	68	1	\N	2026-12-20 01:47:38.877926+00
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
-- Data for Name: branch_protections; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.branch_protections (id, repo_id, pattern, block_force_push, block_deletion, require_mr, required_approvals, required_status_contexts, push_role, dismiss_stale_approvals, statuses_on_head_ok, require_resolved_threads, bots_count_as_approvers, bot_merge_allowlist, require_up_to_date, created_at, status_reporters, dismiss_approvals_on_new_revision, ready_waits_for_checks, single_maintainer, fact_rules, require_viewed_files, class_rules, tiers, require_owners, owners_override, status_applies_to) FROM stdin;
01a29122-0cdb-776d-8627-f5ee53df67e2	01a29122-0808-74df-8174-e245544d3fae	main	t	f	f	1	{}	maintain	f	f	f	f	{}	f	2026-12-20 01:47:37.564521+00	{}	f	f	f	{}	f	[]	[]	f	\N	{}
\.


--
-- Data for Name: change_briefs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.change_briefs (id, mr_id, change_id, commit_oid, author_id, origin, schema, created_at, items, revision_seq) FROM stdin;
01a29122-11dd-7657-9754-7de84f62b412	01a29122-0f53-75d2-b2d4-de0d450c74d7	01a29122-0f73-713c-8355-8fcfb73ccfdc	85f210ce8b3d750814d115fbda3644ffd974056a	01a29122-07ae-7387-a362-672f9342272c	writer	slath-brief/2	2026-12-20 01:47:38.846707+00	[{"kind": "motivation", "text": "The tests count to three."}]	\N
01a29122-11e9-71f9-b17e-4f3ddf4928cf	01a29122-0f53-75d2-b2d4-de0d450c74d7	\N	85f210ce8b3d750814d115fbda3644ffd974056a	01a29122-07ae-7387-a362-672f9342272c	writer	slath-brief/2	2026-12-20 01:47:38.858843+00	[{"kind": "motivation", "text": "The tests count to three."}]	1
\.


--
-- Data for Name: comments; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.comments (id, repo_id, subject_kind, subject_id, author_id, body, edited_at, deleted_at, hidden_at, created_at, origin) FROM stdin;
01a29122-0db2-7677-9238-7472d783b0ea	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-093a-75cf-a9f7-e417153be52a	On it, thanks @alice. See #2.	\N	\N	\N	2026-12-20 01:47:37.779145+00	writer
\.


--
-- Data for Name: commit_statuses; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.commit_statuses (id, repo_id, commit_oid, context, state, description, target_url, creator_kind, creator_id, created_at, origin) FROM stdin;
01a29122-1109-7791-9805-50f036ad53fc	01a29122-0808-74df-8174-e245544d3fae	85f210ce8b3d750814d115fbda3644ffd974056a	ci/build	success	Build passed	\N	user	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.633338+00	writer
\.


--
-- Data for Name: context_records; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.context_records (id, repo_id, uploader_id, initiated_by, agent_name, agent_model, agent_tool, detail, requested_mr, requested_change, requested_commit, mr_id, change_id, binding_state, payload_sha256, payload_bytes, transcript_entries, payload_key_enc, key_id, created_at, deleted_at, deleted_by, deleted_by_retention, deleted_payload_sha256) FROM stdin;
01a29122-11fc-7530-ba3d-7172c529ae92	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	\N	coder	\N	\N	summary	\N	\N	\N	\N	\N	none	9260ca63ce200019199619e1f8e28ae90218a71cb3e183894ef355472b72bf30	68	0	\\x017a3421698a6377644c754c5db16a0a829e60d550a934181974aae9de840ae9ba032007bd68cc42ee7e74d3e33350fca7cd3bffeecc83af3a7df9a838	98286bba	2026-12-20 01:47:38.877926+00	\N	\N	f	\N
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
98286bba	2026-12-20 01:47:35.881889+00	\N
\.


--
-- Data for Name: git_refs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.git_refs (repo_id, name, oid, updated_at) FROM stdin;
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f746167732f72656c656173652f322e30	822b6c5fab6d985b4dbf8caccf6ca5db811ab916	2026-12-20 01:47:37.022768+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f746167732f747265652d746167	b952f8c74fe4b4f428492d75c1e227657be2bf48	2026-12-20 01:47:37.022768+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f746167732f76312e30	032aee9a437815204df8a21bbc7371dcec2bd0e3	2026-12-20 01:47:37.022768+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f746167732f76312e302d6c69676874	3f3ec41f7a4fefa97602911c0258528cc2ad3d25	2026-12-20 01:47:37.022768+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f746167732f76322e302d6d657461	e1e0b1fbb57d0584f431150d048088a9e1508dbe	2026-12-20 01:47:37.022768+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f68656164732f6669782d61	85f210ce8b3d750814d115fbda3644ffd974056a	2026-12-20 01:47:38.030728+00
01a29122-0808-74df-8174-e245544d3fae	\\x726566732f68656164732f6d61696e	e79fb77f4b266e77f44b3484462e3c565e5a3e0a	2026-12-20 01:47:38.44358+00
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
served_by_version	"0.4.0"	2026-12-20 01:47:35.956909+00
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
01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-093a-75cf-a9f7-e417153be52a
\.


--
-- Data for Name: issue_labels; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.issue_labels (issue_id, label_id) FROM stdin;
01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-080d-71a5-bd7d-422c7ed21145
01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-0810-7338-9709-7b05ed8b562a
\.


--
-- Data for Name: issues; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.issues (id, repo_id, number, author_id, title, body, state, state_reason, milestone_id, closed_at, created_at, updated_at, origin, project) FROM stdin;
01a29122-0d57-75cd-83cc-3422d931fb75	01a29122-0808-74df-8174-e245544d3fae	2	01a29122-07ae-7387-a362-672f9342272c	Document the config file		closed	completed	\N	2026-12-20 01:47:37.706486+00	2026-12-20 01:47:37.686788+00	2026-12-20 01:47:37.706486+00	writer	\N
01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-0808-74df-8174-e245544d3fae	1	01a29122-07ae-7387-a362-672f9342272c	Crash when the config is empty	Steps:\n\n1. Start with an empty file.\n\n@bob, can you look?	open	\N	01a29122-0cf4-768c-bb23-71c4674820d1	\N	2026-12-20 01:47:37.604921+00	2026-12-20 01:47:37.780494+00	writer	\N
\.


--
-- Data for Name: jobs; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.jobs (id, queue, kind, payload, dedupe_key, state, run_at, attempts, max_attempts, locked_by, locked_until, last_error, created_at, finished_at) FROM stdin;
1	default	ref.updated	{"push_id": "01a29122-0abe-7247-823f-0dc10b464397", "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	ref.updated:01a29122-0abe-7247-823f-0dc10b464397	done	2026-12-20 01:47:37.022768+00	1	8	\N	\N	\N	2026-12-20 01:47:37.022768+00	2026-12-20 01:47:37.05758+00
2	default	fork.access_review	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	fork.access_review:01a29122-0808-74df-8174-e245544d3fae:01a29122-0b86-7427-906e-d581b344d2cd	done	2026-12-20 01:47:37.223503+00	1	8	\N	\N	\N	2026-12-20 01:47:37.223503+00	2026-12-20 01:47:37.228783+00
3	default	fork.access_review	{"repo_id": "01a29122-0b3f-771e-83e9-ba102e07e57b"}	fork.access_review:01a29122-0b3f-771e-83e9-ba102e07e57b:01a29122-0cbc-7434-91d1-2af2f9747d3c	done	2026-12-20 01:47:37.533116+00	1	8	\N	\N	\N	2026-12-20 01:47:37.533116+00	2026-12-20 01:47:37.537776+00
4	default	notify.fanout	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "opened", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "assigned": [], "issue_id": "01a29122-0d06-70a4-bf2e-3d30d0420eb1", "comment_id": null}	notify.fanout:01a29122-0d0c-70aa-837e-f4182322e78a	done	2026-12-20 01:47:37.613197+00	1	8	\N	\N	\N	2026-12-20 01:47:37.613197+00	2026-12-20 01:47:37.636329+00
5	default	notify.fanout	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "assigned", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "assigned": ["01a29122-093a-75cf-a9f7-e417153be52a"], "issue_id": "01a29122-0d06-70a4-bf2e-3d30d0420eb1", "comment_id": null}	notify.fanout:01a29122-0d39-75a7-bca2-25495e3ac39e	done	2026-12-20 01:47:37.658043+00	1	8	\N	\N	\N	2026-12-20 01:47:37.658043+00	2026-12-20 01:47:37.674771+00
6	default	notify.fanout	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "opened", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "assigned": [], "issue_id": "01a29122-0d57-75cd-83cc-3422d931fb75", "comment_id": null}	notify.fanout:01a29122-0d5b-76f7-9347-f8bbf0d82c6a	done	2026-12-20 01:47:37.69185+00	1	8	\N	\N	\N	2026-12-20 01:47:37.69185+00	2026-12-20 01:47:37.704667+00
7	default	notify.fanout	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "closed", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "assigned": [], "issue_id": "01a29122-0d57-75cd-83cc-3422d931fb75", "comment_id": null}	notify.fanout:01a29122-0d6f-7075-a502-d27ba505a735	done	2026-12-20 01:47:37.712126+00	1	8	\N	\N	\N	2026-12-20 01:47:37.712126+00	2026-12-20 01:47:37.72267+00
8	default	notify.fanout	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "commented", "actor_id": "01a29122-093a-75cf-a9f7-e417153be52a", "assigned": [], "issue_id": "01a29122-0d06-70a4-bf2e-3d30d0420eb1", "comment_id": "01a29122-0db2-7677-9238-7472d783b0ea"}	notify.fanout:01a29122-0dbe-739c-a413-b30463696bf4	done	2026-12-20 01:47:37.791047+00	1	8	\N	\N	\N	2026-12-20 01:47:37.791047+00	2026-12-20 01:47:37.809529+00
9	default	ref.updated	{"push_id": "01a29122-0e3e-7688-8f56-073a492dff4f", "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	ref.updated:01a29122-0e3e-7688-8f56-073a492dff4f	done	2026-12-20 01:47:37.91849+00	1	8	\N	\N	\N	2026-12-20 01:47:37.91849+00	2026-12-20 01:47:37.938633+00
10	default	ref.updated	{"push_id": "01a29122-0eae-7096-b847-48e1d036bcd9", "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	ref.updated:01a29122-0eae-7096-b847-48e1d036bcd9	done	2026-12-20 01:47:38.030728+00	1	8	\N	\N	\N	2026-12-20 01:47:38.030728+00	2026-12-20 01:47:38.0535+00
11	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0ed3-7166-9826-423b5406c970", "users": [], "item_id": null, "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "opened", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "revision": null}	notify.fanout:01a29122-0f2b-7552-9603-ec4ac2098cfa	done	2026-12-20 01:47:38.155699+00	1	8	\N	\N	\N	2026-12-20 01:47:38.155699+00	2026-12-20 01:47:38.174416+00
12	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0f53-75d2-b2d4-de0d450c74d7", "users": [], "item_id": null, "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "opened", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "revision": null}	notify.fanout:01a29122-0f98-770e-b759-417319cee10b	done	2026-12-20 01:47:38.264425+00	1	8	\N	\N	\N	2026-12-20 01:47:38.264425+00	2026-12-20 01:47:38.281196+00
13	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0ed3-7166-9826-423b5406c970", "users": [], "item_id": "01a29122-0fcd-75c1-811a-c9b52658ccf5", "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "reviewed", "actor_id": "01a29122-093a-75cf-a9f7-e417153be52a", "revision": null}	notify.fanout:01a29122-0fdd-74f1-9301-97163f108416	done	2026-12-20 01:47:38.334035+00	1	8	\N	\N	\N	2026-12-20 01:47:38.334035+00	2026-12-20 01:47:38.357692+00
15	default	ref.updated	{"push_id": "01a29122-1054-76a3-938e-cda7645cfcc2", "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	ref.updated:01a29122-1054-76a3-938e-cda7645cfcc2	done	2026-12-20 01:47:38.452493+00	1	8	\N	\N	\N	2026-12-20 01:47:38.452493+00	2026-12-20 01:47:38.467168+00
16	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0ed3-7166-9826-423b5406c970", "users": [], "item_id": null, "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "merged", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "revision": null}	notify.fanout:01a29122-105e-7548-83e1-421a76e38599	done	2026-12-20 01:47:38.462555+00	1	8	\N	\N	\N	2026-12-20 01:47:38.462555+00	2026-12-20 01:47:38.490685+00
14	default	ref.updated	{"push_id": "01a29122-104b-72ef-ab5a-e54c111efd91", "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	ref.updated:01a29122-104b-72ef-ab5a-e54c111efd91	done	2026-12-20 01:47:38.44358+00	1	8	\N	\N	\N	2026-12-20 01:47:38.44358+00	2026-12-20 01:47:38.495157+00
17	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0f53-75d2-b2d4-de0d450c74d7", "users": [], "item_id": "01a29122-1080-70aa-949f-60883e21deb5", "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "thread_comment", "actor_id": "01a29122-093a-75cf-a9f7-e417153be52a", "revision": null}	notify.fanout:01a29122-1086-73ae-92bf-8fb42e651cc5	done	2026-12-20 01:47:38.502484+00	1	8	\N	\N	\N	2026-12-20 01:47:38.502484+00	2026-12-20 01:47:38.525802+00
18	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0f53-75d2-b2d4-de0d450c74d7", "users": [], "item_id": "01a29122-10a3-7590-bd26-f5f7716cfe36", "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "thread_comment", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "revision": null}	notify.fanout:01a29122-10a9-7378-90da-466302b6bbe2	done	2026-12-20 01:47:38.538203+00	1	8	\N	\N	\N	2026-12-20 01:47:38.538203+00	2026-12-20 01:47:38.562981+00
19	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0f53-75d2-b2d4-de0d450c74d7", "users": ["01a29122-093a-75cf-a9f7-e417153be52a"], "item_id": null, "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "review_requested", "actor_id": "01a29122-07ae-7387-a362-672f9342272c", "revision": null}	notify.fanout:01a29122-10bd-73e5-8273-6de03819b2a1	done	2026-12-20 01:47:38.557696+00	1	8	\N	\N	\N	2026-12-20 01:47:38.557696+00	2026-12-20 01:47:38.569181+00
20	default	notify.fanout	{"kind": "merge_request", "mr_id": "01a29122-0f53-75d2-b2d4-de0d450c74d7", "users": [], "item_id": "01a29122-10e0-73c9-a6c5-8710930b04f8", "outcome": null, "repo_id": "01a29122-0808-74df-8174-e245544d3fae", "activity": "reviewed", "actor_id": "01a29122-093a-75cf-a9f7-e417153be52a", "revision": null}	notify.fanout:01a29122-10ee-74f0-8fed-ce8c0989b127	done	2026-12-20 01:47:38.607267+00	1	8	\N	\N	\N	2026-12-20 01:47:38.607267+00	2026-12-20 01:47:38.630686+00
21	default	repo.fork	{"repo_id": "01a29122-111c-77f1-958b-aa33fcb06b85"}	repo.fork:01a29122-111c-77f1-958b-aa33fcb06b85	done	2026-12-20 01:47:38.652627+00	1	8	\N	\N	\N	2026-12-20 01:47:38.652627+00	2026-12-20 01:47:38.747627+00
22	default	fork.access_review	{"repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	fork.access_review:01a29122-0808-74df-8174-e245544d3fae:01a29122-12b8-71b4-aa4c-c0bed3914c06	done	2026-12-20 01:47:39.064459+00	1	8	\N	\N	\N	2026-12-20 01:47:39.064459+00	2026-12-20 01:47:39.068856+00
\.


--
-- Data for Name: labels; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.labels (id, repo_id, name, color, description, created_at, origin) FROM stdin;
01a29122-080d-71a5-bd7d-422c7ed21145	01a29122-0808-74df-8174-e245544d3fae	bug	d73a4a	Something isn't working	2026-12-20 01:47:36.329238+00	writer
01a29122-080f-729e-99b4-4de3a4631053	01a29122-0808-74df-8174-e245544d3fae	enhancement	a2eeef	A new feature or an improvement	2026-12-20 01:47:36.329238+00	writer
01a29122-080f-729e-99b4-4de483bbe1a5	01a29122-0808-74df-8174-e245544d3fae	documentation	0075ca	Changes to the documentation	2026-12-20 01:47:36.329238+00	writer
01a29122-0810-7338-9709-7b044fe98317	01a29122-0808-74df-8174-e245544d3fae	question	d876e3	Needs more information	2026-12-20 01:47:36.329238+00	writer
01a29122-0810-7338-9709-7b05ed8b562a	01a29122-0808-74df-8174-e245544d3fae	good first issue	7057ff	Good for newcomers	2026-12-20 01:47:36.329238+00	writer
01a29122-0811-722f-a0e8-adf7a1c9b7d3	01a29122-0808-74df-8174-e245544d3fae	help wanted	008672	Extra attention is welcome	2026-12-20 01:47:36.329238+00	writer
01a29122-0812-76b5-a9d9-1881b242c0c1	01a29122-0808-74df-8174-e245544d3fae	duplicate	cfd3d7	This issue already exists	2026-12-20 01:47:36.329238+00	writer
01a29122-0812-76b5-a9d9-1882d27a195b	01a29122-0808-74df-8174-e245544d3fae	wontfix	ffffff	This will not be worked on	2026-12-20 01:47:36.329238+00	writer
01a29122-0b43-702f-a3d8-4295b0c4d57f	01a29122-0b3f-771e-83e9-ba102e07e57b	bug	d73a4a	Something isn't working	2026-12-20 01:47:37.152048+00	writer
01a29122-0b44-73dc-80c9-919fcccbef03	01a29122-0b3f-771e-83e9-ba102e07e57b	enhancement	a2eeef	A new feature or an improvement	2026-12-20 01:47:37.152048+00	writer
01a29122-0b44-73dc-80c9-91a051a26aaf	01a29122-0b3f-771e-83e9-ba102e07e57b	documentation	0075ca	Changes to the documentation	2026-12-20 01:47:37.152048+00	writer
01a29122-0b45-7731-9cd0-65b2c46afd0d	01a29122-0b3f-771e-83e9-ba102e07e57b	question	d876e3	Needs more information	2026-12-20 01:47:37.152048+00	writer
01a29122-0b45-7731-9cd0-65b3f5fb4931	01a29122-0b3f-771e-83e9-ba102e07e57b	good first issue	7057ff	Good for newcomers	2026-12-20 01:47:37.152048+00	writer
01a29122-0b46-76e0-a1e5-b1ee589363dc	01a29122-0b3f-771e-83e9-ba102e07e57b	help wanted	008672	Extra attention is welcome	2026-12-20 01:47:37.152048+00	writer
01a29122-0b47-70b8-b41f-4a16849e1127	01a29122-0b3f-771e-83e9-ba102e07e57b	duplicate	cfd3d7	This issue already exists	2026-12-20 01:47:37.152048+00	writer
01a29122-0b47-70b8-b41f-4a176e76ba8e	01a29122-0b3f-771e-83e9-ba102e07e57b	wontfix	ffffff	This will not be worked on	2026-12-20 01:47:37.152048+00	writer
01a29122-0b97-7113-81e1-588409dd9bed	01a29122-0b94-70be-b121-2ce1763d27b7	bug	d73a4a	Something isn't working	2026-12-20 01:47:37.236874+00	writer
01a29122-0b98-7448-b45d-d3ab37daf5e7	01a29122-0b94-70be-b121-2ce1763d27b7	enhancement	a2eeef	A new feature or an improvement	2026-12-20 01:47:37.236874+00	writer
01a29122-0b98-7448-b45d-d3ac4e123f24	01a29122-0b94-70be-b121-2ce1763d27b7	documentation	0075ca	Changes to the documentation	2026-12-20 01:47:37.236874+00	writer
01a29122-0b99-73b0-9809-a701f363d919	01a29122-0b94-70be-b121-2ce1763d27b7	question	d876e3	Needs more information	2026-12-20 01:47:37.236874+00	writer
01a29122-0b99-73b0-9809-a7025549231e	01a29122-0b94-70be-b121-2ce1763d27b7	good first issue	7057ff	Good for newcomers	2026-12-20 01:47:37.236874+00	writer
01a29122-0b99-73b0-9809-a703c8c2a8c0	01a29122-0b94-70be-b121-2ce1763d27b7	help wanted	008672	Extra attention is welcome	2026-12-20 01:47:37.236874+00	writer
01a29122-0b9a-7753-b064-46bac9ec2b05	01a29122-0b94-70be-b121-2ce1763d27b7	duplicate	cfd3d7	This issue already exists	2026-12-20 01:47:37.236874+00	writer
01a29122-0b9a-7753-b064-46bb28ca35fb	01a29122-0b94-70be-b121-2ce1763d27b7	wontfix	ffffff	This will not be worked on	2026-12-20 01:47:37.236874+00	writer
01a29122-0c53-70fb-b3de-1913ed132542	01a29122-0c52-77a5-b958-aaf913da5076	bug	d73a4a	Something isn't working	2026-12-20 01:47:37.426524+00	writer
01a29122-0c54-7070-8540-6051f80cb2ca	01a29122-0c52-77a5-b958-aaf913da5076	enhancement	a2eeef	A new feature or an improvement	2026-12-20 01:47:37.426524+00	writer
01a29122-0c54-7070-8540-60526bbd9ef4	01a29122-0c52-77a5-b958-aaf913da5076	documentation	0075ca	Changes to the documentation	2026-12-20 01:47:37.426524+00	writer
01a29122-0c55-723b-842a-89611b56df86	01a29122-0c52-77a5-b958-aaf913da5076	question	d876e3	Needs more information	2026-12-20 01:47:37.426524+00	writer
01a29122-0c55-723b-842a-89627129c600	01a29122-0c52-77a5-b958-aaf913da5076	good first issue	7057ff	Good for newcomers	2026-12-20 01:47:37.426524+00	writer
01a29122-0c56-7404-901d-cdfc33124c59	01a29122-0c52-77a5-b958-aaf913da5076	help wanted	008672	Extra attention is welcome	2026-12-20 01:47:37.426524+00	writer
01a29122-0c56-7404-901d-cdfd157683e3	01a29122-0c52-77a5-b958-aaf913da5076	duplicate	cfd3d7	This issue already exists	2026-12-20 01:47:37.426524+00	writer
01a29122-0c57-723f-abde-6642c24a8c0e	01a29122-0c52-77a5-b958-aaf913da5076	wontfix	ffffff	This will not be worked on	2026-12-20 01:47:37.426524+00	writer
01a29122-111e-7499-8d37-d6ab9266d897	01a29122-111c-77f1-958b-aa33fcb06b85	bug	d73a4a	Something isn't working	2026-12-20 01:47:38.652627+00	writer
01a29122-111e-7499-8d37-d6ac0a7131fa	01a29122-111c-77f1-958b-aa33fcb06b85	enhancement	a2eeef	A new feature or an improvement	2026-12-20 01:47:38.652627+00	writer
01a29122-111f-712c-b3a3-f0b1dd016a72	01a29122-111c-77f1-958b-aa33fcb06b85	documentation	0075ca	Changes to the documentation	2026-12-20 01:47:38.652627+00	writer
01a29122-111f-712c-b3a3-f0b21158db8a	01a29122-111c-77f1-958b-aa33fcb06b85	question	d876e3	Needs more information	2026-12-20 01:47:38.652627+00	writer
01a29122-111f-712c-b3a3-f0b39c7c3957	01a29122-111c-77f1-958b-aa33fcb06b85	good first issue	7057ff	Good for newcomers	2026-12-20 01:47:38.652627+00	writer
01a29122-1120-7541-ba78-c8017622199c	01a29122-111c-77f1-958b-aa33fcb06b85	help wanted	008672	Extra attention is welcome	2026-12-20 01:47:38.652627+00	writer
01a29122-1120-7541-ba78-c802d6d388da	01a29122-111c-77f1-958b-aa33fcb06b85	duplicate	cfd3d7	This issue already exists	2026-12-20 01:47:38.652627+00	writer
01a29122-1120-7541-ba78-c803b73006ec	01a29122-111c-77f1-958b-aa33fcb06b85	wontfix	ffffff	This will not be worked on	2026-12-20 01:47:38.652627+00	writer
\.


--
-- Data for Name: login_attempts; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.login_attempts (key, window_start, count) FROM stdin;
\.


--
-- Data for Name: login_challenges; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.login_challenges (id_hash, user_id, purpose, first_factor, data, failures, expires_at, created_at) FROM stdin;
\.


--
-- Data for Name: merge_requests; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.merge_requests (id, repo_id, number, author_id, title, description, draft, target_branch, source_repo_id, source_ref, allow_maintainer_edits, state, milestone_id, auto_merge_strategy, auto_merge_by, auto_merge_set_at, delete_source_on_merge, merged_by, merged_at, merge_strategy, merged_oid, closed_at, created_at, updated_at, source_findings, attention, origin, accountable_id, accountable_how, accountable_offer_id) FROM stdin;
01a29122-0ed3-7166-9826-423b5406c970	01a29122-0808-74df-8174-e245544d3fae	3	01a29122-07ae-7387-a362-672f9342272c	Add a README	Fixes #2.	f	main	01a29122-0808-74df-8174-e245544d3fae	\\x726566732f68656164732f646f6373	t	merged	\N	\N	\N	\N	t	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.423922+00	merge-commit	e79fb77f4b266e77f44b3484462e3c565e5a3e0a	\N	2026-12-20 01:47:38.0665+00	2026-12-20 01:47:38.423922+00	\N	ready	writer	\N	\N	\N
01a29122-0f53-75d2-b2d4-de0d450c74d7	01a29122-0808-74df-8174-e245544d3fae	4	01a29122-07ae-7387-a362-672f9342272c	Count to three	Fixes #2.	f	main	01a29122-0808-74df-8174-e245544d3fae	\\x726566732f68656164732f6669782d61	t	open	\N	\N	\N	\N	t	\N	\N	\N	\N	\N	2026-12-20 01:47:38.194325+00	2026-12-20 01:47:38.592714+00	\N	ready	writer	\N	\N	\N
\.


--
-- Data for Name: milestones; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.milestones (id, repo_id, title, description, due_on, state, created_at, updated_at, origin) FROM stdin;
01a29122-0cf4-768c-bb23-71c4674820d1	01a29122-0808-74df-8174-e245544d3fae	v1.0	\N	2027-01-31	open	2026-12-20 01:47:37.590051+00	2026-12-20 01:47:37.590051+00	writer
\.


--
-- Data for Name: mr_ai_disclosures; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_ai_disclosures (mr_id, code, tests, docs, review, tools, author_id, origin, updated_at) FROM stdin;
01a29122-0f53-75d2-b2d4-de0d450c74d7	assisted	none	none	none	an editor plugin	01a29122-07ae-7387-a362-672f9342272c	writer	2026-12-20 01:47:38.868619+00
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
01a29122-0ed3-7166-9826-423b5406c970	jj	tsykwtormnstlzrxluwrztkysysrqnqq	01a29122-0efa-72cc-a813-06840ad4f430	1	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.104036+00
01a29122-0f53-75d2-b2d4-de0d450c74d7	jj	utpzxlqokkxxtnuomkprroxryzplonmy	01a29122-0f73-713c-8355-8fcfb73ccfdc	1	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.225873+00
\.


--
-- Data for Name: mr_change_versions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_change_versions (id, revision_id, change_id, "position", commit_oid, parent_oid, patch_id, state, reason, candidates, conflicted) FROM stdin;
01a29122-0efe-7453-9d5f-d4bc2021343c	01a29122-0ef8-7352-885e-83bd1db26428	01a29122-0efa-72cc-a813-06840ad4f430	0	9a9b799699391e8e8f601ca741076e3b1d6cf8e6	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	6ad69f7b329fade4f3d645423ac425a02b578c53	new	\N	{}	f
01a29122-0f75-704f-9d9b-00db682af0d6	01a29122-0f72-761e-908f-49a4377fefd0	01a29122-0f73-713c-8355-8fcfb73ccfdc	0	85f210ce8b3d750814d115fbda3644ffd974056a	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	5f674b0296a9b737bb50b33ea5a1fb66a0d5cf2a	new	\N	{}	f
\.


--
-- Data for Name: mr_changes; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_changes (id, mr_id, display_id, state, created_at) FROM stdin;
01a29122-0f73-713c-8355-8fcfb73ccfdc	01a29122-0f53-75d2-b2d4-de0d450c74d7	utpzxlqokkxxtnuomkprroxryzplonmy	active	2026-12-20 01:47:38.225873+00
01a29122-0efa-72cc-a813-06840ad4f430	01a29122-0ed3-7166-9826-423b5406c970	tsykwtormnstlzrxluwrztkysysrqnqq	merged	2026-12-20 01:47:38.104036+00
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
-- Data for Name: mr_ledger; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_ledger (id, mr_id, revision_seq, kind, change_id, state, reason, detail, actor_id, created_at) FROM stdin;
01a29122-0f00-748d-ab00-27bbb8a2bfb1	01a29122-0ed3-7166-9826-423b5406c970	1	binding	tsykwtormnstlzrxluwrztkysysrqnqq	new	\N	{"by": null, "commit": "9a9b799699391e8e8f601ca741076e3b1d6cf8e6", "candidates": []}	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.104036+00
01a29122-0f76-7308-b9ef-3d078dc7db2c	01a29122-0f53-75d2-b2d4-de0d450c74d7	1	binding	utpzxlqokkxxtnuomkprroxryzplonmy	new	\N	{"by": null, "commit": "85f210ce8b3d750814d115fbda3644ffd974056a", "candidates": []}	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.225873+00
01a29122-1049-7714-8bb3-0bc23ef182f7	01a29122-0ed3-7166-9826-423b5406c970	1	accountable	\N	\N	author	{"user": "01a29122-07ae-7387-a362-672f9342272c", "accountable": {"how": "author", "name": "alice", "offered_to": null, "work_order": null}}	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.423922+00
01a29122-104a-71f9-b14d-9413c6f1f1da	01a29122-0ed3-7166-9826-423b5406c970	1	review	\N	\N	independent	{"tier": null, "tiers": null, "review": "independent", "owners_override": null}	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.423922+00
01a29122-106c-7036-8e1d-7169316e26d9	01a29122-0f53-75d2-b2d4-de0d450c74d7	\N	target_moved	\N	\N	\N	{"new": "e79fb77f4b266e77f44b3484462e3c565e5a3e0a", "old": "e31a2bdcfa4366d63eec483681f2e7bef2528dd9"}	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.477958+00
\.


--
-- Data for Name: mr_readiness; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_readiness (mr_id, generation, built_generation, tone, headline, built_at, built_format, checks_tone, checks_text, approvals_tone, approvals_text) FROM stdin;
01a29122-0ed3-7166-9826-423b5406c970	12	\N	\N	\N	\N	1	\N	\N	\N	\N
01a29122-0f53-75d2-b2d4-de0d450c74d7	20	\N	\N	\N	\N	1	\N	\N	\N	\N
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
01a29122-10b8-750a-9e5d-bd44474175f0	01a29122-0f53-75d2-b2d4-de0d450c74d7	01a29122-093a-75cf-a9f7-e417153be52a	\N	01a29122-07ae-7387-a362-672f9342272c	reviewed	2026-12-20 01:47:38.551881+00	\N
\.


--
-- Data for Name: mr_reviews; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_reviews (id, mr_id, revision_seq, reviewer_id, verdict, body, created_at, files_total, origin, change_id, deferred, defer_user_id, defer_team_id, hunks_total, hunks_viewed) FROM stdin;
01a29122-0fcd-75c1-811a-c9b52658ccf5	01a29122-0ed3-7166-9826-423b5406c970	1	01a29122-093a-75cf-a9f7-e417153be52a	approve		2026-12-20 01:47:38.317727+00	1	writer	\N	f	\N	\N	1	0
01a29122-10e0-73c9-a6c5-8710930b04f8	01a29122-0f53-75d2-b2d4-de0d450c74d7	1	01a29122-093a-75cf-a9f7-e417153be52a	approve	Looks good.	2026-12-20 01:47:38.592714+00	1	writer	\N	f	\N	\N	1	0
\.


--
-- Data for Name: mr_revisions; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.mr_revisions (id, mr_id, seq, base_oid, merge_base_oid, head_oid, pushed_by, commit_count, mode, mode_reason, missing_objects, created_at, same_patches, observed_commits, claimed_commits, dirs) FROM stdin;
01a29122-0ef8-7352-885e-83bd1db26428	01a29122-0ed3-7166-9826-423b5406c970	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	9a9b799699391e8e8f601ca741076e3b1d6cf8e6	01a29122-07ae-7387-a362-672f9342272c	1	per-change	\N	f	2026-12-20 01:47:38.104036+00	f	0	0	{}
01a29122-0f72-761e-908f-49a4377fefd0	01a29122-0f53-75d2-b2d4-de0d450c74d7	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	85f210ce8b3d750814d115fbda3644ffd974056a	01a29122-07ae-7387-a362-672f9342272c	1	per-change	\N	f	2026-12-20 01:47:38.225873+00	f	0	0	{}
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
01a29122-1080-70aa-949f-60883e21deb5	01a29122-107d-7595-b212-9101d98fac5c	01a29122-093a-75cf-a9f7-e417153be52a	Why three?	f	2026-12-20 01:47:38.493492+00	\N	\N	writer	f
01a29122-10a3-7590-bd26-f5f7716cfe36	01a29122-107d-7595-b212-9101d98fac5c	01a29122-07ae-7387-a362-672f9342272c	The tests count to three.	f	2026-12-20 01:47:38.531184+00	\N	\N	writer	f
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
01a29122-107d-7595-b212-9101d98fac5c	01a29122-0f53-75d2-b2d4-de0d450c74d7	1	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	85f210ce8b3d750814d115fbda3644ffd974056a	a.txt	new	1	1	4e07408562bedb8b60ce05c1decfe3ad16b72230967de01f640b7e4729b49fce	{"after": [], "lines": ["3"], "before": []}	01a29122-093a-75cf-a9f7-e417153be52a	\N	\N	2026-12-20 01:47:38.493492+00	\N	\N	\N	\N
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
01a29122-07ae-7387-a362-672e6dcd1112	alice	user	2026-12-20 01:47:36.236662+00
01a29122-093a-75cf-a9f7-e41622a904c3	bob	user	2026-12-20 01:47:36.632837+00
01a29122-0a01-76dc-b62b-97fcb6b4812b	root-admin	user	2026-12-20 01:47:36.831293+00
01a29122-0b15-733c-ba32-6e299d2c767f	acme	org	2026-12-20 01:47:37.107887+00
01a29122-1171-7484-ac4c-0549d59ee2cd	acme-ci	user	2026-12-20 01:47:38.736739+00
01a29122-12a5-739d-aa39-fb2c140a2e56	demo-agent	user	2026-12-20 01:47:39.044141+00
\.


--
-- Data for Name: notifications; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.notifications (id, user_id, repo_id, subject_kind, subject_id, reason, unread, updated_at) FROM stdin;
01a29122-0d22-7760-8202-14ba39ab1e71	01a29122-093a-75cf-a9f7-e417153be52a	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	assigned	f	2026-12-20 01:47:37.673877+00
01a29122-0dd0-76a4-b5cb-0c5ac204f0cf	01a29122-07ae-7387-a362-672f9342272c	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	mentioned	t	2026-12-20 01:47:37.808484+00
01a29122-0ff4-74a6-bb0a-9703ea3aabc0	01a29122-07ae-7387-a362-672f9342272c	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0ed3-7166-9826-423b5406c970	author	t	2026-12-20 01:47:38.356643+00
01a29122-1078-73e3-b6c9-b6d6b1cc27fe	01a29122-093a-75cf-a9f7-e417153be52a	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0ed3-7166-9826-423b5406c970	commented	t	2026-12-20 01:47:38.489666+00
01a29122-10c1-77a5-97bf-a1fd8b50e478	01a29122-093a-75cf-a9f7-e417153be52a	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0f53-75d2-b2d4-de0d450c74d7	review_requested	t	2026-12-20 01:47:38.568426+00
01a29122-109c-76cb-b6f0-f06d216cb053	01a29122-07ae-7387-a362-672f9342272c	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0f53-75d2-b2d4-de0d450c74d7	author	t	2026-12-20 01:47:38.629803+00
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
01a29122-0b15-733c-ba32-6e2aec6da2c6	01a29122-07ae-7387-a362-672f9342272c	owner	2026-12-20 01:47:37.107887+00
01a29122-0b15-733c-ba32-6e2aec6da2c6	01a29122-093a-75cf-a9f7-e417153be52a	member	2026-12-20 01:47:37.133138+00
\.


--
-- Data for Name: organizations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.organizations (id, namespace_id, display_name, description, default_member_role, created_at, updated_at, require_mfa, avatar_blob_sha256) FROM stdin;
01a29122-0b15-733c-ba32-6e2aec6da2c6	01a29122-0b15-733c-ba32-6e299d2c767f	Acme	\N	none	2026-12-20 01:47:37.107887+00	2026-12-20 01:47:37.107887+00	f	\N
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

COPY public.push_events (id, repo_id, pusher_id, transport, created_at) FROM stdin;
01a29122-0abe-7247-823f-0dc10b464397	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	http	2026-12-20 01:47:37.022768+00
01a29122-0e3e-7688-8f56-073a492dff4f	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	http	2026-12-20 01:47:37.91849+00
01a29122-0eae-7096-b847-48e1d036bcd9	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	http	2026-12-20 01:47:38.030728+00
01a29122-104b-72ef-ab5a-e54c111efd91	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	internal	2026-12-20 01:47:38.44358+00
01a29122-1054-76a3-938e-cda7645cfcc2	01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672f9342272c	internal	2026-12-20 01:47:38.452493+00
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
01a29122-0abe-7247-823f-0dc10b464397	0	\\x726566732f68656164732f6d61696e	\N	e31a2bdcfa4366d63eec483681f2e7bef2528dd9
01a29122-0abe-7247-823f-0dc10b464397	1	\\x726566732f746167732f72656c656173652f322e30	\N	822b6c5fab6d985b4dbf8caccf6ca5db811ab916
01a29122-0abe-7247-823f-0dc10b464397	2	\\x726566732f746167732f747265652d746167	\N	b952f8c74fe4b4f428492d75c1e227657be2bf48
01a29122-0abe-7247-823f-0dc10b464397	3	\\x726566732f746167732f76312e30	\N	032aee9a437815204df8a21bbc7371dcec2bd0e3
01a29122-0abe-7247-823f-0dc10b464397	4	\\x726566732f746167732f76312e302d6c69676874	\N	3f3ec41f7a4fefa97602911c0258528cc2ad3d25
01a29122-0abe-7247-823f-0dc10b464397	5	\\x726566732f746167732f76322e302d6d657461	\N	e1e0b1fbb57d0584f431150d048088a9e1508dbe
01a29122-0e3e-7688-8f56-073a492dff4f	0	\\x726566732f68656164732f646f6373	\N	9a9b799699391e8e8f601ca741076e3b1d6cf8e6
01a29122-0eae-7096-b847-48e1d036bcd9	0	\\x726566732f68656164732f6669782d61	\N	85f210ce8b3d750814d115fbda3644ffd974056a
01a29122-104b-72ef-ab5a-e54c111efd91	0	\\x726566732f68656164732f6d61696e	e31a2bdcfa4366d63eec483681f2e7bef2528dd9	e79fb77f4b266e77f44b3484462e3c565e5a3e0a
01a29122-1054-76a3-938e-cda7645cfcc2	0	\\x726566732f68656164732f646f6373	9a9b799699391e8e8f601ca741076e3b1d6cf8e6	\N
\.


--
-- Data for Name: repo_collaborators; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_collaborators (repo_id, user_id, role, created_at) FROM stdin;
01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-07ae-7387-a362-672f9342272c	admin	2026-12-20 01:47:37.152048+00
01a29122-0808-74df-8174-e245544d3fae	01a29122-093a-75cf-a9f7-e417153be52a	write	2026-12-20 01:47:37.220855+00
01a29122-0808-74df-8174-e245544d3fae	01a29122-12a5-739d-aa39-fb2d4bc1ac0c	write	2026-12-20 01:47:39.062298+00
\.


--
-- Data for Name: repo_forks; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_forks (repo_id, parent_id, default_branch_only, max_visibility, state, error, requested_by, created_at, finished_at) FROM stdin;
01a29122-111c-77f1-958b-aa33fcb06b85	01a29122-0b3f-771e-83e9-ba102e07e57b	f	public	done	\N	01a29122-093a-75cf-a9f7-e417153be52a	2026-12-20 01:47:38.652627+00	2026-12-20 01:47:38.744828+00
\.


--
-- Data for Name: repo_imports; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_imports (repo_id, url, requested_by, state, error, branches, tags, size_bytes, created_at, started_at, finished_at, secret_findings, secret_findings_allowed) FROM stdin;
\.


--
-- Data for Name: repo_redirects; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_redirects (namespace_id, name, repo_id, created_at) FROM stdin;
01a29122-07ae-7387-a362-672e6dcd1112	renamed	01a29122-0b94-70be-b121-2ce1763d27b7	2026-12-20 01:47:37.302953+00
\.


--
-- Data for Name: repo_team_access; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_team_access (repo_id, team_id, role) FROM stdin;
01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0c82-7598-acb1-7dd3f9750bc4	write
\.


--
-- Data for Name: repo_visits; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repo_visits (user_id, repo_id, visited_at) FROM stdin;
01a29122-07ae-7387-a362-672f9342272c	01a29122-0808-74df-8174-e245544d3fae	2026-12-20 01:47:37.20813+00
01a29122-07ae-7387-a362-672f9342272c	01a29122-0b94-70be-b121-2ce1763d27b7	2026-12-20 01:47:37.292576+00
01a29122-07ae-7387-a362-672f9342272c	01a29122-0b3f-771e-83e9-ba102e07e57b	2026-12-20 01:47:37.514259+00
01a29122-093a-75cf-a9f7-e417153be52a	01a29122-0808-74df-8174-e245544d3fae	2026-12-20 01:47:37.768572+00
\.


--
-- Data for Name: repositories; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.repositories (id, namespace_id, name, description, visibility, default_branch, state, fork_parent_id, fork_network_id, allow_forking, trust_bot_runs, auto_approve_external_for, issues_enabled, merge_requests_enabled, size_bytes, next_item_number, merge_strategies, default_merge_strategy, delete_source_branch_default, archived_reason, deleted_at, pushed_at, created_at, updated_at, pushes_since_maintenance, maintained_at, maintenance_runs, maintenance_lease_until, push_protection, secret_allowance_role, sensitive_paths, description_origin, stalled_after_days, change_source_prefix, context_detail, context_entire_import, context_visibility, context_retention_days, next_work_order_number, work_order_plan, ai_disclosure, claim_media, health, deep_repacked_at, review_reminder_days) FROM stdin;
01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b15-733c-ba32-6e299d2c767f	tools	\N	public	main	active	\N	01a29122-0b3f-771e-83e9-ba102e07e57b	t	f	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2026-12-20 01:47:37.152048+00	2026-12-20 01:47:37.152048+00	0	\N	0	\N	block	write	{}	writer	14	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}
01a29122-0b94-70be-b121-2ce1763d27b7	01a29122-07ae-7387-a362-672e6dcd1112	new-name	\N	private	main	active	\N	01a29122-0b94-70be-b121-2ce1763d27b7	t	f	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2026-12-20 01:47:37.236874+00	2026-12-20 01:47:37.302953+00	0	\N	0	\N	block	write	{}	writer	14	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}
01a29122-0c52-77a5-b958-aaf913da5076	01a29122-07ae-7387-a362-672e6dcd1112	inside	\N	internal	main	active	\N	01a29122-0c52-77a5-b958-aaf913da5076	t	f	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2026-12-20 01:47:37.426524+00	2026-12-20 01:47:37.426524+00	0	\N	0	\N	block	write	{}	writer	14	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}
01a29122-111c-77f1-958b-aa33fcb06b85	01a29122-093a-75cf-a9f7-e41622a904c3	tools	\N	public	main	active	01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b3f-771e-83e9-ba102e07e57b	t	f	none	t	t	0	1	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	\N	2026-12-20 01:47:38.652627+00	2026-12-20 01:47:38.652627+00	0	\N	0	\N	block	write	{}	writer	14	push-	summary	f	writers	\N	1	none	optional	everyone	\N	\N	{2,7}
01a29122-0808-74df-8174-e245544d3fae	01a29122-07ae-7387-a362-672e6dcd1112	demo	\N	private	main	active	\N	01a29122-0808-74df-8174-e245544d3fae	t	f	none	t	t	65536	5	{fast-forward,rebase,merge-commit,squash}	rebase	t	\N	\N	2026-12-20 01:47:38.452493+00	2026-12-20 01:47:36.329238+00	2026-12-20 01:47:38.72949+00	5	\N	0	\N	block	write	{deploy/**}	writer	14	push-	summary	f	writers	\N	2	none	optional	everyone	\N	\N	{2,7}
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
-- Data for Name: schema_info; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.schema_info (version, singleton) FROM stdin;
192	t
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
\\x94809618f324dd74c865c80ed83a64fb809d503a0832efbf235c710cca94ce99	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:36.306317+00	2026-12-20 01:47:36.306317+00	2027-01-19 01:47:36.305312+00	password	2026-12-20 02:02:36.305312+00	127.0.0.1	ureq/3.6.0
\\x0a975ecb8053e5314f799adf0ebb53bb1b41f9b6b80f7db68d44d2f4220ae44a	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:36.422918+00	2026-12-20 01:47:36.422918+00	2027-01-19 01:47:36.422135+00	password	2026-12-20 02:02:36.422135+00	127.0.0.1	ureq/3.6.0
\\xcd83cf513ec0b48b06b9ae6594cd606ae3310834278a75ed7f72a07ef97fa449	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:37.092942+00	2026-12-20 01:47:37.092942+00	2027-01-19 01:47:37.092257+00	password	2026-12-20 02:02:37.092257+00	127.0.0.1	ureq/3.6.0
\\x3b5f5dff2f22a653d7396f44f1e6f253fe6a8ad38e4e701e1aa2e504e18de1a2	01a29122-093a-75cf-a9f7-e417153be52a	2026-12-20 01:47:37.348825+00	2026-12-20 01:47:37.348825+00	2027-01-19 01:47:37.348549+00	password	2026-12-20 02:02:37.348549+00	127.0.0.1	ureq/3.6.0
\\xcb385382984f62d63e1f07275cc0ffcab0434810394496565134f04106847308	01a29122-093a-75cf-a9f7-e417153be52a	2026-12-20 01:47:37.400072+00	2026-12-20 01:47:37.400072+00	2027-01-19 01:47:37.399412+00	password	2026-12-20 02:02:37.399412+00	127.0.0.1	ureq/3.6.0
\.


--
-- Data for Name: ssh_keys; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.ssh_keys (id, user_id, title, key_type, public_key, fingerprint_sha256, last_used_at, created_at, repo_id, can_push, added_by) FROM stdin;
01a29122-0c0f-73e5-a633-66d59dcf2047	01a29122-093a-75cf-a9f7-e417153be52a	test key	ssh-ed25519	AAAAC3NzaC1lZDI1NTE5AAAAICOsK9ZbFTAeRMrnXjABP2Sls/gqJbtllzmNAicnj/k5	SHA256:JTok8raSfN6Z6PWvwKXeb+k5XaLAaHpkep1xNSJkBVE	\N	2026-12-20 01:47:37.360556+00	\N	f	\N
01a29122-115e-75db-9b91-fd28d51c10d2	\N	deploy	ssh-ed25519	AAAAC3NzaC1lZDI1NTE5AAAAIPyXNDzpq5+paOU3x2Y0vXE1T5UuNV7DUczxLx6OVrS/	SHA256:FY48p+zXhkIeYeajukD2ZSKS3xabQ7ymxBh0sSPZ2AM	\N	2026-12-20 01:47:38.719506+00	01a29122-0808-74df-8174-e245544d3fae	f	01a29122-07ae-7387-a362-672f9342272c
\.


--
-- Data for Name: stars; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.stars (user_id, repo_id, created_at) FROM stdin;
01a29122-07ae-7387-a362-672f9342272c	01a29122-0808-74df-8174-e245544d3fae	2026-12-20 01:47:38.818316+00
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
01a29122-07ae-7387-a362-672f9342272c	repo	01a29122-0808-74df-8174-e245544d3fae	01a29122-0808-74df-8174-e245544d3fae	watching	2026-12-20 01:47:36.329238+00
01a29122-07ae-7387-a362-672f9342272c	repo	01a29122-0b3f-771e-83e9-ba102e07e57b	01a29122-0b3f-771e-83e9-ba102e07e57b	watching	2026-12-20 01:47:37.152048+00
01a29122-07ae-7387-a362-672f9342272c	repo	01a29122-0b94-70be-b121-2ce1763d27b7	01a29122-0b94-70be-b121-2ce1763d27b7	watching	2026-12-20 01:47:37.236874+00
01a29122-07ae-7387-a362-672f9342272c	repo	01a29122-0c52-77a5-b958-aaf913da5076	01a29122-0c52-77a5-b958-aaf913da5076	watching	2026-12-20 01:47:37.426524+00
01a29122-093a-75cf-a9f7-e417153be52a	repo	01a29122-111c-77f1-958b-aa33fcb06b85	01a29122-111c-77f1-958b-aa33fcb06b85	watching	2026-12-20 01:47:38.652627+00
\.


--
-- Data for Name: tag_rules; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.tag_rules (id, repo_id, pattern, create_role, change_role, teams, created_at) FROM stdin;
01a29122-11c7-70fd-a339-96dd1b7b388c	01a29122-0808-74df-8174-e245544d3fae	v*	write	nobody	{}	2026-12-20 01:47:38.82406+00
\.


--
-- Data for Name: task_tokens; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.task_tokens (id, order_id, token_prefix, token_hash, expires_at, revoked_at, last_used_at, created_at) FROM stdin;
\.


--
-- Data for Name: team_members; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.team_members (team_id, user_id) FROM stdin;
01a29122-0c82-7598-acb1-7dd3f9750bc4	01a29122-093a-75cf-a9f7-e417153be52a
\.


--
-- Data for Name: teams; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.teams (id, org_id, name, description, created_at) FROM stdin;
01a29122-0c82-7598-acb1-7dd3f9750bc4	01a29122-0b15-733c-ba32-6e2aec6da2c6	core	Core team	2026-12-20 01:47:37.475044+00
\.


--
-- Data for Name: timeline_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.timeline_events (id, repo_id, subject_kind, subject_id, actor_id, kind, data, created_at) FROM stdin;
01a29122-0d25-74eb-869b-2f5ac09c71c1	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-07ae-7387-a362-672f9342272c	labeled	{"label": "bug"}	2026-12-20 01:47:37.637815+00
01a29122-0d27-7163-b54f-4ad14713737f	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-07ae-7387-a362-672f9342272c	labeled	{"label": "good first issue"}	2026-12-20 01:47:37.640483+00
01a29122-0d36-74fb-a594-cd13a476660e	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-07ae-7387-a362-672f9342272c	assigned	{"user": "bob"}	2026-12-20 01:47:37.654787+00
01a29122-0d43-7453-9987-d7f061fa6a3d	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d06-70a4-bf2e-3d30d0420eb1	01a29122-07ae-7387-a362-672f9342272c	milestoned	{"milestone": "v1.0"}	2026-12-20 01:47:37.668487+00
01a29122-0d6b-7644-b3c6-15a4763262b8	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d57-75cd-83cc-3422d931fb75	01a29122-07ae-7387-a362-672f9342272c	closed	{"reason": "completed"}	2026-12-20 01:47:37.706486+00
01a29122-0dba-71d1-9469-33acf7431c63	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d57-75cd-83cc-3422d931fb75	01a29122-093a-75cf-a9f7-e417153be52a	referenced	{"kind": "issue", "number": 1, "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	2026-12-20 01:47:37.787017+00
01a29122-0f27-7569-88a1-5fb672495a55	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d57-75cd-83cc-3422d931fb75	01a29122-07ae-7387-a362-672f9342272c	referenced	{"kind": "merge_request", "number": 3, "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	2026-12-20 01:47:38.152406+00
01a29122-0f95-7420-9e68-3bff5013dd00	01a29122-0808-74df-8174-e245544d3fae	issue	01a29122-0d57-75cd-83cc-3422d931fb75	01a29122-07ae-7387-a362-672f9342272c	referenced	{"kind": "merge_request", "number": 4, "repo_id": "01a29122-0808-74df-8174-e245544d3fae"}	2026-12-20 01:47:38.261755+00
01a29122-104a-71f9-b14d-94140d6100f4	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0ed3-7166-9826-423b5406c970	01a29122-07ae-7387-a362-672f9342272c	merged	{"oid": "e79fb77f4b266e77f44b3484462e3c565e5a3e0a", "tier": null, "review": "independent", "target": "main", "strategy": "merge-commit", "accountable": {"how": "author", "name": "alice", "offered_to": null, "work_order": null}}	2026-12-20 01:47:38.423922+00
01a29122-10bb-7140-a3bd-99526d35f4ca	01a29122-0808-74df-8174-e245544d3fae	merge_request	01a29122-0f53-75d2-b2d4-de0d450c74d7	01a29122-07ae-7387-a362-672f9342272c	review_requested	{"user": "bob"}	2026-12-20 01:47:38.551881+00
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

COPY public.users (id, namespace_id, kind, bot_owner_kind, bot_owner_id, display_name, email, email_verified, password_hash, is_admin, state, mfa_required, avatar_blob_sha256, timezone, theme, diff_view, editor_mode, created_at, updated_at, density, code_font_size, email_notifications, diff_ignore_whitespace, vcs_tool, pushed_tool, suspended_with_owner, stopped_at, stopped_by, single_key_shortcuts, work_orders_only) FROM stdin;
01a29122-093a-75cf-a9f7-e417153be52a	01a29122-093a-75cf-a9f7-e41622a904c3	human	\N	\N	\N	bob@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$T/y+N0cRZIKBUWseHmwq6g$JVYu5qeEVhTVudkoT/9jAwWwmt2eHqvVI6AxGQ9K250	f	active	f	\N	\N	system	unified	wysiwyg	2026-12-20 01:47:36.632837+00	2026-12-20 01:47:36.632837+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f
01a29122-0a01-76dc-b62b-97fd6cb945e2	01a29122-0a01-76dc-b62b-97fcb6b4812b	human	\N	\N	\N	root-admin@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$xf5WwipPRKRta/dIYRVKvA$GJv3eNyGYeQjZLFDbrnjGwXPBjBkaGS3K7UHX6cWeZM	t	active	f	\N	\N	system	unified	wysiwyg	2026-12-20 01:47:36.831293+00	2026-12-20 01:47:36.831293+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f
01a29122-07ae-7387-a362-672f9342272c	01a29122-07ae-7387-a362-672e6dcd1112	human	\N	\N	\N	alice@example.org	f	$argon2id$v=19$m=19456,t=2,p=1$4SZnd10QODPVTqcdaQWymw$VtZk15n14i1j8CEV73yTr8rIGXmFLNp7c39H1PMDNF4	f	active	f	\N	\N	system	unified	wysiwyg	2026-12-20 01:47:36.236662+00	2026-12-20 01:47:36.236662+00	comfortable	14	t	f	\N	git	f	\N	\N	t	f
01a29122-1171-7484-ac4c-054a9034183f	01a29122-1171-7484-ac4c-0549d59ee2cd	bot	org	01a29122-0b15-733c-ba32-6e2aec6da2c6	Acme CI	\N	f	\N	f	active	f	\N	\N	system	unified	wysiwyg	2026-12-20 01:47:38.736739+00	2026-12-20 01:47:38.736739+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f
01a29122-12a5-739d-aa39-fb2d4bc1ac0c	01a29122-12a5-739d-aa39-fb2c140a2e56	bot	user	01a29122-07ae-7387-a362-672f9342272c	\N	\N	f	\N	f	active	f	\N	\N	system	unified	wysiwyg	2026-12-20 01:47:39.044141+00	2026-12-20 01:47:39.044141+00	comfortable	14	t	f	\N	\N	f	\N	\N	t	f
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
01a29122-114e-77c0-9b38-ba3cc7b27134	01a29122-0808-74df-8174-e245544d3fae	\N	http://127.0.0.1:9/hook	\\x017cda9c389943e0b23e1214b4b195901f13e23dad594dab30e8298c9e4b4541d38712441e4e2091347e77ed080a76c1f05c403c590fa512aad302	98286bba	{push,merge_request}	t	\N	0	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:38.704598+00	2026-12-20 01:47:38.704598+00	full
\.


--
-- Data for Name: work_order_events; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_order_events (id, order_id, action, decision, policy, target, actor_id, created_at, detail) FROM stdin;
01a29122-12c9-733a-b4e6-6e832d95e786	01a29122-12c7-76cf-afcb-353617553c36	work_order.create	allowed	\N	\N	01a29122-07ae-7387-a362-672f9342272c	2026-12-20 01:47:39.076785+00	\N
\.


--
-- Data for Name: work_order_plans; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_order_plans (id, order_id, version, author_id, origin, approach, paths, tests, criteria, questions, approved_by, approved_at, created_at) FROM stdin;
\.


--
-- Data for Name: work_orders; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.work_orders (id, repo_id, number, issue_id, mr_id, target_kind, bot_id, creator_id, origin, goal, instructions, scope, max_revisions, max_open_mrs, expires_at, required_checks, reviewer_ids, state, end_reason, ended_by, ended_at, claimed_at, created_at, content_trust, plan, end_cause) FROM stdin;
01a29122-12c7-76cf-afcb-353617553c36	01a29122-0808-74df-8174-e245544d3fae	1	01a29122-0d06-70a4-bf2e-3d30d0420eb1	\N	issue	01a29122-12a5-739d-aa39-fb2d4bc1ac0c	01a29122-07ae-7387-a362-672f9342272c	writer	Fix the crash	\N	{}	20	1	2026-12-27 01:47:39.075776+00	{}	{}	open	\N	\N	\N	\N	2026-12-20 01:47:39.076785+00	members	optional	\N
\.


--
-- Name: jobs_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.jobs_id_seq', 22, true);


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
-- Name: merge_requests merge_requests_accountable_how; Type: CHECK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE public.merge_requests
    ADD CONSTRAINT merge_requests_accountable_how CHECK ((accountable_how = ANY (ARRAY['taken'::text, 'accepted'::text]))) NOT VALID;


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
    ADD CONSTRAINT notifications_reason_check CHECK ((reason = ANY (ARRAY['author'::text, 'assigned'::text, 'mentioned'::text, 'review_requested'::text, 'review_reminder'::text, 'mr_ready'::text, 'auto_merge_result'::text, 'commented'::text, 'watching'::text, 'state_change'::text, 'ci_failed'::text]))) NOT VALID;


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
-- Name: repositories repositories_namespace_id_name_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.repositories
    ADD CONSTRAINT repositories_namespace_id_name_key UNIQUE (namespace_id, name);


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
-- Name: bot_commits_order; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX bot_commits_order ON public.bot_commits USING btree (order_id) WHERE (order_id IS NOT NULL);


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
-- Name: merge_requests_author; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_author ON public.merge_requests USING btree (author_id);


--
-- Name: merge_requests_auto_merge; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX merge_requests_auto_merge ON public.merge_requests USING btree (repo_id) WHERE (auto_merge_strategy IS NOT NULL);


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
-- Name: repositories_name_trgm; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_name_trgm ON public.repositories USING gin (((name)::text) public.gin_trgm_ops);


--
-- Name: repositories_public_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX repositories_public_idx ON public.repositories USING btree (updated_at DESC) WHERE ((visibility = 'public'::text) AND (state <> 'deleting'::text));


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
-- Name: attachments attachments_blob_ref; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER attachments_blob_ref AFTER INSERT OR DELETE OR UPDATE OF blob_sha256 ON public.attachments FOR EACH ROW EXECUTE FUNCTION public.slath_attachment_blob_ref();


--
-- Name: audit_events audit_events_append_only; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER audit_events_append_only BEFORE DELETE OR UPDATE ON public.audit_events FOR EACH ROW EXECUTE FUNCTION public.audit_events_append_only();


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
-- Name: repo_collaborators repo_collaborators_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repo_collaborators_readiness AFTER INSERT OR DELETE OR UPDATE ON public.repo_collaborators FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('repo_id');


--
-- Name: repo_team_access repo_team_access_readiness; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER repo_team_access_readiness AFTER INSERT OR DELETE OR UPDATE ON public.repo_team_access FOR EACH ROW EXECUTE FUNCTION public.slath_readiness_by_repo('repo_id');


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
-- PostgreSQL database dump complete
--

\unrestrict ziwbdbSNS4tGr4dX7MR5Qbkzhxoeqpe1lIzwUtiTJ6sFcWhp5mlVK9vLF8N2j1J

