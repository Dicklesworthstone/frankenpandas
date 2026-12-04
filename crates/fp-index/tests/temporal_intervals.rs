//! Nanosecond interval identity must survive the scalar, index and serde paths.
use std::collections::HashSet;

use fp_index::{IndexLabel, IntervalIndex};
use fp_types::{
    Interval, IntervalClosed, Scalar, TemporalIntervalKind, nanargmax, nanargmin, nanmax, nanmin,
    nannunique,
};

const BASE: i64 = 1_700_000_000_000_000_000;

fn timestamp(left: i64, right: i64, tz: Option<&str>) -> Interval {
    Interval::datetime(left, right, tz.map(str::to_owned), IntervalClosed::Right).unwrap()
}

#[test]
fn numeric_interval_serde_and_hash_contract_remain_unchanged() {
    let legacy = serde_json::json!({"left": 0.0, "right": 3.0, "closed": "right"});
    let decoded: Interval = serde_json::from_value(legacy.clone()).unwrap();
    assert!(decoded.temporal.is_none());
    assert_eq!(serde_json::to_value(&decoded).unwrap(), legacy);
    let negative_zero = Interval::new(-0.0, 3.0, IntervalClosed::Right);
    let integer = decoded.clone().with_int_endpoints();
    assert_eq!(decoded, negative_zero);
    assert_eq!(decoded, integer);
    assert_eq!(decoded.key(), negative_zero.key());
    assert_eq!(decoded.key(), integer.key());
    assert_eq!(HashSet::from([decoded, negative_zero, integer]).len(), 1);
}

#[test]
fn scalar_and_index_order_agree_on_closure_and_preserve_timezone_dtype() {
    let interval = timestamp(BASE + 1, BASE + 3, Some("UTC"));
    let ordered = [
        IntervalClosed::Both,
        IntervalClosed::Left,
        IntervalClosed::Neither,
        IntervalClosed::Right,
    ];
    for pair in ordered.windows(2) {
        let first = interval.with_closed(pair[0]);
        let second = interval.with_closed(pair[1]);
        assert!(first < second);
        assert_eq!(first.python_cmp(&second), Some(std::cmp::Ordering::Less));
    }
    let dtype = fp_types::IntervalDtype::new(
        fp_types::DType::Datetime64 {
            tz: Some("UTC".to_owned()),
        },
        Some(IntervalClosed::Right),
    );
    assert_eq!(dtype.to_string(), "interval[datetime64[ns, UTC], right]");
}

#[test]
fn adjacent_nanoseconds_remain_distinct_across_scalar_and_serde_paths() {
    let first = timestamp(BASE + 1, BASE + 3, Some("UTC"));
    let second = timestamp(BASE + 3, BASE + 5, Some("UTC"));
    // Both endpoints used to collapse to the same f64 values.
    assert_eq!((first.left, first.right), (second.left, second.right));
    assert_ne!(first, second);
    assert_ne!(first.key(), second.key());
    assert!(first < second);
    assert_eq!(HashSet::from([first.clone(), second.clone()]).len(), 2);
    let values = vec![
        Scalar::Interval(second.clone()),
        Scalar::Interval(first.clone()),
        Scalar::Interval(second.clone()),
    ];
    assert_eq!(nannunique(&values), Scalar::Int64(2));
    assert_eq!(nanargmin(&values), Some(1));
    assert_eq!(nanargmax(&values), Some(0));
    assert_eq!(nanmin(&values), Scalar::Interval(first.clone()));
    assert_eq!(nanmax(&values), Scalar::Interval(second));

    let encoded = serde_json::to_string(&first).unwrap();
    let decoded: Interval = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded.temporal, first.temporal);
    assert_eq!(decoded.key(), first.key());
    assert_eq!(
        decoded.to_string(),
        "(2023-11-14 22:13:20.000000001+00:00, 2023-11-14 22:13:20.000000003+00:00]"
    );
}

#[test]
fn temporal_domains_and_timezone_identity_match_pandas() {
    let utc = timestamp(BASE + 1, BASE + 3, Some("UTC"));
    let eastern = timestamp(BASE + 1, BASE + 3, Some("US/Eastern"));
    let naive = timestamp(BASE + 1, BASE + 3, None);
    let duration = Interval::timedelta(BASE + 1, BASE + 3, IntervalClosed::Right).unwrap();
    assert_eq!(utc, eastern);
    assert_eq!(utc.key(), eastern.key());
    assert!(utc.overlaps(&eastern));
    assert_ne!(utc, naive);
    assert_ne!(naive, duration);
    assert_ne!(duration.key(), naive.key());
    assert!(utc.python_cmp(&naive).is_none());
    assert!(naive.python_cmp(&duration).is_none());
    assert_eq!(eastern.subtype_name(), "datetime64[ns, US/Eastern]");
    assert_eq!(duration.subtype_name(), "timedelta64[ns]");
}

#[test]
fn exact_temporal_containment_overlap_and_arithmetic() {
    let kind = TemporalIntervalKind::Datetime { tz: None };
    let first = timestamp(BASE + 1, BASE + 3, None);
    let second = timestamp(BASE + 3, BASE + 5, None);
    assert!(!first.contains_temporal(BASE + 1, &kind));
    assert!(first.contains_temporal(BASE + 2, &kind));
    assert!(first.contains_temporal(BASE + 3, &kind));
    assert!(!first.contains_temporal(BASE + 4, &kind));
    assert!(!first.contains_temporal(BASE + 2, &TemporalIntervalKind::Timedelta));
    assert!(!first.contains((BASE + 2) as f64));
    assert!(!first.overlaps(&second));
    assert!(first.overlaps(&second.with_closed(IntervalClosed::Both)));
    assert!(!first.is_empty());
    assert_eq!(first.temporal_mid(), Some(BASE + 2));
    assert_eq!(first.temporal_length(), Some(2));
    assert_eq!(first.length(), 2.0);

    let extremes = timestamp(i64::MIN + 1, i64::MAX, None);
    assert_eq!(extremes.temporal_mid(), Some(0));
    assert_eq!(extremes.temporal_length(), None);
    assert!(Interval::timedelta(3, 2, IntervalClosed::Right).is_err());
    assert!(Interval::timedelta(i64::MIN, 2, IntervalClosed::Right).is_err());
    assert!(
        Interval::datetime(0, 1, Some("not/a/zone".to_owned()), IntervalClosed::Right).is_err()
    );
}

#[test]
fn interval_index_preserves_exact_endpoints_lookup_and_metadata() {
    let kind = TemporalIntervalKind::Datetime {
        tz: Some("UTC".to_owned()),
    };
    let index = IntervalIndex::from_temporal_breaks(
        &[BASE + 1, BASE + 3, BASE + 5],
        kind.clone(),
        IntervalClosed::Right,
    )
    .unwrap()
    .set_name("window");
    assert_eq!(index.dtype(), "interval[datetime64[ns, UTC], right]");
    assert_eq!(
        index.left().labels(),
        &[
            IndexLabel::Datetime64(BASE + 1),
            IndexLabel::Datetime64(BASE + 3)
        ]
    );
    assert_eq!(
        index.right().labels(),
        &[
            IndexLabel::Datetime64(BASE + 3),
            IndexLabel::Datetime64(BASE + 5)
        ]
    );
    assert_eq!(
        index.mid().labels(),
        &[
            IndexLabel::Datetime64(BASE + 2),
            IndexLabel::Datetime64(BASE + 4)
        ]
    );
    assert_eq!(
        index.length().labels(),
        &[IndexLabel::Timedelta64(2), IndexLabel::Timedelta64(2)]
    );
    assert_eq!(index.left().tz(), Some("UTC"));
    assert_eq!(index.contains_temporal(BASE + 3, &kind), vec![true, false]);
    assert_eq!(index.get_loc_temporal(BASE + 4, &kind).unwrap(), 1);
    assert_eq!(
        index
            .get_loc_interval(&timestamp(BASE + 3, BASE + 5, Some("US/Eastern")))
            .unwrap(),
        1
    );
    assert!(index.is_unique());
    assert!(index.is_non_overlapping_monotonic());
    assert!(!index.take(&[1, 0]).unwrap().is_monotonic_increasing());
    assert!(index.take(&[1, 0]).unwrap().is_monotonic_decreasing());
    assert_eq!(index.groupby_positions().len(), 2);
    assert_eq!(index.slice(0, 0).dtype(), index.dtype());
    let changed = index.set_closed(IntervalClosed::Both);
    assert!(changed.is_overlapping());
    assert_eq!(changed.values()[0].temporal, index.values()[0].temporal);
    assert_eq!(changed.name(), index.name());
}

#[test]
fn typed_empty_duration_index_and_input_validation() {
    let kind = TemporalIntervalKind::Timedelta;
    let empty =
        IntervalIndex::from_temporal_breaks(&[], kind.clone(), IntervalClosed::Left).unwrap();
    assert_eq!(empty.dtype(), "interval[timedelta64[ns], left]");
    assert!(empty.empty());
    assert_eq!(empty.left().dtype(), "timedelta64[ns]");
    assert_eq!(empty.mid().dtype(), "timedelta64[ns]");
    assert_eq!(empty.length().dtype(), "timedelta64[ns]");
    assert!(
        IntervalIndex::from_temporal_arrays(&[1], &[], kind.clone(), IntervalClosed::Right)
            .is_err()
    );
    assert!(IntervalIndex::from_temporal_breaks(&[2, 1], kind, IntervalClosed::Right).is_err());
}
#[test]
fn temporal_interval_keys_sort_signed_endpoints_and_closures() {
    let negative = Interval::timedelta(-4, -2, IntervalClosed::Right).unwrap();
    let positive = Interval::timedelta(1, 3, IntervalClosed::Right).unwrap();
    assert!(negative.key() < positive.key());
    let negative_date = Interval::datetime(-4, -2, None, IntervalClosed::Right).unwrap();
    let positive_date = Interval::datetime(1, 3, None, IntervalClosed::Right).unwrap();
    assert!(negative_date.key() < positive_date.key());
    let left_closed = Interval::timedelta(-4, -2, IntervalClosed::Left).unwrap();
    assert!(left_closed.key() < negative.key());
}
