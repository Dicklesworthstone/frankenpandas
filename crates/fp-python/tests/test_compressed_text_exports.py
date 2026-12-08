"""Compressed tabular exports must be readable by an independent reader."""

import pandas as pd
import pytest

import frankenpandas as fp


@pytest.mark.parametrize("suffix", ["gz", "bz2", "xz", "zip"])
def test_json_codec_is_inferred_from_path(tmp_path, suffix):
    path = tmp_path / f"items.json.{suffix}"
    frame = fp.DataFrame({"sku": ["x", "y"], "units": [3, 7]})
    assert frame.to_json(path, orient="records") is None
    got = pd.read_json(path, orient="records")
    assert got.to_dict("list") == {"sku": ["x", "y"], "units": [3, 7]}


@pytest.mark.parametrize("codec", ["gzip", "bz2", "xz"])
def test_series_json_lines_append_compressed_members(tmp_path, codec):
    path = tmp_path / "events.data"
    opts = dict(orient="records", lines=True, compression=codec)
    fp.Series([10, 20]).to_json(path, **opts)
    fp.Series([30]).to_json(path, mode="a", **opts)
    opts = dict(lines=True, typ="series", compression=codec)
    assert pd.read_json(path, **opts).tolist() == [10, 20, 30]
    assert fp.read_json(path, **opts).tolist() == [10, 20, 30]


@pytest.mark.parametrize("suffix", ["gz", "bz2", "xz"])
def test_csv_append_compressed_members(tmp_path, suffix):
    path = tmp_path / f"events.csv.{suffix}"
    fp.DataFrame({"v": [1, 2]}).to_csv(path, index=False)
    fp.DataFrame({"v": [3]}).to_csv(path, index=False, mode="a", header=False)
    assert pd.read_csv(path)["v"].tolist() == [1, 2, 3]


def test_refused_archive_append_preserves_existing_records(tmp_path):
    path = tmp_path / "events.jsonl.zip"
    opts = dict(orient="records", lines=True)
    fp.Series([10]).to_json(path, **opts)
    before = path.read_bytes()
    with pytest.raises(NotImplementedError, match="zip"):
        fp.Series([20]).to_json(path, mode="a", **opts)
    assert path.read_bytes() == before
