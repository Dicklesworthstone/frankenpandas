//! Exact datetime/timedelta edges for Python cut and qcut.

use super::*;

/// Temporal binning reads the validity mask independently of payloads.
fn temporal_binning_values(series: &Series) -> Vec<i64> {
    if let Some((values, valid)) = series.column().as_temporal_nanos_with_validity() {
        return values
            .iter()
            .enumerate()
            .map(|(at, &value)| if valid.get(at) { value } else { Timestamp::NAT })
            .collect();
    }
    series
        .values()
        .iter()
        .map(|value| match value {
            Scalar::Datetime64(value) | Scalar::Timedelta64(value) => *value,
            _ => Timestamp::NAT,
        })
        .collect()
}

fn temporal_binning_index(values: Vec<i64>, dtype: &DType) -> PyResult<Index> {
    match dtype {
        DType::Datetime64 { tz } => Index::from_datetime64_values(values)
            .with_tz(tz.as_deref())
            .map_err(index_error_to_py),
        DType::Timedelta64 => Ok(Index::from_timedelta64_values(values)),
        _ => Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "temporal bin edges require a datetime64 or timedelta64 dtype",
        )),
    }
}

/// Compare exact integer edges; generated quantiles alone use pandas'
/// floating interpolation. Category identity never uses rounded floats.
#[allow(clippy::too_many_arguments)]
fn temporal_bins_result(
    series: &Series,
    mut edges: Vec<i64>,
    dtype: &DType,
    right: bool,
    labels: Option<Vec<String>>,
    include_lowest: bool,
    duplicates: &str,
    ordered: bool,
) -> PyResult<(Series, Option<BinningEdges>)> {
    if edges.contains(&Timestamp::NAT) || edges.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "bins must increase monotonically.",
        ));
    }
    if edges.len() != 2 && edges.windows(2).any(|pair| pair[0] == pair[1]) {
        if duplicates == "drop" {
            edges.dedup();
        } else {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Bin edges must be unique. You can drop duplicate edges by setting the 'duplicates' kwarg",
            ));
        }
    }
    let bin_count = edges.len().saturating_sub(1);
    if labels
        .as_ref()
        .is_some_and(|labels| labels.len() != bin_count)
    {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "Bin labels must be one fewer than the number of bin edges",
        ));
    }
    let closed = if right {
        fp_types::IntervalClosed::Right
    } else {
        fp_types::IntervalClosed::Left
    };
    let mut bin_to_category: Option<Vec<i64>> = None;
    let categories = match labels {
        Some(labels) if !ordered => {
            let mut categories = labels.clone();
            categories.sort_unstable();
            categories.dedup();
            if categories.len() == labels.len() {
                // Unique labels keep their caller-specified order.
                labels.into_iter().map(Scalar::Utf8).collect()
            } else {
                // Repeated unordered labels merge their bins. Remap the
                // codes before categorical construction validates uniqueness.
                bin_to_category = Some(
                    labels
                        .iter()
                        .map(|label| {
                            categories
                                .binary_search(label)
                                .expect("each label is among its distinct categories")
                                as i64
                        })
                        .collect(),
                );
                categories.into_iter().map(Scalar::Utf8).collect()
            }
        }
        Some(labels) => labels.into_iter().map(Scalar::Utf8).collect(),
        None => edges
            .windows(2)
            .enumerate()
            .map(|(at, pair)| {
                let left = if at == 0 && right && include_lowest {
                    pair[0]
                        .checked_sub(1)
                        .filter(|&value| value != Timestamp::NAT)
                        .ok_or_else(|| {
                            PyErr::new::<pyo3::exceptions::PyOverflowError, _>(
                                "temporal interval endpoint is out of bounds",
                            )
                        })?
                } else {
                    pair[0]
                };
                let interval = match dtype {
                    DType::Datetime64 { tz } => {
                        fp_types::Interval::datetime(left, pair[1], tz.clone(), closed)
                    }
                    _ => fp_types::Interval::timedelta(left, pair[1], closed),
                }
                .map_err(|error| {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(error.to_string())
                })?;
                Ok(Scalar::Interval(interval))
            })
            .collect::<PyResult<Vec<_>>>()?,
    };
    let codes = temporal_binning_values(series)
        .into_iter()
        .map(|value| {
            if value == Timestamp::NAT {
                return -1;
            }
            let position = if include_lowest && edges.first() == Some(&value) {
                1
            } else if right {
                edges.partition_point(|&edge| edge < value)
            } else {
                edges.partition_point(|&edge| edge <= value)
            };
            if position == 0 || position >= edges.len() {
                -1
            } else {
                let bin = position - 1;
                bin_to_category
                    .as_ref()
                    .map_or(bin as i64, |mapping| mapping[bin])
            }
        })
        .collect();
    let categorical = Series::from_categorical_codes(series.name(), codes, categories, ordered)
        .map_err(frame_error_to_py)?;
    let binned = Series::new(
        series.name(),
        series.index().clone(),
        categorical.column().clone(),
    )
    .map_err(frame_error_to_py)?;
    let bins = temporal_binning_index(edges, dtype)?;
    Ok((binned, Some(BinningEdges::Temporal(bins))))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn temporal_cut_series(
    py: Python<'_>,
    series: &Series,
    bins: &Bound<'_, PyAny>,
    right: bool,
    labels: Option<Vec<String>>,
    include_lowest: bool,
    duplicates: &str,
    ordered: bool,
) -> PyResult<(Series, Option<BinningEdges>)> {
    if bins.extract::<i64>().is_ok_and(|count| count <= 0) {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "`bins` should be a positive integer.",
        ));
    }
    if let Ok(count) = bins.extract::<usize>() {
        if series.is_empty() {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Cannot cut empty array",
            ));
        }
        let mut edges = Vec::<i64>::new();
        let edge_count = count.checked_add(1).filter(|_| count > 0).ok_or_else(|| {
            PyErr::new::<pyo3::exceptions::PyMemoryError, _>("too many bin edges")
        })?;
        edges
            .try_reserve_exact(edge_count)
            .map_err(|_| PyErr::new::<pyo3::exceptions::PyMemoryError, _>("too many bin edges"))?;
        let values = temporal_binning_values(series);
        let mut present = values
            .iter()
            .copied()
            .filter(|&value| value != Timestamp::NAT);
        let Some(first) = present.next() else {
            if series.dtype() == DType::Timedelta64 {
                return Err(if duplicates == "drop" {
                    PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                        "'numpy.timedelta64' object cannot be interpreted as an integer",
                    )
                } else {
                    PyErr::new::<pyo3::exceptions::PyValueError, _>(
                        "Bin edges must be unique: all temporal bin edges are NaT",
                    )
                });
            }
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Neither `start` nor `end` can be NaT",
            ));
        };
        let (low, high) = present.fold((first, first), |(low, high), value| {
            (low.min(value), high.max(value))
        });
        let constant = low == high;
        let (low, high) = if constant {
            // Constant temporal values receive one second of padding.
            (
                i128::from(low) - 1_000_000_000,
                i128::from(high) + 1_000_000_000,
            )
        } else {
            (i128::from(low), i128::from(high))
        };
        let delta = high - low;
        let step = delta as f64 / count as f64;
        let bounded = |value: i128| {
            i64::try_from(value)
                .ok()
                .filter(|&value| value != Timestamp::NAT)
                .ok_or_else(|| {
                    PyErr::new::<pyo3::exceptions::PyOverflowError, _>(
                        "temporal bin edge is out of bounds",
                    )
                })
        };
        let datetime = matches!(series.dtype(), DType::Datetime64 { .. });
        for at in 0..=count {
            let value = if datetime {
                // Datetime ranges interpolate offsets before adding the
                // integer epoch, including the float-rounded final offset.
                let offset = if at == count {
                    delta as f64
                } else {
                    at as f64 * step
                };
                low + offset.floor() as i128
            } else {
                // pandas' timedelta ranges interpolate absolute floats and
                // truncate toward zero, including constant and negative spans.
                let start = low as f64;
                let end = high as f64;
                if at == count {
                    end as i128
                } else {
                    (start + at as f64 * ((end - start) / count as f64)) as i128
                }
            };
            edges.push(bounded(value)?);
        }
        if !constant {
            let adjustment = (delta as f64 * 0.001) as i128;
            let at = if right { 0 } else { count };
            edges[at] =
                bounded(i128::from(edges[at]) + if right { -adjustment } else { adjustment })?;
        }
        return temporal_bins_result(
            series,
            edges,
            &series.dtype(),
            right,
            labels,
            include_lowest,
            duplicates,
            ordered,
        );
    }
    let (edge_series, _) = binning_series(py, bins)?;
    let dtype = edge_series.dtype();
    match (&series.dtype(), &dtype) {
        (DType::Datetime64 { tz: values_tz }, DType::Datetime64 { tz: bins_tz }) => {
            if values_tz.is_some() != bins_tz.is_some() {
                return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                    "Cannot use timezone-naive bins with timezone-aware values, or vice-versa",
                ));
            }
        }
        (DType::Timedelta64, DType::Timedelta64) => {}
        (DType::Datetime64 { .. }, _) => {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "bins must be of datetime64 dtype",
            ));
        }
        _ => {
            return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "bins must be of timedelta64 dtype",
            ));
        }
    }
    temporal_bins_result(
        series,
        temporal_binning_values(&edge_series),
        &dtype,
        right,
        labels,
        include_lowest,
        duplicates,
        ordered,
    )
}

pub(super) fn temporal_qcut_series(
    series: &Series,
    quantiles: &[f64],
    labels: Option<Vec<String>>,
    duplicates: &str,
) -> PyResult<(Series, Option<BinningEdges>)> {
    if quantiles.iter().any(|q| !(0.0..=1.0).contains(q)) {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "percentiles should all be in the interval [0, 1]",
        ));
    }
    if quantiles.is_empty() {
        return Err(PyErr::new::<pyo3::exceptions::PyIndexError, _>(
            "index 0 is out of bounds for axis 0 with size 0",
        ));
    }
    let present: Vec<i64> = temporal_binning_values(series)
        .into_iter()
        .filter(|&value| value != Timestamp::NAT)
        .collect();
    if present.is_empty() {
        return Err(if duplicates == "drop" {
            PyErr::new::<pyo3::exceptions::PyTypeError, _>(
                "'NaTType' object cannot be interpreted as an integer",
            )
        } else {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(
                "Bin edges must be unique: all temporal quantiles are NaT",
            )
        });
    }
    let index = Index::from_i64_values((0..present.len() as i64).collect());
    let column = nanos_column(present, matches!(series.dtype(), DType::Datetime64 { .. }))
        .with_dtype(series.dtype());
    let filtered = Series::new(series.name(), index, column).map_err(frame_error_to_py)?;
    let edges = quantiles
        .iter()
        .map(
            |&q| match filtered.quantile(q).map_err(frame_error_to_py)? {
                Scalar::Datetime64(value) | Scalar::Timedelta64(value) => Ok(value),
                _ => Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
                    "Bin edges must be unique: all temporal quantiles are NaT",
                )),
            },
        )
        .collect::<PyResult<Vec<_>>>()?;
    temporal_bins_result(
        series,
        edges,
        &series.dtype(),
        true,
        labels,
        true,
        duplicates,
        true,
    )
}
