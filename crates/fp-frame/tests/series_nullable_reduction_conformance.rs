//! No-mock conformance guard for the nullable-Float64 typed Series reduction
//! fast paths: `Series.sum()`/`mean()`/`var()`/`std()` over a Float64 column WITH
//! missing values now fold the typed `(data, validity)` buffer (skipping missing
//! slots) instead of materializing a `Vec<Scalar>` and matching each element.
//! Bit-identical to the Scalar-loop reference: missing values are skipped, sum is
//! a 0.0-seeded left-fold in row order, var is the two-pass mean-centered ddof=1
//! fold. Also guards the all-valid path (unchanged).

use fp_columnar::Column;
use fp_frame::{FrameError, Series};
use fp_index::{Index, IndexLabel};
use fp_types::{NullKind, Scalar};

fn series(vals: Vec<Scalar>) -> Series {
    let n = vals.len();
    Series::new(
        "v",
        Index::new_known_unique_int64_unit_range(0, n),
        Column::from_values(vals).unwrap(),
    )
    .unwrap()
}

fn f(x: f64) -> Scalar {
    Scalar::Float64(x)
}
fn nan() -> Scalar {
    Scalar::Null(NullKind::NaN)
}

fn as_f64(s: Scalar) -> f64 {
    match s {
        Scalar::Float64(x) => x,
        Scalar::Int64(x) => x as f64,
        Scalar::Null(_) => f64::NAN,
        other => panic!("unexpected {other:?}"),
    }
}

// valid [2,4,6]: sum 12, count 3, mean 4, var (4+0+4)/2 = 4, std 2
#[test]
fn series_nullable_sum() {
    let s = series(vec![f(2.0), nan(), f(4.0), nan(), f(6.0)]);
    assert!((as_f64(s.sum().unwrap()) - 12.0).abs() < 1e-12);
}

#[test]
fn series_nullable_mean() {
    let s = series(vec![f(2.0), nan(), f(4.0), nan(), f(6.0)]);
    assert!((as_f64(s.mean().unwrap()) - 4.0).abs() < 1e-12);
}

#[test]
fn series_nullable_var() {
    let s = series(vec![f(2.0), nan(), f(4.0), nan(), f(6.0)]);
    assert!((as_f64(s.var().unwrap()) - 4.0).abs() < 1e-12);
}

#[test]
fn series_nullable_std() {
    let s = series(vec![f(2.0), nan(), f(4.0), nan(), f(6.0)]);
    assert!((as_f64(s.std().unwrap()) - 2.0).abs() < 1e-12);
}

// all-missing: sum 0.0 (0.0-seeded fold), mean NaN (count 0), var/std NaN (count<2)
#[test]
fn series_all_missing() {
    let s = series(vec![nan(), nan()]);
    assert_eq!(as_f64(s.sum().unwrap()), 0.0);
    assert!(as_f64(s.mean().unwrap()).is_nan());
    assert!(as_f64(s.var().unwrap()).is_nan());
    assert!(as_f64(s.std().unwrap()).is_nan());
}

// all-valid regression guard (unchanged path): [1,2,3,4] sum 10, mean 2.5,
// var (2.25+0.25+0.25+2.25)/3 = 5/3, std sqrt(5/3)
#[test]
fn series_all_valid_unchanged() {
    let s = series(vec![f(1.0), f(2.0), f(3.0), f(4.0)]);
    assert!((as_f64(s.sum().unwrap()) - 10.0).abs() < 1e-12);
    assert!((as_f64(s.mean().unwrap()) - 2.5).abs() < 1e-12);
    assert!((as_f64(s.var().unwrap()) - 5.0 / 3.0).abs() < 1e-12);
    assert!((as_f64(s.std().unwrap()) - (5.0_f64 / 3.0).sqrt()).abs() < 1e-12);
}

#[test]
fn nullable_float_hasnans_uses_mask_instead_of_present_nan() {
    let valid = Column::from_nullable_f64_values_with_validity(
        vec![f64::NAN, 2.0],
        fp_columnar::ValidityMask::all_valid(2),
    );
    for column in [
        valid.clone(),
        valid
            .cast_to_width(fp_types::NumericWidth::Float32, true)
            .unwrap(),
    ] {
        let s = Series::new("v", Index::new_known_unique_int64_unit_range(0, 2), column).unwrap();
        assert!(!s.hasnans());
        assert!(matches!(s.values()[0], Scalar::Float64(value) if value.is_nan()));
    }

    let mut mask = fp_columnar::ValidityMask::all_valid(2);
    mask.set(1, false);
    let s = Series::new(
        "v",
        Index::new_known_unique_int64_unit_range(0, 2),
        Column::from_nullable_f64_values_with_validity(vec![f64::NAN, 2.0], mask),
    )
    .unwrap();
    assert!(s.hasnans());

    let empty = Series::new(
        "v",
        Index::new_known_unique_int64_unit_range(0, 0),
        Column::from_nullable_f64_values_with_validity(
            vec![],
            fp_columnar::ValidityMask::all_valid(0),
        ),
    )
    .unwrap();
    assert!(!empty.hasnans());
    assert!(series(vec![f(f64::NAN)]).hasnans());
}

#[test]
fn nullable_float_extrema_preserve_nan_positions_labels_and_skipna() {
    for width in [None, Some(fp_types::NumericWidth::Float32)] {
        for missing in [false, true] {
            let mut validity = fp_columnar::ValidityMask::all_valid(5);
            validity.set(0, !missing);
            let column = Column::from_nullable_f64_values_with_validity(
                vec![2.0, f64::NAN, -1.0, 7.0, f64::NAN],
                validity,
            );
            let column = match width {
                Some(width) => column.cast_to_width(width, true).unwrap(),
                None => column,
            };
            let labels = Index::from_utf8(
                ["first", "nan", "low", "high", "nan-again"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            );
            let source = Series::new("values", labels, column).unwrap();
            let label = IndexLabel::Utf8("nan".to_owned());
            assert_eq!(source.argmin().unwrap(), 1);
            assert_eq!(source.argmax().unwrap(), 1);
            assert_eq!(source.idxmin().unwrap(), label);
            assert_eq!(source.idxmax().unwrap(), label);
            assert_eq!(source.idxmin_ext(true).unwrap(), Some(label.clone()));
            assert_eq!(source.idxmax_ext(true).unwrap(), Some(label.clone()));
            assert_eq!(
                source.argmin_skipna(false).unwrap(),
                if missing { -1 } else { 1 }
            );
            assert_eq!(
                source.argmax_skipna(false).unwrap(),
                if missing { -1 } else { 1 }
            );
            let expected_label = (!missing).then_some(label);
            assert_eq!(source.idxmin_ext(false).unwrap(), expected_label);
            assert_eq!(source.idxmax_ext(false).unwrap(), expected_label);
            assert!(!source.column().scalar_cache_is_materialized());
        }
    }
}

#[test]
fn nullable_float_extrema_empty_and_all_masked_match_pandas_errors() {
    for len in [0, 3] {
        let column = Column::from_nullable_f64_values_with_validity(
            vec![f64::NAN; len],
            fp_columnar::ValidityMask::all_invalid(len),
        );
        let source =
            Series::new("values", Index::from_i64((0..len as i64).collect()), column).unwrap();
        for (error, operation) in [
            (source.argmin().unwrap_err(), "argmin"),
            (source.argmax().unwrap_err(), "argmax"),
            (source.idxmin().unwrap_err(), "argmin"),
            (source.idxmax().unwrap_err(), "argmax"),
            (source.idxmin_ext(true).unwrap_err(), "argmin"),
            (source.idxmax_ext(true).unwrap_err(), "argmax"),
        ] {
            assert!(matches!(
                error,
                FrameError::CompatibilityRejected(message)
                    if message == format!("attempt to get {operation} of an empty sequence")
            ));
        }
        if len > 0 {
            assert_eq!(source.argmin_skipna(false).unwrap(), -1);
            assert_eq!(source.argmax_skipna(false).unwrap(), -1);
            assert_eq!(source.idxmin_ext(false).unwrap(), None);
            assert_eq!(source.idxmax_ext(false).unwrap(), None);
        } else {
            assert!(source.argmin_skipna(false).is_err());
            assert!(source.argmax_skipna(false).is_err());
            assert!(source.idxmin_ext(false).is_err());
            assert!(source.idxmax_ext(false).is_err());
        }
    }
}
