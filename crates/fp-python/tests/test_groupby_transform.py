"""Compare named transforms, including the row index and result dimensionality."""

import pandas as pd
import pytest

import frankenpandas as fp


@pytest.mark.parametrize("select", [False, True], ids=["frame", "series"])
@pytest.mark.parametrize(
    "method,args,kwargs",
    [
        ("shift", (2,), {"fill_value": -9}),
        ("rank", (), {"method": "dense", "pct": True, "ascending": False}),
        ("diff", (-1,), {}),
        ("ffill", (), {"limit": 1}),
        ("cumcount", (), {"ascending": False}),
        ("ngroup", (), {"ascending": False}),
    ],
)
def test_groupby_transform_kernel(select, method, args, kwargs):
    def transform(mod):
        frame = mod.DataFrame(
            {"g": ["b", "a", "b", "a", "b", None], "v": [5.0, None, 3.0, 2.0, 5.0, 9.0]},
            index=mod.Index([4, 2, 4, 8, 6, 7], name="row"),
        )
        groups = frame.groupby("g", sort=False)
        if select:
            groups = groups["v"]
        return groups.transform(method, *args, **kwargs)

    got, expected = transform(fp), transform(pd)
    assert got.index.tolist() == expected.index.tolist()
    assert got.index.name == expected.index.name
    if isinstance(expected, pd.DataFrame):
        assert isinstance(got, fp.DataFrame)
        assert got.columns.tolist() == expected.columns.tolist()
        got, expected = got["v"], expected["v"]
    else:
        assert isinstance(got, fp.Series)
    assert got.name == expected.name
    assert str(got.dtype) == str(expected.dtype)
    pd.testing.assert_series_equal(pd.Series(got.tolist()), pd.Series(expected.tolist()))


@pytest.mark.parametrize("as_index", [True, False])
@pytest.mark.parametrize("keys", ["g", ["g", "h"]])
@pytest.mark.parametrize(
    "method, kwargs", [("sum", {"min_count": 2}), ("std", {"ddof": 0}), ("nunique", {"dropna": False})]
)
def test_series_groupby_transform_reduction(as_index, keys, method, kwargs):
    def transform(mod):
        frame = mod.DataFrame(
            {
                "g": ["b", "a", None, "b", "b", "a"],
                "h": [1, 2, 3, 1, 2, 1],
                "v": [9.0, 4.0, 99.0, None, 3.0, 8.0],
            },
            index=mod.Index([4, 7, 4, 2, 3, 5], name="row"),
        )
        return frame.groupby(keys, sort=False, as_index=as_index)["v"].transform(method, **kwargs)

    got, expected = transform(fp), transform(pd)
    assert isinstance(got, fp.Series)
    assert got.index.tolist() == expected.index.tolist()
    assert got.index.name == expected.index.name
    assert got.name == expected.name
    assert str(got.dtype) == str(expected.dtype)
    pd.testing.assert_series_equal(pd.Series(got.tolist()), pd.Series(expected.tolist()))
