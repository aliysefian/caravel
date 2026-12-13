#!/usr/bin/env python3
"""Parse every GitHub Actions workflow the way GitHub will, before pushing.

GitHub silently turns an unparsable workflow into a zero-job "failure" run named after the file path, so a YAML
mistake (an unquoted `: ` inside a step name, a duplicated key, a tab) disables CI without any test ever running.
This happened to this repository between 2026-12-09 and 2026-12-13.

Usage: python3 scripts/check-workflows.py            (exit 1 on the first problem)
Requires PyYAML (`python3-yaml` on Debian/Ubuntu, present on GitHub runners).
"""
import pathlib
import sys

try:
    import yaml
except ImportError:  # pragma: no cover
    print("PyYAML is required: pip install pyyaml  (or apt install python3-yaml)", file=sys.stderr)
    sys.exit(2)


class StrictLoader(yaml.SafeLoader):
    pass


def construct_mapping(loader, node):
    seen = {}
    for key_node, value_node in node.value:
        key = loader.construct_object(key_node)
        if key in seen:
            raise yaml.YAMLError(f"duplicate key {key!r} at line {key_node.start_mark.line + 1}")
        seen[key] = loader.construct_object(value_node, deep=True)
    return seen


StrictLoader.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, construct_mapping)

root = pathlib.Path(__file__).resolve().parent.parent
problems = 0
files = sorted((root / ".github" / "workflows").glob("*.y*ml"))
if not files:
    print("no workflows found", file=sys.stderr)
    sys.exit(1)
for path in files:
    rel = path.relative_to(root)
    text = path.read_text(encoding="utf-8")
    if "\t" in text:
        print(f"{rel}: contains a tab character")
        problems += 1
    try:
        doc = yaml.load(text, Loader=StrictLoader)
    except yaml.YAMLError as err:
        print(f"{rel}: {err}")
        problems += 1
        continue
    # PyYAML reads the bare `on:` key as boolean True (YAML 1.1); GitHub accepts it.
    if not isinstance(doc, dict) or ("on" not in doc and True not in doc):
        print(f"{rel}: missing `on:` trigger")
        problems += 1
    jobs = doc.get("jobs") if isinstance(doc, dict) else None
    if not isinstance(jobs, dict) or not jobs:
        print(f"{rel}: no jobs")
        problems += 1
        continue
    for name, job in jobs.items():
        steps = job.get("steps") if isinstance(job, dict) else None
        if not isinstance(steps, list) or not steps:
            print(f"{rel}: job {name!r} has no steps")
            problems += 1
            continue
        for i, step in enumerate(steps):
            if not isinstance(step, dict) or not ({"run", "uses"} & step.keys()):
                print(f"{rel}: job {name!r} step {i + 1} has neither `run` nor `uses`")
                problems += 1
            elif "name" in step and not isinstance(step["name"], str):
                print(f"{rel}: job {name!r} step {i + 1} has a non-string name {step['name']!r}")
                problems += 1
    print(f"{rel}: ok ({len(jobs)} jobs)")
sys.exit(1 if problems else 0)
