-- SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Why a stopped work order stopped when no person stopped it: its bot can
-- no longer write to the repository (`bot`), or the person who delegated
-- it was deleted or lost write access (`creator`).
ALTER TABLE work_orders
    ADD COLUMN end_cause text NULL CHECK (end_cause IN ('bot', 'creator'));

UPDATE schema_info SET version = 176;
