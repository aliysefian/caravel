#!/usr/bin/env python3
"""Validate the exported REST document against the pinned official OAS 3.1 schema."""

import json
import sys
from pathlib import Path

from jsonschema import Draft202012Validator, FormatChecker
from referencing import Registry, Resource


def load(name):
    with (Path(__file__).parent / "schemas" / name).open(encoding="utf-8") as source:
        return json.load(source)


def validator():
    schemas = [
        load("openapi-schema.json"),
        load("openapi-schema-base.json"),
        load("openapi-dialect.json"),
        load("openapi-meta.json"),
    ]
    registry = Registry().with_resources(
        (schema["$id"], Resource.from_contents(schema)) for schema in schemas
    )
    Draft202012Validator.check_schema(schemas[1])
    return Draft202012Validator(schemas[1], registry=registry, format_checker=FormatChecker())


def main(path):
    with Path(path).open(encoding="utf-8") as source:
        document = json.load(source)
    check = validator()
    errors = sorted(check.iter_errors(document), key=lambda e: tuple(map(str, e.absolute_path)))
    for error in errors:
        print(f"/{'/'.join(map(str, error.absolute_path))}: {error.message}", file=sys.stderr)
    if errors:
        return 1
    # Ensure this CI gate detects a malformed version instead of only loading the schema.
    invalid = {**document, "openapi": "not-an-openapi-version"}
    if check.is_valid(invalid):
        print("Schema failed its negative control", file=sys.stderr)
        return 1
    print("Official OpenAPI 3.1 schema: valid (negative control rejected)")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: validate-openapi.py <document.json>")
    sys.exit(main(sys.argv[1]))
