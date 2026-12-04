"""Exact temporal IntervalIndex and range behavior against pandas 2.2.3.

Modern timestamps separated by a nanosecond deliberately share the same
float64 representation. These cases exercise the stored temporal domain,
not just the displayed interval endpoints.
"""

import pickle

import numpy as np
import pandas as pd
import pytest

import frankenpandas as fp


KINDS = ("datetime", "aware", "timedelta")
CLOSED = ("left", "right", "both", "neither")


def _points(module, kind, offsets=(0, 1, 3, 7)):
    if kind == "timedelta":
        return [module.Timedelta(offset, unit="ns") for offset in offsets]
    base = module.Timestamp(
        "2024-03-10 00:00:00", tz="America/New_York" if kind == "aware" else None
    )
    return [base + module.Timedelta(offset, unit="ns") for offset in offsets]


def _endpoint(value):
    if value is fp.NaT or value is pd.NaT:
        return None
    if isinstance(value, (float, np.floating)) and np.isnan(value):
        return None
    return getattr(value, "value", value)


def _intervals(values):
    result = []
    for value in values:
        if isinstance(value, (float, np.floating)) and np.isnan(value):
            result.append(None)
        else:
            result.append((_endpoint(value.left), _endpoint(value.right), value.closed))
    return result


def _assert_index(actual, expected):
    assert isinstance(actual, fp.IntervalIndex)
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.closed == expected.closed
    assert actual.name == expected.name
    assert _intervals(actual) == _intervals(expected)
    np.testing.assert_array_equal(actual.isna(), expected.isna())
    np.testing.assert_array_equal(actual.is_empty, expected.is_empty)
    for attribute in ("left", "right", "mid", "length"):
        left, right = getattr(actual, attribute), getattr(expected, attribute)
        assert type(left).__name__ == type(right).__name__
        assert str(left.dtype) == str(right.dtype)
        if hasattr(right, "asi8"):
            np.testing.assert_array_equal(left.asi8, right.asi8)
        else:
            np.testing.assert_array_equal(np.asarray(left), np.asarray(right))
    for attribute in (
        "is_unique",
        "is_overlapping",
        "is_monotonic_increasing",
        "is_monotonic_decreasing",
        "is_non_overlapping_monotonic",
    ):
        assert getattr(actual, attribute) == getattr(expected, attribute), attribute


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("closed", CLOSED)
def test_temporal_breaks_keep_exact_endpoints_and_accessors(kind, closed):
    actual = fp.IntervalIndex.from_breaks(_points(fp, kind), closed=closed, name="bins")
    expected = pd.IntervalIndex.from_breaks(_points(pd, kind), closed=closed, name="bins")
    _assert_index(actual, expected)
    assert [_endpoint(value) for pair in actual.to_tuples() for value in pair] == [
        _endpoint(value) for pair in expected.to_tuples() for value in pair
    ]


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("constructor", ("arrays", "tuples", "intervals"))
def test_temporal_constructors_keep_missing_rows(kind, constructor):
    def build(module):
        points = _points(module, kind)
        if constructor == "arrays":
            return module.IntervalIndex.from_arrays(
                [points[0], module.NaT, points[2]],
                [points[1], module.NaT, points[3]],
                closed="left",
                name="bins",
            )
        if constructor == "tuples":
            return module.IntervalIndex.from_tuples(
                [(points[0], points[1]), None, (points[2], points[3])],
                closed="left",
                name="bins",
            )
        return module.IntervalIndex(
            [module.Interval(points[0], points[1], closed="left"), None,
             module.Interval(points[2], points[3], closed="left")],
            name="bins",
        )

    actual, expected = build(fp), build(pd)
    _assert_index(actual, expected)
    _assert_index(actual.dropna(), expected.dropna())
    _assert_index(actual.fillna(actual[0]), expected.fillna(expected[0]))
    _assert_index(pickle.loads(pickle.dumps(actual)), expected)
    for missing in (None, np.nan):
        assert actual.get_loc(missing) == expected.get_loc(missing)


@pytest.mark.parametrize("dtype", ("datetime64[ns]", "timedelta64[ns]"))
def test_numpy_temporal_breaks_and_all_missing_endpoints(dtype):
    raw = np.array([1_710_028_800_000_000_001, 1_710_028_800_000_000_003,
                    1_710_028_800_000_000_007], dtype="int64").view(dtype)
    _assert_index(fp.IntervalIndex.from_breaks(raw), pd.IntervalIndex.from_breaks(raw))
    missing = np.array(["NaT", "NaT"], dtype=dtype)
    _assert_index(
        fp.IntervalIndex.from_arrays(missing, missing, closed="neither"),
        pd.IntervalIndex.from_arrays(missing, missing, closed="neither"),
    )


@pytest.mark.parametrize("kind", KINDS)
def test_empty_temporal_indexes_keep_dtype_and_closed(kind):
    def build(module):
        if kind == "timedelta":
            breaks = module.TimedeltaIndex([])
        else:
            breaks = module.DatetimeIndex([], tz="UTC" if kind == "aware" else None)
        return module.IntervalIndex.from_breaks(breaks, closed="left", name="empty")

    actual, expected = build(fp), build(pd)
    _assert_index(actual, expected)
    _assert_index(pickle.loads(pickle.dumps(actual)), expected)
    full_actual = fp.IntervalIndex.from_breaks(_points(fp, kind), closed="left")
    full_expected = pd.IntervalIndex.from_breaks(_points(pd, kind), closed="left")
    for operation in (lambda index: index[:0], lambda index: index.take([]),
                      lambda index: index.delete([0, 1, 2])):
        _assert_index(operation(full_actual), operation(full_expected))


@pytest.mark.parametrize("subtype", ("datetime64[ns]", "datetime64[ns, UTC]", "timedelta64[ns]"))
def test_explicit_temporal_dtype_of_missing_interval_index(subtype):
    dtype = f"interval[{subtype}, left]"
    _assert_index(
        fp.IntervalIndex([None, np.nan], dtype=dtype, closed="left"),
        pd.IntervalIndex([None, np.nan], dtype=dtype, closed="left"),
    )


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("closed", CLOSED)
def test_exact_temporal_membership_lookup_and_overlap(kind, closed):
    actual = fp.IntervalIndex.from_breaks(_points(fp, kind), closed=closed)
    expected = pd.IntervalIndex.from_breaks(_points(pd, kind), closed=closed)
    for left, right in zip(_points(fp, kind, (-1, 0, 1, 2, 3, 7, 8)),
                           _points(pd, kind, (-1, 0, 1, 2, 3, 7, 8))):
        np.testing.assert_array_equal(actual.contains(left), expected.contains(right))
        try:
            expected_location = expected.get_loc(right)
        except KeyError:
            with pytest.raises(KeyError):
                actual.get_loc(left)
        else:
            actual_location = actual.get_loc(left)
            if isinstance(expected_location, slice):
                assert actual_location == expected_location
            else:
                np.testing.assert_array_equal(actual_location, expected_location)
    query_actual = fp.Interval(*_points(fp, kind, (1, 2)), closed="both")
    query_expected = pd.Interval(*_points(pd, kind, (1, 2)), closed="both")
    np.testing.assert_array_equal(actual.overlaps(query_actual), expected.overlaps(query_expected))
    np.testing.assert_array_equal(actual.contains(fp.NaT), expected.contains(pd.NaT))
    if closed != "both":
        np.testing.assert_array_equal(
            actual.get_indexer(_points(fp, kind, (-1, 1, 2, 7, 8)) + [fp.NaT]),
            expected.get_indexer(_points(pd, kind, (-1, 1, 2, 7, 8)) + [pd.NaT]),
        )
    else:
        with pytest.raises(fp.errors.InvalidIndexError):
            actual.get_indexer(_points(fp, kind))
        with pytest.raises(pd.errors.InvalidIndexError):
            expected.get_indexer(_points(pd, kind))


@pytest.mark.parametrize("kind", KINDS)
def test_temporal_sort_unique_factorize_series_and_set_closed(kind):
    def build(module):
        a, b, c, _ = _points(module, kind)
        return module.IntervalIndex.from_tuples([(b, c), (a, b), (b, c)], name="bins")

    actual, expected = build(fp), build(pd)
    _assert_index(actual.sort_values(), expected.sort_values())
    _assert_index(actual.unique(), expected.unique())
    _assert_index(actual.set_closed("neither"), expected.set_closed("neither"))
    actual_codes, actual_unique = actual.factorize(sort=True)
    expected_codes, expected_unique = expected.factorize(sort=True)
    np.testing.assert_array_equal(actual_codes, expected_codes)
    _assert_index(actual_unique, expected_unique)
    actual_series, expected_series = fp.Series(actual), pd.Series(expected)
    assert str(actual_series.dtype) == str(expected_series.dtype)
    assert _intervals(actual_series) == _intervals(expected_series)
    assert _intervals(actual_series.array) == _intervals(expected_series.array)


def test_timezone_identity_compares_instants_but_index_dtype_keeps_zone():
    def build(module, zone):
        first = module.Timestamp("2024-01-01", tz="UTC").tz_convert(zone)
        return module.IntervalIndex.from_breaks([first, first + module.Timedelta(1, unit="ns")])

    actual, expected = build(fp, "UTC"), build(pd, "UTC")
    other_actual, other_expected = build(fp, "America/New_York"), build(pd, "America/New_York")
    assert (actual[0] == other_actual[0]) == (expected[0] == other_expected[0])
    assert hash(actual[0]) == hash(other_actual[0])
    assert actual.equals(other_actual) == expected.equals(other_expected)
    np.testing.assert_array_equal(actual.overlaps(other_actual[0]), expected.overlaps(other_expected[0]))
    np.testing.assert_array_equal(actual.contains(other_actual.right[0]), expected.contains(other_expected.right[0]))


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("shape", ("default", "forward", "backward", "bounded", "interpolate", "empty"))
def test_temporal_interval_range(kind, shape):
    def build(module):
        start, end = _points(module, kind, (1, 6))
        kwargs = {"name": "bins", "closed": "left"}
        if shape == "default":
            kwargs.update(start=start, periods=2)
        elif shape == "forward":
            kwargs.update(start=start, periods=3, freq="2ns")
        elif shape == "backward":
            kwargs.update(end=end, periods=3, freq="2ns")
        elif shape == "bounded":
            kwargs.update(start=start, end=end, freq="2ns")
        elif shape == "interpolate":
            kwargs.update(start=start, end=end, periods=2)
        else:
            kwargs.update(start=start, periods=0)
        return module.interval_range(**kwargs)

    _assert_index(build(fp), build(pd))


@pytest.mark.parametrize("freq", ("D", "12h", "MS"))
def test_datetime_interval_range_uses_calendar_and_timezone_rules(freq):
    def build(module):
        return module.interval_range(
            start=module.Timestamp("2024-03-09", tz="America/New_York"),
            periods=3, freq=freq, closed="both",
        )

    _assert_index(build(fp), build(pd))


@pytest.mark.parametrize("offsets", ((1, 6), (6, 1)))
@pytest.mark.parametrize("zone", (None, "America/New_York"))
def test_date_range_interpolation_preserves_epoch_nanoseconds_both_directions(offsets, zone):
    def build(module):
        base = module.Timestamp("2024-01-01", tz=zone)
        start, end = [base + module.Timedelta(offset, unit="ns") for offset in offsets]
        return module.date_range(start=start, end=end, periods=3)

    actual, expected = build(fp), build(pd)
    assert str(actual.dtype) == str(expected.dtype)
    np.testing.assert_array_equal(actual.asi8, expected.asi8)


@pytest.mark.parametrize("periods", (7, 11))
@pytest.mark.parametrize("reverse", (False, True))
def test_temporal_range_long_spans_follow_relative_linspace_rounding(periods, reverse):
    def endpoints(module):
        left = module.Timestamp("2024-01-01") + module.Timedelta(1, unit="ns")
        right = module.Timestamp("2025-01-01") + module.Timedelta(7, unit="ns")
        return (right, left) if reverse else (left, right)

    actual = fp.date_range(*endpoints(fp), periods=periods)
    expected = pd.date_range(*endpoints(pd), periods=periods)
    np.testing.assert_array_equal(actual.asi8, expected.asi8)
    if not reverse:
        _assert_index(fp.interval_range(*endpoints(fp), periods=periods - 1),
                      pd.interval_range(*endpoints(pd), periods=periods - 1))
        span = pd.Timestamp("2025-01-01").value - pd.Timestamp("2024-01-01").value
        _assert_index(
            fp.interval_range(fp.Timedelta(1, unit="ns"), fp.Timedelta(span + 7, unit="ns"), periods=periods - 1),
            pd.interval_range(pd.Timedelta(1, unit="ns"), pd.Timedelta(span + 7, unit="ns"), periods=periods - 1),
        )


@pytest.mark.parametrize("kind", KINDS)
def test_temporal_constructor_rejects_one_sided_missing_and_reversed_endpoints(kind):
    for module in (fp, pd):
        left, right = _points(module, kind, (1, 3))
        with pytest.raises(ValueError):
            module.IntervalIndex.from_arrays([left], [module.NaT])
        with pytest.raises(ValueError):
            module.IntervalIndex.from_arrays([right], [left])
        with pytest.raises(ValueError):
            module.interval_range(start=left, periods=2, freq="-1ns")


@pytest.mark.parametrize("closed", CLOSED)
def test_numeric_intervals_remain_numeric(closed):
    _assert_index(
        fp.interval_range(start=0, end=10, periods=3, closed=closed),
        pd.interval_range(start=0, end=10, periods=3, closed=closed),
    )
    _assert_index(
        fp.IntervalIndex.from_breaks(np.array([0, 1, 3], dtype="int64"), closed=closed),
        pd.IntervalIndex.from_breaks(np.array([0, 1, 3], dtype="int64"), closed=closed),
    )


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("operation", ("loc", "reindex", "drop"))
def test_temporal_point_keys_reach_series_and_dataframe(kind, operation):
    def build(module):
        index = module.IntervalIndex.from_breaks(_points(module, kind), name="bins")
        series = module.Series([10, 20, 30], index=index, name="v")
        frame = module.DataFrame({"v": [10, 20, 30]}, index=index)
        return series, frame

    def targets(module):
        points = _points(module, kind, (1, 2, 8))
        constructor = module.TimedeltaIndex if kind == "timedelta" else module.DatetimeIndex
        return constructor(points)

    def assert_values(actual, expected):
        assert str(actual.dtype) == str(expected.dtype)
        assert [_endpoint(value) for value in actual.tolist()] == [
            _endpoint(value) for value in expected.tolist()
        ]

    actual, frame_actual = build(fp)
    expected, frame_expected = build(pd)
    point_actual = _points(fp, kind, (2,))[0]
    point_expected = _points(pd, kind, (2,))[0]
    if operation == "loc":
        assert actual.loc[point_actual] == expected.loc[point_expected] == 20
        assert frame_actual.loc[point_actual, "v"] == frame_expected.loc[point_expected, "v"]
        assert actual.loc[actual.index[1]] == expected.loc[expected.index[1]]
        assert_values(actual.loc[targets(fp)[:2]], expected.loc[targets(pd)[:2]])
        for series, point, module in ((actual, point_actual, fp), (expected, point_expected, pd)):
            with pytest.raises(KeyError):
                series.loc[int(point.value)]
            if kind == "aware":
                with pytest.raises(KeyError):
                    series.loc[module.Timestamp(point.value)]
        actual.loc[point_actual] = 99
        expected.loc[point_expected] = 99
        frame_actual.loc[point_actual, "v"] = 99
        frame_expected.loc[point_expected, "v"] = 99
        assert_values(actual, expected)
        assert_values(frame_actual["v"], frame_expected["v"])
    elif operation == "reindex":
        result_actual, result_expected = actual.reindex(targets(fp)), expected.reindex(targets(pd))
        assert_values(result_actual, result_expected)
        assert str(result_actual.index.dtype) == str(result_expected.index.dtype)
        np.testing.assert_array_equal(result_actual.index.asi8, result_expected.index.asi8)
        assert_values(frame_actual.reindex(index=targets(fp))["v"],
                      frame_expected.reindex(index=targets(pd))["v"])
    else:
        result_actual, result_expected = actual.drop(point_actual), expected.drop(point_expected)
        assert_values(result_actual, result_expected)
        _assert_index(result_actual.index, result_expected.index)
        assert_values(frame_actual.drop(index=point_actual)["v"],
                      frame_expected.drop(index=point_expected)["v"])
