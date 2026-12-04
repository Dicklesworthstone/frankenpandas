"""Temporal cut/qcut preserve interval identity, nanoseconds, masks and zones."""

import numpy as np
import pandas as pd
import pytest

import frankenpandas as fp


def temporal_values(module, kind, missing=True):
    if kind == "timedelta":
        result = module.to_timedelta([0, 1, 2, 3, 4], unit="D")
    else:
        result = module.date_range(
            "2024-03-08", periods=5, tz="America/New_York" if kind == "zoned" else None
        )
    if missing:
        result = result.insert(2, module.NaT)
    return result


def endpoint(value):
    return type(value).__name__, value.value, str(getattr(value, "tz", None))


def interval(value):
    if isinstance(value, (float, np.floating)) and np.isnan(value):
        return None
    return endpoint(value.left), endpoint(value.right), value.closed


def assert_bins(actual, expected):
    assert type(actual).__name__ == type(expected).__name__
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.name == expected.name
    np.testing.assert_array_equal(actual.asi8, expected.asi8)


def assert_binned(actual, expected):
    assert type(actual).__name__ == type(expected).__name__
    assert str(actual.dtype) == str(expected.dtype)
    if isinstance(expected, pd.Series):
        assert actual.name == expected.name
        assert actual.index.tolist() == expected.index.tolist()
        actual, expected = actual.array, expected.array
    assert str(actual.categories.dtype) == str(expected.categories.dtype)
    assert actual.ordered == expected.ordered
    np.testing.assert_array_equal(actual.codes, expected.codes)
    assert [interval(value) for value in actual.categories] == [
        interval(value) for value in expected.categories
    ]
    assert [interval(value) for value in actual] == [interval(value) for value in expected]


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("container", ["index", "series", "array"])
@pytest.mark.parametrize("right", [False, True])
@pytest.mark.parametrize("include_lowest", [False, True])
def test_temporal_cut_generated_edges(kind, container, right, include_lowest):
    def run(module):
        values = temporal_values(module, kind)
        if container == "series":
            values = module.Series(values, index=list("abcdef"), name="when")
        elif container == "array":
            values = values.to_numpy()
        return module.cut(values, 3, right=right, include_lowest=include_lowest, retbins=True)

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("right", [False, True])
@pytest.mark.parametrize("include_lowest", [False, True])
def test_temporal_cut_explicit_edges(kind, right, include_lowest):
    def run(module):
        values = temporal_values(module, kind)
        edges = temporal_values(module, kind, missing=False)[::2]
        return module.cut(values, edges, right=right, include_lowest=include_lowest, retbins=True)

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("value", [0, -1, 2**60])
def test_temporal_cut_constant_values_use_domain_specific_rounding(kind, value):
    dtype = "datetime64[ns]" if kind == "datetime" else "timedelta64[ns]"
    values = np.full(4, value, dtype="int64").view(dtype)
    actual = fp.cut(values, 3, retbins=True)
    expected = pd.cut(values, 3, retbins=True)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("count", [6, 10])
def test_temporal_cut_long_spans_follow_pandas_endpoint_rounding(kind, count):
    low = pd.Timestamp("2024-01-01").value + 1
    high = pd.Timestamp("2025-01-01").value + 7
    dtype = "datetime64[ns]" if kind == "datetime" else "timedelta64[ns]"
    values = np.array([low, low + 1, (low + high) // 2, high], dtype="int64").view(dtype)
    actual = fp.cut(values, count, retbins=True)
    expected = pd.cut(values, count, retbins=True)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("empty", [False, True])
@pytest.mark.parametrize("duplicates", ["raise", "drop"])
def test_temporal_qcut_all_missing_matches_pandas_error(kind, empty, duplicates):
    dtype = "datetime64[ns]" if kind == "datetime" else "timedelta64[ns]"
    values = np.array([] if empty else [np.iinfo("int64").min] * 3, dtype="int64").view(dtype)
    with pytest.raises(Exception) as expected:
        pd.qcut(values, 2, duplicates=duplicates)
    with pytest.raises(type(expected.value)):
        fp.qcut(values, 2, duplicates=duplicates)


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("right", [False, True])
def test_temporal_cut_nanosecond_boundaries_do_not_round_to_float(kind, right):
    def run(module):
        start = module.Timestamp("2024-01-01").value if kind == "datetime" else 2**60
        dtype = "datetime64[ns]" if kind == "datetime" else "timedelta64[ns]"
        values = np.array([start + offset for offset in (0, 1, 2, 3, 4, 5)], dtype="int64").view(dtype)
        edges = np.array([start, start + 2, start + 4], dtype="int64").view(dtype)
        return module.cut(values, edges, right=right, include_lowest=True, retbins=True)

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("labels", [False, ["early", "late"]])
def test_temporal_cut_custom_labels_and_codes(kind, labels):
    def run(module):
        return module.cut(temporal_values(module, kind), 2, labels=labels, retbins=True)

    actual, expected = run(fp), run(pd)
    assert_bins(actual[1], expected[1])
    if labels is False:
        np.testing.assert_array_equal(actual[0], expected[0])
    else:
        assert actual[0].categories.tolist() == expected[0].categories.tolist()
        assert actual[0].ordered == expected[0].ordered
        np.testing.assert_array_equal(actual[0].codes, expected[0].codes)


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("explicit", [False, True])
@pytest.mark.parametrize("series", [False, True])
@pytest.mark.parametrize("labels", [["z", "a", "z"], ["same"] * 3, ["z", "a", "m"]])
def test_temporal_cut_unordered_labels_merge_bins(kind, explicit, series, labels):
    def run(module):
        values = temporal_values(module, kind)
        bins = (
            temporal_values(module, kind, missing=False).take([0, 1, 3, 4])
            if explicit
            else 3
        )
        if series:
            values = module.Series(values, index=list("abcdef"), name="when")
        return module.cut(values, bins, labels=labels, ordered=False, retbins=True)

    (actual, actual_bins), (expected, expected_bins) = run(fp), run(pd)
    assert_bins(actual_bins, expected_bins)
    assert type(actual).__name__ == type(expected).__name__
    if series:
        assert actual.name == expected.name
        assert actual.index.tolist() == expected.index.tolist()
        actual, expected = actual.array, expected.array
    assert actual.categories.tolist() == expected.categories.tolist()
    assert actual.ordered is False
    np.testing.assert_array_equal(actual.codes, expected.codes)
    assert [None if pd.isna(value) else value for value in actual] == [
        None if pd.isna(value) else value for value in expected
    ]


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("method", ["cut", "qcut"])
def test_temporal_ordered_bins_reject_duplicate_labels(kind, method):
    for module in (pd, fp):
        with pytest.raises(ValueError, match="unique"):
            getattr(module, method)(
                temporal_values(module, kind), 2, labels=["same", "same"]
            )


@pytest.mark.parametrize("kind", ["datetime", "timedelta", "zoned"])
@pytest.mark.parametrize("q", [2, 4, [0.0, 0.25, 0.75, 1.0]])
def test_temporal_qcut_quantiles(kind, q):
    def run(module):
        return module.qcut(temporal_values(module, kind), q, retbins=True)

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("duplicates", ["raise", "drop"])
def test_temporal_cut_duplicate_edges(kind, duplicates):
    def run(module):
        values = temporal_values(module, kind, missing=False)
        edges = [values[0], values[2], values[2], values[4]]
        return module.cut(values, edges, duplicates=duplicates, retbins=True)

    if duplicates == "raise":
        for module in (pd, fp):
            with pytest.raises(ValueError, match="unique"):
                run(module)
    else:
        actual, expected = run(fp), run(pd)
        assert_binned(actual[0], expected[0])
        assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
@pytest.mark.parametrize("shape", ["empty", "all_missing", "constant"])
def test_temporal_cut_explicit_edges_preserve_empty_and_missing(kind, shape):
    def run(module):
        source = temporal_values(module, kind, missing=False)
        values = source[:0] if shape == "empty" else source.take([1, 1, 1])
        if shape == "all_missing":
            values = module.Series([module.NaT] * 3, dtype=str(source.dtype))
        return module.cut(values, source[::2], retbins=True)

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert_bins(actual[1], expected[1])


@pytest.mark.parametrize("kind", ["datetime", "timedelta"])
def test_temporal_cut_interval_bins_and_grouping(kind):
    def run(module):
        values = temporal_values(module, kind, missing=False)
        bins = module.IntervalIndex.from_breaks(values[::2])
        result = module.cut(values, bins)
        grouped = module.Series([1, 2, 3, 4, 5]).groupby(result, observed=False).sum()
        return result, grouped

    actual, expected = run(fp), run(pd)
    assert_binned(actual[0], expected[0])
    assert actual[1].tolist() == expected[1].tolist()
    assert [interval(value) for value in actual[1].index] == [interval(value) for value in expected[1].index]


@pytest.mark.parametrize("aware_values", [False, True])
def test_temporal_cut_rejects_timezone_awareness_mismatch(aware_values):
    for module in (pd, fp):
        values = module.date_range("2024", periods=3, tz="UTC" if aware_values else None)
        bins = module.date_range("2024", periods=3, tz=None if aware_values else "UTC")
        with pytest.raises(ValueError, match="timezone"):
            module.cut(values, bins)
