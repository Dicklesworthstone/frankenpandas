"""GroupBy row selection honors missing-value options and preserves row order."""

import math

import numpy as np
import pandas as pd
import pytest

import frankenpandas as fp


def _cell(value):
    if value is None:
        return ("none",)
    if value is pd.NA or value is fp.NA:
        return ("NA",)
    if value is pd.NaT or value is fp.NaT:
        return ("NaT",)
    if isinstance(value, tuple):
        return tuple(_cell(part) for part in value)
    if isinstance(value, (float, np.floating)) and math.isnan(value):
        return ("nan",)
    if type(value).__name__ in ("Timestamp", "Timedelta", "Period"):
        return (type(value).__name__, str(value))
    return value


def _assert_index(actual, expected):
    assert str(actual.dtype) == str(expected.dtype)
    assert list(actual.names) == list(expected.names)
    assert [_cell(value) for value in actual.tolist()] == [
        _cell(value) for value in expected.tolist()
    ]


def _assert_series(actual, expected):
    assert actual.name == expected.name
    assert str(actual.dtype) == str(expected.dtype)
    _assert_index(actual.index, expected.index)
    assert actual.isna().tolist() == expected.isna().tolist()
    assert [_cell(value) for value in actual.tolist()] == [
        _cell(value) for value in expected.tolist()
    ]
    if str(expected.dtype) == "category":
        assert actual.cat.categories.tolist() == expected.cat.categories.tolist()
        assert actual.cat.ordered == expected.cat.ordered


def _assert_same(actual, expected):
    if isinstance(expected, pd.Series):
        _assert_series(actual, expected)
        return
    assert actual.shape == expected.shape
    _assert_index(actual.index, expected.index)
    _assert_index(actual.columns, expected.columns)
    for position in range(expected.shape[1]):
        _assert_series(actual.iloc[:, position], expected.iloc[:, position])


def _grouped(module, kind, *, sort=True, dropna=True, repeated_index=False):
    index = [7, 3, 7, 1, 2, 9, 1] if repeated_index else [7, 3, 8, 1, 2, 9, 0]
    frame = module.DataFrame(
        {
            "key": ["b", "a", "b", None, "a", "b", "c"],
            "x": [None, 2.0, 3.0, 4.0, None, 5.0, None],
            "y": [10.0, None, 30.0, 40.0, None, None, None],
        },
        index=module.Index(index, name="row"),
    )
    if kind == "external":
        return frame[["y", "x"]].groupby(frame["key"], sort=sort, dropna=dropna)
    group = frame.groupby("key", sort=sort, dropna=dropna)
    if kind == "selected":
        return group[["y", "x"]]
    if kind == "series":
        return group["x"]
    return group


@pytest.mark.parametrize("kind", ["frame", "selected", "external", "series"])
@pytest.mark.parametrize("how", ["any", "all"])
@pytest.mark.parametrize("n", [0, 1, -1, -2, 99, -99])
@pytest.mark.parametrize("sort", [False, True])
@pytest.mark.parametrize("dropna", [False, True])
def test_groupby_nth_dropna_selects_after_removing_missing_rows(kind, how, n, sort, dropna):
    actual = _grouped(fp, kind, sort=sort, dropna=dropna).nth(n, dropna=how)
    expected = _grouped(pd, kind, sort=sort, dropna=dropna).nth(n, dropna=how)
    _assert_same(actual, expected)


@pytest.mark.parametrize("kind", ["frame", "selected", "external", "series"])
@pytest.mark.parametrize("n", [0, -1, [0, -1, 0]])
def test_groupby_nth_default_keeps_existing_selection_and_original_order(kind, n):
    actual = _grouped(fp, kind).nth(n)
    expected = _grouped(pd, kind).nth(n)
    _assert_same(actual, expected)


@pytest.mark.parametrize("kind", ["frame", "series"])
@pytest.mark.parametrize(
    "n,how",
    [
        (0, "invalid"),
        ([0, 1], "any"),
        ([0, 1], "all"),
        ([0, 1], "invalid"),
        (slice(None), "any"),
        (True, "any"),
        (np.bool_(False), "all"),
        (1.0, "any"),
    ],
)
def test_groupby_nth_rejects_invalid_missing_value_requests(kind, n, how):
    with pytest.raises(ValueError) as expected:
        _grouped(pd, kind).nth(n, dropna=how)
    with pytest.raises(ValueError) as actual:
        _grouped(fp, kind).nth(n, dropna=how)
    assert str(actual.value) == str(expected.value)


@pytest.mark.parametrize("kind", ["frame", "series"])
@pytest.mark.parametrize("values", [[None, 1, 2], [1, None, 2], [1, 2, None], [None, None, 2]])
def test_groupby_nth_repeated_index_missing_rows_match_pandas(kind, values):
    def run(module):
        frame = module.DataFrame(
            {"key": ["x", "x", "y"], "value": values},
            index=module.Index(["a", "a", "b"], name="row"),
        )
        group = frame.groupby("key")
        if kind == "series":
            group = group["value"]
        return group.nth(0, dropna="any")

    try:
        expected = run(pd)
    except ValueError as error:
        with pytest.raises(ValueError, match=str(error)):
            run(fp)
    else:
        _assert_same(run(fp), expected)


@pytest.mark.parametrize("dtype", ["Int64", "boolean", "string", "category", "datetime64[ns]", "timedelta64[ns]"])
@pytest.mark.parametrize("how", ["any", "all"])
@pytest.mark.parametrize("kind", ["selected", "series"])
def test_groupby_nth_retains_extension_and_temporal_dtypes(dtype, how, kind):
    def run(module):
        values = {
            "Int64": [None, 2, 3, None],
            "boolean": [None, True, False, None],
            "string": [None, "x", "y", None],
            "category": [None, "x", "y", None],
            "datetime64[ns]": [None, "2024-01-02", "2024-01-03", None],
            "timedelta64[ns]": [None, 2, 3, None],
        }[dtype]
        source = module.Series(values, dtype=dtype, name="value")
        frame = module.DataFrame({"key": ["a", "b", "a", "c"], "value": source})
        group = frame.groupby("key")
        group = group[["value"]] if kind == "selected" else group["value"]
        return group.nth(0, dropna=how)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("dtype", ["Float32", "Float64"])
@pytest.mark.parametrize("how", ["any", "all"])
def test_groupby_nth_present_nan_is_not_a_masked_na(dtype, how):
    def run(module):
        with np.errstate(all="ignore"):
            source = np.sqrt(module.Series([None, -1.0, 4.0, None, 9.0], dtype=dtype, name="value"))
        return source.groupby(["a", "a", "a", "b", "b"]).nth(0, dropna=how)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("kind", ["frame", "series"])
@pytest.mark.parametrize("how", ["any", "all"])
def test_groupby_nth_accepts_sparse_missing_value_masks(kind, how):
    def run(module):
        source = module.Series(
            [0, 1, None, 2],
            dtype=module.SparseDtype("float64", fill_value=0),
            name="value",
        )
        if kind == "frame":
            source = module.DataFrame({"value": source})
        return source.groupby(["a", "a", "b", "b"]).nth(0, dropna=how)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("how", ["any", "all"])
@pytest.mark.parametrize("zero_columns", [False, True])
def test_groupby_nth_empty_results_keep_axes_and_dtypes(how, zero_columns):
    def run(module):
        if zero_columns:
            return module.DataFrame(index=module.Index([0, 1, 2], name="row")).groupby([1, 1, 2]).nth(0, dropna=how)
        frame = module.DataFrame({
            "key": module.Series([], dtype="string"),
            "value": module.Series([], dtype="Int64"),
        })
        return frame.groupby("key").nth(0, dropna=how)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("kind", ["frame", "selected", "external", "series"])
@pytest.mark.parametrize("decision", ["some", "all", "none", "missing"])
@pytest.mark.parametrize("filter_dropna", [False, True, None])
@pytest.mark.parametrize("group_dropna", [False, True])
def test_groupby_filter_keeps_rejected_rows_as_missing_when_requested(
    kind, decision, filter_dropna, group_dropna
):
    def verdict(group):
        if decision == "some":
            return len(group) > 1
        if decision == "missing":
            return np.nan
        return decision == "all"

    actual = _grouped(fp, kind, dropna=group_dropna, repeated_index=True).filter(verdict, dropna=filter_dropna)
    expected = _grouped(pd, kind, dropna=group_dropna, repeated_index=True).filter(verdict, dropna=filter_dropna)
    _assert_same(actual, expected)


@pytest.mark.parametrize("dtype", ["int32", "float32", "bool", "Int64", "boolean", "string", "category", "datetime64[ns]", "timedelta64[ns]"])
@pytest.mark.parametrize("kind", ["frame", "series"])
def test_groupby_filter_missing_rows_preserve_supported_column_dtypes(dtype, kind):
    def run(module):
        values = {
            "int32": [1, 2, 3, 4],
            "float32": [1.0, 2.0, 3.0, 4.0],
            "bool": [True, False, True, False],
            "Int64": [1, None, 3, 4],
            "boolean": [True, None, False, True],
            "string": ["x", None, "z", "w"],
            "category": ["x", None, "z", "w"],
            "datetime64[ns]": ["2024-01-01", None, "2024-01-03", "2024-01-04"],
            "timedelta64[ns]": [1, None, 3, 4],
        }[dtype]
        source = module.Series(values, dtype=dtype, name="value")
        if kind == "series":
            group = source.groupby(["a", "b", "a", None])
        else:
            group = module.DataFrame({"value": source}).groupby(["a", "b", "a", None])
        return group.filter(lambda value: len(value) > 1, dropna=False)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("dtype", ["Float32", "Float64"])
def test_groupby_filter_retains_present_nan_in_kept_nullable_rows(dtype):
    def run(module):
        with np.errstate(all="ignore"):
            source = np.sqrt(module.Series([-1.0, None, 4.0, -4.0], dtype=dtype, name="value"))
        return source.groupby(["a", "b", "a", "c"]).filter(lambda value: len(value) > 1, dropna=False)

    _assert_same(run(fp), run(pd))


@pytest.mark.parametrize("kind", ["frame", "series"])
@pytest.mark.parametrize("observed", [False, True])
def test_groupby_filter_observes_empty_categories_and_group_names(kind, observed):
    def run(module):
        frame = module.DataFrame({
            "key": module.Series(module.Categorical(["a", "a"], categories=["b", "a", "c"], ordered=True)),
            "value": [1, 2],
        })
        group = frame.groupby("key", observed=observed, sort=True)
        if kind == "series":
            group = group["value"]
        seen = []

        def verdict(part):
            seen.append((_cell(part.name), len(part)))
            return len(part) > 0

        result = group.filter(verdict, dropna=False)
        return result, seen

    actual, seen_actual = run(fp)
    expected, seen_expected = run(pd)
    _assert_same(actual, expected)
    assert seen_actual == seen_expected


@pytest.mark.parametrize("kind", ["frame", "series"])
def test_groupby_filter_empty_source_is_not_widened(kind):
    def run(module):
        frame = module.DataFrame({
            "key": module.Series([], dtype="string"),
            "value": module.Series([], dtype="Int64"),
        })
        group = frame.groupby("key")
        if kind == "series":
            group = group["value"]
        return group.filter(lambda _: False, dropna=False)

    _assert_same(run(fp), run(pd))


def test_groupby_filter_preserves_multiindex_and_repeated_columns():
    def run(module):
        index = module.MultiIndex.from_tuples(
            [("a", 1), ("b", 2), ("a", 1), ("c", 3)],
            names=["letter", "number"],
        )
        frame = module.DataFrame(
            [[1, 10], [2, 20], [3, 30], [4, 40]],
            columns=["value", "value"],
            index=index,
        )
        return frame.groupby(["keep", "drop", "keep", "drop2"]).filter(
            lambda part: len(part) > 1, dropna=False
        )

    _assert_same(run(fp), run(pd))
