"""Evidence freshness and comparisons must not turn changed scope into apparent progress."""

from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest

from comparison import compare, write_comparison
from reviews import assess_reviews, identity, read_reviews, record_review, select_function, selector
from sources import exclude_nodes, partition
from tooling import AuditError


def report():
    return {
        "commit": "baseline", "selection": "production", "requested_paths": [], "config": {},
        "tools": {}, "functions": [{
            "file": "src/a.rs", "owner": "<free>", "name": "handle", "partition": "production",
            "start": 1, "end": 8, "sha256": "function-original", "physical_code_lines": 8,
            "cyclomatic": 4, "cognitive": 6,
        }],
        "sources": [{"file": "src/a.rs", "sha256": "file-original"},
                    {"file": "src/caller.rs", "sha256": "caller-original"}],
        "clones": [], "clone_groups": [],
    }


class ExclusionTests(unittest.TestCase):
    def test_excluding_function_and_match_arm_preserves_unicode_coordinates_and_other_code(self):
        source = '''#[inline]
fn board_action() { let text = "日本語"; }
fn other() { let board_label = "board"; }
fn dispatch(kind: Kind) {
    match kind { Kind::Board => board_action(), Kind::Terminal => other() }
}
'''.encode()
        rules = [{"query": '((function_item name: (identifier) @name) @exclude (#eq? @name "board_action"))', "reason": "separate work"},
                 {"query": '((match_arm pattern: (_) @pattern) @exclude (#eq? @pattern "Kind::Board"))', "reason": "separate work"}]
        masked, exclusions = exclude_nodes(source, rules)
        self.assertEqual(len(masked), len(source))
        self.assertEqual([i for i, c in enumerate(source) if c == 10], [i for i, c in enumerate(masked) if c == 10])
        _, functions, _ = partition(masked, False, "production", ["test"])
        self.assertEqual([f["name"] for f in functions], ["other", "dispatch"])
        self.assertEqual(functions[0]["start"], 3)
        self.assertEqual(len(exclusions), 2)
        self.assertIn(b'let board_label = "board"', masked)
        self.assertNotIn(b"Kind::Board", masked)
        self.assertIn(b"Kind::Terminal", masked)

    def test_partial_syntax_exclusion_fails_instead_of_hiding_parse_errors(self):
        with self.assertRaises(AuditError):
            exclude_nodes(b"fn example() {}", [{"query": "(identifier) @exclude", "reason": "invalid boundary"}])
        with self.assertRaises(AuditError):
            exclude_nodes(b"fn example() {}", [{"query": "(function_item) @wrong", "reason": "missing capture"}])


class ReviewTests(unittest.TestCase):
    def test_review_survives_line_moves_but_flags_body_and_related_changes(self):
        original = report()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "reviews.json"
            record_review(original, selector(original["functions"][0]), "preserve", "Distinct lifecycle", ["src/caller.rs"], path)
            ledger = read_reviews(path)
        changed = deepcopy(original)
        changed["functions"][0]["start"] += 10
        changed["functions"][0]["end"] += 10
        self.assertEqual(assess_reviews(changed, ledger)[0]["evidence"], "evidence_unchanged")
        changed["sources"][1]["sha256"] = "changed-caller"
        self.assertEqual(assess_reviews(changed, ledger)[0]["evidence"], "related_evidence_changed_or_absent")
        changed["functions"][0]["sha256"] = "changed-function"
        self.assertEqual(assess_reviews(changed, ledger)[0]["evidence"], "source_changed")
        changed["functions"] = []
        self.assertEqual(assess_reviews(changed, ledger)[0]["evidence"], "absent_from_scope")

    def test_unparsed_function_is_neither_absent_nor_removed(self):
        original = report()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "reviews.json"
            record_review(original, selector(original["functions"][0]), "preserve", "Distinct lifecycle", [], path)
            ledger = read_reviews(path)
        unparsed = deepcopy(original)
        unparsed["unparsed_functions"] = [
            {
                key: value
                for key, value in function.items()
                if key not in ("physical_code_lines", "cyclomatic", "cognitive")
            }
            for function in unparsed["functions"]
        ]
        unparsed["functions"] = []
        self.assertEqual(assess_reviews(unparsed, ledger)[0]["evidence"], "unparsed")
        for left, right in ((original, unparsed), (unparsed, original), (unparsed, unparsed)):
            with self.subTest(before=left is unparsed, after=right is unparsed):
                result = compare(left, right)
                self.assertEqual(result["added"], [])
                self.assertEqual(result["removed"], [])
                self.assertEqual(result["changed"], [])
                self.assertEqual(
                    [row["identity"] for row in result["unparsed"]],
                    [identity(original["functions"][0])],
                )
        mapping = [{
            "label": "handle",
            "before": [selector(original["functions"][0])],
            "after": [selector(original["functions"][0])],
        }]
        result = compare(original, unparsed, mapping)
        self.assertEqual(result["correspondences"][0]["max_after"]["functions"], 1)
        self.assertIsNone(result["correspondences"][0]["max_after"]["cognitive"])
        self.assertEqual(result["correspondences"][0]["max_after"]["unparsed_functions"], 1)
        self.assertEqual(
            [row["identity"] for row in result["unparsed"]],
            [identity(original["functions"][0])],
        )
        self.assertEqual(result["counts"]["after"]["unparsed_functions"], 1)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            before_path, after_path = root / "before.json", root / "after.json"
            mapping_path = root / "mapping.json"
            before_path.write_text(json.dumps({
                "schema_version": 1, "status": "complete", "errors": [], **original,
            }))
            after_path.write_text(json.dumps({
                "schema_version": 1, "status": "complete", "errors": [], **unparsed,
            }))
            mapping_path.write_text(json.dumps(mapping))
            write_comparison(before_path, after_path, mapping_path, root / "out", 5)
            summary = (root / "out/summary.md").read_text()
        self.assertIn("| handle | 1 / 1 | 6 / unparsed |", summary)
        self.assertIn("unparsed in after", summary)
        self.assertIn("unparsed: 1", summary)

    def test_ambiguous_identity_is_never_silently_paired_or_reviewed(self):
        ambiguous = report()
        ambiguous["functions"].append({**ambiguous["functions"][0], "start": 20})
        with self.assertRaises(AuditError):
            select_function(ambiguous, selector(ambiguous["functions"][0]))
        result = compare(ambiguous, report())
        self.assertEqual(len(result["ambiguous"]), 1)
        self.assertFalse(result["changed"])

    def test_split_mapping_includes_helper_complexity_and_unmatched_functions(self):
        before, after = report(), report()
        original = before["functions"][0]
        after["functions"] = [
            {**original, "name": "entry", "cognitive": 1},
            {**original, "name": "helper", "cognitive": 5},
            {**original, "name": "unrelated", "cognitive": 2},
        ]
        mapping = [{"label": "handler", "before": [selector(original)],
                    "after": [selector(f) for f in after["functions"][:2]]}]
        result = compare(before, after, mapping)
        self.assertEqual(result["correspondences"][0]["max_after"]["cognitive"], 5)
        self.assertEqual(result["correspondences"][0]["max_after"]["functions"], 2)
        self.assertEqual([f["name"] for f in result["added"]], ["unrelated"])
        self.assertFalse(result["removed"])
        with self.assertRaises(AuditError):
            compare(before, after, mapping + mapping)

    def test_scope_rule_and_tool_changes_are_not_comparable(self):
        before = report()
        for field, value in (("selection", "tests"), ("config", {"exclude": ["src/a.rs"]}),
                             ("requested_paths", ["src"]), ("rules_sha256", {"rule": "new"}),
                             ("tools", {"rca": {"sha256": "new"}}),
                             ("implementation", {"sources.py": "changed-classification"})):
            after = deepcopy(before)
            after[field] = value
            with self.subTest(field=field), self.assertRaises(AuditError):
                compare(before, after)

    def test_explicit_variant_family_mapping_counts_every_variant_without_pairing(self):
        before, after = report(), report()
        original = before["functions"][0]
        before["functions"].append({**original, "start": 20, "cognitive": 17})
        after["functions"] = [{**f, "file": "src/moved.rs"} for f in before["functions"]]
        mapping = [{"label": "OS variants", "before": [{**selector(original), "variants": "all"}],
                    "after": [{**selector(after["functions"][0]), "variants": "all"}]}]
        result = compare(before, after, mapping)
        self.assertEqual(result["correspondences"][0]["max_after"]["functions"], 2)
        self.assertEqual(result["correspondences"][0]["max_before"]["cognitive"], 17)
        self.assertFalse(result["ambiguous"] or result["added"] or result["removed"])
        with self.assertRaises(AuditError):
            compare(before, after, mapping + mapping)
        with self.assertRaises(AuditError):
            select_function(before, mapping[0]["before"][0])
        for change in ({"name": "absent"}, {"variants": "first"}, {"extra": True}):
            invalid = deepcopy(mapping)
            invalid[0]["before"][0].update(change)
            with self.subTest(change=change), self.assertRaises(AuditError):
                compare(before, after, invalid)
