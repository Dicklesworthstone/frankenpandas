"""Integer widths survive positional and label assignment (fvsao.23)."""

import pytest

pd = pytest.importorskip("pandas")
fp = pytest.importorskip("frankenpandas")


@pytest.mark.parametrize("dtype", ["int8", "int16", "int32", "uint8", "uint16", "uint32", "uint64"])
@pytest.mark.parametrize("accessor,key", [("iloc", 1), ("loc", ["b", "c"]), ("iat", 2)])
def test_integer_assignment_preserves_width(dtype, accessor, key):
    def assigned(module):
        series = module.Series([1, 2, 3], dtype=dtype, index=["a", "b", "c"])
        getattr(series, accessor)[key] = 7
        return series

    result, expected = assigned(fp), assigned(pd)
    assert str(result.dtype) == str(expected.dtype)
    assert result.tolist() == expected.tolist()
    assert result.index.tolist() == expected.index.tolist()


@pytest.mark.parametrize("dtype", ["Int8", "Int16", "Int32", "UInt8", "UInt16", "UInt32", "UInt64"])
def test_nullable_integer_assignment_preserves_width_and_mask(dtype):
    def assigned(module):
        series = module.Series([1, None, 3], dtype=dtype)
        series.iloc[1] = 7
        series.iloc[0] = None
        return series

    result, expected = assigned(fp), assigned(pd)
    assert str(result.dtype) == str(expected.dtype)
    assert result.isna().tolist() == expected.isna().tolist()
    assert result.dropna().tolist() == expected.dropna().tolist()


@pytest.mark.parametrize(
    "dtype,value",
    [
        ("int8", 300),
        ("int16", 100_000),
        ("int32", -(2**40)),
        ("uint8", 500),
        ("uint8", -2),
        ("uint16", -2),
        ("uint32", -2),
        ("uint64", -2),
    ],
)
@pytest.mark.parametrize("container", ["series", "frame"])
def test_out_of_range_scalar_widens_without_losing_values(dtype, value, container):
    def assigned(module):
        series = module.Series([1, 2, 3], dtype=dtype)
        if container == "series":
            series.iloc[1] = value
            return series
        frame = module.DataFrame({"x": series})
        frame.loc[[0, 2], "x"] = value
        return frame["x"]

    result, expected = assigned(fp), assigned(pd)
    assert str(result.dtype) == str(expected.dtype)
    assert result.tolist() == expected.tolist()
