"""Times CPython's `ast.parse` on a folder. See run.js."""
import ast
import json
import pathlib
import sys
import time
import warnings

warnings.simplefilter("ignore")
folder, seconds = sys.argv[1], float(sys.argv[2])
sources, rejected = [], 0
for path in pathlib.Path(folder).iterdir():
    source = path.read_bytes()
    try:
        ast.parse(source)
        sources.append(source)
    except (SyntaxError, ValueError):
        rejected += 1
best, end = float("inf"), time.perf_counter() + seconds
while time.perf_counter() < end:
    start = time.perf_counter()
    for source in sources:
        ast.parse(source)
    best = min(best, time.perf_counter() - start)
megabytes = sum(map(len, sources)) / 1e6
print(json.dumps({"mb": megabytes, "speed": megabytes / best, "rejected": rejected}))
