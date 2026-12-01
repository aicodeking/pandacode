"""Number, name and schedule formatting shared by every report section."""

from statistics import median

from .common import LABELINGS


def ms(value):
    return f"{value:.5f}" if value < 0.1 else f"{value:.3f}"


def times(values):
    return ", ".join(map(ms, values))


def ratio(value):
    if value >= 100:
        return f"{value:.0f}×"
    if value >= 10:
        return f"{value:.1f}×"
    return f"{value:.2f}×"


def detail(row):
    return (f"BEFORE {ms(median(row['before']))} ms, AFTER {ms(median(row['after']))} ms "
            f"({ratio(row['ratio'])}, FDR q {row['q']:.4f}, {row['class']})")


def load_span(runs):
    values = [loads[0] for run in runs for loads in run["loads"]]
    return f"{min(values):.1f}–{max(values):.1f}"


def host_load_words(runs, host):
    """How loaded the host was, judged by the peak 1-minute load against its core count."""
    peak = max(loads[0] for run in runs for loads in run["loads"])
    cores = int(host.get("NCPU", "0") or 0)
    if not cores:
        return "The shared host's load is recorded below."
    if peak < cores / 4:
        return f"The {cores}-core host was quiet."
    if peak < cores:
        return f"The {cores}-core host was moderately loaded."
    return f"The shared {cores}-core host was under substantial load."


def slot_sums(order):
    return {config: sum(slot for slot, label in enumerate(order, 1) if label[0] == config) for config in "BPA"}


def schedule_words(schedule):
    order = schedule["ab"]
    sums = slot_sums(order)
    balance = (f"The six BEFORE slots and six AFTER slots each sum to {sums['B']}." if sums["B"] == sums["A"]
               else f"The BEFORE slots sum to {sums['B']} and the AFTER slots to {sums['A']}.")
    return f"The A/B order was {' '.join(order)}. {balance}"


def randomization_words(schedule):
    if schedule["seed"]:
        return (f"The order of each adjacent pair was drawn at random ({schedule['method'] or 'coin flip'}, "
                f"seed `{schedule['seed']}`), so the six-pair sign-flip test is a randomization test of the run "
                f"order actually used. The {len(LABELINGS)}-way permutation p- and q-values additionally assume "
                "exchangeability across all 12 slots, including drift between pairs.")
    return ("The fixed schedule balances linear drift by slot index. Its order was chosen without randomization, "
            f"so the {len(LABELINGS)}-way permutation p- and q-values are conditional on exchangeability across "
            "the 12 slots. The six-pair adjacent sign-flip test checks sensitivity to run order. A formal "
            "confirmatory trial would need randomized balanced blocks on an isolated, quiet host.")
