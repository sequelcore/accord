"""A machine consumer stops on unknown schemas, codes, or unusable witnesses."""
import copy
import unittest
import materials


class WireTests(unittest.TestCase):
    def setUp(self):
        self.report = dict(receipt=17, status="checked", definitions=[], diagnostics=[dict(code="ACC0012", evidence="/definitions")])

    def test_known_wire_contract_has_resolvable_evidence(self):
        materials.validate_wire(self.report)

    def test_every_code_the_receipt_reference_lists_is_known(self):
        for code in ("ACC0001", "ACC0013", "ACC0014", "ACC0015"):
            materials.validate_wire(dict(self.report, diagnostics=[dict(code=code, evidence="/definitions")]))

    def test_unknown_schema_and_code_are_rejected(self):
        for update in (dict(receipt=2), dict(diagnostics=[dict(code="ACC9999", evidence="/definitions")])):
            with self.assertRaises(AssertionError):
                materials.validate_wire(dict(self.report, **update))

    def test_parametric_counterexamples_require_a_complete_substitution(self):
        definition = dict(scope=dict(kind="parametric", parameters=[dict(name="K", bound="Ord")]),
                          obligations=[dict(counterexample=[], stand_in={"K": "i64"})])
        report = dict(self.report, definitions=[definition])
        materials.validate_wire(report)
        del definition["obligations"][0]["stand_in"]
        with self.assertRaises(AssertionError):
            materials.validate_wire(report)

    def test_an_unusable_witness_is_not_accepted(self):
        report = copy.deepcopy(self.report)
        report["definitions"] = [dict(scope=dict(kind="concrete"), witness=dict(source="bad", value=None, valid=False))]
        with self.assertRaises(AssertionError):
            materials.validate_wire(report)


if __name__ == "__main__":
    unittest.main()
