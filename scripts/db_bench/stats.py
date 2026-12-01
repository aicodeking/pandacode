"""Exact permutation tests, FDR control and A/B result rows."""

from bisect import bisect_left, bisect_right
from math import fsum, log
from statistics import median

from .common import ALPHA, EFFECT, EXPECTED, LABELINGS, PAIR_SIGNS


def exact_p(before, after, ranks=False):
    values = before + after
    if ranks:
        # Twice the midranks are integers, including ties.
        ordered = sorted(values)
        values = [bisect_left(ordered, value) + 1 + bisect_right(ordered, value) for value in values]
    else:
        values = list(map(log, values))
    total = fsum(values)
    observed = abs(2 * fsum(values[:6]) - total)
    return sum(abs(2 * fsum(values[i] for i in perm) - total) >= observed - 1e-12
               for perm in LABELINGS) / len(LABELINGS)


def sign_flip_p(log_ratios):
    observed = abs(fsum(log_ratios))
    return sum(abs(fsum(sign * value for sign, value in zip(signs, log_ratios))) >= observed - 1e-12
               for signs in PAIR_SIGNS) / len(PAIR_SIGNS)


def apply_fdr(rows, p_key, q_key):
    running = 1.0
    ordered = sorted(rows, key=lambda row: row[p_key])
    for rank, row in reversed(list(enumerate(ordered, 1))):
        running = min(running, row[p_key] * len(rows) / rank)
        row[q_key] = running


def classify(ratio, q):
    if q > ALPHA or ratio == 1:
        return "neutral"
    if ratio >= EFFECT:
        return "clear win"
    if ratio > 1:
        return "small win"
    return "trade-off" if ratio <= 1 / EFFECT else "small slowdown"


def measurements(runs, config, case, key="p50_ms"):
    return [run["cases"][case][key] for run in runs if run["config"] == config]


def ab_results(runs):
    adjacent = [sorted((left, right), key=lambda run: run["config"], reverse=True)
                for left, right in zip(runs[::2], runs[1::2])]
    rows = {}
    for case in EXPECTED:
        before, after = [measurements(runs, config, case) for config in "BA"]
        pairs = [log(b["cases"][case]["p50_ms"] / a["cases"][case]["p50_ms"]) for b, a in adjacent]
        p95_before, p95_after = [median(measurements(runs, config, case, "p95_ms")) for config in "BA"]
        p95_pairs_slower = sum(b["cases"][case]["p95_ms"] < a["cases"][case]["p95_ms"] for b, a in adjacent)
        rows[case] = dict(batched="(batched ×" in runs[0]["cases"][case]["note"],
                          before=before, after=after, ratio=median(before) / median(after),
                          floor=min(before) / min(after), perm=exact_p(before, after),
                          rank=exact_p(before, after, ranks=True), pair=sign_flip_p(pairs),
                          pairs_slower=sum(value < 0 for value in pairs),
                          p95_before=p95_before, p95_after=p95_after,
                          p95_ratio=p95_before / p95_after, p95_pairs_slower=p95_pairs_slower)
    apply_fdr(rows.values(), "perm", "q")
    apply_fdr(rows.values(), "pair", "pair_q")
    for row in rows.values():
        row["class"] = classify(row["ratio"], row["q"])
    return rows
