"""Mutation regressions for the native product-seed checker."""
import copy
import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "validate_product_seed", Path(__file__).resolve().parents[1] / "scripts" / "validate-product-seed.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class ProductSeedChecker(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = checker.load_inputs()

    def test_current_and_legacy_are_distinct_and_valid(self):
        self.assertEqual(checker.validate(*self.inputs), (360, 360, 32))

    def reject(self, mutate):
        inputs = copy.deepcopy(self.inputs)
        mutate(*inputs)
        with self.assertRaises(ValueError):
            checker.validate(*inputs)

    def test_native_record_removal(self):
        self.reject(lambda seed, legacy, catalog: seed["products"].pop())

    def test_legacy_duplicate(self):
        self.reject(lambda seed, legacy, catalog: legacy["products"][0].update(id=legacy["products"][1]["id"]))

    def test_missing_split_mapping(self):
        self.reject(lambda seed, legacy, catalog: seed["productMappings"].pop(next(iter(seed["productMappings"]))))

    def test_wrong_historical_price(self):
        self.reject(lambda seed, legacy, catalog: seed["products"][0]["variants"][0].update(retail=-1))

    def test_wrong_site_identity(self):
        self.reject(lambda seed, legacy, catalog: seed["products"][0].update(siteId="invalid"))

    def test_operational_records_rejected(self):
        self.reject(lambda seed, legacy, catalog: seed["orders"].append({"id": "synthetic"}))

    def test_duplicate_native_price_id(self):
        self.reject(lambda seed, legacy, catalog: seed["products"][0]["variants"][0].update(
            id=seed["products"][1]["variants"][0]["id"]))


if __name__ == "__main__":
    unittest.main()
