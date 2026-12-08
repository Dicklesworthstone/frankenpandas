"""Public resampling mappings agree with the positions used for actual binning."""

import pandas as pd
import pytest

import frankenpandas as fp


@pytest.mark.parametrize("frame", [False, True])
@pytest.mark.parametrize("zone", [None, "America/New_York"])
@pytest.mark.parametrize("missing", [False, True])
def test_resampler_membership(frame, zone, missing):
    def mappings(module):
        times = ["2024-03-11", "2024-03-08", "2024-03-11", "2024-03-11"]
        if missing:
            times.insert(1, None)
        index = module.DatetimeIndex(times, tz=zone)
        values = list(range(len(times)))
        obj = (module.DataFrame({"v": values}, index=index) if frame
               else module.Series(values, index=index))
        binned = obj.resample("D")
        return (
            [(label.value, list(rows)) for label, rows in binned.indices.items()],
            [(label.value, int(end)) for label, end in binned.groups.items()],
        )

    assert mappings(fp) == mappings(pd)
