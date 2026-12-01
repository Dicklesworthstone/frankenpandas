"""Declared MultiIndex catalogs are observable, including unused labels."""

import numpy as np
import pandas as pd
import pytest

import frankenpandas as fpd


def assert_multiindex(actual, expected):
    assert actual.nlevels == expected.nlevels
    assert actual.shape == expected.shape
    assert list(actual.names) == list(expected.names)
    assert actual.levshape == expected.levshape
    np.testing.assert_equal(actual.tolist(), expected.tolist())
    for got, want in zip(actual.levels, expected.levels):
        np.testing.assert_equal(got.tolist(), want.tolist())
        assert str(got.dtype) == str(want.dtype)
        assert got.name == want.name
    for got, want in zip(actual.codes, expected.codes):
        np.testing.assert_array_equal(got, want)
        assert got.dtype == want.dtype
        assert not got.flags.writeable


def _reindex_axes(mod):
    return mod.MultiIndex.from_tuples(
        [("b", 2), ("a", 1), ("a", 2), ("b", 1)], names=["group", "item"]
    )


@pytest.mark.parametrize("axis", ["index", "columns", "both"])
@pytest.mark.parametrize("level,target", [("item", [2, 1, 9]), (0, ["a", "unused"]), (1, [])])
def test_frame_reindex_multiindex_level(axis, level, target):
    def run(mod):
        source = _reindex_axes(mod)
        frame = mod.DataFrame(np.arange(16).reshape(4, 4), index=source, columns=source)
        if axis == "both":
            return frame.reindex(index=target, columns=target, level=level)
        return frame.reindex(target, axis=axis, level=level)

    actual, expected = run(fpd), run(pd)
    assert_multiindex(actual.index, expected.index)
    assert_multiindex(actual.columns, expected.columns)
    np.testing.assert_array_equal(actual.to_numpy(), expected.to_numpy())


@pytest.mark.parametrize("dtype", ["int8", "Int16", "object", "string"])
def test_series_reindex_multiindex_level_preserves_catalogs_and_values(dtype):
    def run(mod):
        series = mod.Series([10, 20, 30, 40], index=_reindex_axes(mod), name="sample", dtype=dtype)
        return series.reindex([2, 1, 9], level="item")

    actual, expected = run(fpd), run(pd)
    assert_multiindex(actual.index, expected.index)
    assert actual.name == expected.name
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.tolist() == expected.tolist()


@pytest.mark.parametrize("multi_axis", ["index", "columns"])
@pytest.mark.parametrize("flat_target", [["z", "gap"], [], ["x", "y", "z", "t"]])
def test_level_reindex_mixed_axes(multi_axis, flat_target):
    flat_axis = "columns" if multi_axis == "index" else "index"

    def run(mod):
        axes = {
            multi_axis: _reindex_axes(mod),
            flat_axis: mod.Index(["x", "y", "z", "t"], name="flat"),
        }
        frame = mod.DataFrame(np.arange(16).reshape(4, 4), **axes)
        targets = {multi_axis: ["a", "unused"], flat_axis: flat_target}
        return frame.reindex(**targets, level="group")

    actual, expected = run(fpd), run(pd)
    assert_multiindex(getattr(actual, multi_axis), getattr(expected, multi_axis))
    actual_flat, expected_flat = getattr(actual, flat_axis), getattr(expected, flat_axis)
    assert actual_flat.tolist() == expected_flat.tolist()
    assert actual_flat.name == expected_flat.name
    assert str(actual_flat.dtype) == str(expected_flat.dtype)
    np.testing.assert_array_equal(actual.to_numpy(), expected.to_numpy())


def test_level_reindex_flat_columns_to_multiindex_target():
    frame = fpd.DataFrame([[1, 2]], columns=["a", "b"])
    with pytest.raises(NotImplementedError, match="flat columns onto a MultiIndex"):
        frame.reindex(columns=_reindex_axes(fpd), level="group")


@pytest.mark.parametrize("axis", ["index", "columns"])
def test_level_reindex_duplicate_frame_axis(axis):
    def run(mod, target):
        source = mod.MultiIndex.from_tuples([("a", 1), ("a", 1)])
        frame = mod.DataFrame([[1, 2], [3, 4]], index=source, columns=source)
        return frame.reindex(target, axis=axis, level=0)

    for mod in (fpd, pd):
        with pytest.raises(ValueError, match="duplicate labels"):
            run(mod, ["a"])
    actual, expected = run(fpd, ["absent"]), run(pd, ["absent"])
    assert actual.shape == expected.shape
    assert_multiindex(getattr(actual, axis), getattr(expected, axis))


@pytest.mark.parametrize("codes", [[[], []], [[1, 2, 1], [1, 2, 2]]])
@pytest.mark.parametrize("names", [None, ["r", "c"], [0, ("column", 1)]])
def test_declared_catalogs_survive_constructor_and_series_index(codes, names):
    levels = [["z", "b", "a", "unused"], [4, 2, 1]]
    actual = fpd.MultiIndex(levels=levels, codes=codes, names=names)
    expected = pd.MultiIndex(levels=levels, codes=codes, names=names)
    assert_multiindex(actual, expected)
    values = np.arange(len(expected))
    assert_multiindex(
        fpd.Series(values, index=actual).index,
        pd.Series(values, index=expected).index,
    )


@pytest.mark.parametrize(
    "levels,codes",
    [
        ([["b", "a", "unused"], [2, 1]], [[0, -1, 1], [-1, 1, 0]]),
        ([[], []], [[-1], [-1]]),
        ([["b", "a"]], [[1.9, 0.0]]),
        ([["b", "a"]], [["1", "0"]]),
        ([np.array([3, 1, 2], dtype="int16")], [[1, 0]]),
        ([np.array([1.5, 0.5], dtype="float32")], [[1, 0]]),
    ],
)
def test_declared_codes_missing_values_and_numeric_widths(levels, codes):
    assert_multiindex(
        fpd.MultiIndex(levels=levels, codes=codes),
        pd.MultiIndex(levels=levels, codes=codes),
    )


def test_declared_constructor_name_alias_and_object_dtype():
    def build(mod):
        level = mod.Index(["z", "a", "unused"], name="old")
        return mod.MultiIndex(levels=[level], codes=[[1, 0]], name=["new"], dtype=object)

    assert_multiindex(build(fpd), build(pd))


@pytest.mark.parametrize(
    "dtype",
    ["int64", "float64", "bool", "datetime64[ns]", "timedelta64[ns]", "int8", "float32", "object"],
)
def test_empty_declared_catalog_preserves_its_dtype(dtype):
    def build(mod):
        level = mod.Index([], dtype=dtype)
        return mod.MultiIndex(levels=[level], codes=[[]], names=["typed"])

    actual, expected = build(fpd), build(pd)
    assert_multiindex(actual, expected)
    assert_multiindex(actual[:0], expected[:0])
    assert_multiindex(
        fpd.Series([], index=actual, dtype="float64").index,
        pd.Series([], index=expected, dtype="float64").index,
    )


def test_numeric_labels_keep_an_explicit_object_catalog():
    def build(mod):
        level = mod.Index([1, 2], dtype="object")
        return mod.MultiIndex(levels=[level], codes=[[1, 0]], names=["objects"])

    actual, expected = build(fpd), build(pd)
    assert_multiindex(actual, expected)
    assert_multiindex(actual[:0], expected[:0])


def test_declared_constructor_copy_owns_input_catalogs_and_codes():
    levels, codes = [["z", "a", "unused"]], [[1, 0]]
    actual = fpd.MultiIndex(levels=levels, codes=codes, copy=True)
    expected = pd.MultiIndex(levels=levels, codes=codes, copy=True)
    levels[0][0] = "changed"
    codes[0][0] = 0
    assert_multiindex(actual, expected)


@pytest.mark.parametrize(
    "kwargs",
    [
        {"levels": [], "codes": []},
        {"levels": [["a"]], "codes": [[], []]},
        {"levels": [["a"], [1]], "codes": [[0], []]},
        {"levels": [["a"]], "codes": [[-2]]},
        {"levels": [["a"]], "codes": [[1]]},
        {"levels": [["a", "a"]], "codes": [[0]]},
        {"levels": [[True, 1]], "codes": [[0]]},
        {"levels": [np.array([[1, 2]])], "codes": [[0]]},
        {"levels": [[1]], "codes": [[0]], "names": []},
        {"levels": [[1]], "codes": [[0]], "names": "row"},
    ],
)
def test_declared_constructor_rejects_invalid_structure(kwargs):
    for mod in (pd, fpd):
        with pytest.raises(ValueError):
            mod.MultiIndex(**kwargs)


@pytest.mark.parametrize("kwargs", [{}, {"levels": [[1]]}, {"codes": [[0]]}])
def test_declared_constructor_requires_levels_and_codes(kwargs):
    for mod in (pd, fpd):
        with pytest.raises(TypeError):
            mod.MultiIndex(**kwargs)


def test_declared_constructor_rejects_multidimensional_codes():
    with pytest.raises(ValueError, match="one-dimensional"):
        fpd.MultiIndex(levels=[[1]], codes=[np.array([[0]])])


@pytest.mark.parametrize("option", [{"sortorder": 0}, {"verify_integrity": False}])
def test_declared_constructor_refuses_unimplemented_options(option):
    with pytest.raises(NotImplementedError):
        fpd.MultiIndex(levels=[[1]], codes=[[0]], **option)


def test_declared_constructor_refuses_missing_catalog_labels_explicitly():
    with pytest.raises(NotImplementedError):
        fpd.MultiIndex(levels=[[None, "a"]], codes=[[1]])


@pytest.mark.parametrize("target, level", [
    (["a", "z", "unused"], "label"),
    (["z", "new", "a"], -1),
    ([2.0, 1.0, 8.5], "number"),
    (np.array([2, 1, 4], dtype="int32"), 0),
    ([], 0),
    (np.array([], dtype="float64"), 0),
])
def test_reindex_level_indexer_and_catalogs(target, level):
    def run(mod):
        index = mod.MultiIndex(
            levels=[np.array([2, 1, 3], dtype="int16"), ["z", "a", "old"]],
            codes=[[1, 0, 1, 0, 0], [0, 1, 1, 0, 1]],
            names=["number", "label"],
        )
        return index.reindex(target, level=level)

    actual, rows = run(fpd)
    expected, expected_rows = run(pd)
    assert_multiindex(actual, expected)
    assert isinstance(rows, np.ndarray)
    np.testing.assert_array_equal(rows, expected_rows, strict=True)


@pytest.mark.parametrize("dtype", ["object", "float32", "int32"])
def test_reindex_level_named_empty_index_keeps_target_dtype(dtype):
    def run(mod):
        index = mod.MultiIndex.from_product([[1, 2], ["x"]], names=["n", "letter"])
        return index.reindex(mod.Index([], dtype=dtype, name="ignored"), level="n")

    actual, rows = run(fpd)
    expected, expected_rows = run(pd)
    assert_multiindex(actual, expected)
    np.testing.assert_array_equal(rows, expected_rows, strict=True)


def test_reindex_level_errors_match_pandas():
    for mod in (pd, fpd):
        index = mod.MultiIndex.from_product([[1, 2], ["a"]], names=["key", "key"])
        with pytest.raises(ValueError, match="occurs multiple times"):
            index.reindex([1], level="key")
        with pytest.raises(NotImplementedError, match="non-unique index"):
            index.reindex([1, 1], level=0)
        with pytest.raises(TypeError, match="ambiguous"):
            index.reindex(index, level=0)
        with pytest.raises(TypeError, match="Fill method"):
            index.reindex([1], level=0, method="pad")


def test_reindex_level_refuses_ambiguous_boolean_numeric_matches():
    index = fpd.MultiIndex.from_product([[0, 1], ["x"]])
    with pytest.raises(NotImplementedError, match="boolean and numeric"):
        index.reindex([True], level=0)


@pytest.mark.parametrize("labels", [[1, 2], [2, 1]])
def test_reindex_identical_numeric_catalog_dtype(labels):
    def run(mod):
        index = mod.MultiIndex(levels=[labels], codes=[[1, 0]])
        return index.reindex([float(i) for i in labels], level=0)

    actual, rows = run(fpd)
    expected, expected_rows = run(pd)
    assert_multiindex(actual, expected)
    np.testing.assert_array_equal(rows, expected_rows, strict=True)


@pytest.mark.parametrize("unsigned,signed,target", [
    ("uint32", "int8", [3, 1]),
    ("uint8", "int16", [255, 0, 4]),
    ("uint8", "int16", [256, 4]),
    ("uint16", "int64", [65537, 4]),
    ("uint32", "int64", [2**32 + 1, 4]),
    ("uint8", "int8", [-1, 4]),
    ("uint32", "int64", [-1, 4, 2**32]),
    ("uint64", "int8", [-1, 4]),
    ("uint64", "int64", [2**63 - 1, 4]),
])
def test_reindex_unsigned_catalog_signed_target(unsigned, signed, target):
    def run(mod):
        idx = mod.MultiIndex(levels=[mod.Index([4, 0, 3, 1], dtype=unsigned), ["x"]],
                             codes=[[2, 0, 1, 3, 0], [0] * 5])
        return idx.reindex(mod.Index(target, dtype=signed), level=0)

    actual, rows = run(fpd)
    expected, expected_rows = run(pd)
    assert_multiindex(actual, expected)
    np.testing.assert_array_equal(rows, expected_rows, strict=True)


def test_reindex_refuses_duplicate_catalog_from_unsigned_wrap():
    index = fpd.MultiIndex.from_product([fpd.Index([0, 1], dtype="uint8"), ["x"]])
    with pytest.raises(NotImplementedError, match="collide after unsigned conversion"):
        index.reindex([256, 0], level=0)
