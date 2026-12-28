#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes crates/core/tests/matrix.csv: the authorization matrix, cell by cell.

This is a transcription of the documented permission table, written
independently of the policy code. crates/core/tests/matrix.rs checks the
policy against the CSV, so a policy change that isn't reflected here (and
the other way round) fails the tests. Regenerate after changing the table:

    python3 scripts/gen_authz_matrix.py
"""
import sys
from pathlib import Path

# action: (anonymous on a public repo, read, write, maintain, admin)
Y, N = True, False
TABLE = {
    "repo.read": (Y, Y, Y, Y, Y),
    "repo.fork": (N, Y, Y, Y, Y),
    "repo.push": (N, N, Y, Y, Y),
    # Protected branches refine this per rule (push_role) on top of the policy.
    "repo.push_protected": (N, N, Y, Y, Y),
    "repo.push_maintainer_edit": (N, N, Y, Y, Y),
    "tag.move_or_delete": (N, N, N, Y, Y),
    "release.write": (N, N, Y, Y, Y),
    "release.publish": (N, N, Y, Y, Y),
    "release.withdraw": (N, N, N, Y, Y),
    "issue.create": (N, Y, Y, Y, Y),
    "comment.create": (N, Y, Y, Y, Y),
    "issue.edit_own": (N, Y, Y, Y, Y),
    "comment.edit_own": (N, Y, Y, Y, Y),
    "issue.triage": (N, N, Y, Y, Y),
    "comment.moderate": (N, N, N, Y, Y),
    # Private reports: one's own and those one was added to (the service's
    # check), and all of them for maintainers.
    "report.create": (N, Y, Y, Y, Y),
    "report.read": (N, Y, Y, Y, Y),
    "report.comment": (N, Y, Y, Y, Y),
    "report.manage": (N, N, N, Y, Y),
    # Removing an attachment: its uploader (which one is the service's
    # check), or an admin for anyone's.
    "attachment.remove_own": (N, Y, Y, Y, Y),
    "attachment.remove": (N, N, N, N, Y),
    "mr.create": (N, N, Y, Y, Y),
    # By pushing a change source: the push itself asks for it.
    "mr.create_by_push": (N, N, Y, Y, Y),
    # From a fork in the same network; push on the source is checked there.
    "mr.create_fork": (N, Y, Y, Y, Y),
    "mr.comment": (N, Y, Y, Y, Y),
    "mr.review": (N, Y, Y, Y, Y),
    "mr.suggest": (N, Y, Y, Y, Y),
    "mr.edit_own": (N, Y, Y, Y, Y),
    "mr.triage": (N, N, Y, Y, Y),
    "mr.approve": (N, N, Y, Y, Y),
    "mr.merge": (N, N, Y, Y, Y),
    "mr.auto_merge": (N, N, Y, Y, Y),
    # Writes to the source: push permission there (checked on the source repo).
    "mr.update_branch": (N, N, Y, Y, Y),
    "mr.apply_suggestion": (N, N, Y, Y, Y),
    "status.write": (N, N, Y, Y, Y),
    "ci.approve_external_run": (N, N, Y, Y, Y),
    # Vouching for code from outside: people only (the service's check).
    "ci.run_trusted": (N, N, Y, Y, Y),
    "ci.rerun": (N, N, Y, Y, Y),
    "ci.cancel": (N, N, Y, Y, Y),
    # Starting a workflow by hand: people only (the service's check, since
    # bots hold roles too).
    "ci.dispatch": (N, N, Y, Y, Y),
    "labels.manage": (N, N, N, Y, Y),
    "milestones.manage": (N, N, N, Y, Y),
    "protection.manage": (N, N, N, N, Y),
    "webhooks.manage": (N, N, N, N, Y),
    "secrets.manage": (N, N, N, N, Y),
    "collaborators.manage": (N, N, N, N, Y),
    "repo.settings": (N, N, N, N, Y),
    "repo.rename": (N, N, N, N, Y),
    "repo.archive": (N, N, N, N, Y),
    "repo.delete": (N, N, N, N, Y),
    "repo.transfer": (N, N, N, N, Y),
    "repo.visibility": (N, N, N, N, Y),
    # Delegating to a bot, and ending a delegation early: writers.
    "work_order.create": (N, N, Y, Y, Y),
    "work_order.stop": (N, N, Y, Y, Y),
    # Submitting and approving an order's plan: writers, and the order's own
    # task token for submitting (approving is people only: the service's
    # check, since bots hold roles too).
    "work_order.plan": (N, N, Y, Y, Y),
    # A bot claiming an order assigned to it (which order is the service's
    # check): any signed-in reader, with the claim scope.
    "work_order.claim": (N, Y, Y, Y, Y),
}

# Token scope that covers each action group.
SCOPE = {a: "repo:write" for a in TABLE}
SCOPE["repo.read"] = "repo:read"
for a in ("issue.create", "comment.create", "issue.edit_own", "comment.edit_own", "issue.triage",
          "comment.moderate", "attachment.remove_own", "attachment.remove", "labels.manage",
          "milestones.manage"):
    SCOPE[a] = "issues:write"
for a in TABLE:
    if a.startswith("mr."):
        SCOPE[a] = "mrs:write"
SCOPE["status.write"] = "statuses:write"
# The push asks for the merge request, so the push scope covers it.
SCOPE["mr.create_by_push"] = "repo:write"
SCOPE["work_order.claim"] = "work_orders:claim"
# No other scope covers private reports.
for a in TABLE:
    if a.startswith("report."):
        SCOPE[a] = "reports:write"
SCOPES = ["repo:read", "repo:write", "issues:write", "mrs:write", "statuses:write", "user:read", "user:write", "admin",
          "work_orders:claim", "reports:write"]
# A work order's task token: the bot's own role, but only these actions,
# and only in the order's repository.
TASK_ACTIONS = {"repo.read", "repo.push", "mr.create", "mr.create_by_push", "mr.edit_own", "mr.comment",
                "comment.create", "comment.edit_own", "status.write", "work_order.plan"}
IMPLIES = {("repo:write", "repo:read"), ("user:write", "user:read")}

# Actions still allowed on archived repositories.
READS = {"repo.read", "repo.fork", "report.read"}
# What somebody whom the repository's owner has blocked still can do.
BLOCKED_READS = {"repo.read", "report.read"}
ROLES = ["read", "write", "maintain", "admin"]


def implies(have: str, need: str) -> bool:
    return have == need or (have, need) in IMPLIES


def rows():
    for action, cells in TABLE.items():
        anon, *by_role = cells
        for vis in ("public", "internal", "private"):
            for state in ("active", "archived"):
                def decide(allowed: bool, can_read: bool) -> str:
                    if not can_read:
                        return "deny_hidden"
                    if state == "archived" and action not in READS and action != "repo.archive":
                        return "deny_visible"
                    return "allow" if allowed else "deny_visible"

                yield (action, vis, state, "anon", "none", "session",
                       decide(anon, vis == "public"))
                # A signed-in user without a role reads public and internal
                # repos implicitly.
                yield (action, vis, state, "user", "none", "session",
                       decide(by_role[0], vis in ("public", "internal")))
                for role, allowed in zip(ROLES, by_role):
                    yield (action, vis, state, "user", role, "session", decide(allowed, True))
        # Suspended users and repositories being deleted: nothing, invisibly.
        yield (action, "public", "active", "suspended", "admin", "session", "deny_hidden")
        yield (action, "private", "deleting", "user", "admin", "session", "deny_hidden")
        yield (action, "public", "deleting", "anon", "none", "session", "deny_hidden")
        # A fork whose owner lost access to its private parent: hidden from
        # everyone but site administrators (not in this table).
        yield (action, "private", "locked", "user", "admin", "session", "deny_hidden")
        yield (action, "public", "locked", "anon", "none", "session", "deny_hidden")
        # Whoever the owner has blocked reads, and nothing else.
        for vis in ("public", "private"):
            for role in ("none", *ROLES):
                visible = vis == "public" or role != "none"
                exp = "deny_hidden" if not visible else "allow" if action in BLOCKED_READS else "deny_visible"
                yield (action, vis, "active", "user", role, "session-blocked", exp)
        # Tokens: the scope caps an admin's role.
        for scope in SCOPES:
            ok = implies(scope, SCOPE[action])
            yield (action, "private", "active", "user", "admin", f"token:{scope}", "allow" if ok else "deny_visible")
        # A token restricted to other repositories acts as an anonymous visitor.
        yield (action, "private", "active", "user", "admin", "token-other:repo:write", "deny_hidden")
        yield (action, "public", "active", "user", "admin", "token-other:repo:write",
               "allow" if anon else "deny_visible")
        yield (action, "internal", "active", "user", "admin", "token-other:repo:write", "deny_hidden")
        # A task token: its actions with the bot's role, nothing else; other
        # repositories don't exist for it, public ones included.
        for role, allowed in zip(ROLES, by_role):
            for state in ("active", "archived"):
                if action not in TASK_ACTIONS or not allowed:
                    exp = "deny_visible"
                elif state == "archived" and action not in READS:
                    exp = "deny_visible"
                else:
                    exp = "allow"
                yield (action, "private", state, "bot", role, "task", exp)
                # Elsewhere in the repository (not an item of its order):
                # it reads, but writes nothing.
                yield (action, "private", state, "bot", role, "task-elsewhere",
                       exp if action in READS else "deny_visible")
        yield (action, "public", "active", "bot", "admin", "task-other", "deny_hidden")
        # Forking needs the repository to allow it.
        if action == "repo.fork":
            yield (action, "public", "active", "user", "admin", "session-noforks", "deny_visible")


def render() -> str:
    lines = [
        "# Generated by scripts/gen_authz_matrix.py from the documented permission table.",
        "# subject: anon | user (active human) | suspended",
        "# role: the subject's effective role (none | read | write | maintain | admin)",
        "# credential: session | session-noforks (repo disallows forks) | session-blocked (by the owner) | token:<scope> | token-other:<scope> (restricted to another repo) | task | task-elsewhere | task-other (a work order's task token: on its order's items, elsewhere in the repo, in another repo)",
        "# expect: allow | deny_hidden (404) | deny_visible (403)",
        "action,visibility,state,subject,role,credential,expect",
    ]
    lines += [",".join(r) for r in rows()]
    return "\n".join(lines) + "\n"


OUT = Path(__file__).resolve().parent.parent / "crates/core/tests/matrix.csv"
ROLES_OUT = Path(__file__).resolve().parent.parent / "crates/core/tests/roles.csv"

ROLES = ["read", "write", "maintain", "admin"]


def expected_role(collab, team, org, ns_owner, site_admin, mfa_unmet, blocked):
    """The effective role, as the product defines the roles (and org
    require_mfa from "MFA"): site admins are admins everywhere; a user who
    doesn't meet the organization's MFA requirement has no grants on its
    repositories; otherwise the highest of all grants. For whoever the
    namespace's owner has blocked it's at most read, unless they own the
    namespace themselves."""
    if site_admin:
        return "admin"
    if mfa_unmet:
        return "none"
    grants = []
    if collab != "none":
        grants.append(collab)
    if team != "none":
        grants.append(team)
    if org == "owner" or ns_owner:
        grants.append("admin")
    if org == "member-default-read":
        grants.append("read")
    if not grants:
        return "none"
    if blocked and not (org == "owner" or ns_owner):
        return "read"
    return max(grants, key=ROLES.index)


def render_roles() -> str:
    lines = [
        "# Generated by scripts/gen_authz_matrix.py: the effective role for every combination of grants.",
        "# org: none | member-default-none | member-default-read | owner",
        "collaborator,team,org,namespace_owner,site_admin,org_mfa_unmet,blocked,expect",
    ]
    for collab in ["none", *ROLES]:
        for team in ["none", *ROLES]:
            for org in ["none", "member-default-none", "member-default-read", "owner"]:
                for ns in (False, True):
                    for admin in (False, True):
                        for mfa in (False, True):
                            for blocked in (False, True):
                                flags = ",".join(str(f).lower() for f in (ns, admin, mfa, blocked))
                                exp = expected_role(collab, team, org, ns, admin, mfa, blocked)
                                lines.append(f"{collab},{team},{org},{flags},{exp}")
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    text = render()
    roles = render_roles()
    if "--check" in argv:
        ok = True
        for path, want in ((OUT, text), (ROLES_OUT, roles)):
            if not path.exists() or path.read_text(encoding="utf-8") != want:
                print(f"authz-matrix: {path.name} differs from the table; run scripts/gen_authz_matrix.py", file=sys.stderr)
                ok = False
        return 0 if ok else 1
    OUT.write_text(text, encoding="utf-8")
    ROLES_OUT.write_text(roles, encoding="utf-8")
    print(f"wrote {text.count(chr(10)) - 6} rows to {OUT} and {roles.count(chr(10)) - 3} to {ROLES_OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
