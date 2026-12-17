import unittest

from build_checker import msrv_verified


class DeclaredMsrv(unittest.TestCase):
    def test_matches_observed_rustc_series(self):
        self.assertTrue(msrv_verified("rustc 1.89.0 (29483883e 2025-08-04)", "1.89"))

    def test_rejects_other_series_and_malformed_versions(self):
        self.assertFalse(msrv_verified("rustc 1.90.0 (hash date)", "1.89"))
        self.assertFalse(msrv_verified("rustc 1.89.0 (hash date)", "1.89.0"))
        self.assertFalse(msrv_verified("not rustc output", "1.89"))


if __name__ == "__main__":
    unittest.main()
