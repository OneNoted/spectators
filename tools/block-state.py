"""Look up a named block state in the vanilla blocks.json report."""
import argparse
import json
import re
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("report", type=Path)
parser.add_argument("block", help="e.g. purpur_pillar[axis=y]; omitted properties use vanilla defaults")
args = parser.parse_args()
match = re.fullmatch(r"(?:minecraft:)?([a-z0-9_]+)(?:\[([^\]]+)\])?", args.block)
if not match:
    parser.error("invalid block specification")
name, properties = match.groups()
states = json.loads(args.report.read_text()).get(f"minecraft:{name}", {}).get("states", [])
if not states:
    parser.error(f"unknown block {name}")
wanted = dict(next(s for s in states if s.get("default")).get("properties", {}))
for field in (properties or "").split(",") if properties else []:
    key, sep, value = field.partition("=")
    if not sep or key not in wanted:
        parser.error(f"invalid property {field}")
    wanted[key] = value
state = next((s for s in states if s.get("properties", {}) == wanted), None)
if state is None:
    parser.error(f"no such state for {name}: {wanted}")
symbol = re.sub(r"[^a-z0-9]+", "_", args.block.removeprefix("minecraft:")).strip("_").upper()
print(f"pub const {symbol}: u32 = {state['id']};")
