"""Integer IDs and nanosecond limits on either side of float64 precision."""

import pandas as pd
import pytest

import frankenpandas as fpd


@pytest.mark.parametrize("kind", ["int64", "datetime", "timedelta"])
@pytest.mark.parametrize("direction", ["backward", "forward", "nearest"])
@pytest.mark.parametrize("grouped", [False, True])
@pytest.mark.parametrize("limit", [2**53, 2**53 + 1, 2**53 + 3])
def test_merge_asof_includes_only_distances_within_exact_limit(kind, direction, grouped, limit):
    def run(module):
        def keys(values):
            if kind == "datetime":
                return module.to_datetime(values, unit="ns")
            if kind == "timedelta":
                return module.to_timedelta(values, unit="ns")
            return values

        bound = limit if kind == "int64" else module.Timedelta(limit, unit="ns")
        # One source quote at the origin. Each trade tests the exact last
        # allowed distance or its immediate neighbour in chronological order.
        times = [limit - 1, limit, limit + 1]
        if direction == "forward":
            times = [-value for value in reversed(times)]
        left = module.DataFrame({"t": keys(times), "g": ["X"] * 3})
        right = module.DataFrame({"t": keys([0]), "g": ["X"], "quote": [42]})
        result = module.merge_asof(
            left, right, on="t", by="g" if grouped else None,
            direction=direction, tolerance=bound,
        )
        return [None if pd.isna(value) else value for value in result["quote"].tolist()]

    assert run(fpd) == run(pd)
