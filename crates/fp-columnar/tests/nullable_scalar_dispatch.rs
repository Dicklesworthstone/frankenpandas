use fp_columnar::{ArithmeticOp, Column, ComparisonOp};
use fp_types::{DType, NullKind, Scalar};

fn booleans() -> Column {
    Column::new(
        DType::BoolNullable,
        vec![
            Scalar::Bool(true),
            Scalar::Null(NullKind::Null),
            Scalar::Bool(false),
        ],
    )
    .unwrap()
}

fn assert_missing(column: &Column, expected: &[bool]) {
    let values: Vec<Scalar> = expected.iter().copied().map(Scalar::Bool).collect();
    assert_eq!(column.isna().unwrap().values(), values.as_slice());
    assert_eq!(
        column.count(),
        expected.iter().filter(|&&missing| !missing).count()
    );
}

fn assert_nan(value: &Scalar) {
    assert!(matches!(value, Scalar::Float64(number) if number.is_nan()));
}

#[test]
fn nullable_boolean_float_arithmetic_preserves_mask_and_operand_order() {
    let source = booleans();
    for op in [
        ArithmeticOp::Add,
        ArithmeticOp::Sub,
        ArithmeticOp::Mul,
        ArithmeticOp::Div,
        ArithmeticOp::FloorDiv,
        ArithmeticOp::Mod,
        ArithmeticOp::Pow,
    ] {
        for reflected in [false, true] {
            let result = source
                .binary_scalar(&Scalar::Float64(f64::NAN), op, reflected)
                .expect("nullable boolean arithmetic accepts a floating scalar");
            assert_eq!(result.dtype(), DType::Float64Nullable);
            assert_missing(&result, &[false, true, false]);
            for row in [0, 2] {
                let identity = op == ArithmeticOp::Pow && row == if reflected { 2 } else { 0 };
                if identity {
                    assert_eq!(result.values()[row], Scalar::Float64(1.0));
                } else {
                    assert_nan(&result.values()[row]);
                }
            }
            assert_eq!(result.values()[1], Scalar::Null(NullKind::Null));
        }
    }

    for (reflected, expected) in [(false, [-1.0, -2.0]), (true, [1.0, 2.0])] {
        let result = source
            .binary_scalar(&Scalar::Float64(2.0), ArithmeticOp::Sub, reflected)
            .unwrap();
        assert_eq!(result.dtype(), DType::Float64Nullable);
        assert_missing(&result, &[false, true, false]);
        assert_eq!(result.values()[0], Scalar::Float64(expected[0]));
        assert_eq!(result.values()[2], Scalar::Float64(expected[1]));
    }

    let zeroth = source
        .binary_scalar(&Scalar::Float64(0.0), ArithmeticOp::Pow, false)
        .unwrap();
    assert_eq!(zeroth.dtype(), DType::Float64Nullable);
    assert_missing(&zeroth, &[false, false, false]);
    assert_eq!(zeroth.values(), vec![Scalar::Float64(1.0); 3].as_slice());

    for len in [0, 2] {
        let missing =
            Column::new(DType::BoolNullable, vec![Scalar::Null(NullKind::Null); len]).unwrap();
        let result = missing
            .binary_scalar(&Scalar::Float64(f64::NAN), ArithmeticOp::Add, false)
            .unwrap();
        assert_eq!(result.dtype(), DType::Float64Nullable);
        assert_missing(&result, &vec![true; len]);
    }
}

#[test]
fn nullable_boolean_comparison_distinguishes_nan_from_na() {
    let source = booleans();
    for op in [
        ComparisonOp::Eq,
        ComparisonOp::Ne,
        ComparisonOp::Lt,
        ComparisonOp::Le,
        ComparisonOp::Gt,
        ComparisonOp::Ge,
    ] {
        let result = source
            .compare_scalar(&Scalar::Float64(f64::NAN), op)
            .unwrap();
        assert_eq!(result.dtype(), DType::BoolNullable);
        assert_missing(&result, &[false, true, false]);
        assert_eq!(result.values()[0], Scalar::Bool(op == ComparisonOp::Ne));
        assert_eq!(result.values()[2], Scalar::Bool(op == ComparisonOp::Ne));

        let missing = source
            .compare_scalar(&Scalar::Null(NullKind::Null), op)
            .unwrap();
        assert_eq!(missing.dtype(), DType::BoolNullable);
        assert_missing(&missing, &[true, true, true]);
    }
}

#[test]
fn nullable_float_scalar_nan_na_and_computed_nan_keep_distinct_masks() {
    let source = Column::new(
        DType::Float64Nullable,
        vec![
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(0.0),
        ],
    )
    .unwrap();
    for reflected in [false, true] {
        let nan = source
            .binary_scalar(&Scalar::Float64(f64::NAN), ArithmeticOp::Add, reflected)
            .unwrap();
        assert_eq!(nan.dtype(), DType::Float64Nullable);
        assert_missing(&nan, &[false, true, false]);
        assert_nan(&nan.values()[0]);
        assert_nan(&nan.values()[2]);

        let missing = source
            .binary_scalar(&Scalar::Null(NullKind::Null), ArithmeticOp::Add, reflected)
            .unwrap();
        assert_eq!(missing.dtype(), DType::Float64Nullable);
        assert_missing(&missing, &[true, true, true]);

        let power = source
            .binary_scalar(&Scalar::Null(NullKind::Null), ArithmeticOp::Pow, reflected)
            .unwrap();
        assert_eq!(power.dtype(), DType::Float64Nullable);
        let mask = if reflected {
            [true, true, false]
        } else {
            [false, true, true]
        };
        assert_missing(&power, &mask);
        assert_eq!(
            power.values()[if reflected { 2 } else { 0 }],
            Scalar::Float64(1.0)
        );
    }

    let computed = source
        .binary_scalar(&Scalar::Float64(0.0), ArithmeticOp::Div, false)
        .unwrap()
        .binary_scalar(&Scalar::Float64(1.0), ArithmeticOp::Add, false)
        .unwrap();
    assert_eq!(computed.dtype(), DType::Float64Nullable);
    assert_missing(&computed, &[false, true, false]);
    assert_eq!(computed.values()[0], Scalar::Float64(f64::INFINITY));
    assert_nan(&computed.values()[2]);
}
