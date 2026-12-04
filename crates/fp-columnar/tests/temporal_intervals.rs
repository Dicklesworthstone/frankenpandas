use fp_columnar::{Column, ComparisonOp};
use fp_types::{DType, Interval, IntervalClosed, Scalar};

fn interval(left: i64, right: i64) -> Scalar {
    Scalar::Interval(
        Interval::datetime(left, right, Some("UTC".to_owned()), IntervalClosed::Right).unwrap(),
    )
}

#[test]
fn exact_interval_distinct_membership_and_factorization() {
    let base = 1_700_000_000_000_000_000;
    let first = interval(base + 1, base + 3);
    let second = interval(base + 3, base + 5);
    let column = Column::new(
        DType::Interval,
        vec![first.clone(), second.clone(), first.clone()],
    )
    .unwrap();
    assert_eq!(
        column.unique().unwrap().values(),
        &[first.clone(), second.clone()]
    );
    assert_eq!(
        column.duplicated().unwrap().values(),
        &[Scalar::Bool(false), Scalar::Bool(false), Scalar::Bool(true)]
    );
    assert_eq!(
        column.isin(&[second.clone()]).unwrap().values(),
        &[Scalar::Bool(false), Scalar::Bool(true), Scalar::Bool(false)]
    );
    let (codes, uniques) = column.factorize().unwrap();
    assert_eq!(
        codes.values(),
        &[Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(0)]
    );
    assert_eq!(uniques.values(), &[first.clone(), second]);
    assert_eq!(
        column
            .compare_scalar(&first, ComparisonOp::Eq)
            .unwrap()
            .values(),
        &[Scalar::Bool(true), Scalar::Bool(false), Scalar::Bool(true)]
    );
    assert_eq!(
        column
            .compare_scalar(&first, ComparisonOp::Gt)
            .unwrap()
            .values(),
        &[Scalar::Bool(false), Scalar::Bool(true), Scalar::Bool(false)]
    );
}

#[test]
fn interval_comparison_rejects_incompatible_temporal_domains() {
    let column = Column::new(DType::Interval, vec![interval(1, 3)]).unwrap();
    let duration = Scalar::Interval(Interval::timedelta(1, 3, IntervalClosed::Right).unwrap());
    assert_eq!(
        column
            .compare_scalar(&duration, ComparisonOp::Eq)
            .unwrap()
            .values(),
        &[Scalar::Bool(false)]
    );
    assert_eq!(
        column
            .compare_scalar(&duration, ComparisonOp::Ne)
            .unwrap()
            .values(),
        &[Scalar::Bool(true)]
    );
    assert!(column.compare_scalar(&duration, ComparisonOp::Lt).is_err());
}
