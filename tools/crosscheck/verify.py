"""Verifies every receipt of a JSON lines dump (tools/crosscheck.sh) at level signed with the
Python library datumesh, checks its receipt hash, and checks that the manifest given for each
slice entry among its inputs is one the library accepts with that entry. A list by value (`where`,
SPEC 15.13, provisional) is newer than the library: it must refuse the manifest with E_SCHEMA, never
take it for another list, and its entry is worked out here."""
import hashlib
import json
import sys
from importlib.metadata import version

from datumesh import DatumeshError, keys_from_response, slice_entry, verify

seen = set()
manifests = by_value = 0
for n, line in enumerate(open(sys.argv[1], encoding="utf-8"), 1):
    o = json.loads(line)
    if o["hash"] in seen:
        continue
    seen.add(o["hash"])
    keys = [keys_from_response(host, 200, doc) for host, doc in sorted(o["keys"].items())]
    r = verify(o["receipt"], keys)
    if not (r.ok and r.level == "signed" and r.hash == o["hash"]):
        print(f"line {n}: ok={r.ok} code={r.code} level={r.level} hash={r.hash} want {o['hash']}: {r.detail}")
        sys.exit(1)
    inputs = json.loads(o["receipt"])["inputs"]
    entries = [e for e in inputs if e.startswith("slice:")]
    if sorted(entries) != sorted(o.get("manifests", {}).keys()):
        print(f"line {n}: the manifests given are not those of the slice entries")
        sys.exit(1)
    for entry, text in o.get("manifests", {}).items():
        m = json.loads(text)
        if set(m["slice"]) == {"cell", "value"}:
            try:
                slice_entry(m)
                print(f"line {n}: the library takes the list by value {entry}")
                sys.exit(1)
            except DatumeshError as e:
                if e.code != "E_SCHEMA":
                    raise
            canonical = json.dumps(m["slice"], ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
            members = slice_entry({"members": m["members"], "slice": m["slice"]["cell"]}).rsplit(":", 1)[1]
            if f"slice:{hashlib.sha256(canonical).hexdigest()}:{members}" != entry:
                print(f"line {n}: the list by value of {entry} gives another entry")
                sys.exit(1)
            by_value += 1
            continue
        got = slice_entry(m)
        if got != entry:
            print(f"line {n}: manifest of {entry} gives entry {got}")
            sys.exit(1)
        manifests += 1
print(f"python datumesh {version('datumesh')}: {len(seen)} receipts verified at signed, {manifests} slice-entry manifests checked, {by_value} lists by value refused as they must be")
