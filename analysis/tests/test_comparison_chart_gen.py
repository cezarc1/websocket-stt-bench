from collections import Counter

from stt_analysis.comparison_chart_gen import RUNTIME_MODELS, RUNTIMES, SESSION_MODELS


def test_each_server_has_exactly_one_color_per_capacity_chart() -> None:
    servers = Counter(name for name, *_ in RUNTIMES)
    for groups in (SESSION_MODELS, RUNTIME_MODELS):
        memberships = Counter(name for _, members, _ in groups for name in members)
        assert memberships == servers
        assert len({bar for _, _, (bar, _) in groups}) == len(groups)
