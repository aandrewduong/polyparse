"""Compares polyparse's Python trees with CPython's own `ast` module.

Usage: python -X utf8 tools/compare_cpython.py <dir> [max files]
"""
import ast, json, pathlib, subprocess, sys, warnings

warnings.simplefilter("ignore")
sys.setrecursionlimit(20000)
root, limit = pathlib.Path(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 1000
exe = pathlib.Path(__file__).parent.parent / "target/release/examples/dump"
files = [p for p in sorted(root.rglob("*.py")) if p.stat().st_size < 400_000]
step = max(1, len(files) / limit)
files = [files[int(i * step)] for i in range(min(limit, len(files)))]
stats = dict(same=0, both_reject=0, we_reject=0, we_accept=0, differ=0)
shown = 0
POSITIONS = {"type", "start", "end"}


def show(msg):
    global shown
    shown += 1
    if shown <= 25:
        print(msg[:500])


def diff(a, b, lines, path, in_fstring=False):
    """First difference between a CPython node `a` and our JSON `b`."""
    if isinstance(a, ast.expr_context):
        a = type(a).__name__
    if isinstance(a, ast.AST):
        name = type(a).__name__
        if not isinstance(b, dict) or b.get("type") != name:
            return f"{path}: {name} vs {str(b)[:80]}"
        if isinstance(a, ast.Constant):
            v, kind = a.value, b["literal"]
            expect = "None" if v is None else "Ellipsis" if v is ... else type(v).__name__
            if kind != expect:
                return f"{path}: {expect} vs {kind}"
            if kind == "str" and "\\N{" not in b["value"] and "\ufffd" not in b["value"] and v != b["value"]:
                return f"{path}: {v!r:.80} vs {b['value']!r:.80}"
            if kind == "bytes" and v.decode("latin-1") != b["value"]:
                return f"{path}: {v!r:.80} vs {b['value']!r:.80}"
            if kind in ("int", "float") and v < 1e300 and float(v) != (float(b["value"]) if b["value"] is not None else float("inf")):
                return f"{path}: {v} vs {b['value']}"
        # CPython's positions inside f-strings are approximate, so skip those.
        if hasattr(a, "lineno") and not in_fstring:
            start = lines[a.lineno - 1] + a.col_offset
            end = lines[a.end_lineno - 1] + a.end_col_offset
            if (start, end) != (b["start"], b["end"]):
                return f"{path} {name} line {a.lineno}: span {(start, end)} vs {(b['start'], b['end'])}"
        inner = in_fstring or isinstance(a, ast.JoinedStr)
        for f in a._fields:
            if isinstance(a, ast.Constant) or f == "type_comment" or f == "type_ignores":
                continue
            # `type` is taken by the node type in JSON.
            key = "exc_type" if f == "type" else f
            value = getattr(a, f, None)
            if f == "is_lazy":
                value, b = bool(value), {**b, key: b.get(key, False)}
            if isinstance(a, ast.JoinedStr):  # 3.12.0 adds stray empty constants
                value = [v for v in value if not (isinstance(v, ast.Constant) and v.value == "")]
            d = diff(value, b.get(key), lines, f"{path}.{f}", inner)
            if d:
                return d
        return None
    if isinstance(a, list):
        if not isinstance(b, list) or len(a) != len(b):
            return f"{path}: list of {len(a)} vs {str(b)[:80]}"
        for i, (x, y) in enumerate(zip(a, b)):
            if isinstance(x, str):
                y = y["name"]
            d = diff(x, y, lines, f"{path}[{i}]", in_fstring)
            if d:
                return d
        return None
    if a != b and not (isinstance(a, str) and not a.isascii()):
        return f"{path}: {a!r} vs {b!r}"
    return None


def main():
    for i in range(0, len(files), 100):
        batch = []
        for p in files[i : i + 100]:
            data = p.read_bytes()
            try:
                text = data.decode("utf-8")
            except UnicodeDecodeError:
                continue
            if "\ufeff" in text[:1] or "\x00" in text or "\r" in text.replace("\r\n", ""):
                continue
            batch.append((p, data))
        out = subprocess.run([exe], input="\n".join(str(p) for p, _ in batch).encode(), capture_output=True, check=True, timeout=20).stdout
        for (p, data), line in zip(batch, out.split(b"\n")):
            ours = json.loads(line)
            try:
                tree = ast.parse(data)
            except (SyntaxError, ValueError) as e:
                if ours["errors"]:
                    stats["both_reject"] += 1
                else:
                    stats["we_accept"] += 1
                    show(f"ACCEPTED {p}: {e}")
                continue
            if ours["errors"]:
                stats["we_reject"] += 1
                show(f"REJECTED {p}{ours['errors'][0]}")
                continue
            lines = [0]
            for l in data.split(b"\n"):
                lines.append(lines[-1] + len(l) + 1)
            d = diff(tree, ours["ast"], lines, "")
            stats["differ" if d else "same"] += 1
            if d:
                show(f"DIFFERS {p} {d}")
    print(len(files), "files", stats)


main()
