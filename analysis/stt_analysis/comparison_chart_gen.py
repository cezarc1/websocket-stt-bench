"""Generate capacity, concurrency and code size charts for the README,
plus before/after comparisons and scaling to 4 vCPU for docs/RESULTS.md.

Run from the ``analysis/`` dir (the package only resolves there, same as
the ``analyze-results`` just recipe), and pass an absolute/relative ``--out``
back to the repo ``docs/`` (the default out path is relative to the cwd):

    cd analysis && ../.tools/bin/uv run python -m \
        stt_analysis.comparison_chart_gen --out ../docs/loc-vs-capacity.png \
        --vcpu-out ../docs/capacity-by-vcpu.png \
        --runtime-out ../docs/capacity-by-runtime.png \
        --concurrency-out ../docs/async-vs-event-loop.png \
        --moves-out ../docs/what-moved-the-numbers.png \
        --scaling-out ../docs/scaling-to-4-vcpu.png

Update the version labels and ``RUNTIMES`` when benchmark numbers shift. Add new
servers to both the session and runtime groups below, then re-run.
"""

import argparse
from pathlib import Path
from typing import Any

import matplotlib

matplotlib.use("Agg")

import matplotlib.patheffects as pe
import matplotlib.pyplot as plt
from matplotlib.lines import Line2D
from matplotlib.patches import Patch

# Versions for the December 2026 measurements. Keep this snapshot with the
# results so a future change to versions.lock.toml cannot relabel an old run.
RUST = "Rust 1.95.0"
OCAML = "OCaml 5.4.1"
OXCAML = "OxCaml 5.2.0+ox"
GO = "Go 1.26.10"
JAVA = "Java 25.0.3+9"
PYTHON = "Python 3.15.2"

RUST_MIO = f"{RUST} / mio"
RUST_TOKIO = f"{RUST} / Tokio"
OCAML_ASYNC = f"{OCAML} / Async"
OXCAML_ASYNC = f"{OXCAML} / Async"
CPP_UWS = "C++23 / uWebSockets"
TYPESCRIPT_BUN = "TypeScript 6.0.3 / Bun 1.3.13"
GO_HTTP = f"{GO} / net/http"
JAVA_HELIDON = f"{JAVA} / Helidon Níma"
SCALA_PEKKO = "Scala 3.3.7 / Pekko"
PYTHON_FT = f"{PYTHON}t free-threaded"
PYTHON_GIL = f"{PYTHON} GIL"
ELIXIR_PHOENIX = "Elixir 1.19.5 / Phoenix"
BLOOD_VEIN = "Blood 0.0.25 / Vein"
RATTLE_ASYNC = "Rattle / rattle-async"

# (name, sessions at 1 vCPU, sessions at 2 vCPU or None, LoC,
#  label dx_pts, dy_pts, horizontal alignment)
# 1 vCPU: edges after the 2026-12-17 review fixes, Rust / Tokio after its session
# loop was rewritten on 12-19 (image lean-only), Rust / mio after its copies were
# removed on 12-28 (image exp3-direct), Blood on 12-28 (image blood-loops),
# Rattle on 12-28 (image rattle-hc-4; at 1 vCPU it fails above 4,900 but passes again
# at 6,500 and 7,500, see its BENCHMARK.md) (co-located, pinned homelab,
# harness v2, load generator connecting by Service IP; docs/research/LOG.md).
# Confirmed = passed twice with a fail one step above; PASSED_ONCE below marks
# the rest. Five servers are shown at a changed deployment setting, see
# TUNED. 2 vCPU: measured after the fixes, or None while that stage is running
# and for the single-threaded servers. LoC is the like-for-like "LoC" column of
# `python3 scripts/loc_count.py` (repo root); the rule and the list of excluded
# infrastructure files are in that script.
RUNTIMES: list[tuple[str, int, int | None, int, int, int, str]] = [
    (RUST_MIO, 13200, 12400, 1197, -14, 8, "right"),
    (BLOOD_VEIN, 13000, 13300, 575, -14, 8, "right"),
    (OCAML, 9700, None, 985, 0, 0, "left"),
    (OXCAML, 9600, None, 980, 14, 0, "left"),
    (CPP_UWS, 8700, 12600, 1303, -10, 0, "right"),
    (RUST_TOKIO, 7400, 10800, 617, 12, 0, "left"),
    (OXCAML_ASYNC, 6400, None, 1930, 10, 0, "left"),
    (TYPESCRIPT_BUN, 5900, None, 932, 10, 0, "left"),
    (OCAML_ASYNC, 5900, None, 1039, 0, 17, "center"),
    (GO_HTTP, 5700, 6900, 802, 10, 0, "left"),
    (RATTLE_ASYNC, 4900, 11300, 939, -10, 0, "right"),
    (JAVA_HELIDON, 3700, 7200, 1013, -10, 0, "right"),
    (SCALA_PEKKO, 2000, 2800, 846, 10, 2, "left"),
    (PYTHON_FT, 1700, 3000, 597, 12, 0, "left"),
    (PYTHON_GIL, 1700, 3000, 597, 0, 0, "left"),
    (ELIXIR_PHOENIX, 1700, 2900, 801, 10, -6, "left"),
]
# One pass at the edge and a fail one step above; the repeat is queued.
PASSED_ONCE: set[str] = set()
# Lower bounds: the load generator's send lag, not the server, ended the
# measurement (attempts above were INVALID, not FAIL).
LOWER_BOUND_1VCPU = {RUST_MIO}
LOWER_BOUND_2VCPU = {CPP_UWS, BLOOD_VEIN}
# False while the 4-vCPU data below predates the images the other sizes were
# measured on; the scaling chart mixes sizes, so it is then not drawn.
FOUR_VCPU_IS_CURRENT = True
# See docs/RESULTS.md for the settings and measurements at the defaults.
TUNED = {
    RUST_TOKIO,
    GO_HTTP,
    JAVA_HELIDON,
    OXCAML_ASYNC,
    OCAML_ASYNC,
}

# Pareto-optimal points: no other runtime has at least as many sessions in at
# most as many lines, with one of the two strictly better. Highlighted in
# gold in the rendered chart.
PARETO = {
    name
    for name, sessions, _, loc, *_ in RUNTIMES
    if not any(
        s >= sessions and n <= loc and (s > sessions or n < loc) for _, s, _, n, *_ in RUNTIMES
    )
}

# Builds that land on the same point (or within one search step, on the same
# source) share one marker, drawn at the first build's position.
SCATTER_MERGED: set[str] = {OCAML, PYTHON_GIL}
SCATTER_LABELS: dict[str, str] = {
    OXCAML: f"{OXCAML} and {OCAML}",
    PYTHON_FT: f"{PYTHON} / FastAPI (both builds)",
}

RUN_LABEL = "measured 2026-12-17 to 28 on one i9-13900F"
ONE_VCPU, TWO_VCPU = "#2a78d6", "#eb6834"  # validated categorical slots 1-2

DEFAULT_OUT = Path("docs/loc-vs-capacity.png")
DEFAULT_VCPU_OUT = Path("docs/capacity-by-vcpu.png")
DEFAULT_RUNTIME_OUT = Path("docs/capacity-by-runtime.png")
DEFAULT_CONCURRENCY_OUT = Path("docs/async-vs-event-loop.png")
DEFAULT_SCALING_OUT = Path("docs/scaling-to-4-vcpu.png")
DEFAULT_MOVES_OUT = Path("docs/what-moved-the-numbers.png")

# 4-vCPU evidence from the `review-fixes-4vcpu` campaign (2026-12-18, the
# post-review images; docs/research/LOG.md). (sessions, kind):
#   confirmed    passed twice with a fail one step above
#   passed_once  one pass and a fail just above; the search ran out of points
#   at_least     one pass; above it the load generator ends the measurement
FOUR_VCPU: dict[str, tuple[int, str]] = {
    ELIXIR_PHOENIX: (5200, "confirmed"),
    PYTHON_FT: (4800, "confirmed"),
    GO_HTTP: (12500, "at_least"),
    JAVA_HELIDON: (11000, "confirmed"),
    PYTHON_GIL: (5200, "confirmed"),
    SCALA_PEKKO: (5500, "confirmed"),
}
FOUR_VCPU_NOTE = {
    "confirmed": "measured {error:+.0%}",
    "passed_once": "passed once at {sessions:,} ({error:+.0%}),\nfailed one step above; not confirmed",
    "at_least": "passed once at {sessions:,} ({error:+.0%}); above it\nthe load generator is the limit",
}
# Appended to a measured panel's note.
FOUR_VCPU_WHY = {JAVA_HELIDON: "its 3 GiB heap runs out above this"}
# Not measured at 4 vCPU, with a point drawn from the curve.
ESTIMATED: dict[str, str] = {}
NOT_MEASURED_WHY = {
    RUST_TOKIO: "not measured: the curve's {predicted:,.0f} sessions\nis more than this harness can drive",
    CPP_UWS: "not measured: 2 vCPU is already at the\nload generator's limit",
}
# Rust / mio is left out: it held more on 1 vCPU than on 2, so there is no step to fit.
# Blood is left out too: 2 vCPU is a lower bound and 4 wasn't measured.
# Rattle wasn't measured at 4 either.
SCALING_ORDER = [
    ELIXIR_PHOENIX,
    PYTHON_FT,
    GO_HTTP,
    JAVA_HELIDON,
    PYTHON_GIL,
    SCALA_PEKKO,
    RUST_TOKIO,
    CPP_UWS,
]
INK, MUTED = "#191919", "#666666"
CAPACITY_LABEL = "Concurrent connections within the SLO    ·    More is better →"
# Session-count label offsets in points, by vCPU: clear of the line and the curve.
LABEL_OFFSET = {1: (6, -13), 2: (0, -15), 4: (0, 9)}


# Group by how the gateway coordinates a session. Several models use epoll
# underneath. Helidon receives callbacks but runs its flush and write loops
# on virtual threads. Both Python builds use the same asyncio tasks.
CUSTOM_LOOPS = {RUST_MIO, BLOOD_VEIN, OCAML, OXCAML}
CALLBACKS = {CPP_UWS, TYPESCRIPT_BUN}
ASYNC_TASKS = {RUST_TOKIO, OCAML_ASYNC, OXCAML_ASYNC, RATTLE_ASYNC, PYTHON_FT, PYTHON_GIL}
LIGHTWEIGHT_THREADS = {GO_HTTP, JAVA_HELIDON}
ACTORS = {SCALA_PEKKO, ELIXIR_PHOENIX}
EVENT_LOOP = CUSTOM_LOOPS | CALLBACKS

# Keep each bar color paired with a contrasting count color.
BLUE = ("#2467B2", "white")
TEAL = ("#007D70", "white")
LILAC = ("#BCA7E7", INK)
GOLD = ("#F2B444", INK)
ROSE = ("#B43960", "white")

SESSION_MODELS = [
    ("Agent-written event loop", CUSTOM_LOOPS, BLUE),
    ("Event loop callbacks", CALLBACKS, TEAL),
    ("Async tasks", ASYNC_TASKS, LILAC),
    ("Goroutines / virtual threads", LIGHTWEIGHT_THREADS, GOLD),
    ("Actors", ACTORS, ROSE),
]

# Classify the gateway's session code in the benchmark builds. The JVM,
# Bun's JavaScriptCore and the BEAM all have JITs. CPython uses reference
# counting and a cycle collector, even when the I/O server is native code.
AOT_NO_GC = {BLOOD_VEIN, CPP_UWS, RATTLE_ASYNC, RUST_MIO, RUST_TOKIO}
AOT_GC = {GO_HTTP, OXCAML, OCAML, OXCAML_ASYNC, OCAML_ASYNC}
JIT_GC = {TYPESCRIPT_BUN, JAVA_HELIDON, SCALA_PEKKO, ELIXIR_PHOENIX}
INTERPRETED_GC = {PYTHON_FT, PYTHON_GIL}
RUNTIME_MODELS = [
    ("Compiled ahead of time, no GC", AOT_NO_GC, BLUE),
    ("Compiled ahead of time + GC", AOT_GC, TEAL),
    ("JIT runtime + GC", JIT_GC, LILAC),
    ("Interpreted + GC", INTERPRETED_GC, GOLD),
]


def at_least(name: str) -> str:
    """Prefix for a 1-vCPU count that is a lower bound."""
    return "\u2265 " if name in LOWER_BOUND_1VCPU else ""


def render(out_path: Path) -> None:
    """Compare 1-vCPU capacity with code size, highlighting the Pareto frontier."""
    fig, ax = plt.subplots(figsize=(11, 5.7), dpi=150)

    for name, x, _, y, dx, dy, ha in RUNTIMES:
        if name in SCATTER_MERGED:
            continue
        is_pareto = name in PARETO
        fill = "#f5b400" if is_pareto else ONE_VCPU
        once = name in PASSED_ONCE
        ax.scatter(
            [x],
            [y],
            marker="D" if name in EVENT_LOOP else "o",
            s=(170 if is_pareto else 95) * (0.8 if name in EVENT_LOOP else 1),
            edgecolors=fill if once else (INK if is_pareto else "white"),
            linewidths=2.2 if once else 1,
            color="white" if once else fill,
            zorder=4 if is_pareto else 3,
        )
        text = SCATTER_LABELS.get(name, name)
        ax.annotate(
            text + ("\u2020" if name in TUNED else ""),
            xy=(x, y),
            xytext=(dx, dy),
            textcoords="offset points",
            fontsize=10.5,
            ha=ha,
            va="center",
            color=INK,
            weight="bold" if is_pareto else "normal",
            path_effects=[pe.withStroke(linewidth=3, foreground="white")],
            zorder=5,
        )

        if is_pareto:
            ax.annotate(
                f"{at_least(name)}{x:,} streams · {y:,} lines",
                xy=(x, y),
                xytext=(dx, dy - 13),
                textcoords="offset points",
                ha=ha,
                va="center",
                fontsize=9.5,
                color=MUTED,
            )

    ax.set_title("Lines of code vs. concurrent streams on 1 vCPU", loc="left",
                 fontsize=14, weight="bold", color=INK, pad=16)  # fmt: skip
    ax.set_xlabel(CAPACITY_LABEL, color=INK, fontweight="bold")
    ax.set_ylabel("Lines of code", color=MUTED)
    ax.set_xlim(0, 14000)
    ax.set_ylim(400, 2050)
    xticks = range(0, 14001, 2000)
    yticks = range(600, 2001, 200)
    ax.set_xticks(list(xticks), [f"{x:,}" for x in xticks], fontsize=9.5, color=MUTED)
    ax.set_yticks(list(yticks), [f"{y:,}" for y in yticks], fontsize=9.5, color=MUTED)
    ax.grid(linestyle=":", alpha=0.35)
    ax.set_axisbelow(True)
    ax.tick_params(length=0)
    ax.spines[:].set_visible(False)

    shape: dict[str, Any] = {
        "linewidth": 0,
        "markersize": 8,
        "color": ONE_VCPU,
    }
    handles = [
        Line2D([], [], marker="D", label="Callbacks on an event loop", **shape),
        Line2D([], [], marker="o", label="Tasks, threads or actors", **shape),
    ]
    if PASSED_ONCE:
        handles.append(
            Line2D(
                [],
                [],
                marker="o",
                linewidth=0,
                markersize=9,
                markerfacecolor="white",
                markeredgecolor=ONE_VCPU,
                markeredgewidth=2.2,
                label="Passed once at this load",
            )
        )
    ax.legend(handles=handles, loc="upper left", frameon=False, fontsize=10, handletextpad=0.3)
    fig.text(
        0.01, 0.01,
        "Gold means no other server handled as many streams with fewer lines of code.    "
        "\u2020 Tuned deployment setting.   \u2265 Load generator reached its limit.",
        ha="left", va="bottom", fontsize=8.5, color=MUTED,
    )  # fmt: skip

    fig.tight_layout(rect=(0, 0.035, 1, 1))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(out_path)
    plt.close(fig)
    print(f"wrote {out_path}")


def render_vcpu(out_path: Path, *, by_runtime: bool = False) -> None:
    """Keep the two capacity charts aligned and change only the color key and its explanation."""
    if by_runtime:
        groups = RUNTIME_MODELS
        title = "Concurrent WebSocket connections by compilation and garbage collection"
        note = "JIT = just-in-time compilation.   GC = garbage collection."
    else:
        groups = SESSION_MODELS
        title = "Concurrent WebSocket connections sustained on 1 and 2 vCPUs"
        note = "Colors show how each server handles a session."

    rows = sorted(RUNTIMES, key=lambda r: -r[1])
    colors = {name: pair for _, servers, pair in groups for name in servers}
    fig, ax = plt.subplots(figsize=(11, 7.1), dpi=150)
    for i, (name, one, two, *_) in enumerate(rows):
        bar_color, text_color = colors[name]
        ax.barh(i, one, 0.68, color=bar_color, zorder=2)
        # Keep the count clear of a 2-vCPU dot that lands inside the bar.
        count_x = min(one, two or one) - (110 if two is None or two > one else 220)
        ax.text(count_x, i, f"{at_least(name)}{one:,}", ha="right", va="center", fontsize=9.5,
                zorder=4, color=text_color, fontweight="bold")  # fmt: skip
        if two is None:
            continue
        ax.plot([one, two], [i, i], color=INK, linewidth=1, zorder=3)
        ax.plot(two, i, marker="o", markersize=7, markerfacecolor="white", markeredgecolor=INK,
                markeredgewidth=1.5, zorder=4)  # fmt: skip
        bound = "\u2265 " if name in LOWER_BOUND_2VCPU else ""
        ax.text(max(one, two) + 170, i, f"{bound}{two:,}", ha="left", va="center", fontsize=9,
                color=INK)  # fmt: skip
    names = []
    for name, *_ in rows:
        label = f"{name} / custom epoll loop" if name in (OCAML, OXCAML) else name
        names.append(label + ("\u2020" if name in TUNED else ""))
    ax.set_yticks(range(len(rows)), names, fontsize=10, color=INK)
    ax.set_ylim(len(rows) - 0.4, -0.6)
    ax.set_xlim(0, 15000)
    ticks = range(0, 12001, 2000)
    ax.set_xticks(list(ticks), [f"{x:,}" for x in ticks], fontsize=9, color=MUTED)
    ax.set_xlabel(CAPACITY_LABEL, color=INK, fontweight="bold")
    ax.grid(True, axis="x", linestyle=":", alpha=0.35, zorder=0)
    ax.set_axisbelow(True)
    ax.tick_params(length=0)
    ax.spines[["top", "right", "bottom", "left"]].set_visible(False)
    fig.text(0.015, 0.98, title, va="top", fontsize=13.5, fontweight="bold", color=INK)
    cpu_key = [
        Patch(facecolor=MUTED, label="1 vCPU"),
        Line2D([], [], linewidth=0, marker="o", markersize=7, markerfacecolor="white",
               markeredgecolor=INK, markeredgewidth=1.5, label="2 vCPUs"),
    ]  # fmt: skip
    fig.legend(handles=cpu_key, loc="upper right", bbox_to_anchor=(0.985, 0.975), ncols=2,
               handlelength=1.4, handletextpad=0.4, borderaxespad=0, borderpad=0,
               frameon=False, fontsize=10)  # fmt: skip
    models = [Patch(facecolor=bar, label=label) for label, _, (bar, _) in groups]
    fig.legend(handles=models, loc="upper left", bbox_to_anchor=(0.015, 0.92, 0.97, 0),
               mode="expand", ncols=len(models), handlelength=1.4, handletextpad=0.4,
               borderaxespad=0, borderpad=0, frameon=False, fontsize=10)  # fmt: skip
    fig.text(
        0.015, 0.01,
        f"{note}   "
        "\u2020 Tuned deployment setting.   \u2265 Load generator reached its limit.   "
        "No dot means no 2-vCPU measurement.",
        ha="left", va="bottom", fontsize=8.5, color=MUTED,
    )  # fmt: skip
    fig.tight_layout(rect=(0, 0.03, 1, 0.89))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    plt.savefig(out_path, dpi=150)
    plt.close(fig)
    print(f"wrote {out_path}")


def render_concurrency(out_path: Path) -> None:
    """Compare the two implementations in each language at the same CPU quota."""
    pairs = [
        (OCAML, OCAML_ASYNC, OCAML),
        (RUST, RUST_TOKIO, RUST_MIO),
        (OXCAML, OXCAML_ASYNC, OXCAML),
    ]
    sessions = {name: one for name, one, *_ in RUNTIMES}
    fig, ax = plt.subplots(figsize=(11, 3.1), dpi=150)
    for y, (_, tasks, loop) in enumerate(pairs):
        a, b = sessions[tasks], sessions[loop]
        ax.plot([a, b], [y, y], color=ONE_VCPU, linewidth=3)
        ax.plot(a, y, "o", ms=10, mfc="white", mec=MUTED, mew=2)
        ax.plot(b, y, "o", ms=11, color=ONE_VCPU)
        ax.annotate(f"{a:,}", (a, y), xytext=(-12, 0), textcoords="offset points",
                    ha="right", va="center", fontsize=12, color=MUTED)  # fmt: skip
        ax.annotate(f"{at_least(loop)}{b:,}", (b, y), xytext=(12, 0), textcoords="offset points",
                    va="center", fontsize=12, color=INK)  # fmt: skip
        ax.text(1, y, f"{at_least(loop)}{b / a - 1:+.0%}", transform=ax.get_yaxis_transform(),
                ha="right", va="center", fontsize=13, color=ONE_VCPU, weight="bold")  # fmt: skip
    ax.set_yticks(range(len(pairs)), [p[0] for p in pairs], fontsize=12, color=INK)
    ax.set_ylim(len(pairs) - 0.5, -0.5)
    ax.set_xlim(4600, 15400)
    ticks = range(5000, 13001, 1000)
    ax.set_xticks(list(ticks), [f"{x:,}" for x in ticks], fontsize=10, color=MUTED)
    ax.grid(axis="x", linestyle=":", alpha=0.4)
    ax.tick_params(length=0)
    ax.spines[:].set_visible(False)
    ax.set_title("Concurrent streams on 1 vCPU", loc="left", fontsize=14,
                 weight="bold", color=INK, pad=16)  # fmt: skip
    handles = [
        Line2D([], [], ls="", marker="o", ms=9, mfc="white", mec=MUTED, mew=2,
               label="Async runtime"),
        Line2D([], [], ls="", marker="o", ms=10, color=ONE_VCPU, label="Agent-written event loop"),
    ]  # fmt: skip
    ax.legend(handles=handles, loc="lower right", bbox_to_anchor=(1, 1.03), ncol=2,
              frameon=False, fontsize=11, handletextpad=0.2, columnspacing=1)  # fmt: skip
    fig.tight_layout()
    out_path.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(out_path)
    plt.close(fig)
    print(f"wrote {out_path}")


# Sessions at 1 vCPU before and after one kind of change (docs/research/findings.md
# items 6, 8 and 10). Review: run10 against the same server's default settings
# afterwards. Bun is left out of the review group because its gain is mixed with the
# load-generator fix; the servers in the group's note moved by 10% or less.
MOVES: list[tuple[str, list[tuple[str, int, int]], str]] = [
    (
        "Same server, before \u2192 after a code review by agents",
        [
            (f"{OXCAML} (epoll)", 4800, 9600),
            (SCALA_PEKKO, 1300, 2000),
            (f"{RUST_MIO} (epoll)", 7500, 11400),
            (GO_HTTP, 3200, 4800),
            (ELIXIR_PHOENIX, 1300, 1700),
            (PYTHON_FT, 1450, 1700),
        ],
        f"Moved 10% or less: C++23, {JAVA}, {RUST_TOKIO}, {OCAML_ASYNC}, {OXCAML_ASYNC}",
    ),
    (
        "Same code, one deployment setting changed",
        [
            (f"{OXCAML_ASYNC} scheduler limits", 2800, 6400),
            (f"{OCAML_ASYNC} scheduler limits", 2600, 5900),
            (f"{GO} model connections", 4800, 5700),
            (f"{RUST_TOKIO} model connections", 6400, 7400),
            (f"{JAVA} carrier threads", 3400, 3700),
        ],
        "",
    ),
    (
        "Same server, one bug fixed in the load generator",
        [(TYPESCRIPT_BUN, 3900, 5900)],
        "",
    ),
]


def render_moves(out_path: Path) -> None:
    """Before/after dots per kind of change, on a log axis so equal length is equal ratio."""
    fig, ax = plt.subplots(figsize=(11, 6.3), dpi=150)
    ax.set_xscale("log")
    y, ticks = 0.0, []
    for title, rows, note in MOVES:
        ax.text(0, y, title, transform=ax.get_yaxis_transform(), ha="left", va="center",
                fontsize=10.5, fontweight="bold", color=INK)  # fmt: skip
        y += 1
        for name, before, after in rows:
            ax.annotate("", xy=(after, y), xytext=(before, y), zorder=2,
                        arrowprops={"arrowstyle": "-", "color": ONE_VCPU, "linewidth": 2.5,
                                    "shrinkA": 0, "shrinkB": 0})  # fmt: skip
            ax.plot(before, y, marker="o", markersize=7.5, markerfacecolor="white",
                    markeredgecolor=ONE_VCPU, markeredgewidth=1.8, zorder=3)  # fmt: skip
            ax.plot(after, y, marker="o", markersize=8.5, color=ONE_VCPU, zorder=3)
            ax.annotate(f"{before:,}", (before, y), xytext=(-9, 0), textcoords="offset points",
                        ha="right", va="center", fontsize=9, color=MUTED)  # fmt: skip
            ax.annotate(f"{after:,}", (after, y), xytext=(9, 0), textcoords="offset points",
                        ha="left", va="center", fontsize=9, color=INK)  # fmt: skip
            ratio = after / before
            ax.text(1.0, y, f"{ratio:.1f}\u00d7" if ratio >= 1.095 else f"{ratio:.2f}\u00d7",
                    transform=ax.get_yaxis_transform(), ha="right", va="center", fontsize=10,
                    fontweight="bold", color=INK)  # fmt: skip
            ticks.append((y, name))
            y += 1
        if note:
            ax.text(0, y, note, transform=ax.get_yaxis_transform(), ha="left", va="center",
                    fontsize=9, color=MUTED, style="italic")  # fmt: skip
            y += 1
        y += 0.45
    ax.set_yticks([v for v, _ in ticks], [n for _, n in ticks], fontsize=9.5, color=INK)
    ax.set_ylim(y - 0.9, -0.7)
    ax.set_xlim(1030, 16500)
    marks = [1500, 2000, 3000, 4000, 6000, 8000, 12000]
    ax.set_xticks(marks, [f"{m:,}" for m in marks], fontsize=9, color=MUTED)
    ax.set_xticks([], minor=True)
    ax.set_xlabel("Concurrent sessions at 1 vCPU (log scale: equal length = equal ratio)",
                  color=MUTED)  # fmt: skip
    ax.grid(True, axis="x", linestyle=":", alpha=0.35, zorder=0)
    ax.tick_params(length=0)
    ax.spines[["top", "right", "bottom", "left"]].set_visible(False)
    ax.set_title("Code review, deployment settings and a bug in the load generator",
                 loc="left", fontsize=13.5, fontweight="bold", color=INK, pad=12)  # fmt: skip
    fig.text(
        0.01, 0.01,
        "Each pair shows the highest passing load before and after the change.",
        ha="left", va="bottom", fontsize=8.5, color=MUTED,
    )  # fmt: skip
    plt.tight_layout(rect=(0, 0.03, 1, 1))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    plt.savefig(out_path, dpi=150)
    plt.close(fig)
    print(f"wrote {out_path}")


def amdahl(parallel: float, n: float) -> float:
    """Speedup on n vCPUs for a program whose parallel fraction is `parallel`."""
    return 1 / ((1 - parallel) + parallel / n)


def parallel_fraction(speedup_at_2: float) -> float:
    """The parallel fraction Amdahl's law implies from the 1 -> 2 vCPU speedup."""
    return 2 * (speedup_at_2 - 1) / speedup_at_2


def render_scaling(out_path: Path) -> None:
    """Small multiples: speedup over 1 vCPU at 1, 2 and 4 vCPU, one panel per gateway."""
    by_name = {r[0]: r for r in RUNTIMES}
    fig, axes = plt.subplots(3, 3, figsize=(13, 10.5), dpi=150, sharex=True, sharey=True)
    curve_x = [1 + i * 0.05 for i in range(61)]
    solid: dict[str, Any] = {
        "color": ONE_VCPU,
        "markersize": 7,
        "markeredgecolor": "white",
        "markeredgewidth": 1.5,
    }
    for ax in axes.flat[len(SCALING_ORDER) :]:
        ax.set_visible(False)
    for ax, name in zip(axes.flat, SCALING_ORDER, strict=False):
        _, one, two, *_ = by_name[name]
        assert two is not None
        p = parallel_fraction(two / one)
        predicted = round(amdahl(p, 4) * one, -1)
        ax.plot([1, 4], [1, 4], color="#c9c9c9", linewidth=1, linestyle=":", zorder=1)
        bound = name in LOWER_BOUND_2VCPU  # no curve through a lower bound
        if not bound:
            ax.plot(curve_x, [amdahl(p, x) for x in curve_x], color="#8a8a8a", linewidth=1.3,
                    linestyle="--", zorder=2)  # fmt: skip
        ax.plot([1, 2], [1, two / one], linewidth=2, marker="s" if bound else "o", zorder=4,
                linestyle=(0, (1, 1.6)) if bound else "-", **solid)  # fmt: skip
        ax.plot(1, 1, marker="o", zorder=5, **solid)
        labels = [(1, 1.0, f"{one:,}"), (2, two / one, f"{'\u2265' if bound else ''}{two:,}")]
        if name in FOUR_VCPU:
            sessions, kind = FOUR_VCPU[name]
            confirmed = kind == "confirmed"
            ax.plot([2, 4], [two / one, sessions / one], color=ONE_VCPU, linewidth=2,
                    linestyle="-" if confirmed else (0, (1, 1.6)), zorder=3)  # fmt: skip
            ax.plot(4, sessions / one, marker="o" if confirmed else "s", zorder=4, **solid)
            prefix = {"confirmed": "", "passed_once": "~", "at_least": "\u2265"}[kind]
            labels.append((4, sessions / one, f"{prefix}{sessions:,}"))
            note = f"curve predicted {predicted:,.0f}\n" + FOUR_VCPU_NOTE[kind].format(
                sessions=sessions, error=sessions / (amdahl(p, 4) * one) - 1
            )
            if name in FOUR_VCPU_WHY:
                note += "\n" + FOUR_VCPU_WHY[name]
        elif name in ESTIMATED:
            ax.plot(4, amdahl(p, 4), marker="o", markersize=7, markerfacecolor="white",
                    markeredgecolor=ONE_VCPU, markeredgewidth=1.8, zorder=4)  # fmt: skip
            labels.append((4, amdahl(p, 4), f"{round(predicted, -2):,.0f}?"))
            note = ESTIMATED[name]
        else:
            note = NOT_MEASURED_WHY[name].format(predicted=round(predicted, -2))
        for x, y, text in labels:
            ax.annotate(text, (x, y), xytext=LABEL_OFFSET[x], textcoords="offset points",
                        ha="left" if x == 1 else "center", fontsize=8.5, color=INK)  # fmt: skip
        ax.text(0.04, 0.96, name, transform=ax.transAxes, ha="left", va="top", fontsize=10.5,
                fontweight="bold", color=INK)  # fmt: skip
        ax.text(0.04, 0.87, note, transform=ax.transAxes, ha="left", va="top", fontsize=8.5,
                color=MUTED)  # fmt: skip
        ax.set_xlim(0.7, 4.35)
        ax.set_ylim(0.6, 4.3)
        ax.set_xticks([1, 2, 4])
        ax.set_yticks([1, 2, 3, 4], [f"{n}\u00d7" for n in (1, 2, 3, 4)])
        ax.grid(True, axis="y", linestyle=":", alpha=0.3, zorder=0)
        ax.tick_params(colors=MUTED, labelsize=9)
        for side in ("top", "right"):
            ax.spines[side].set_visible(False)
    for ax in axes[-1]:
        ax.set_xlabel("vCPU", fontsize=10, color=MUTED)
    for ax in axes[:, 0]:
        ax.set_ylabel("Sessions vs 1 vCPU", fontsize=10, color=MUTED)
    handles = [
        Line2D([], [], linewidth=2, marker="o", label="Confirmed (passed twice, fail above)", **solid),
        Line2D([], [], linewidth=0, marker="s", label="Lower bound (\u2265): load generator's limit", **solid),
        Line2D([], [], color="#8a8a8a", linewidth=1.3, linestyle="--",
               label="Amdahl curve through 1 and 2 vCPU"),
        Line2D([], [], color="#c9c9c9", linewidth=1, linestyle=":", label="Perfect scaling"),
    ]  # fmt: skip
    fig.legend(handles=handles, loc="upper center", ncol=4, frameon=False, fontsize=9,
               bbox_to_anchor=(0.5, 0.955))  # fmt: skip
    fig.suptitle("Does the 1 \u2192 2 vCPU step predict 4 vCPU? \u2014 websocket-stt-bench",
                 fontsize=13, y=0.985)  # fmt: skip
    fig.text(
        0.99,
        0.005,
        "All sizes on the post-review images (2026-12-17 to 19), Go, Java and Rust/Tokio at the "
        "deployment settings marked in the table. Session counts are labelled at each point.\n"
        "The curve through two points was within 16% for Elixir and both Pythons, and far under "
        "for Scala and Go, whose 2-vCPU point is the low one.",
        ha="right",
        va="bottom",
        fontsize=8.5,
        style="italic",
        color="#444",
    )
    plt.tight_layout(rect=(0, 0.045, 1, 0.93))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    plt.savefig(out_path, dpi=150, bbox_inches="tight")
    print(f"wrote {out_path}")


# Three ways of splitting the gateways, each a list of (lane label, members).
PATTERNS: list[tuple[str, list[tuple[str, set[str]]]]] = [
    (
        "Memory management",
        [
            ("No garbage collector", AOT_NO_GC),
            ("Garbage collected", AOT_GC | JIT_GC | INTERPRETED_GC),
        ],
    ),
    (
        "How the code runs",
        [
            ("Compiled ahead of time", AOT_NO_GC | AOT_GC),
            ("VM with a JIT compiler", JIT_GC),
            ("Bytecode interpreter", INTERPRETED_GC),
        ],
    ),
    (
        "How the server is written",
        [
            ("Callbacks on an event loop", EVENT_LOOP),
            ("Tasks, goroutines or\nvirtual threads", ASYNC_TASKS | LIGHTWEIGHT_THREADS),
            ("Actors", ACTORS),
        ],
    ),
]
# Same language or same VM, one thing changed: (label, slower, faster).
PAIRS = [
    (f"{RUST} tasks \u2192 event loop", RUST_TOKIO, RUST_MIO),
    (f"{OXCAML} tasks \u2192 event loop", OXCAML_ASYNC, OXCAML),
    ("JVM 25 Pekko actors \u2192 virtual threads", SCALA_PEKKO, JAVA_HELIDON),
]


def render_patterns(out_path: Path) -> None:
    """Dot strips on one log axis: which way of splitting the field separates it?"""
    sessions = {r[0]: r[1] for r in RUNTIMES}
    heights = [3.3, *[len(lanes) for _, lanes in PATTERNS], len(PAIRS) * 0.62]
    fig, axes = plt.subplots(
        len(heights), 1, figsize=(13, 11.2), dpi=150, sharex=True,
        gridspec_kw={"height_ratios": heights, "hspace": 0.16},
    )  # fmt: skip
    names_ax, *strip_axes, pairs_ax = axes
    by_x: dict[int, list[str]] = {}
    for name, x in sessions.items():
        by_x.setdefault(x, []).append(name)
    for ax in axes:
        for x in by_x:
            ax.axvline(x, color="#ececec", linewidth=0.8, zorder=0)
        ax.set_xscale("log")
        ax.spines[["top", "right", "left"]].set_visible(False)
        ax.tick_params(axis="y", length=0)
        ax.tick_params(axis="x", which="both", bottom=ax is pairs_ax)
    names_ax.spines["bottom"].set_visible(False)
    names_ax.set_yticks([])
    names_ax.set_ylim(0, 1)
    for x, names in by_x.items():
        # Builds that share a scatter marker share a name here too.
        names = [SCATTER_LABELS.get(n, n) for n in names if n not in SCATTER_MERGED]
        if names:
            names_ax.text(x, 0.02, "\n".join(names), rotation=90, va="bottom",
                          ha="left" if len(names) > 1 else "center",
                          fontsize=8, color=INK)  # fmt: skip
    for ax, (title, lanes) in zip(strip_axes, PATTERNS, strict=True):
        assert sorted(n for _, members in lanes for n in members) == sorted(sessions), title
        for row, (_lane, members) in enumerate(lanes):
            y = len(lanes) - 1 - row
            xs = sorted(sessions[n] for n in members)
            ax.fill_between([xs[0] / 1.012, xs[-1] * 1.012], y - 0.3, y + 0.3, color=ONE_VCPU,
                            alpha=0.13, linewidth=0, zorder=1)  # fmt: skip
            seen: dict[int, int] = {}
            for x in xs:
                k = seen.get(x, 0)
                seen[x] = k + 1
                ax.scatter([x], [y + (0.14 if xs.count(x) > 1 else 0) * (1 - 2 * k)], s=62,
                           color=ONE_VCPU, edgecolors="white", linewidths=1.2, zorder=3)  # fmt: skip
            span = f"{xs[0]:,}\u2013{xs[-1]:,}" if xs[0] != xs[-1] else f"{xs[0]:,}"
            ax.text(1.005, y, f"{span}  (n={len(xs)})", transform=ax.get_yaxis_transform(),
                    ha="left", va="center", fontsize=8.8, color=MUTED)  # fmt: skip
        ax.set_yticks(range(len(lanes)), [lane for lane, _ in reversed(lanes)], fontsize=9.5)
        ax.set_ylim(-0.55, len(lanes) - 0.45)
        ax.set_title(title, loc="left", fontsize=10.5, fontweight="bold", color=INK, pad=3)
    for row, (_pair, slow, fast) in enumerate(PAIRS):
        y = len(PAIRS) - 1 - row
        a, b = sessions[slow], sessions[fast]
        pairs_ax.annotate("", xy=(b, y), xytext=(a, y), zorder=2,
                          arrowprops={"arrowstyle": "-|>", "color": TWO_VCPU, "linewidth": 2,
                                      "shrinkA": 4, "shrinkB": 4})  # fmt: skip
        pairs_ax.scatter([a, b], [y, y], s=62, color=TWO_VCPU, edgecolors="white",
                         linewidths=1.2, zorder=3)  # fmt: skip
        pairs_ax.text(1.005, y, f"{b / a:.2f}\u00d7", transform=pairs_ax.get_yaxis_transform(),
                      ha="left", va="center", fontsize=9.5, fontweight="bold", color=INK)  # fmt: skip
    pairs_ax.set_yticks(range(len(PAIRS)), [p[0] for p in reversed(PAIRS)], fontsize=9.5)
    pairs_ax.set_ylim(-0.6, len(PAIRS) - 0.4)
    pairs_ax.set_title("Same language or VM, one thing changed", loc="left", fontsize=10.5,
                       fontweight="bold", color=INK, pad=3)  # fmt: skip
    ticks = [2000, 3000, 4000, 6000, 8000, 12000]
    pairs_ax.set_xticks(ticks, [f"{t:,}" for t in ticks], fontsize=9.5)
    pairs_ax.set_xticks([], minor=True)
    pairs_ax.set_xlim(1540, 12600)
    pairs_ax.set_xlabel(
        "Concurrent sessions sustained at 1 vCPU (log scale: equal distance = equal ratio)",
        fontsize=10.5,
    )
    fig.suptitle("Which label separates the field? \u2014 websocket-stt-bench, 1 vCPU",
                 fontsize=14, y=0.992)  # fmt: skip
    fig.text(
        0.99, 0.005,
        f"{RUN_LABEL}. One dot per server under test; shaded band = that group's range.\n"
        f"{len(RUNTIMES)} servers, one implementation each: the groups overlap in more than the one label.",
        ha="right", va="bottom", fontsize=8.5, color="#444", style="italic",
    )  # fmt: skip
    fig.subplots_adjust(left=0.2, right=0.87, top=0.955, bottom=0.08)
    plt.savefig(out_path, dpi=150)
    plt.close(fig)
    print(f"wrote {out_path}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Render the benchmark comparison charts.")
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT,
        help=f"Output PNG path (default: {DEFAULT_OUT})",
    )
    parser.add_argument(
        "--vcpu-out",
        type=Path,
        default=DEFAULT_VCPU_OUT,
        help=f"Output PNG path for the 1-vs-2-vCPU chart (default: {DEFAULT_VCPU_OUT})",
    )
    parser.add_argument(
        "--runtime-out",
        type=Path,
        default=DEFAULT_RUNTIME_OUT,
        help=f"Output PNG path for capacity by compilation and GC (default: {DEFAULT_RUNTIME_OUT})",
    )
    parser.add_argument(
        "--concurrency-out",
        type=Path,
        default=DEFAULT_CONCURRENCY_OUT,
        help=f"Output PNG path for async vs event loop (default: {DEFAULT_CONCURRENCY_OUT})",
    )
    parser.add_argument(
        "--moves-out",
        type=Path,
        default=DEFAULT_MOVES_OUT,
        help=f"Output PNG path for the what-moved-the-numbers chart (default: {DEFAULT_MOVES_OUT})",
    )
    parser.add_argument(
        "--scaling-out",
        type=Path,
        default=DEFAULT_SCALING_OUT,
        help=f"Output PNG path for the 1-2-4-vCPU scaling chart (default: {DEFAULT_SCALING_OUT})",
    )
    parser.add_argument(
        "--patterns-out",
        type=Path,
        default=None,
        help="Output PNG path for the which-label-separates-the-field chart (skipped if unset)",
    )
    args = parser.parse_args()
    if args.patterns_out:
        render_patterns(args.patterns_out)
    render(args.out)
    render_concurrency(args.concurrency_out)
    render_moves(args.moves_out)
    by_name = {r[0]: r for r in RUNTIMES}
    missing = [n for n in SCALING_ORDER if by_name[n][2] is None]
    if missing:
        print(f"skipped capacity and scaling charts: missing 2-vCPU data for {', '.join(missing)}")
        return
    render_vcpu(args.vcpu_out)
    render_vcpu(args.runtime_out, by_runtime=True)
    if not FOUR_VCPU_IS_CURRENT:
        print("skipped the 1-2-4-vCPU chart: its 4-vCPU data predates these images")
        return
    render_scaling(args.scaling_out)


if __name__ == "__main__":
    main()
