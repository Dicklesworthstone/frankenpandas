//! Nullable floating-point distinct values keep computed NaN separate from NA.
//! The expected buckets and tie order were checked with live pandas 2.2.3.

use fp_columnar::{Column, ValidityMask};
use fp_frame::{Series, masked_index_column};
use fp_index::{Index, IndexLabel, MaskedDtype, OrderedF64};
use fp_types::{DType, NullKind, NumericWidth, Scalar};

fn source(width: Option<NumericWidth>) -> Series {
    let column = Column::from_nullable_f64_values_with_validity(
        vec![f64::NAN, 99.0, -0.0, 2.0, f64::NAN, 99.0, 0.0, 2.0, 3.0],
        ValidityMask::from_words(vec![0b1_1101_1101], 9),
    );
    let column = match width {
        Some(width) => column.with_width_unchecked(width),
        None => column,
    };
    Series::new("data", Index::from_range(0, 9, 1), column).unwrap()
}

#[test]
fn nullable_distinct_6f379_series_counts_nan_and_na_separately() {
    for width in [None, Some(NumericWidth::Float32)] {
        let series = source(width);
        let distinct = series.unique();
        assert_eq!(distinct.len(), 5);
        assert!(matches!(distinct[0], Scalar::Float64(value) if value.is_nan()));
        assert!(matches!(distinct[1], Scalar::Null(_)));
        assert!(
            matches!(distinct[2], Scalar::Float64(value) if value.to_bits() == (-0.0_f64).to_bits())
        );
        assert_eq!(distinct[3..], [Scalar::Float64(2.0), Scalar::Float64(3.0)]);
        assert_eq!(series.nunique(), 4);
        assert_eq!(series.nunique_with_dropna(false), 5);

        for normalize in [false, true] {
            for dropna in [false, true] {
                for sort in [false, true] {
                    for ascending in [false, true] {
                        let counted = series
                            .value_counts_with_options(normalize, sort, ascending, dropna)
                            .unwrap();
                        let mut expected_rows = vec![0, 2, 3, 8];
                        if !dropna {
                            expected_rows.push(1);
                        }
                        if sort {
                            expected_rows.sort_by_key(|&row| {
                                let count = if row == 8 { 1_i64 } else { 2 };
                                if ascending { count } else { -count }
                            });
                        }
                        assert_eq!(counted.len(), expected_rows.len());
                        assert_eq!(counted.index().name(), Some(series.name()));
                        assert_eq!(
                            counted.index().masked(),
                            Some(width.map_or(MaskedDtype::Float64, MaskedDtype::Width)),
                        );
                        assert_eq!(
                            counted.column().dtype(),
                            if normalize {
                                DType::Float64Nullable
                            } else {
                                DType::Int64Nullable
                            },
                        );
                        let index_values = masked_index_column(counted.index()).unwrap().unwrap();
                        let (actual, valid) = index_values.as_masked_f64_slice().unwrap();
                        assert_eq!(index_values.width(), width);
                        let (original, _) = series.column().as_masked_f64_slice().unwrap();
                        for (position, row) in expected_rows.into_iter().enumerate() {
                            assert_eq!(valid.get(position), row != 1);
                            assert_eq!(counted.index().isna()[position], row == 1);
                            if row != 1 {
                                assert_eq!(actual[position].to_bits(), original[row].to_bits());
                            }
                            let count = if row == 8 { 1 } else { 2 };
                            let expected = if normalize {
                                Scalar::Float64(count as f64 / if dropna { 7.0 } else { 9.0 })
                            } else {
                                Scalar::Int64(count)
                            };
                            assert_eq!(counted.column().scalar_at(position), Some(expected));
                        }
                    }
                }
            }
        }
        let default = series.value_counts().unwrap();
        assert_eq!(default.column().dtype(), DType::Int64Nullable);
        assert_eq!(default.len(), 4);
        assert!(
            matches!(default.index().labels()[0], IndexLabel::Float64(value) if value.0.is_nan())
        );
    }
}

#[test]
fn nullable_distinct_6f379_index_roundtrip_preserves_present_nan() {
    for masked in [
        MaskedDtype::Float64,
        MaskedDtype::Width(NumericWidth::Float32),
    ] {
        let index = Index::new(vec![
            IndexLabel::Float64(OrderedF64(f64::NAN)),
            IndexLabel::Null(NullKind::Null),
            IndexLabel::Float64(OrderedF64(-0.0)),
        ])
        .with_masked(masked);
        let column = masked_index_column(&index).unwrap().unwrap();
        let (values, validity) = column.as_masked_f64_slice().unwrap();
        assert!(values[0].is_nan());
        assert_eq!(values[2].to_bits(), (-0.0_f64).to_bits());
        assert_eq!(index.isna(), vec![false, true, false]);
        assert!(validity.get(0));
        assert!(!validity.get(1));
        assert!(validity.get(2));
    }
}

#[test]
fn nullable_distinct_6f379_empty_missing_and_plain_float_controls() {
    for len in [0, 3] {
        let column = Column::from_nullable_f64_values_with_validity(
            vec![f64::NAN; len],
            ValidityMask::all_invalid(len),
        )
        .with_width_unchecked(NumericWidth::Float32);
        let series = Series::new("data", Index::from_range(0, len as i64, 1), column).unwrap();
        assert_eq!(series.unique().len(), usize::from(len > 0));
        assert_eq!(series.nunique(), 0);
        assert_eq!(series.nunique_with_dropna(false), usize::from(len > 0));
        for dropna in [true, false] {
            let counted = series
                .value_counts_with_options(true, false, false, dropna)
                .unwrap();
            assert_eq!(counted.len(), usize::from(len > 0 && !dropna));
            assert_eq!(counted.column().dtype(), DType::Float64Nullable);
            assert_eq!(
                counted.index().masked(),
                Some(MaskedDtype::Width(NumericWidth::Float32))
            );
        }
    }
    let plain = Series::new(
        "plain",
        Index::from_range(0, 3, 1),
        Column::from_f64_values(vec![f64::NAN, 0.0, -0.0]),
    )
    .unwrap();
    assert_eq!(plain.nunique(), 1);
    assert_eq!(plain.nunique_with_dropna(false), 2);
    assert_eq!(plain.value_counts().unwrap().len(), 1);
    assert_eq!(
        plain
            .value_counts_with_options(false, false, false, false)
            .unwrap()
            .len(),
        2
    );
}
