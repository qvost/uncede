"""Local process-accounting and report gates. No native performance measurements."""

import copy
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from perf_complete import ServerSample, endpoint_routes, host_snapshot, measured_process, process_identity, validate_report, validate_server_sample
from perf_route import encoded, sha


class ProcessAccounting(unittest.TestCase):
    def test_prefreeze_host_records_logical_cpu_count_and_scheduler_affinity_with_explicit_meaning(self):
        with tempfile.TemporaryDirectory(prefix="uncede-cpu-count-") as temporary:
            with patch("perf_complete.os.cpu_count", return_value=32), patch("perf_complete.os.sched_getaffinity", return_value={2, 3, 4}):
                host = host_snapshot(Path(temporary))
                self.assertEqual(host["logical_cpu_count"], 32)
                self.assertEqual(host["allowed_logical_cpu_count"], 3)
                self.assertIn("not physical cores", host["cpu_count_meaning"])
            with patch("perf_complete.os.cpu_count", return_value=None), self.assertRaisesRegex(RuntimeError, "CPU count"):
                host_snapshot(Path(temporary))

    def test_post_exec_memory_does_not_report_the_python_launchers_inherited_rss(self):
        inherited = bytearray(64 * 1024 * 1024)
        program = "import time; payload=bytearray(8*1024*1024); print('ready', flush=True); time.sleep(0.03)"
        result = measured_process([sys.executable, "-c", program], {"PATH": "/usr/bin:/bin"}, timeout=5)
        self.assertEqual(len(inherited), 64 * 1024 * 1024)
        self.assertGreater(result["cli_rss_samples"], 0)
        self.assertGreater(result["cli_peak_rss_bytes"], 8 * 1024 * 1024)
        self.assertLess(result["cli_peak_rss_bytes"], len(inherited))
        self.assertGreaterEqual(result["command_lifetime_peak_rss_bytes"], len(inherited))

    def test_loopback_origin_must_bind_exact_current_named_route_listener(self):
        route = {"url": "https://authored.localhost:8443", "port": 12345, "current_listener": True}
        inventory = {"routes": [route]}
        self.assertEqual(endpoint_routes(inventory, route["url"]), [route])
        self.assertEqual(endpoint_routes(inventory, "http://127.0.0.1:12345"), [route])
        for value in ["http://127.0.0.1:12346", "http://foreign.example:12345"]:
            self.assertEqual(endpoint_routes(inventory, value), [])
        inventory["routes"][0]["current_listener"] = False
        self.assertEqual(endpoint_routes(inventory, "http://127.0.0.1:12345"), [])
        with self.assertRaisesRegex(RuntimeError, "credential-free"):
            endpoint_routes(inventory, "http://127.0.0.1:12345/other")

    def test_native_samples_require_live_stable_root_and_real_positive_observations(self):
        identity = process_identity(os.getpid())
        with ServerSample(identity) as sampler:
            pass
        value = sampler.result()
        validate_server_sample(value, identity)
        for changed in ({"samples": 0}, {"root_failures": 1}, {"peak_summed_rss_bytes": 0},
                        {"root_identity": {**identity, "start_ticks": identity["start_ticks"] + 1}}, {"processes": []}):
            with self.subTest(changed=changed), self.assertRaises(RuntimeError):
                validate_server_sample({**value, **changed}, identity)
        stale = ServerSample({**identity, "start_ticks": identity["start_ticks"] + 1})
        stale.sample()
        self.assertEqual(stale.result()["root_failures"], 1)
        self.assertEqual(stale.result()["samples"], 0)

    def test_child_rss_and_cpu_are_per_process_and_partial_exit_is_preserved(self):
        environment = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
        result = measured_process([sys.executable, "-c", "import json; print(json.dumps({'authored': True})); raise SystemExit(2)"],
                                  environment, timeout=5)
        self.assertEqual(result["returncode"], 2)
        self.assertEqual(json.loads(result["stdout"]), {"authored": True})
        self.assertGreater(result["cli_peak_rss_bytes"], 0)
        self.assertGreaterEqual(result["child_user_seconds"], 0)
        self.assertFalse(result["timed_out"])
        self.assertIn("Post-exec", result["rss_method"])

    def test_timeout_kills_only_its_new_process_group_and_is_not_a_fast_success(self):
        result = measured_process([sys.executable, "-c", "import time; time.sleep(5)"],
                                  {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}, timeout=0.05)
        self.assertTrue(result["timed_out"])
        self.assertEqual(result["returncode"], -9)


class PhysicalReportGate(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="uncede-complete-perf-")
        self.root = Path(self.temp.name)
        (self.root / "objects").mkdir()
        self.capture = self.store({"origin": "synthetic"})
        self.contract = self.store({"obligations": [
            {"id": "snapshot:authored", "required": True, "evidence": "captured_reads"},
            {"id": "edits:authored", "required": True, "evidence": "native_trace"}]})
        self.candidate = self.store({"capture": self.capture, "contract": self.contract})
        for name, key in [("capture", self.capture), ("contract", self.contract), ("candidate", self.candidate)]:
            (self.root / (name + ".ref")).write_bytes(encoded({"format_version": 1, "kind": name, "digest": key}))
        self.report = {"capture": self.capture, "contract": self.contract, "candidate": self.candidate,
            "source_origin": "synthetic", "verdict": "partial", "findings": [
                {"obligation": "snapshot:authored", "status": "matched"},
                {"obligation": "edits:authored", "status": "unresolved"}]}

    def tearDown(self):
        self.temp.cleanup()

    def store(self, value):
        raw = encoded(value)
        key = sha(raw)
        (self.root / "objects" / key).write_bytes(raw)
        return key

    def output(self, report=None):
        report = self.report if report is None else report
        return {"result": report, "evaluation": self.store(report)}

    def test_partial_requires_all_captured_reads_and_no_changed_findings(self):
        result = validate_report(self.root, self.output())
        self.assertEqual(result["required_captured_reads_matched"], 1)
        for label in ("changed", "unresolved", "missing", "duplicate", "dependency"):
            report = copy.deepcopy(self.report)
            if label in {"changed", "unresolved"}:
                report["findings"][0]["status"] = label
            elif label == "missing":
                report["findings"] = report["findings"][1:]
            elif label == "duplicate":
                report["findings"].append(copy.deepcopy(report["findings"][0]))
            else:
                report["capture"] = "a" * 64
            with self.subTest(label=label), self.assertRaises(RuntimeError):
                validate_report(self.root, self.output(report))

    def test_stdout_report_cannot_replace_different_cas_bytes(self):
        output = self.output()
        output["result"] = {**self.report, "verdict": "checked"}
        with self.assertRaisesRegex(RuntimeError, "CAS report"):
            validate_report(self.root, output)


if __name__ == "__main__":
    unittest.main()
