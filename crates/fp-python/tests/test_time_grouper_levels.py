"""Time groups bin a selected level and expose the original source rows."""

import pandas as pd
import pytest

import frankenpandas as fp


def grouped(module, container, multi, level, zone):
    dates = module.DatetimeIndex(
        ["2024-03-11", "2024-03-08", "2024-03-11", "2024-03-09"],
        name="when", tz=zone,
    )
    index = (module.MultiIndex.from_arrays([list("abcd"), dates], names=["id", "when"])
             if multi else dates)
    values = [10, 2, 50, 7]
    data = (module.Series(values, index=index, name="amount") if container == "series"
            else module.DataFrame({"amount": values}, index=index))
    return data.groupby(module.Grouper(level=level, freq="D"))


@pytest.mark.parametrize("container", ["series", "frame"])
@pytest.mark.parametrize("multi,level", [(False, "when"), (False, 0), (True, "when"), (True, -1)])
@pytest.mark.parametrize("zone", [None, "America/New_York"])
def test_time_grouper_on_level(container, multi, level, zone):
    def answer(module):
        groups = grouped(module, container, multi, level, zone)
        reduced = groups.sum()
        when = module.Timestamp("2024-03-11", tz=zone)
        selected = groups.get_group(when)
        if container == "frame":
            reduced = reduced["amount"]
            selected = selected["amount"]
        rows = [(key[0], key[1].value) for key in selected.index] if multi else [
            key.value for key in selected.index
        ]
        return (reduced.tolist(), reduced.index.name, str(reduced.index.dtype),
                [stamp.value for stamp in reduced.index], selected.tolist(), rows)

    assert answer(fp) == answer(pd)


@pytest.mark.parametrize("container", ["series", "frame"])
@pytest.mark.parametrize("level,exception", [("absent", KeyError), ("id", TypeError)])
def test_time_grouper_invalid_level(container, level, exception):
    for module in (pd, fp):
        with pytest.raises(exception):
            grouped(module, container, True, level, None).sum()
