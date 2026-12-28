#!/usr/bin/env python3
"""Count production lines of code per gateway. Source of the README's LOC column.

Run from the repo root:  python3 scripts/loc_count.py [--json] [--files SERVICE]

Rules, the same for every gateway:
  * Only source files under services/<gateway>/ that git tracks, or would track
    (new files not yet added, minus anything .gitignore excludes), are counted.
  * Test code is excluded: test directories, `_test.go`, `*.test.ts`, and Rust
    `#[cfg(test)] mod ... { }` blocks inside production files, and Rattle's
    `tests.rt`.
  * A line counts if it still has a non-blank character after comments and
    documentation are removed. Documentation means comments, Python docstrings
    and Elixir `@moduledoc` / `@doc` / `@typedoc` strings.
  * Interface files (.mli, .hpp) and C stubs are production code and count.
  * Rattle's specs and proofs in files of their own (.antt) are not counted.
    Contracts written inside its source files are.
  * Build files, config files, lockfiles and vendored code are not counted.
  * A gateway that builds another gateway's source unchanged (SHARED) is
    counted as that source plus its own files.

Two numbers per gateway:
  raw  every counted production line.
  LoC  the like-for-like count, and the number the README and charts use:
       raw minus infrastructure. A file is infrastructure when it reimplements
       a general-purpose capability that at least one other gateway here gets
       from a library or from its runtime. INFRA below lists every such file
       under one of four categories:
         websocket   WebSocket framing, handshake, masking, SHA-1, Base64
         http        HTTP/1.1 request and response parsing, client transport
         json        hand-written JSON encoding and decoding
         event-loop  epoll bindings, timers, buffers, non-blocking socket I/O
       Code that only *uses* a library (libcurl glue, reqwest calls) is not
       infrastructure and counts. So does a file that mixes infrastructure with
       gateway logic: only whole files are excluded.

OPTIONAL lists code that ships but is switched off in every benchmarked
deployment. It is counted, and reported separately so it can be quoted.
"""

import argparse
import ast
import json
import os
import re
import subprocess
import sys
from pathlib import PurePosixPath

C_LIKE = {".rs", ".go", ".ts", ".java", ".scala", ".cpp", ".hpp", ".h", ".c", ".cc", ".blood"}
OCAML = {".ml", ".mli"}
ELIXIR = {".ex"}
PYTHON = {".py"}
RATTLE = {".rt"}
SOURCE = C_LIKE | RATTLE | OCAML | ELIXIR | PYTHON

# service -> (display name, production roots relative to the service directory)
SERVICES = {
    "python-fastapi": ("Python", ["app"]),
    "rust-axum": ("Async Rust/Axum", ["src"]),
    "typescript-bun": ("TypeScript/Bun", ["src"]),
    "scala-pekko": ("Scala/Pekko", ["src/main"]),
    "elixir-phoenix": ("Elixir", ["lib"]),
    "go-nethttp": ("Go", ["cmd", "internal"]),
    "java-helidon-nima": ("Java", ["src/main"]),
    "ocaml-websocket-async": ("Stock OCaml/Async", ["lib", "bin"]),
    "ocaml-oxcaml": ("OxCaml/Async", ["lib", "bin"]),
    "rust-sync": ("Rust/sync (mio)", ["src"]),
    "ocaml-oxcaml-epoll": ("oxcaml-epoll", ["lib", "linux", "bin"]),
    "ocaml-epoll": ("ocaml-epoll (stock OCaml)", ["compat"]),
    "cpp23-uwebsockets": ("C++23", ["src"]),
    "rattle": ("Rattle", ["core/src", "protocol/src", "gateway/src"]),
    "blood-vein": (
        "Blood",
        ["client.blood", "config.blood", "inference.blood", "main.blood"]
        + ["protocol.blood", "session.blood", "socket.blood"],
    ),
}

# service -> category -> files, as paths relative to the service directory
# without the extension (so one entry covers a .ml and its .mli).
INFRA = {
    "ocaml-websocket-async": {
        "websocket": ["lib/base64", "lib/sha1", "lib/websocket_frame", "lib/websocket_handshake"],
        "http": ["lib/http1", "lib/http1_client"],
    },
    "ocaml-oxcaml": {
        "websocket": ["lib/base64", "lib/sha1", "lib/websocket_frame", "lib/websocket_handshake"],
        "http": ["lib/http1", "lib/http1_client"],
    },
    "ocaml-oxcaml-epoll": {
        "websocket": ["lib/base64", "lib/sha1", "lib/handshake", "lib/ws", "lib/mask"],
        "http": ["lib/http_request", "lib/http_response", "lib/http_inbound", "linux/http_slot"],
        "json": ["lib/json_codec"],
        "event-loop": [
            "linux/epoll",
            "linux/epoll_stubs",
            "lib/timer_heap",
            "lib/int_stack",
            "lib/dynbuf",
            "lib/outbuf",
            "linux/conn_io",
        ],
    },
    "rattle": {
        "json": ["protocol/src/json"],
    },
    "rust-sync": {
        "http": ["src/http", "src/inference/slot", "src/inference/pool"],
    },
    "blood-vein": {"event-loop": ["socket"]},
}
CATEGORIES = ("websocket", "http", "json", "event-loop")

# service -> the service whose production source it builds unchanged. Its own
# roots hold only what it adds, and its row is that plus the shared source.
SHARED = {"ocaml-epoll": "ocaml-oxcaml-epoll"}

OPTIONAL = {
    "ocaml-oxcaml": (
        "diagnostics/tracing module, off unless OXCAML_DIAG or OXCAML_TRACE is set",
        ["diagnostics"],
    ),
}

CHAR_LIT = re.compile(r"'(\\[^']*|[^\\'\n])'")
RAW_RUST = re.compile(r'b?r(#*)"')
ELIXIR_DOC = re.compile(
    r'^[ \t]*@(?:moduledoc|doc|typedoc)\s+(?:~[sS])?"""\n.*?^[ \t]*"""[ \t]*$|'
    r'^[ \t]*@(?:moduledoc|doc|typedoc)\s+"(?:[^"\\\n]|\\.)*"[ \t]*$',
    re.DOTALL | re.MULTILINE,
)
CFG_TEST_MOD = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+\w+\s*\{")


def newlines(text: str) -> str:
    return "\n" * text.count("\n")


def blank(text: str) -> str:
    """Keep a string literal's quotes and line count, drop its content."""
    return text[0] + newlines(text) + text[-1] if len(text) > 1 else text


def strip_c_like(s: str, ext: str) -> str:
    out, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if s.startswith("//", i):
            j = s.find("\n", i)
            i = n if j < 0 else j
        elif s.startswith("/*", i):
            j = s.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append(newlines(s[i:j]))
            i = j
        elif (
            ext == ".rs"
            and (m := RAW_RUST.match(s, i))
            and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] == "_"))
        ):
            end = '"' + m.group(1)
            j = s.find(end, m.end())
            j = n if j < 0 else j + len(end)
            out.append(blank(s[i:j]))
            i = j
        elif ext in (".scala", ".java") and s.startswith('"""', i):
            j = s.find('"""', i + 3)
            j = n if j < 0 else j + 3
            out.append(blank(s[i:j]))
            i = j
        elif c == '"' or (c == "`" and ext in (".go", ".ts")) or (c == "'" and ext == ".ts"):
            j = i + 1
            while j < n and s[j] != c:
                j += 2 if s[j] == "\\" and not (c == "`" and ext == ".go") else 1
            out.append(blank(s[i : j + 1]))
            i = j + 1
        elif c == "'" and (m := CHAR_LIT.match(s, i)):
            out.append("'x'")
            i = m.end()
        else:
            out.append(c)
            i += 1
    return "".join(out)


def strip_ocaml(s: str) -> str:
    out, i, n, depth = [], 0, len(s), 0
    while i < n:
        if s.startswith("(*", i) and not s.startswith("(*)", i):
            depth += 1
            i += 2
        elif depth and s.startswith("*)", i):
            depth -= 1
            i += 2
        elif depth:
            if s[i] == "\n":
                out.append("\n")
            i += 1
        elif s[i] == '"':
            j = i + 1
            while j < n and s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            out.append(blank(s[i : j + 1]))
            i = j + 1
        elif s.startswith("{|", i):
            j = s.find("|}", i)
            j = n if j < 0 else j + 2
            out.append(blank(s[i:j]))
            i = j
        elif s[i] == "'" and (m := CHAR_LIT.match(s, i)):
            out.append("'x'")
            i = m.end()
        else:
            out.append(s[i])
            i += 1
    return "".join(out)


def strip_elixir(s: str) -> str:
    s = ELIXIR_DOC.sub(lambda m: newlines(m.group(0)), s)
    out, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if c == "?" and i + 1 < n and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] in "_)")):
            out.append("?x")
            i += 2
        elif s.startswith('"""', i) or s.startswith("'''", i):
            j = s.find(s[i : i + 3], i + 3)
            j = n if j < 0 else j + 3
            out.append(blank(s[i:j]))
            i = j
        elif c in "\"'":
            j = i + 1
            while j < n and s[j] != c:
                j += 2 if s[j] == "\\" else 1
            out.append(blank(s[i : j + 1]))
            i = j + 1
        elif c == "~" and i + 2 < n and s[i + 1].isalpha() and s[i + 2] in "/|([{<":
            close = {"/": "/", "|": "|", "(": ")", "[": "]", "{": "}", "<": ">"}[s[i + 2]]
            j = i + 3
            while j < n and s[j] != close:
                j += 2 if s[j] == "\\" else 1
            out.append(blank(s[i : j + 1]))
            i = j + 1
        elif c == "#":
            j = s.find("\n", i)
            i = n if j < 0 else j
        else:
            out.append(c)
            i += 1
    return "".join(out)


def python_code_lines(src: str) -> int:
    """Lines holding a token other than a comment or a docstring."""
    import io
    import tokenize

    doc_lines: set[int] = set()
    for node in ast.walk(ast.parse(src)):
        body = getattr(node, "body", None)
        if (
            isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef))
            and body
        ):
            first = body[0]
            if (
                isinstance(first, ast.Expr)
                and isinstance(first.value, ast.Constant)
                and isinstance(first.value.value, str)
            ):
                doc_lines.update(range(first.lineno, (first.end_lineno or first.lineno) + 1))
    skip = {
        tokenize.COMMENT,
        tokenize.NL,
        tokenize.NEWLINE,
        tokenize.INDENT,
        tokenize.DEDENT,
        tokenize.ENDMARKER,
    }
    lines: set[int] = set()
    for tok in tokenize.generate_tokens(io.StringIO(src).readline):
        if tok.type not in skip:
            lines.update(range(tok.start[0], tok.end[0] + 1))
    return len(lines - doc_lines)


def drop_rust_test_modules(stripped: str) -> str:
    """`stripped` has comments removed and string contents blanked, so braces balance."""
    while m := CFG_TEST_MOD.search(stripped):
        depth, i = 1, m.end()
        while i < len(stripped) and depth:
            depth += {"{": 1, "}": -1}.get(stripped[i], 0)
            i += 1
        stripped = stripped[: m.start()] + stripped[i:]
    return stripped


def code_lines(path: str, src: str) -> int:
    ext = PurePosixPath(path).suffix
    if ext in PYTHON:
        return python_code_lines(src)
    if ext in C_LIKE | RATTLE:
        text = strip_c_like(src, ext)
        if ext == ".rs":
            text = drop_rust_test_modules(text)
    elif ext in OCAML:
        text = strip_ocaml(src)
    else:
        text = strip_elixir(src)
    return sum(1 for line in text.split("\n") if line.strip())


def is_test(rel: str) -> bool:
    parts = PurePosixPath(rel).parts
    name = parts[-1]
    return (
        any(p in ("test", "tests", "__tests__") for p in parts[:-1])
        or name.endswith(("_test.go", "_tests.blood"))
        or ".test." in name
        or name.startswith("test_")
        or name == "tests.rt"
    )


def count(ref: str | None) -> dict[str, dict]:
    if ref:
        listing = ["git", "ls-tree", "-r", "--name-only", ref, "services"]
    else:
        listing = ["git", "ls-files", "--cached", "--others", "--exclude-standard", "services"]
    tracked = sorted(
        set(subprocess.run(listing, capture_output=True, text=True, check=True).stdout.split("\n"))
    )
    if not ref:
        tracked = [p for p in tracked if os.path.isfile(p)]
    result: dict[str, dict] = {}
    for svc, (label, roots) in SERVICES.items():
        infra = {path: cat for cat, paths in INFRA.get(svc, {}).items() for path in paths}
        optional = OPTIONAL.get(svc, ("", []))[1]
        row = {"label": label, "files": 0, "raw": 0, "loc": 0, "infra": 0, "optional": 0}
        row |= {
            "by_category": dict.fromkeys(CATEGORIES, 0),
            "per_file": {},
            "unmatched": set(infra),
        }
        for path in tracked:
            prefix = f"services/{svc}/"
            if not path.startswith(prefix):
                continue
            rel = path[len(prefix) :]
            if PurePosixPath(rel).suffix not in SOURCE or is_test(rel):
                continue
            if not any(rel == r or rel.startswith(r + "/") for r in roots):
                continue
            if ref:
                src = subprocess.run(
                    ["git", "show", f"{ref}:{path}"], capture_output=True, text=True, check=True
                ).stdout
            else:
                with open(path, encoding="utf-8") as fh:
                    src = fh.read()
            n = code_lines(path, src)
            stem = PurePosixPath(rel).stem
            row["files"] += 1
            row["raw"] += n
            row["per_file"][rel] = (n, "")
            key = str(PurePosixPath(rel).with_suffix(""))
            if key in infra:
                row["infra"] += n
                row["by_category"][infra[key]] += n
                row["per_file"][rel] = (n, infra[key])
                row["unmatched"].discard(key)
            if stem in optional:
                row["optional"] += n
        row["loc"] = row["raw"] - row["infra"]
        if row["unmatched"] and not ref:
            sys.exit(f"{svc}: INFRA lists files that do not exist: {sorted(row['unmatched'])}")
        result[svc] = row
    for svc, base in SHARED.items():
        row, shared = result[svc], result[base]
        for field in ("files", "raw", "loc", "infra", "optional"):
            row[field] += shared[field]
        for cat in CATEGORIES:
            row["by_category"][cat] += shared["by_category"][cat]
        row["per_file"] |= {f"../{base}/{rel}": v for rel, v in shared["per_file"].items()}
    return result


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--json", action="store_true", help="print JSON instead of a table")
    ap.add_argument("--files", metavar="SERVICE", help="also list per-file counts for one service")
    ap.add_argument(
        "--ref", help="count a git revision (for example HEAD) instead of the working tree"
    )
    args = ap.parse_args()
    rows = count(args.ref)
    if args.json:
        keep = ("label", "files", "loc", "raw", "infra", "by_category", "optional")
        json.dump({k: {f: v[f] for f in keep} for k, v in rows.items()}, sys.stdout, indent=1)
        print()
        return 0
    head = f"{'gateway':24}{'files':>6}{'LoC':>7}{'raw':>7}{'infra':>7}"
    print(head + "".join(f"{c:>12}" for c in CATEGORIES) + f"{'optional':>10}")
    for svc, r in sorted(rows.items(), key=lambda kv: kv[1]["loc"]):
        line = f"{svc:24}{r['files']:6}{r['loc']:7}{r['raw']:7}{r['infra'] or '':>7}"
        line += "".join(f"{r['by_category'][c] or '':>12}" for c in CATEGORIES)
        print(line + f"{r['optional'] or '':>10}")
    for svc, (why, _) in OPTIONAL.items():
        print(f"\noptional in {svc}: {why}")
    if args.files:
        print()
        for rel, (n, cat) in sorted(rows[args.files]["per_file"].items()):
            print(f"  {n:5}  {rel}{'   [' + cat + ']' if cat else ''}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
