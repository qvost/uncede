"""Exercise allocation admission without representing authored data as native proof."""

import copy
import unittest
from unittest.mock import patch

from allocation_controls import compare_allocations


def observed(ids, reference):
    state = {"customers": {"count": 2}, "task": {"customer_code": "south", "estimate": 3, "double": 6},
             "customer_active_by_code": {"north": True, "south": False}}
    bindings = {"customers_by_code": {code: {"id": row} for code, row in ids.items()},
                "task": {"fields": {"reference": reference}},
                "task_columns": {"Customer": {"id": "reference"}}}
    return state, bindings


class NativeAllocationAdmission(unittest.TestCase):
    def compare(self, old, new):
        with patch("allocation_controls.independent_state", side_effect=[old, new]):
            return compare_allocations({"authored": "old"}, {"authored": "new"})

    def test_permuted_numeric_row_ids_and_following_native_reference_are_required(self):
        old = observed({"north": 1, "south": 2}, 2)
        new = observed({"north": 2, "south": 1}, 1)
        state, receipt = self.compare(old, new)
        self.assertEqual(state, old[0])
        self.assertEqual(receipt["before_native_reference"], 2)
        self.assertEqual(receipt["after_native_reference"], 1)

    def test_same_ids_stale_reference_or_changed_values_do_not_earn_credit(self):
        old = observed({"north": 1, "south": 2}, 2)
        for new in (copy.deepcopy(old), observed({"north": 2, "south": 1}, 2),
                    observed({"north": 101, "south": 102}, 102)):
            with self.assertRaises(ValueError):
                self.compare(old, new)
        new = observed({"north": 2, "south": 1}, 1)
        new[0]["task"]["estimate"] = 7
        with self.assertRaisesRegex(ValueError, "logical state"):
            self.compare(old, new)


if __name__ == "__main__":
    unittest.main()
