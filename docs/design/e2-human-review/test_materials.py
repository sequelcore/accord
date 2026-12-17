"""A machine consumer stops on unknown schemas, codes, or unusable witnesses."""
import copy
import unittest
import materials


class WireTests(unittest.TestCase):
    def setUp(self):
        self.report = dict(receipt=18, status="checked", definitions=[], diagnostics=[dict(code="ACC0012", evidence="/definitions")])

    def test_known_wire_contract_has_resolvable_evidence(self):
        materials.validate_wire(self.report)

    def test_every_code_the_receipt_reference_lists_is_known(self):
        for code in ("ACC0001", "ACC0013", "ACC0014", "ACC0015"):
            materials.validate_wire(dict(self.report, diagnostics=[dict(code=code, evidence="/definitions")]))

    def test_unknown_schema_and_code_are_rejected(self):
        for update in (dict(receipt=2), dict(receipt=17), dict(diagnostics=[dict(code="ACC9999", evidence="/definitions")])):
            with self.assertRaises(AssertionError):
                materials.validate_wire(dict(self.report, **update))

    def test_parametric_counterexamples_require_a_complete_substitution(self):
        definition = dict(scope=dict(kind="parametric", parameters=[dict(name="K", bound="Ord")]),
                          runtime_dependencies=[], trusted_axioms=[],
                          obligations=[dict(counterexample=[], stand_in={"K": "i64"})])
        report = dict(self.report, definitions=[definition])
        materials.validate_wire(report)
        del definition["obligations"][0]["stand_in"]
        with self.assertRaises(AssertionError):
            materials.validate_wire(report)

    def test_an_unusable_witness_is_not_accepted(self):
        report = copy.deepcopy(self.report)
        report["definitions"] = [dict(scope=dict(kind="concrete"), runtime_dependencies=[], trusted_axioms=[],
                                      witness=dict(source="bad", value=None, valid=False))]
        with self.assertRaises(AssertionError):
            materials.validate_wire(report)

    def test_trust_inventory_names_every_assumption(self):
        dependency = dict(name="file_size", reach="direct", result_type=dict(kind="enum", name="FileSize"),
                          effects=["files_read"], assumptions=["returns", "respects_effects", "valid_values"])
        axiom = dict(kind="order_law", parameter="K", law="total", statement="x < y or x == y or y < x",
                     type=dict(kind="text"), assurance="z3_only")
        definition = dict(scope=dict(kind="parametric", parameters=[dict(name="K", bound="Ord")]),
                          runtime_dependencies=[dependency], trusted_axioms=[axiom], obligations=[])
        materials.validate_wire(dict(self.report, definitions=[definition]))
        for broken in (
            {key: value for key, value in definition.items() if key != "runtime_dependencies"},
            {key: value for key, value in definition.items() if key != "trusted_axioms"},
            dict(definition, runtime_dependencies=[dict(dependency, reach="maybe")]),
            dict(definition, runtime_dependencies=[dict(dependency, assumptions=["returns"])]),
            dict(definition, runtime_dependencies=[dict(dependency, effects=["files"])]),
            dict(definition, trusted_axioms=[dict(axiom, assurance="proved")]),
            dict(definition, trusted_axioms=[dict(axiom, parameter="V")]),
            dict(definition, scope=dict(kind="parametric", parameters=[dict(name="K", bound="Eq")])),
        ):
            with self.assertRaises(AssertionError):
                materials.validate_wire(dict(self.report, definitions=[broken]))


if __name__ == "__main__":
    unittest.main()
