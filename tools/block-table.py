"""Write the block table the map uses (one `name state_count` line per block, in state-id order)
from the vanilla blocks.json report (see tools/vanilla/README.md for how to generate reports)."""
import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("report", type=Path)
parser.add_argument("out", type=Path)
args = parser.parse_args()
blocks = json.loads(args.report.read_text())
rows = sorted((min(s["id"] for s in b["states"]), name.removeprefix("minecraft:"), len(b["states"])) for name, b in blocks.items())
expected = 0
for first, name, count in rows:
    assert first == expected, f"state ids are not contiguous at {name}"
    expected += count
args.out.write_text("".join(f"{name} {count}\n" for _, name, count in rows))
print(f"{len(rows)} blocks, {expected} states")
