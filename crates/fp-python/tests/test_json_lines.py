"""JSON Lines through the public Series and DataFrame entry points."""

from io import StringIO
import json

import pandas as pd
import pytest

import frankenpandas as fp


def test_series_json_lines_round_trip_matches_pandas(tmp_path):
    values = [12.345, None, -7.25]
    index = ["a", "b", "c"]
    opts = dict(orient="records", lines=True, double_precision=1)
    expected = pd.Series(values, index=index).to_json(**opts)
    series = fp.Series(values, index=index)
    assert series.to_json(**opts) == expected

    path = tmp_path / "numbers.jsonl"
    assert series.to_json(path, **opts) is None
    assert fp.Series([4.5]).to_json(path, mode="a", **opts) is None
    got = fp.read_json(path, typ="series", lines=True)
    oracle = pd.read_json(path, typ="series", lines=True)
    assert got.index.tolist() == oracle.index.tolist()
    assert str(got.dtype) == str(oracle.dtype)
    assert got.isna().tolist() == oracle.isna().tolist()
    assert got.dropna().tolist() == oracle.dropna().tolist()


def test_series_strings_remain_single_json_lines():
    values = ["a,b", 'a"b', "a\\b", "a\nb", "café"]
    text = fp.Series(values).to_json(orient="records", lines=True, force_ascii=False)
    assert text.endswith("\n")
    assert [json.loads(line) for line in text.splitlines()] == values
    assert fp.read_json(StringIO(text), typ="series", lines=True).tolist() == values


@pytest.mark.parametrize("typ", ["series", "frame"])
@pytest.mark.parametrize("nrows", [None, 0, 2])
def test_json_lines_limits_count_physical_lines(typ, nrows):
    lines = ["1", "", "2"] if typ == "series" else ['{"x":1}', "", '{"x":2}']
    text = "\n".join(lines)
    opts = dict(lines=True, typ=typ, nrows=nrows)
    got = fp.read_json(StringIO(text), **opts)
    expected = pd.read_json(StringIO(text), **opts)
    if typ == "frame":
        got, expected = got["x"], expected["x"]
    assert got.tolist() == expected.tolist()
    assert got.index.tolist() == expected.index.tolist()


def test_series_reader_rejects_a_malformed_record_beyond_the_first():
    with pytest.raises(ValueError):
        fp.read_json(StringIO("1\nnot-json\n2"), typ="series", lines=True)


def test_frame_duplicate_json_keys_leave_destination_intact(tmp_path):
    path = tmp_path / "out.jsonl"
    path.write_text("existing\n")
    frame = fp.DataFrame([[10, 20]], columns=["x", "x"])
    with pytest.raises(ValueError, match="columns must be unique"):
        frame.to_json(path, lines=True, orient="records")
    assert path.read_text() == "existing\n"
