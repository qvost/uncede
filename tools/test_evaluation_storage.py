import unittest

from evaluation_storage import expand_finding_dictionary


class FindingDictionary(unittest.TestCase):
    def setUp(self):
        self.stored = {
            "evaluation_encoding": "finding_dictionary_v1",
            "findings": [{"obligation": "snapshot", "result": 0}],
            "finding_results": [{"status": "matched", "detail": "same", "evidence": []}],
            "verdict": "checked",
        }

    def test_expands_compact_results_to_public_finding_shape(self):
        self.assertEqual(expand_finding_dictionary(self.stored), {
            "findings": [{"obligation": "snapshot", "status": "matched", "detail": "same", "evidence": []}],
            "verdict": "checked",
        })

    def test_leaves_unencoded_evaluation_unchanged(self):
        value = {"findings": [{"obligation": "snapshot"}]}
        self.assertEqual(expand_finding_dictionary(value), value)

    def test_rejects_invalid_result_indexes_and_shapes(self):
        for index in (-1, True, 1):
            with self.subTest(index=index):
                self.stored["findings"][0]["result"] = index
                with self.assertRaises(ValueError):
                    expand_finding_dictionary(self.stored)
        self.stored["findings"][0]["result"] = 0
        self.stored["finding_results"][0]["extra"] = "not part of the stored format"
        with self.assertRaises(ValueError):
            expand_finding_dictionary(self.stored)


if __name__ == "__main__":
    unittest.main()
