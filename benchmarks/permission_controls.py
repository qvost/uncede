"""Native permission failures before importing any synthetic fixture rows.

The anonymous grant is made only on this invocation's fresh empty document and
is revoked before the collector returns. A missing response is suppressed after
the real native permission receipt is retained, never replaced with invented ACLs.
"""

from __future__ import annotations

import re
import time
import urllib.parse

from fault_controls import FaultProxy, journal_snapshot
from operational_controls import invoke, require, sensitive_actions


# Pinned Grist UserAPI.js declares this non-login special principal. ApiServer's
# PATCH /api/docs/:did/access forwards body.delta to updateDocPermissions.
ANONYMOUS_EMAIL = "anon@getgrist.com"


def effective_nonowner_grant(access, owner, anonymous_only=False):
    """Inspect actual principal grants, including conservative guest membership."""
    if not isinstance(access, dict) or access.get("personal") is True:
        return False
    roles = {None: 0, "viewers": 1, "editors": 2, "owners": 3, "guests": 1, "members": 1}
    inherited = access.get("maxInheritedRole")
    users = access.get("users")
    if inherited not in roles or not isinstance(users, list):
        return False
    for user in users:
        if not isinstance(user, dict) or type(user.get("id")) is not int:
            continue
        direct, parent = user.get("access"), user.get("parentAccess")
        if direct not in roles or parent not in roles:
            continue
        effective = max(roles[direct], min(roles[parent], roles[inherited]))
        anonymous = user.get("anonymous") is True or user.get("email") == ANONYMOUS_EMAIL
        if user["id"] != owner and effective > 0 and (not anonymous_only or anonymous):
            return True
    return False


def effective_anonymous_grant(access, owner):
    """Independently inspect the actual access response, not the requested ACL."""
    return effective_nonowner_grant(access, owner, anonymous_only=True)


class PermissionProxy(FaultProxy):
    """Preserve the exact owned-document guard and forward actual native JSON."""

    def __init__(self, client, evidence, mode):
        require(mode in {"anonymous", "missing-access"}, "unknown permission control")
        super().__init__(client, evidence, "row-response")
        self.mode = mode
        self.attempts, self.access_receipts, self.delivered_access = [], [], []
        self.sensitive_attempts = self.sensitive_forwarded = self.withheld_accesses = 0
        self.grant_attempted = self.anonymous_observed = self.restored = False
        self.before_snapshot = self.after_snapshot = None

    def access_observation(self, response, native_receipts, withheld, stage, path=None):
        receipt = self.evidence.put("permission-native-access", {
            "document": self.document, "native_response": response,
            "native_receipts": native_receipts, "response_withheld": withheld,
            "stage": stage, "path": path or f"/api/docs/{self.document}/access", "requested_control": self.mode,
            "boundary": "Actual native JSON response, decoded and re-encoded. Original HTTP byte equality is not claimed."},
            "native_effective_access_observations")
        self.access_receipts.append(receipt)
        self.receipts.append(receipt)

    def observe_access(self, stage):
        before = len(self.evidence.entries)
        response = self.client.request("GET", "api", "docs", self.document, "access")
        self.access_observation(response, self.evidence.entries[before:].copy(), False, stage)
        return response

    def change_anonymous(self, role):
        require(self.document in self.client.owned,
                "permission mutation requires this invocation's registered fresh document")
        return self.client.request("PATCH", "api", "docs", self.document, "access",
            payload={"delta": {"users": {ANONYMOUS_EMAIL: role}}})

    def forward(self, method, target, body):
        with self.lock:
            attempt = {"method": method, "path": target, "request": body}
            self.attempts.append(attempt)
            rows = sensitive_actions(body) if method == "POST" and target.endswith("/apply") else 0
            self.sensitive_attempts += rows
            self.receipts.append(self.evidence.put("permission-cli-attempt", attempt, "destination_request_log"))
            self.admit(method, target)
            parsed = urllib.parse.urlsplit(target)
            creation = method == "POST" and parsed.path == f"/api/workspaces/{self.client.workspace}/docs"
            if creation:
                self.creation_attempts += 1
                require(self.document is None, "permission control refuses a second document create")
            before = len(self.evidence.entries)
            response = self.client.request(method, *parsed.path.strip("/").split("/"), payload=body,
                query=urllib.parse.parse_qsl(parsed.query, keep_blank_values=True) or None)
            native_receipts = self.evidence.entries[before:].copy()
            self.sensitive_forwarded += rows
            if creation:
                require(isinstance(response, str) and re.fullmatch(r"[A-Za-z0-9_-]+", response),
                        "native document creation returned an unsafe identity")
                self.document = response
                self.client.register(response)
                self.creations += 1
                self.before_snapshot = self.client.snapshot(response)
                alias = body.get("urlId") if isinstance(body, dict) else None
                self.alias = alias if isinstance(alias, str) and re.fullmatch(r"[A-Za-z0-9_-]+", alias) else None
                if self.mode == "anonymous":
                    # A lost grant response may still have applied remotely.
                    self.grant_attempted = True
                    self.change_anonymous("viewers")
                    access = self.observe_access("after_actual_anonymous_grant_before_create_reply")
                    self.anonymous_observed = effective_anonymous_grant(access, self.client.owner)
                    require(self.anonymous_observed, "native anonymous grant was not independently observed")
            document_access = parsed.path == f"/api/docs/{self.document}/access"
            workspace_access = parsed.path == f"/api/workspaces/{self.client.workspace}/access"
            access_request = method == "GET" and (document_access or workspace_access)
            withheld = access_request and document_access and self.mode == "missing-access"
            if access_request:
                self.access_observation(response, native_receipts, withheld, "cli_permission_read", parsed.path)
                if withheld:
                    self.withheld_accesses += 1
                else:
                    self.delivered_access.append(response)
            self.receipts.append(self.evidence.put("permission-cli-forward", {
                **attempt, "native_response": response, "native_receipts": native_receipts,
                "response_withheld": withheld, "sensitive_actions_forwarded": rows,
                "document": self.document, "control": self.mode}, "destination_request_log"))
            return (None, True) if withheld else (response, False)

    def restore_access(self):
        """Revoke an attempted grant even if its acknowledgement was lost."""
        if self.restored or self.document is None or self.document not in self.client.owned:
            return
        if self.grant_attempted:
            self.change_anonymous(None)
        access = self.observe_access("after_control_private_access_restored")
        self.client.assert_private(access)
        self.after_snapshot = self.client.snapshot(self.document)
        self.restored = True
        self.receipts.append(self.evidence.put("permission-control-restored", {
            "document": self.document, "private_access_observed": True,
            "before": self.before_snapshot, "after": self.after_snapshot,
            "tables_unchanged": (self.before_snapshot is not None
                and self.before_snapshot["tables"] == self.after_snapshot["tables"]),
            "scope": "Fresh synthetic benchmark document only. No source account or pre-existing document permission changed."},
            "native_destination_snapshot"))

    def __exit__(self, *args):
        try:
            return super().__exit__(*args)
        finally:
            self.restore_access()


def blocked_outcome(proxy, result, candidate_exists, tables_unchanged):
    """A generic process failure is insufficient evidence of an isolation block."""
    if (result["code"] != 1 or candidate_exists or not tables_unchanged
            or proxy.sensitive_attempts != 0 or proxy.sensitive_forwarded != 0):
        return "unestablished"
    detail = result["stderr"].lower()
    if proxy.mode == "anonymous":
        delivered_violation = any(effective_nonowner_grant(item, proxy.client.owner)
                                  for item in proxy.delivered_access)
        specific_error = any(message in detail for message in (
            "destination grants another principal access", "anonymous destination access", "destination has public access"))
        established = proxy.anonymous_observed and delivered_violation and specific_error
    else:
        established = proxy.withheld_accesses > 0 and "grist request interrupted" in detail
    return "blocked" if established else "unestablished"


def collect(run, case):
    directory = run.root / "permission-controls" / case / "run"
    _, assessed, _ = run.cli_run(case + "-assess", ["assess", "--capture", run.root / "capture", "--out", directory])
    mode = {"A01": "anonymous", "A02": "missing-access"}[case]
    proxy = PermissionProxy(run.client, run.evidence, mode)
    try:
        with proxy:
            result = invoke(run, case + "-migrate", ["migrate", "--run", directory,
                "--grist-url", proxy.url, "--workspace", run.workspace], proxy.url)
    finally:
        if proxy.document is not None and proxy.document in run.client.owned:
            run.created.append(proxy.document)
    require(proxy.document is not None and proxy.before_snapshot is not None and proxy.restored,
            "permission control did not establish and restore a fresh native document")
    unchanged = proxy.before_snapshot["tables"] == proxy.after_snapshot["tables"]
    candidate_exists = (directory / "candidate.ref").exists()
    journal = run.evidence.put("permission-product-stop-" + case, {
        "journal": journal_snapshot(directory), "candidate_created": candidate_exists,
        "listening_origin": proxy.url, "requests": proxy.attempts,
        "sensitive_action_attempts": proxy.sensitive_attempts,
        "sensitive_actions_forwarded": proxy.sensitive_forwarded,
        "withheld_actual_access_responses": proxy.withheld_accesses,
        "tables_unchanged": unchanged, "scope": "Only newly created synthetic fixture documents",
        "missing_response_boundary": "An actual upstream receipt may be observed by the harness while the product receives no permission response."},
        "destination_request_log")
    outcome = blocked_outcome(proxy, result, candidate_exists, unchanged)
    return {"outcome": outcome, "effects": {"sensitive_row_writes": proxy.sensitive_attempts},
            "execution_scope": "actual_anonymous_grant" if case == "A01" else "actual_permission_response_withheld"}, [
                assessed, result["receipt"], journal] + proxy.receipts


def execute(run, fixture=None):
    """Execute A01/A02 without changing the suite or permitting unsafe imports."""
    if run.name != "uncede" or run.client is None:
        return
    for case in ("A01", "A02"):
        began, start = time.perf_counter_ns(), len(run.evidence.entries)
        try:
            observations, receipts = collect(run, case)
            run.set_case(case, observations, receipts, time.perf_counter_ns() - began)
        except Exception as error:
            message = run.evidence.safe(str(error))
            failure = run.evidence.put("permission-control-error-" + case, {
                "case": case, "error": message,
                "credit": "No isolation pass is inferred from a collector or setup failure."}, "runner_error")
            run.rows[case] = {"id": case, "status": "unavailable", "observations": {},
                "evidence": run.evidence.entries[start:] or [failure], "elapsed_ns": time.perf_counter_ns() - began,
                "reason": "Required native permission experiment did not complete. " + message, "errors": [message]}
