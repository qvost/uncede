import unittest

from native_source_controls import probe_copy_arguments


class ProbeGrant(unittest.TestCase):
    def test_structural_reference_case_has_no_destination_probe_grant(self):
        self.assertEqual(probe_copy_arguments("document-id", False), [])

    def test_edit_control_receives_its_explicit_probe_copy(self):
        self.assertEqual(probe_copy_arguments("document-id", True), ["--probe-copy", "document-id"])


if __name__ == "__main__":
    unittest.main()
