"""Rebuild the per-class section in the owner and follower matrices."""
import json
from pathlib import Path
import subprocess
import sys
import tomllib

here = Path(__file__).resolve().parent
marker = "# Generated PHP class inventory"
sources = subprocess.check_output(["php", here / "inventory.php"], text=True)
classes = dict(line.split("\t") for line in sources.splitlines())
mapping = dict(line.split("\t") for line in (here / "classes.tsv").read_text().splitlines())
if classes.keys() != mapping.keys():
    raise SystemExit(f"Review unmapped or removed declarations: {classes.keys() ^ mapping.keys()}")

differences = {
    "native-float": "The JSON transport requires finite floats. A literal outside that range fails coercion.",
    "native-input": "An empty input object stays an object when passed to a native resolver. PHP arrays may encode as lists.",
    "native-rules": "Supply Laravel rules on the field. PHP rule-prefix inference from reflected input classes is unavailable.",
    "native-typeinfo": "The visitor exposes the current typed scope. PHP stack getters and enum metadata are unavailable.",
    "native-ast": "Typed literal and array conversion use native nodes. PHP source objects and array locations do not round-trip.",
    "native-queryplan": "Lookahead indexes selected paths. PHP implementor grouping and cost counters are unavailable.",
    "native-resolveinfo": "Resolvers receive the native selection tree and typed context. PHP reflection and implementor grouping are unavailable.",
    "native-csrfguard": "The guard implements the default decision tree. Supply framework middleware for custom switches.",
    "native-serverconfig": "Use native schema and HTTP options. PSR request and response factories are specific to PHP.",
}
tests = {
    "nested-lists": ("nested_lists", "NestedLists"),
    "field-policies": ("field_policies", "FieldPolicies"),
    "field-options": ("field_options", "FieldOptions"),
    "syntax-helpers": ("syntax_helpers", "SyntaxHelpers"),
    "input-values": ("input_values", "InputValues"),
    "server-options": ("server_options", "ServerOptions"),
}
for root in (here.parent, Path(sys.argv[1])):
    path = root / "parity.toml"
    original = path.read_text().split(marker)[0].rstrip()
    rows = {row["id"]: row for row in tomllib.loads(original)["ability"]}
    rust = root == here.parent
    lines = [original, "", marker, "# Run conformance/parity.py in the fixture owner after updating classes.tsv."]
    for cls, methods in classes.items():
        key = mapping[cls]
        item = {"id": cls.lower().replace(chr(92), "."), "upstream": cls, "status": "covered"}
        if key in differences:
            item.update(status="diverged", reason=differences[key])
        elif key in tests:
            rs, go = tests[key]
            item["tests"] = [f"crates/laravel-rust-graphql-server-core/tests/callbacks.rs::{rs}" if rust
                             else f"callbacks_test.go::Test{go}"]
        elif key == "request-context":
            item["tests"] = ["crates/laravel-rust-graphql-server/tests/async.rs::route_context" if rust
                             else "laravelgraphql/provider_test.go::TestRequestContext"]
        else:
            source = rows[key]
            for field in ("status", "reason", "tests"):
                if field in source:
                    item[field] = source[field]
        lines.extend(["", "[[ability]]"])
        if methods:
            lines.append("# " + methods.replace(",", ", "))
        for field, value in item.items():
            lines.append(f"{field} = {json.dumps(value)}")
    path.write_text("\n".join(lines) + "\n")
