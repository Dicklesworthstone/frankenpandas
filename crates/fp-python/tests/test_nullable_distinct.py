"""Computed NaN and masked NA remain distinct in nullable float statistics."""

import math

import numpy as np
import pandas as pd
import pytest

import frankenpandas as fp


SHAPES = {
    "mixed": [-1.0, None, -0.0, 4.0, -4.0, None, 0.0, 4.0, 9.0],
    "masked_first": [None, -1.0, None, 4.0, -4.0],
    "present_nan": [-1.0, -4.0, -9.0],
    "missing": [None, None],
    "empty": [],
    "finite": [4.0, 9.0, 4.0],
}


def source(module, dtype, shape):
    with np.errstate(all="ignore"):
        return np.sqrt(module.Series(SHAPES[shape], dtype=dtype, name="data"))


def assert_scalar(actual, expected):
    # NaN-aware equality alone conflates a computed NaN with an NA slot.
    if expected is pd.NA:
        assert actual is fp.NA
    elif isinstance(expected, (float, np.floating)) and math.isnan(expected):
        assert actual is not fp.NA
        assert isinstance(actual, (float, np.floating)) and math.isnan(actual)
    else:
        assert actual is not fp.NA
        assert actual == expected


def assert_counts(actual, expected):
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.name == expected.name
    assert actual.isna().tolist() == expected.isna().tolist()
    assert str(actual.index.dtype) == str(expected.index.dtype)
    assert actual.index.name == expected.index.name
    assert actual.index.isna().tolist() == expected.index.isna().tolist()
    assert len(actual) == len(expected)
    for got, want in zip(actual.tolist(), expected.tolist()):
        assert_scalar(got, want)
    for position, (got, want) in enumerate(zip(actual.index.tolist(), expected.index.tolist())):
        assert_scalar(got, want)
        assert_scalar(actual.index[position], want)
    for got, want in zip(actual.index, expected.index):
        assert_scalar(got, want)


@pytest.mark.parametrize("dtype", ["Float64", "Float32"])
@pytest.mark.parametrize("shape", SHAPES)
@pytest.mark.parametrize("entrypoint", ["series", "array", "module"])
def test_nullable_distinct_6f379_unique_keeps_mask_and_width(dtype, shape, entrypoint):
    def run(module):
        series = source(module, dtype, shape)
        if entrypoint == "module":
            return module.unique(series)
        if entrypoint == "array":
            return series.array.unique()
        return series.unique()

    actual, expected = run(fp), run(pd)
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.isna().tolist() == expected.isna().tolist()
    assert len(actual) == len(expected)
    for got, want in zip(actual, expected):
        assert_scalar(got, want)
        if want is not pd.NA and not math.isnan(want) and want == 0:
            assert np.signbit(got) == np.signbit(want)


@pytest.mark.parametrize("dtype", ["Float64", "Float32"])
@pytest.mark.parametrize("shape", SHAPES)
@pytest.mark.parametrize("dropna", [False, True])
def test_nullable_distinct_6f379_nunique_counts_present_nan(dtype, shape, dropna):
    assert source(fp, dtype, shape).nunique(dropna=dropna) == source(pd, dtype, shape).nunique(dropna=dropna)


@pytest.mark.parametrize("dtype", ["Float64", "Float32"])
@pytest.mark.parametrize("shape", SHAPES)
@pytest.mark.parametrize("normalize", [False, True])
@pytest.mark.parametrize("sort", [False, True])
@pytest.mark.parametrize("ascending", [False, True])
@pytest.mark.parametrize("dropna", [False, True])
def test_nullable_distinct_6f379_value_counts_preserves_buckets_and_order(
    dtype, shape, normalize, sort, ascending, dropna
):
    options = dict(normalize=normalize, sort=sort, ascending=ascending, dropna=dropna)
    actual = source(fp, dtype, shape).value_counts(**options)
    expected = source(pd, dtype, shape).value_counts(**options)
    assert_counts(actual, expected)


@pytest.mark.parametrize("dtype", ["Float64", "Float32"])
@pytest.mark.parametrize("dropna", [False, True])
def test_nullable_distinct_6f379_count_index_display_and_roundtrip(dtype, dropna):
    actual = source(fp, dtype, "mixed").value_counts(dropna=dropna)
    expected = source(pd, dtype, "mixed").value_counts(dropna=dropna)
    assert repr(actual.index) == repr(expected.index)
    actual_values = actual.index.to_series(index=list(range(len(actual))))
    expected_values = expected.index.to_series(index=list(range(len(expected))))
    assert str(actual_values.dtype) == str(expected_values.dtype)
    assert actual_values.isna().tolist() == expected_values.isna().tolist()
    for got, want in zip(actual_values, expected_values):
        assert_scalar(got, want)


@pytest.mark.parametrize("dtype", ["float64", "float32"])
@pytest.mark.parametrize("shape", ["mixed", "missing", "empty"])
@pytest.mark.parametrize("dropna", [False, True])
def test_nullable_distinct_6f379_plain_float_negative_controls(dtype, shape, dropna):
    actual, expected = source(fp, dtype, shape), source(pd, dtype, shape)
    assert actual.nunique(dropna=dropna) == expected.nunique(dropna=dropna)
    actual_unique, expected_unique = actual.unique(), expected.unique()
    assert str(actual_unique.dtype) == str(expected_unique.dtype)
    assert len(actual_unique) == len(expected_unique)
    for got, want in zip(actual_unique, expected_unique):
        assert_scalar(got, want)
    assert_counts(actual.value_counts(dropna=dropna), expected.value_counts(dropna=dropna))
