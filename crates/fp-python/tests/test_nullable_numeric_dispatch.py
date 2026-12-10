"""Scalar numeric dispatch preserves pandas' dtype, NA mask and power rules.

The array made by broadcasting a scalar is not always an equivalent operand:
NaN is a present scalar of a masked array, and numpy specializes scalar powers.
Regression coverage for br-frankenpandas-k1hwi and br-frankenpandas-hi8dj.
"""

from __future__ import annotations

import operator
import warnings

import numpy as np
import pytest

pd = pytest.importorskip("pandas")
fpd = pytest.importorskip("frankenpandas")


ARITHMETIC = {
    "add": operator.add,
    "sub": operator.sub,
    "mul": operator.mul,
    "truediv": operator.truediv,
    "floordiv": operator.floordiv,
    "mod": operator.mod,
    "pow": operator.pow,
}

COMPARISONS = {
    "eq": operator.eq,
    "ne": operator.ne,
    "lt": operator.lt,
    "le": operator.le,
    "gt": operator.gt,
    "ge": operator.ge,
}


def _assert_same(actual, expected):
    assert str(actual.dtype) == str(expected.dtype)
    assert actual.name == expected.name
    assert actual.index.tolist() == expected.index.tolist()
    assert actual.isna().tolist() == expected.isna().tolist()
    assert actual.count() == expected.count()
    left = actual.to_numpy(dtype="float64", na_value=np.nan)
    right = expected.to_numpy(dtype="float64", na_value=np.nan)
    np.testing.assert_array_equal(np.isnan(left), np.isnan(right))
    present = ~np.isnan(right)
    # Exact values, including signed zero. NaN payload bits are immaterial;
    # isna() above distinguishes a present NaN from an extension-array NA.
    np.testing.assert_array_equal(left[present].view(np.uint64), right[present].view(np.uint64))


def _source(module, dtype, shape="mixed"):
    if shape == "empty":
        values = []
    elif shape == "all_na":
        values = [None, None]
    elif dtype == "boolean":
        values = [True, None, False]
    else:
        values = [1, None, 0]
    return module.Series(values, dtype=dtype, name="values", index=[f"r{i}" for i in range(len(values))])


@pytest.mark.parametrize("dtype", ["boolean", "Int8", "Int32", "Int64", "UInt8", "Float32", "Float64"])
@pytest.mark.parametrize("operation", ARITHMETIC)
@pytest.mark.parametrize("reflected", [False, True])
@pytest.mark.parametrize("shape", ["mixed", "empty", "all_na"])
def test_nan_scalar_keeps_present_rows_and_only_input_na_is_masked(dtype, operation, reflected, shape):
    def run(module):
        values = _source(module, dtype, shape)
        op = ARITHMETIC[operation]
        with np.errstate(all="ignore"):
            return op(np.nan, values) if reflected else op(values, np.nan)

    _assert_same(run(fpd), run(pd))


@pytest.mark.parametrize("dtype", ["boolean", "Int64", "Float64"])
@pytest.mark.parametrize("operation", COMPARISONS)
@pytest.mark.parametrize("scalar_kind", ["nan", "na", "pandas_na", "finite"])
def test_nullable_scalar_comparison_distinguishes_nan_from_na(dtype, operation, scalar_kind):
    def run(module):
        value = {"nan": np.nan, "na": module.NA, "pandas_na": pd.NA, "finite": 0.5}[scalar_kind]
        return COMPARISONS[operation](_source(module, dtype), value)

    _assert_same(run(fpd), run(pd))


@pytest.mark.parametrize("dtype", ["boolean", "Int8", "Int64", "Float64"])
@pytest.mark.parametrize("operation", ARITHMETIC)
@pytest.mark.parametrize("reflected", [False, True])
@pytest.mark.parametrize("scalar", [0.0, 0.5, 2.0, np.inf, -np.inf])
def test_numeric_scalars_preserve_dtype_mask_and_zero_division(dtype, operation, reflected, scalar):
    def run(module):
        values = _source(module, dtype)
        op = ARITHMETIC[operation]
        with np.errstate(all="ignore"):
            return op(scalar, values) if reflected else op(values, scalar)

    _assert_same(run(fpd), run(pd))


@pytest.mark.parametrize("dtype", ["boolean", "Int8", "Int64", "Float64"])
@pytest.mark.parametrize("operation", ARITHMETIC)
@pytest.mark.parametrize("reflected", [False, True])
@pytest.mark.parametrize("external_na", [False, True], ids=["native_na", "pandas_na"])
def test_na_scalar_keeps_nullable_missing_semantics(dtype, operation, reflected, external_na):
    def run(module):
        values = _source(module, dtype)
        op = ARITHMETIC[operation]
        missing = pd.NA if external_na else module.NA
        return op(missing, values) if reflected else op(values, missing)

    try:
        expected = run(pd)
    except (TypeError, NotImplementedError) as error:
        with pytest.raises(type(error)):
            run(fpd)
    else:
        _assert_same(run(fpd), expected)


@pytest.mark.parametrize("dtype", ["int8", "int16", "int32", "Int8", "Int16", "Int32", "Int64", "Float64"])
@pytest.mark.parametrize("exponent", [2.0, 0.5, -1.0])
def test_scalar_power_uses_numpy_scalar_kernel_and_keeps_input_mask(dtype, exponent):
    values = [-119, -11, -1, 0, 1, 3, 7, 11, 17, 23, 101, 127]
    if dtype.lower() in ("int32", "int64", "float64"):
        values += [254606713, 1317042551, 2147483647]
    if dtype[0].isupper():
        values.insert(2, None)

    def run(module):
        with np.errstate(all="ignore"):
            return module.Series(values, dtype=dtype) ** exponent

    _assert_same(run(fpd), run(pd))


@pytest.mark.parametrize("dtype", ["Float64", "Int32", "int32"])
@pytest.mark.parametrize("exponent", [2.0, 0.5, -1.0])
def test_array_power_keeps_array_exponent_semantics(dtype, exponent):
    values = [254606713, 1317042551, 2147483647, 0, 1, -11]
    if dtype[0].isupper():
        values.insert(1, None)

    def run(module):
        source = module.Series(values, dtype=dtype)
        powers = module.Series([exponent] * len(values), dtype="float64")
        with np.errstate(all="ignore"):
            return source ** powers

    _assert_same(run(fpd), run(pd))


def test_nullable_nan_scalar_and_nan_array_are_distinct_operands():
    def run(module):
        source = _source(module, "Float64")
        return source + np.nan, source + np.full(len(source), np.nan)

    actual = run(fpd)
    expected = run(pd)
    for left, right in zip(actual, expected):
        _assert_same(left, right)
    assert actual[0].isna().tolist() == [False, True, False]
    assert actual[1].isna().tolist() == [True, True, True]


@pytest.mark.parametrize("operation", ["add", "pow", "truediv"])
def test_plain_float_nan_keeps_numpy_missing_semantics(operation):
    def run(module):
        source = module.Series([1.0, np.nan, 0.0], dtype="float64")
        with np.errstate(all="ignore"):
            return ARITHMETIC[operation](source, np.nan)

    _assert_same(run(fpd), run(pd))


@pytest.mark.parametrize("dtype", ["Float32", "Float64", "float32", "float64"])
@pytest.mark.parametrize("operation", ["argmin", "argmax", "idxmin", "idxmax"])
@pytest.mark.parametrize("skipna", [True, False])
@pytest.mark.parametrize(
    "values",
    [
        [4.0, -4.0, 0.0, -9.0, 49.0],
        [None, 4.0, -4.0, 0.0, -9.0, 49.0],
        [None, 9.0, 4.0, 4.0, 9.0],
        [-1.0],
        [None, None],
        [],
    ],
    ids=["present_nan", "na_and_present_nan", "first_tie", "only_nan", "all_na", "empty"],
)
def test_float_extrema_respect_extension_masks(dtype, operation, skipna, values):
    def run(module):
        index = [f"r{row}" for row in range(len(values))]
        source = module.Series(values, dtype=dtype, index=index, name="values")
        with np.errstate(all="ignore"):
            # sqrt(-1) is a PRESENT NaN in an extension array; constructor
            # NaNs are masked, so constructing NaNs would miss this bug.
            source = np.sqrt(source)
        return getattr(source, operation)(skipna=skipna)

    with warnings.catch_warnings(record=True) as expected_warnings:
        warnings.simplefilter("always", FutureWarning)
        try:
            expected = run(pd)
        except ValueError:
            with pytest.raises(ValueError):
                run(fpd)
            return

    with warnings.catch_warnings(record=True) as actual_warnings:
        warnings.simplefilter("always", FutureWarning)
        actual = run(fpd)
    assert [item.category for item in actual_warnings] == [
        item.category for item in expected_warnings
    ]
    if isinstance(expected, float) and np.isnan(expected):
        assert isinstance(actual, float) and np.isnan(actual)
    else:
        assert actual == expected
        if operation.startswith("arg"):
            assert type(actual) is type(expected)


@pytest.mark.parametrize("dtype", ["Float32", "Float64"])
def test_nullable_float_extrema_keep_positions_after_gather_and_long_masks(dtype):
    def run(module):
        values = [4.0] * 130
        values[1] = None
        values[64] = -4.0
        values[129] = -9.0
        source = module.Series(values, dtype=dtype, index=[f"r{row}" for row in range(130)])
        with np.errstate(all="ignore"):
            source = np.sqrt(source)
        selected = source.iloc[[1, 129, 0, 64]]
        return [
            (series.argmin(), series.argmax(), series.idxmin(), series.idxmax())
            for series in (source, selected)
        ]

    assert run(fpd) == run(pd) == [(64, 64, "r64", "r64"), (1, 1, "r129", "r129")]
