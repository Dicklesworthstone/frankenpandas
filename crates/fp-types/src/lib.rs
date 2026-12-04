#![forbid(unsafe_code)]
#![warn(rustdoc::broken_intra_doc_links)]

//! Foundational value-type abstractions for **frankenpandas** — the
//! enums, structs, and free functions that every other crate
//! (fp-columnar, fp-index, fp-frame, fp-io, ...) consumes when
//! representing scalar data, dtypes, missing values, and time deltas.
//!
//! The types here intentionally stay tiny and dependency-light
//! (`serde`, `thiserror`) so they can sit at the bottom of the
//! workspace dep graph.
//!
//! ## Core value types
//!
//! - [`DType`]: the dtype enum — `Null`, `Bool`, `Int64`, `Float64`,
//!   `Utf8`, `Categorical`, `Timedelta64`, `Datetime64`, `Period`,
//!   `Interval`, `Sparse`. Drives column / series storage decisions
//!   across the workspace.
//! - [`Scalar`]: the per-cell value enum, parameterized by `DType`.
//!   Each variant holds the actual data (`Int64(i64)`, `Float64(f64)`,
//!   `Utf8(String)`, ...) plus the `Null(NullKind)` variant for
//!   missing values.
//! - [`NullKind`]: distinguishes the three pandas missing-value
//!   "flavors" — `Null` (Python `None` / SQL NULL), `NaN`
//!   (floating-point not-a-number), `NaT` (timedelta / datetime
//!   not-a-time). `Scalar::Null(...)` carries the kind so downstream
//!   code can preserve pandas semantics.
//! - [`SparseDType`]: descriptor for sparse-encoded dtypes (paired
//!   value dtype + fill value).
//!
//! ## Time / duration types
//!
//! - [`Timedelta`]: nanosecond-precision duration with arithmetic
//!   helpers ([`Timedelta::add`], [`Timedelta::sub`],
//!   [`Timedelta::mul_scalar`], [`Timedelta::div_scalar`],
//!   [`Timedelta::div_timedelta`]) that propagate `NaT` per pandas
//!   semantics. [`TimedeltaComponents`] breaks a timedelta into
//!   days/hours/minutes/seconds/nanos for display.
//! - [`Timestamp`]: nanosecond-precision wall-clock timestamp with
//!   optional timezone. Includes floor / ceil / round helpers and
//!   `NaT` propagation.
//!
//! ## Dtype inference + casting
//!
//! - [`infer_dtype`]: derive a [`DType`] from a slice of scalars
//!   (used during DataFrame construction).
//! - [`common_dtype`]: pandas-style dtype promotion for binary ops.
//! - [`cast_scalar`] / [`cast_scalar_owned`]: convert a scalar to a
//!   target dtype with explicit error reporting on impossible casts.
//!
//! ## Missing-value helpers
//!
//! Free fns matching `pd.isna` / `pd.notna`, plus fill/drop helpers, plus
//! the `nan*` aggregations ([`nansum`], [`nanmean`], [`nancount`],
//! [`nanmin`], [`nanmax`], [`nanmedian`], [`nanvar`], [`nanstd`])
//! that mirror pandas' missing-aware reductions.
//!
//! ⚠️ Only HALF that list is a module-level pandas surface. `pd.isna` and
//! `pd.notna` are free functions; `pd.fillna` and `pd.dropna` do NOT exist
//! (measured 2.2.3: `AttributeError` on the module) -- pandas exposes fill
//! and drop only as METHODS, `Series.fillna` / `DataFrame.dropna`. The free
//! fns here are an FP convenience, not a pandas mirror.
//!
//! ## Error reporting
//!
//! Errors are explicit enums via `thiserror`: [`TypeError`] for
//! dtype-related failures (incompatible-cast, no-common-dtype) and
//! [`TimedeltaError`] for parse failures.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DType {
    Null,
    Bool,
    /// Nullable boolean extension dtype. Matches pandas `BooleanDtype()`.
    #[serde(rename = "boolean")]
    BoolNullable,
    Int64,
    /// Nullable Int64 extension dtype. Matches pandas `Int64Dtype()` / `pd.NA`.
    #[serde(rename = "Int64")]
    Int64Nullable,
    Float64,
    /// Nullable Float64 extension dtype. Matches pandas `Float64Dtype()` / `pd.NA`.
    ///
    /// Distinct from [`DType::Float64`] the way `Int64Nullable` is distinct from
    /// `Int64`: same 8-byte payload, different missing value. MEASURED, live
    /// pandas 2.2.3 — a Float64 lane stores `pd.NA`, and it does so even when
    /// the input was an explicit NaN:
    ///
    /// ```text
    ///   pd.Series([1.5, None], dtype="Float64")[1]      -> <NA>   (is pd.NA)
    ///   pd.Series([float("nan")], dtype="Float64")[0]   -> <NA>   COERCED
    ///   pd.Series([1.5, None])[1]                       -> nan    (numpy)
    /// ```
    ///
    /// which is why [`Scalar::missing_for_dtype`] gives this dtype
    /// `NullKind::Null` and gives `Float64` `NullKind::NaN`.
    ///
    /// The serde spelling is pandas' spelling: `float64` is the numpy dtype and
    /// `Float64` is the extension dtype, so this rename does NOT collide with
    /// `Float64` — the enum is `rename_all = "snake_case"`, exactly as
    /// `Int64Nullable`/`Int64` already are. (br-frankenpandas-qkqfb)
    #[serde(rename = "Float64")]
    Float64Nullable,
    #[serde(alias = "string", alias = "str")]
    Utf8,
    Categorical,
    Timedelta64,
    /// Nanosecond-precision datetime since Unix epoch.
    ///
    /// A timezone is metadata shared by the whole column; values remain UTC
    /// nanoseconds in the contiguous datetime buffer.
    Datetime64 {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    /// Period ordinal. Matches pandas `period[freq]`. Stores ordinal + frequency code.
    Period,
    /// Numeric interval value. Matches pandas `interval[float64]`.
    Interval,
    Sparse,
}

impl DType {
    /// Returns true if the dtype is numeric (integer or floating point).
    #[must_use]
    pub const fn is_numeric(&self) -> bool {
        matches!(
            self,
            Self::Int64 | Self::Int64Nullable | Self::Float64 | Self::Float64Nullable
        )
    }

    /// Returns true if the dtype is an integer type.
    #[must_use]
    pub const fn is_integer(&self) -> bool {
        matches!(self, Self::Int64 | Self::Int64Nullable)
    }

    /// Returns true if the dtype is a floating point type.
    #[must_use]
    pub const fn is_floating(&self) -> bool {
        matches!(self, Self::Float64 | Self::Float64Nullable)
    }

    /// Returns true if the dtype is boolean.
    #[must_use]
    pub const fn is_bool(&self) -> bool {
        matches!(self, Self::Bool | Self::BoolNullable)
    }

    /// Returns true if the dtype is object/string type.
    #[must_use]
    pub const fn is_object(&self) -> bool {
        matches!(self, Self::Utf8)
    }

    /// Returns true if the dtype is datetime.
    #[must_use]
    pub const fn is_datetime(&self) -> bool {
        matches!(self, Self::Datetime64 { .. })
    }

    /// Returns true if the dtype is timedelta.
    #[must_use]
    pub const fn is_timedelta(&self) -> bool {
        matches!(self, Self::Timedelta64)
    }

    /// Returns true if the dtype is categorical.
    #[must_use]
    pub const fn is_categorical(&self) -> bool {
        matches!(self, Self::Categorical)
    }

    /// Returns true if the dtype is sparse.
    #[must_use]
    pub const fn is_sparse(&self) -> bool {
        matches!(self, Self::Sparse)
    }

    /// Returns true if the dtype is period.
    #[must_use]
    pub const fn is_period(&self) -> bool {
        matches!(self, Self::Period)
    }

    /// Returns true if the dtype is interval.
    #[must_use]
    pub const fn is_interval(&self) -> bool {
        matches!(self, Self::Interval)
    }

    /// Return the dtype name as a string.
    ///
    /// Matches numpy dtype.name property.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::BoolNullable => "boolean",
            Self::Int64 => "int64",
            Self::Int64Nullable => "Int64",
            Self::Float64 => "float64",
            // MEASURED: str(pd.Float64Dtype()) == "Float64", the same
            // capital-letter convention as Int64/boolean.
            Self::Float64Nullable => "Float64",
            Self::Utf8 => "object",
            Self::Datetime64 { .. } => "datetime64[ns]",
            Self::Timedelta64 => "timedelta64[ns]",
            Self::Categorical => "category",
            Self::Period => "period",
            Self::Interval => "interval",
            Self::Sparse => "Sparse",
            Self::Null => "object",
        }
    }

    /// Return the dtype kind character.
    ///
    /// Matches numpy dtype.kind property.
    #[must_use]
    pub const fn kind(&self) -> char {
        match self {
            Self::Bool | Self::BoolNullable => 'b',
            Self::Int64 | Self::Int64Nullable => 'i',
            // MEASURED: pd.Float64Dtype().kind == 'f', matching numpy float64 —
            // the extension dtype reports its underlying kind, exactly as
            // Int64Nullable reports 'i'.
            Self::Float64 | Self::Float64Nullable => 'f',
            Self::Utf8 => 'O',
            Self::Datetime64 { .. } => 'M',
            Self::Timedelta64 => 'm',
            Self::Categorical => 'O',
            Self::Period => 'O',
            Self::Interval => 'O',
            Self::Sparse => 'O',
            Self::Null => 'O',
        }
    }

    /// Return the dtype itemsize in bytes.
    ///
    /// Matches numpy dtype.itemsize property.
    #[must_use]
    pub const fn itemsize(&self) -> usize {
        match self {
            Self::Bool | Self::BoolNullable => 1,
            Self::Int64
            | Self::Int64Nullable
            | Self::Float64
            | Self::Float64Nullable
            | Self::Datetime64 { .. }
            | Self::Timedelta64
            | Self::Period => 8,
            Self::Utf8 | Self::Categorical | Self::Interval | Self::Sparse | Self::Null => 8,
        }
    }

    /// Returns true if this is an extension dtype (categorical, sparse, period, interval, nullable).
    ///
    /// Matches `pd.api.types.is_extension_array_dtype()`.
    #[must_use]
    pub const fn is_extension(&self) -> bool {
        matches!(
            self,
            Self::Categorical
                | Self::Sparse
                | Self::Period
                | Self::Interval
                | Self::Int64Nullable
                | Self::Float64Nullable
                | Self::BoolNullable
        )
    }

    /// Returns true if this is a nullable extension dtype (Int64, boolean).
    ///
    /// Nullable extension dtypes preserve their dtype when nulls are introduced,
    /// unlike numpy dtypes which promote to float64.
    #[must_use]
    pub const fn is_nullable(&self) -> bool {
        matches!(
            self,
            Self::Int64Nullable | Self::Float64Nullable | Self::BoolNullable
        )
    }

    /// Returns the non-nullable equivalent dtype.
    ///
    /// For nullable extension dtypes, returns the numpy equivalent.
    /// For non-nullable dtypes, returns self.
    #[must_use]
    pub fn to_non_nullable(&self) -> Self {
        match self {
            Self::Int64Nullable => Self::Int64,
            Self::Float64Nullable => Self::Float64,
            Self::BoolNullable => Self::Bool,
            other => other.clone(),
        }
    }

    /// Returns the nullable equivalent dtype.
    ///
    /// For numpy int64/bool, returns the nullable extension dtype.
    /// For already-nullable or other dtypes, returns self.
    #[must_use]
    pub fn to_nullable(&self) -> Self {
        match self {
            Self::Int64 => Self::Int64Nullable,
            Self::Float64 => Self::Float64Nullable,
            Self::Bool => Self::BoolNullable,
            other => other.clone(),
        }
    }

    /// Returns true if this is a signed integer type.
    ///
    /// Matches `pd.api.types.is_signed_integer_dtype()`.
    #[must_use]
    pub const fn is_signed_integer(&self) -> bool {
        matches!(self, Self::Int64 | Self::Int64Nullable)
    }

    /// Returns true for the Utf8 dtype.
    ///
    /// ⚠️ NARROWER THAN `pd.api.types.is_string_dtype()`, which the old wording
    /// ("string/object dtype") papered over. MEASURED, live pandas 2.2.3
    /// (CrimsonPine 2026-08-19):
    /// ```text
    ///   Series(['a','b'])                        object    is_string_dtype TRUE
    ///   Series([1,2], dtype=object)              object    is_string_dtype FALSE
    ///   Series(Categorical(['a','b']))           category  is_string_dtype TRUE
    ///   Series(['a','b'], dtype='string')        string    is_string_dtype TRUE
    ///   Series([1,2])                            int64     is_string_dtype FALSE
    /// ```
    /// So pandas is NOT testing "object dtype": an object column holding ints is
    /// FALSE, and a CATEGORICAL column is TRUE. This returns true only for `Utf8`,
    /// which means it disagrees with pandas on a categorical-of-strings.
    ///
    /// Left as-is rather than widened: making this true for `Categorical`
    /// unconditionally would be wrong for a categorical of non-strings, and this
    /// enum carries no element type for its categories to test.
    #[must_use]
    pub const fn is_string_dtype(&self) -> bool {
        matches!(self, Self::Utf8)
    }

    /// Returns true for any real numeric dtype (integer or float).
    ///
    /// Matches `pd.api.types.is_any_real_numeric_dtype()`.
    #[must_use]
    pub const fn is_any_real_numeric(&self) -> bool {
        self.is_numeric()
    }

    /// Returns true for datetime-like dtypes (datetime, timedelta, period).
    ///
    /// Matches `pd.api.types.is_datetime64_any_dtype()` family.
    #[must_use]
    pub const fn is_datetime_like(&self) -> bool {
        matches!(
            self,
            Self::Datetime64 { .. } | Self::Timedelta64 | Self::Period
        )
    }

    /// Return the numpy dtype character code.
    ///
    /// Matches numpy dtype.char property.
    #[must_use]
    pub const fn char(&self) -> char {
        match self {
            Self::Bool | Self::BoolNullable => '?',
            Self::Int64 | Self::Int64Nullable => 'l',
            Self::Float64 | Self::Float64Nullable => 'd',
            Self::Utf8 => 'O',
            Self::Datetime64 { .. } => 'M',
            Self::Timedelta64 => 'm',
            Self::Categorical | Self::Period | Self::Interval | Self::Sparse | Self::Null => 'O',
        }
    }

    /// Return the numpy type number.
    ///
    /// Matches numpy dtype.num property.
    #[must_use]
    pub const fn num(&self) -> i32 {
        match self {
            Self::Bool | Self::BoolNullable => 0,
            Self::Int64 | Self::Int64Nullable => 7,
            Self::Float64 | Self::Float64Nullable => 12,
            Self::Utf8 => 17,
            Self::Datetime64 { .. } => 21,
            Self::Timedelta64 => 22,
            Self::Categorical | Self::Period | Self::Interval | Self::Sparse | Self::Null => 17,
        }
    }

    /// Return the byte order character.
    ///
    /// Matches numpy dtype.byteorder property. Returns '=' (native) for all types.
    #[must_use]
    pub const fn byteorder(&self) -> char {
        '='
    }

    /// Return the numpy dtype string representation.
    ///
    /// Matches numpy dtype.str property.
    #[must_use]
    pub const fn str_repr(&self) -> &'static str {
        match self {
            Self::Bool | Self::BoolNullable => "|b1",
            Self::Int64 | Self::Int64Nullable => "<i8",
            Self::Float64 | Self::Float64Nullable => "<f8",
            Self::Utf8 => "|O8",
            Self::Datetime64 { .. } => "<M8[ns]",
            Self::Timedelta64 => "<m8[ns]",
            Self::Categorical | Self::Period | Self::Interval | Self::Sparse | Self::Null => "|O8",
        }
    }

    /// Construct pandas' timezone-naive `datetime64[ns]` dtype.
    #[must_use]
    pub const fn datetime64_naive() -> Self {
        Self::Datetime64 { tz: None }
    }

    /// Construct a timezone-aware `datetime64[ns, tz]` dtype.
    #[must_use]
    pub fn datetime64_tz(tz: impl Into<String>) -> Self {
        Self::Datetime64 {
            tz: Some(tz.into()),
        }
    }

    /// Return the column-level timezone carried by a datetime dtype.
    #[must_use]
    pub fn timezone(&self) -> Option<&str> {
        match self {
            Self::Datetime64 { tz } => tz.as_deref(),
            _ => None,
        }
    }

    /// Render the pandas dtype spelling, including a timezone when present.
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            Self::Datetime64 { tz: Some(tz) } => format!("datetime64[ns, {tz}]"),
            _ => self.name().to_owned(),
        }
    }
}

impl std::str::FromStr for DType {
    type Err = TypeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        match trimmed {
            "int64" | "int" | "i8" | "integer" | "<i8" => Ok(Self::Int64),
            "Int64" | "Int64Dtype" => Ok(Self::Int64Nullable),
            "float64" | "float" | "f8" | "floating" | "<f8" => Ok(Self::Float64),
            "Float64" | "Float64Dtype" => Ok(Self::Float64Nullable),
            "bool" | "|b1" => Ok(Self::Bool),
            "boolean" | "BooleanDtype" => Ok(Self::BoolNullable),
            "string" | "str" | "object" | "utf8" | "Utf8" | "O" | "|O8" => Ok(Self::Utf8),
            "category" | "categorical" | "CategoricalDtype" => Ok(Self::Categorical),
            "timedelta64" | "timedelta64[ns]" | "timedelta" | "Timedelta" | "<m8[ns]" => {
                Ok(Self::Timedelta64)
            }
            "period" | "Period" => Ok(Self::Period),
            "interval" | "Interval" => Ok(Self::Interval),
            "sparse" | "Sparse" => Ok(Self::Sparse),
            "null" | "Null" => Ok(Self::Null),
            _ if trimmed.starts_with("period[") || trimmed.starts_with("Period[") => {
                Ok(Self::Period)
            }
            _ if trimmed.starts_with("interval[") || trimmed.starts_with("Interval[") => {
                Ok(Self::Interval)
            }
            _ if trimmed.starts_with("sparse[") || trimmed.starts_with("Sparse[") => {
                Ok(Self::Sparse)
            }
            _ if trimmed.starts_with("datetime64")
                || trimmed.starts_with("datetime")
                || trimmed.starts_with("<M8") =>
            {
                if let Some(idx) = trimmed.find(',') {
                    let tz_part = if let Some(rest) = trimmed.get(idx + 1..) {
                        rest.trim().trim_end_matches(']').trim().to_string()
                    } else {
                        String::new()
                    };
                    Ok(Self::Datetime64 { tz: Some(tz_part) })
                } else {
                    Ok(Self::Datetime64 { tz: None })
                }
            }
            _ => Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "DType".to_string(),
            }),
        }
    }
}

impl std::fmt::Display for DType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display_name())
    }
}

/// A numpy numeric dtype narrower than the 64-bit storage a column keeps its
/// values in: pandas' int8 / int16 / int32, uint8 / uint16 / uint32 / uint64
/// and float32, and over a nullable column the masked Int8 ... UInt64 /
/// Float32 (fvsao.23).
///
/// The values stay in the Int64 / Float64 storage (or its nullable form);
/// the width is the dtype pandas reports and confines the values: an integer
/// width holds only values in its range (a cast or arithmetic wraps into it,
/// as numpy does: `astype('int8')` of 300 is 44), float32 only values exactly
/// representable as an `f32` (every result is rounded to the nearest `f32`,
/// which for `+ - * /` and `sqrt` is what float32 arithmetic gives: binary64
/// carries more than 2 * 24 + 2 significand bits, so rounding twice cannot
/// land elsewhere).
///
/// uint64 holds only values below 2**63 in that storage: a larger one would
/// be its negative two's-complement pattern, which every path that does not
/// know the width reads as the negative number, so it is refused instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NumericWidth {
    #[serde(rename = "int8")]
    Int8,
    #[serde(rename = "int16")]
    Int16,
    #[serde(rename = "int32")]
    Int32,
    #[serde(rename = "uint8")]
    UInt8,
    #[serde(rename = "uint16")]
    UInt16,
    #[serde(rename = "uint32")]
    UInt32,
    #[serde(rename = "uint64")]
    UInt64,
    #[serde(rename = "float32")]
    Float32,
}

impl NumericWidth {
    /// Every width, integers first.
    pub const ALL: [Self; 8] = [
        Self::Int8,
        Self::Int16,
        Self::Int32,
        Self::UInt8,
        Self::UInt16,
        Self::UInt32,
        Self::UInt64,
        Self::Float32,
    ];

    /// pandas' dtype name: numpy's (`int32`) over a numpy column, the masked
    /// extension dtype's (`Int32`, `UInt8`, `Float32`) over a nullable one.
    #[must_use]
    pub const fn name(self, nullable: bool) -> &'static str {
        match (self, nullable) {
            (Self::Int8, false) => "int8",
            (Self::Int16, false) => "int16",
            (Self::Int32, false) => "int32",
            (Self::UInt8, false) => "uint8",
            (Self::UInt16, false) => "uint16",
            (Self::UInt32, false) => "uint32",
            (Self::UInt64, false) => "uint64",
            (Self::Float32, false) => "float32",
            (Self::Int8, true) => "Int8",
            (Self::Int16, true) => "Int16",
            (Self::Int32, true) => "Int32",
            (Self::UInt8, true) => "UInt8",
            (Self::UInt16, true) => "UInt16",
            (Self::UInt32, true) => "UInt32",
            (Self::UInt64, true) => "UInt64",
            (Self::Float32, true) => "Float32",
        }
    }

    /// The width and whether it is the masked (nullable) dtype, for a pandas
    /// or numpy dtype name: `int32` / `i4` / `<i4`, `Int32` / `Int32Dtype`,
    /// `float32` / `f4` / `single`, ... `None` for any other name, the 64-bit
    /// ones included (those are [`DType`]'s).
    #[must_use]
    pub fn parse(name: &str) -> Option<(Self, bool)> {
        let name = name.trim();
        let name = name
            .strip_prefix('<')
            .or_else(|| name.strip_prefix('|'))
            .or_else(|| name.strip_prefix('='))
            .unwrap_or(name);
        let found = match name {
            "int8" | "i1" | "byte" => (Self::Int8, false),
            "int16" | "i2" | "short" => (Self::Int16, false),
            "int32" | "i4" | "intc" => (Self::Int32, false),
            "uint8" | "u1" | "ubyte" => (Self::UInt8, false),
            "uint16" | "u2" | "ushort" => (Self::UInt16, false),
            "uint32" | "u4" | "uintc" => (Self::UInt32, false),
            "uint64" | "u8" | "uint" | "ulonglong" | "uintp" => (Self::UInt64, false),
            "float32" | "f4" | "single" => (Self::Float32, false),
            "Int8" | "Int8Dtype" => (Self::Int8, true),
            "Int16" | "Int16Dtype" => (Self::Int16, true),
            "Int32" | "Int32Dtype" => (Self::Int32, true),
            "UInt8" | "UInt8Dtype" => (Self::UInt8, true),
            "UInt16" | "UInt16Dtype" => (Self::UInt16, true),
            "UInt32" | "UInt32Dtype" => (Self::UInt32, true),
            "UInt64" | "UInt64Dtype" => (Self::UInt64, true),
            "Float32" | "Float32Dtype" => (Self::Float32, true),
            _ => return None,
        };
        Some(found)
    }

    /// The storage dtype a column of this width keeps its values in.
    #[must_use]
    pub const fn storage(self, nullable: bool) -> DType {
        match (self.is_float(), nullable) {
            (true, false) => DType::Float64,
            (true, true) => DType::Float64Nullable,
            (false, false) => DType::Int64,
            (false, true) => DType::Int64Nullable,
        }
    }

    /// Whether a column of `dtype` can carry this width: an integer width
    /// over Int64 / Int64Nullable, float32 over Float64 / Float64Nullable.
    #[must_use]
    pub const fn fits_storage(self, dtype: &DType) -> bool {
        if self.is_float() {
            matches!(dtype, DType::Float64 | DType::Float64Nullable)
        } else {
            matches!(dtype, DType::Int64 | DType::Int64Nullable)
        }
    }

    /// numpy's `itemsize`: bytes per element.
    #[must_use]
    pub const fn itemsize(self) -> usize {
        match self {
            Self::Int8 | Self::UInt8 => 1,
            Self::Int16 | Self::UInt16 => 2,
            Self::Int32 | Self::UInt32 | Self::Float32 => 4,
            Self::UInt64 => 8,
        }
    }

    /// numpy's `kind`: `'i'`, `'u'` or `'f'`.
    #[must_use]
    pub const fn kind(self) -> char {
        match self {
            Self::Int8 | Self::Int16 | Self::Int32 => 'i',
            Self::UInt8 | Self::UInt16 | Self::UInt32 | Self::UInt64 => 'u',
            Self::Float32 => 'f',
        }
    }

    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::Float32)
    }

    #[must_use]
    pub const fn is_unsigned(self) -> bool {
        matches!(
            self,
            Self::UInt8 | Self::UInt16 | Self::UInt32 | Self::UInt64
        )
    }

    /// The smallest and largest value an integer width holds in the Int64
    /// storage (uint64's largest is `i64::MAX`, see the type's doc); `None`
    /// for float32.
    #[must_use]
    pub const fn int_bounds(self) -> Option<(i64, i64)> {
        match self {
            Self::Int8 => Some((i8::MIN as i64, i8::MAX as i64)),
            Self::Int16 => Some((i16::MIN as i64, i16::MAX as i64)),
            Self::Int32 => Some((i32::MIN as i64, i32::MAX as i64)),
            Self::UInt8 => Some((0, u8::MAX as i64)),
            Self::UInt16 => Some((0, u16::MAX as i64)),
            Self::UInt32 => Some((0, u32::MAX as i64)),
            Self::UInt64 => Some((0, i64::MAX)),
            Self::Float32 => None,
        }
    }

    /// Whether an integer width holds `value` unchanged.
    #[must_use]
    pub const fn holds_int(self, value: i64) -> bool {
        match self.int_bounds() {
            Some((low, high)) => low <= value && value <= high,
            None => false,
        }
    }

    /// `value` wrapped into an integer width as numpy's casts and integer
    /// arithmetic wrap it (modulo 2**bits, two's complement): int8 of 300 is
    /// 44, uint8 of -5 is 251. Any wrapping i64 result reduces to the right
    /// one, since 2**bits divides 2**64. `None` for float32, and for a uint64
    /// result at or above 2**63 (not held; see the type's doc).
    #[must_use]
    pub const fn wrap_int(self, value: i64) -> Option<i64> {
        match self {
            Self::Int8 => Some(value as i8 as i64),
            Self::Int16 => Some(value as i16 as i64),
            Self::Int32 => Some(value as i32 as i64),
            Self::UInt8 => Some(value as u8 as i64),
            Self::UInt16 => Some(value as u16 as i64),
            Self::UInt32 => Some(value as u32 as i64),
            Self::UInt64 if value >= 0 => Some(value),
            Self::UInt64 | Self::Float32 => None,
        }
    }

    /// `value` rounded to the nearest `f32` (ties to even), as a float32
    /// column holds it: 0.1 is 0.10000000149011612. NaN and infinities stay;
    /// a finite value beyond `f32::MAX` becomes an infinity, as numpy's cast.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn round_f32(value: f64) -> f64 {
        f64::from(value as f32)
    }

    /// The smallest signed integer width holding every value in
    /// `low..=high`, or `None` when only int64 does (`to_numeric(...,
    /// downcast='integer')`).
    #[must_use]
    pub const fn smallest_signed(low: i64, high: i64) -> Option<Self> {
        if low >= i8::MIN as i64 && high <= i8::MAX as i64 {
            Some(Self::Int8)
        } else if low >= i16::MIN as i64 && high <= i16::MAX as i64 {
            Some(Self::Int16)
        } else if low >= i32::MIN as i64 && high <= i32::MAX as i64 {
            Some(Self::Int32)
        } else {
            None
        }
    }

    /// The smallest unsigned integer width holding every value in
    /// `low..=high`, or `None` when a value is negative
    /// (`downcast='unsigned'`).
    #[must_use]
    pub const fn smallest_unsigned(low: i64, high: i64) -> Option<Self> {
        if low < 0 {
            None
        } else if high <= u8::MAX as i64 {
            Some(Self::UInt8)
        } else if high <= u16::MAX as i64 {
            Some(Self::UInt16)
        } else if high <= u32::MAX as i64 {
            Some(Self::UInt32)
        } else {
            Some(Self::UInt64)
        }
    }

    /// pandas' dtype for the codes of a categorical with `categories`
    /// categories: the smallest signed width whose maximum exceeds the
    /// count (codes run -1 .. count - 1; `coerce_indexer_dtype`), so 126
    /// categories are int8 and 127 are int16. `None` means int64.
    #[must_use]
    pub const fn for_category_codes(categories: usize) -> Option<Self> {
        if categories < i8::MAX as usize {
            Some(Self::Int8)
        } else if categories < i16::MAX as usize {
            Some(Self::Int16)
        } else if categories < i32::MAX as usize {
            Some(Self::Int32)
        } else {
            None
        }
    }
}

/// numpy's `pairwise_sum`, the kernel of its float `add.reduce` over a
/// contiguous run, every addition in `T`: below 8 values a running sum from
/// 0; up to 128, eight running sums seeded with the first eight values and
/// stepped over the 8-value blocks, folded as
/// `((r0 + r1) + (r2 + r3)) + ((r4 + r5) + (r6 + r7))`, then the remainder in
/// order; beyond that the two halves (the first a multiple of 8 long) summed
/// apart. pandas' float32 and float64 sums are it bit for bit, where a sum
/// rounded once or added left to right differs in the last place (fvsao.23,
/// br-frankenpandas-9iim6).
#[must_use]
pub fn numpy_pairwise_sum<T>(values: &[T]) -> T
where
    T: Copy + Default + std::ops::Add<Output = T>,
{
    // The same split as `pairwise_range`, over the slice itself (no copy).
    if values.len() <= PAIRWISE_BLOCK {
        return pairwise_block(values);
    }
    let mut half = values.len() / 2;
    half -= half % 8;
    numpy_pairwise_sum(&values[..half]) + numpy_pairwise_sum(&values[half..])
}

/// numpy's `PW_BLOCKSIZE`: runs this long or shorter are summed directly.
const PAIRWISE_BLOCK: usize = 128;

/// [`numpy_pairwise_sum`] over `len` values that numpy reads from one array
/// but fp holds in another shape (a cast, chunks, missing slots as 0):
/// `fill(start, block)` writes values `start..start + block.len()` into each
/// block, at most 128 long, the blocks asked for left to right.
pub fn numpy_pairwise_sum_by<T, F>(len: usize, fill: &F) -> T
where
    T: Copy + Default + std::ops::Add<Output = T>,
    F: Fn(usize, &mut [T]),
{
    pairwise_range(0, len, fill)
}

/// Values `start..start + len` of [`numpy_pairwise_sum_by`].
fn pairwise_range<T, F>(start: usize, len: usize, fill: &F) -> T
where
    T: Copy + Default + std::ops::Add<Output = T>,
    F: Fn(usize, &mut [T]),
{
    if len <= PAIRWISE_BLOCK {
        let mut buffer = [T::default(); PAIRWISE_BLOCK];
        let block = &mut buffer[..len];
        fill(start, block);
        return pairwise_block(block);
    }
    let mut half = len / 2;
    half -= half % 8;
    pairwise_range(start, half, fill) + pairwise_range(start + half, len - half, fill)
}

/// [`numpy_pairwise_sum`] of `term(value)` over `values`, each term made
/// where it is added.
fn numpy_pairwise_sum_of<T, F>(values: &[f64], term: &F) -> T
where
    T: Copy + Default + std::ops::Add<Output = T>,
    F: Fn(f64) -> T,
{
    if values.len() > PAIRWISE_BLOCK {
        let mut half = values.len() / 2;
        half -= half % 8;
        return numpy_pairwise_sum_of(&values[..half], term)
            + numpy_pairwise_sum_of(&values[half..], term);
    }
    let n = values.len();
    if n < 8 {
        return values
            .iter()
            .fold(T::default(), |acc, &value| acc + term(value));
    }
    let mut sums: [T; 8] = std::array::from_fn(|lane| term(values[lane]));
    let whole = n - n % 8;
    for block in values[8..whole].as_chunks::<8>().0 {
        for (sum, &value) in sums.iter_mut().zip(block) {
            *sum = *sum + term(value);
        }
    }
    let folded =
        ((sums[0] + sums[1]) + (sums[2] + sums[3])) + ((sums[4] + sums[5]) + (sums[6] + sums[7]));
    values[whole..]
        .iter()
        .fold(folded, |acc, &value| acc + term(value))
}

/// numpy's pairwise sum of at most 128 contiguous values.
fn pairwise_block<T>(values: &[T]) -> T
where
    T: Copy + Default + std::ops::Add<Output = T>,
{
    let n = values.len();
    if n < 8 {
        return values.iter().fold(T::default(), |acc, &value| acc + value);
    }
    let mut sums = [T::default(); 8];
    sums.copy_from_slice(&values[..8]);
    let whole = n - n % 8;
    for block in values[8..whole].as_chunks::<8>().0 {
        for (sum, &value) in sums.iter_mut().zip(block) {
            *sum = *sum + value;
        }
    }
    let folded =
        ((sums[0] + sums[1]) + (sums[2] + sums[3])) + ((sums[4] + sums[5]) + (sums[6] + sums[7]));
    values[whole..]
        .iter()
        .fold(folded, |acc, &value| acc + value)
}

/// A numeric column's values as pandas' float reductions read them: one
/// buffer or the chunks of one (a `concat` result), float64 or a numpy int64
/// array (read through numpy's int64 -> float64 cast; ints that pandas holds
/// as float64 because one is missing are `Float`).
#[derive(Debug, Clone, Copy)]
pub enum ReductionValues<'a> {
    Float(&'a [f64]),
    Int(&'a [i64]),
    FloatChunks(&'a [&'a [f64]]),
    IntChunks(&'a [&'a [i64]]),
}

impl ReductionValues<'_> {
    fn len(self) -> usize {
        match self {
            Self::Float(values) => values.len(),
            Self::Int(values) => values.len(),
            Self::FloatChunks(chunks) => chunks.iter().map(|chunk| chunk.len()).sum(),
            Self::IntChunks(chunks) => chunks.iter().map(|chunk| chunk.len()).sum(),
        }
    }
}

/// Reads [`ReductionValues`] block by block, left to right (a chunked
/// column's cursor only moves forward).
struct ValueReader<'a> {
    values: ReductionValues<'a>,
    /// The chunk the last block started in and that chunk's first position.
    cursor: std::cell::Cell<(usize, usize)>,
}

impl<'a> ValueReader<'a> {
    fn new(values: ReductionValues<'a>) -> Self {
        Self {
            values,
            cursor: std::cell::Cell::new((0, 0)),
        }
    }

    /// Values `start..start + block.len()` as float64.
    #[allow(clippy::cast_precision_loss)] // numpy's int64 -> float64 cast
    fn read(&self, start: usize, block: &mut [f64]) {
        match self.values {
            ReductionValues::Float(values) => {
                block.copy_from_slice(&values[start..start + block.len()]);
            }
            ReductionValues::Int(values) => {
                for (slot, &value) in block.iter_mut().zip(&values[start..]) {
                    *slot = value as f64;
                }
            }
            ReductionValues::FloatChunks(chunks) => {
                self.read_chunks(chunks, start, block, |slots, values| {
                    slots.copy_from_slice(values);
                });
            }
            ReductionValues::IntChunks(chunks) => {
                self.read_chunks(chunks, start, block, |slots, values| {
                    for (slot, &value) in slots.iter_mut().zip(values) {
                        *slot = value as f64;
                    }
                });
            }
        }
    }

    fn read_chunks<T>(
        &self,
        chunks: &[&[T]],
        start: usize,
        block: &mut [f64],
        copy: impl Fn(&mut [f64], &[T]),
    ) {
        let (mut chunk, mut chunk_start) = self.cursor.get();
        if start < chunk_start {
            (chunk, chunk_start) = (0, 0);
        }
        while start >= chunk_start + chunks[chunk].len() {
            chunk_start += chunks[chunk].len();
            chunk += 1;
        }
        self.cursor.set((chunk, chunk_start));
        let mut filled = 0;
        while filled < block.len() {
            let offset = start + filled - chunk_start;
            let take = (chunks[chunk].len() - offset).min(block.len() - filled);
            copy(
                &mut block[filled..filled + take],
                &chunks[chunk][offset..offset + take],
            );
            filled += take;
            if filled < block.len() {
                chunk_start += chunks[chunk].len();
                chunk += 1;
            }
        }
    }
}

/// How pandas holds a column's missing values, which decides the order its
/// float reductions add in (br-frankenpandas-9iim6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingLayout {
    /// A numpy float64 / int64 array: pandas' nanops fill the missing (NaN,
    /// NaT) slots with 0 in place and sum the whole array, every pairwise
    /// block keeping its position.
    Numpy,
    /// A masked (nullable `Float64` / `Int64`) array: numpy adds each run of
    /// present values onto a running total (`add.reduce(where=)`).
    Masked,
}

/// numpy's buffer for a casting reduction: an int64 array summed as float64
/// is cast, and summed, 8192 values at a time.
const NUMPY_CAST_BUFFER: usize = 8192;

/// pandas' float reductions of one numeric column - `sum`, `mean`, `var`,
/// `std`, `sem`, `skew`, `kurt` - adding in numpy's exact order, so a long
/// column answers pandas' bits rather than a nearby value. Measured against
/// live pandas 2.2.3 / numpy 2.3.5; bead br-frankenpandas-9iim6 holds the
/// model and the alternatives it rejected.
#[derive(Debug, Clone, Copy)]
pub struct PandasReductions<'a> {
    values: ReductionValues<'a>,
    /// Packed presence bits, bit `i % 64` of word `i / 64` for slot `i`;
    /// `None` when every slot is present.
    present: Option<&'a [u64]>,
    /// The float values' NaNs are the missing slots (and some value is one).
    nan_missing: bool,
    layout: MissingLayout,
    len: usize,
    count: usize,
    /// The float total, when the count's sweep already added it.
    total: Option<f64>,
}

impl<'a> PandasReductions<'a> {
    /// A numpy float64 array, its NaNs the missing values (nanops' mask is
    /// `isnan`); read without a presence bitmap.
    #[must_use]
    pub fn numpy_nan_missing(values: ReductionValues<'a>) -> Self {
        let len = values.len();
        let mut reductions = Self {
            values,
            present: None,
            nan_missing: true,
            layout: MissingLayout::Numpy,
            len,
            count: len,
            total: None,
        };
        if let ReductionValues::Float(_) | ReductionValues::FloatChunks(_) = values {
            // One sweep counts the values and adds them, NaN as 0 in place.
            let SumPair(total, count) = reductions.add_reduce(|value| SumPair(value, 1), false);
            reductions.count = count;
            reductions.total = Some(total);
        }
        reductions.nan_missing = reductions.count < len;
        reductions
    }

    /// `present` is the packed presence bits (`None`: all present).
    #[must_use]
    pub fn new(
        values: ReductionValues<'a>,
        present: Option<&'a [u64]>,
        layout: MissingLayout,
    ) -> Self {
        let len = values.len();
        let count = present.map_or(len, |words| {
            let whole: usize = words[..len / 64]
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum();
            let tail = len % 64;
            whole
                + if tail == 0 {
                    0
                } else {
                    (words[len / 64] & ((1_u64 << tail) - 1)).count_ones() as usize
                }
        });
        Self {
            values,
            present: present.filter(|_| count < len),
            nan_missing: false,
            layout,
            len,
            count,
            total: None,
        }
    }

    /// The present values.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    /// The first slot in `from..end` whose presence is `present`, else `end`.
    fn next_slot(&self, from: usize, end: usize, present: bool) -> usize {
        let Some(words) = self.present else {
            return if present { from } else { end };
        };
        let mut i = from;
        while i < end {
            let word = if present {
                words[i / 64]
            } else {
                !words[i / 64]
            };
            let ahead = word >> (i % 64);
            if ahead != 0 {
                return (i + ahead.trailing_zeros() as usize).min(end);
            }
            i += 64 - i % 64;
        }
        end
    }

    /// numpy's `add.reduce` of `term(value)` over the present values, in this
    /// layout's order; `cast_buffered` adds 8192 values at a time onto the
    /// total, as numpy sums an int64 array as float64. A `T` of several sums
    /// adds each in that same order.
    fn add_reduce<T>(&self, term: impl Fn(f64) -> T, cast_buffered: bool) -> T
    where
        T: Copy + Default + std::ops::Add<Output = T>,
    {
        let reader = ValueReader::new(self.values);
        // The values of `first..first + block.len()`, each through `term`.
        let read_terms = |first: usize, block: &mut [T]| {
            let mut values = [0.0_f64; PAIRWISE_BLOCK];
            let values = &mut values[..block.len()];
            reader.read(first, values);
            let terms = block.iter_mut().zip(values.iter());
            if self.nan_missing {
                // The NaN slots are 0, in place.
                for (slot, &value) in terms {
                    *slot = if value.is_nan() {
                        T::default()
                    } else {
                        term(value)
                    };
                }
            } else {
                for (slot, &value) in terms {
                    *slot = term(value);
                }
            }
        };
        let buffer = if cast_buffered {
            NUMPY_CAST_BUFFER
        } else {
            self.len.max(1)
        };
        let mut total = T::default();
        let mut chunk_start = 0;
        while chunk_start < self.len {
            let chunk_end = (chunk_start + buffer).min(self.len);
            match self.layout {
                MissingLayout::Numpy => {
                    if let (ReductionValues::Float(values), None) = (self.values, self.present) {
                        let values = &values[chunk_start..chunk_end];
                        let part = if self.nan_missing {
                            // The NaN slots are 0, in place.
                            let term = |value: f64| {
                                if value.is_nan() {
                                    T::default()
                                } else {
                                    term(value)
                                }
                            };
                            numpy_pairwise_sum_of(values, &term)
                        } else {
                            numpy_pairwise_sum_of(values, &term)
                        };
                        total = total + part;
                        chunk_start = chunk_end;
                        continue;
                    }
                    let fill = |start: usize, block: &mut [T]| {
                        let first = chunk_start + start;
                        read_terms(first, block);
                        // The missing slots are 0, in place.
                        let end = first + block.len();
                        let mut slot = self.next_slot(first, end, false);
                        while slot < end {
                            let run_end = self.next_slot(slot, end, true);
                            block[slot - first..run_end - first].fill(T::default());
                            slot = self.next_slot(run_end, end, false);
                        }
                    };
                    total = total + numpy_pairwise_sum_by(chunk_end - chunk_start, &fill);
                }
                MissingLayout::Masked => {
                    let mut run_start = self.next_slot(chunk_start, chunk_end, true);
                    while run_start < chunk_end {
                        let run_end = self.next_slot(run_start, chunk_end, false);
                        let fill = |start: usize, block: &mut [T]| {
                            read_terms(run_start + start, block);
                        };
                        total = total + numpy_pairwise_sum_by(run_end - run_start, &fill);
                        run_start = self.next_slot(run_end, chunk_end, true);
                    }
                }
            }
            chunk_start = chunk_end;
        }
        total
    }

    /// The values' total as [`Self::add_reduce`] adds them, a present float
    /// buffer summed in place.
    fn total(&self, cast_buffered: bool) -> f64 {
        if let Some(total) = self.total {
            return total;
        }
        if let (ReductionValues::Float(values), None, false) =
            (self.values, self.present, self.nan_missing)
        {
            return 0.0 + numpy_pairwise_sum(values);
        }
        self.add_reduce(|value| value, cast_buffered)
    }

    /// The total `mean` divides: an int64 array's through numpy's cast
    /// buffer (a datetime64's NaT slots are 0 in it).
    fn mean_total(&self) -> f64 {
        let int = matches!(
            self.values,
            ReductionValues::Int(_) | ReductionValues::IntChunks(_)
        );
        self.total(int)
    }

    /// `Series.sum()` of a float column, missing values skipped.
    #[must_use]
    pub fn sum(&self) -> f64 {
        self.total(false)
    }

    /// `Series.mean()`; NaN with no present value.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    pub fn mean(&self) -> f64 {
        if self.count == 0 {
            return f64::NAN;
        }
        self.mean_total() / self.count as f64
    }

    /// nanops' mean of int64 values whose slots holding `missing` (a
    /// datetime64 column's NaT) it fills with 0: the total added as float64
    /// through numpy's cast buffer, 8192 at a time - as [`Self::mean`] adds
    /// an int column - read straight off `values`, over the count of the
    /// others. A filled copy and a presence bitmap the sum only re-zeroed
    /// made a datetime mean 0.37x pandas (br-frankenpandas-vk7y9). NaN when
    /// every slot is missing.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float values and count
    pub fn int64_mean_skipping(values: &[i64], missing: i64) -> f64 {
        let count = values.iter().filter(|&&value| value != missing).count();
        if count == 0 {
            return f64::NAN;
        }
        let mut total = 0.0;
        for chunk in values.chunks(NUMPY_CAST_BUFFER) {
            let fill = |start: usize, block: &mut [f64]| {
                for (slot, &value) in block.iter_mut().zip(&chunk[start..]) {
                    *slot = if value == missing { 0.0 } else { value as f64 };
                }
            };
            total += numpy_pairwise_sum_by(chunk.len(), &fill);
        }
        total / count as f64
    }

    /// `Series.var(ddof=ddof)`; NaN with `ddof` or fewer present values.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    pub fn var(&self, ddof: usize) -> f64 {
        if self.count <= ddof {
            return f64::NAN;
        }
        // nanops casts an int64 array to float64 whole before its mean; the
        // masked var sums int64 values through the cast buffer.
        let total = if self.layout == MissingLayout::Masked {
            self.mean_total()
        } else {
            self.total(false)
        };
        let mean = total / self.count as f64;
        let squares = self.add_reduce(
            |value| {
                let deviation = mean - value;
                deviation * deviation
            },
            false,
        );
        squares / (self.count - ddof) as f64
    }

    /// `Series.std(ddof=ddof)`.
    #[must_use]
    pub fn std(&self, ddof: usize) -> f64 {
        self.var(ddof).sqrt()
    }

    /// This column as nanops reads it: pandas' `sem`, `skew` and `kurt` read
    /// even a masked column with its missing slots filled with 0.
    fn as_numpy(&self) -> Self {
        Self {
            layout: MissingLayout::Numpy,
            ..*self
        }
    }

    /// `Series.sem(ddof=ddof)`: `sqrt(var) / sqrt(count)`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    pub fn sem(&self, ddof: usize) -> f64 {
        self.as_numpy().var(ddof).sqrt() / (self.count as f64).sqrt()
    }

    /// The central sums `(m2, m3 or m4)` of nanskew / nankurt.
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    fn central_moments(&self, fourth: bool) -> (f64, f64) {
        let numpy = self.as_numpy();
        let mean = numpy.total(false) / self.count as f64;
        // Both sums in one sweep: each adds in numpy's order on its own.
        let SumPair(m2, higher) = numpy.add_reduce(
            |value| {
                let deviation = value - mean;
                let square = deviation * deviation;
                let higher = if fourth {
                    square * square
                } else {
                    square * deviation
                };
                SumPair(square, higher)
            },
            false,
        );
        (m2, higher)
    }

    /// `Series.skew()`: pandas' nanskew; NaN below 3 values, 0 for constant
    /// data.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    pub fn skew(&self) -> f64 {
        if self.count < 3 {
            return f64::NAN;
        }
        let (m2, m3) = self.central_moments(false);
        let (m2, m3) = (zero_out_fperr(m2), zero_out_fperr(m3));
        if m2 == 0.0 {
            return 0.0;
        }
        let count = self.count as f64;
        // pandas raises with libm pow (n = 2922 tells it from sqrt); a
        // literal 0.5 exponent would let LLVM substitute sqrt.
        let half = std::hint::black_box(0.5);
        (count * (count - 1.0).powf(half) / (count - 2.0)) * (m3 / m2.powf(1.5))
    }

    /// `Series.kurt()`: pandas' nankurt; NaN below 4 values, 0 when the
    /// denominator vanishes (constant data).
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // pandas' float count
    pub fn kurt(&self) -> f64 {
        if self.count < 4 {
            return f64::NAN;
        }
        let (m2, m4) = self.central_moments(true);
        let count = self.count as f64;
        let numerator = zero_out_fperr(count * (count + 1.0) * (count - 1.0) * m4);
        let denominator = zero_out_fperr((count - 2.0) * (count - 3.0) * (m2 * m2));
        if denominator == 0.0 {
            return 0.0;
        }
        let adjustment = 3.0 * ((count - 1.0) * (count - 1.0)) / ((count - 2.0) * (count - 3.0));
        numerator / denominator - adjustment
    }
}

/// Two sums carried side by side (two float sums, or a float sum and a
/// count), added lane by lane.
#[derive(Debug, Clone, Copy, Default)]
struct SumPair<A, B = A>(A, B);

impl<A: std::ops::Add<Output = A>, B: std::ops::Add<Output = B>> std::ops::Add for SumPair<A, B> {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1)
    }
}

/// A float key's bits spread for an FxHash table: the high half folded
/// into the low (bijective, so equal bits stay equal and distinct stay
/// distinct). An integer-valued float's bits end in up to 52 zeros, which
/// FxHash's multiply keeps where the table takes its bucket from: 100 round
/// keys shared about two buckets, and drop_duplicates / duplicated / groupby
/// of round floats ran 4-6x slower than of fractional ones. The splitmix64
/// finalizer spread them too but cost fractional keys a sixth
/// (br-frankenpandas-mixf64, br-frankenpandas-bss5q.3).
#[must_use]
pub const fn spread_float_bits(bits: u64) -> u64 {
    bits ^ (bits >> 32)
}

/// pandas' `_zero_out_fperr`: a moment below 1e-14 in magnitude is 0.
fn zero_out_fperr(value: f64) -> f64 {
    if value.abs() < 1e-14 { 0.0 } else { value }
}

/// What pandas' default text-to-float64 conversion - `read_csv` /
/// `read_table` with `float_precision=None` or `'high'`, and `to_numeric` of
/// strings - makes of a token (br-frankenpandas-py3c0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PandasDecimal {
    /// A decimal number, converted as pandas converts it.
    Value(f64),
    /// A token that starts as a number but that pandas does not read as a
    /// float: trailing text, an exponent without digits or with more than 17,
    /// a value past float64's range.
    Rejected,
    /// No digits before an exponent: not a decimal (the `inf` / `nan`
    /// spellings, `.`, `-`); the caller's own rules apply.
    NotDecimal,
}

/// Significant digits pandas' converter keeps, leading zeros included;
/// also the most exponent digits it reads.
const PANDAS_DECIMAL_DIGITS: usize = 17;

/// The significand as pandas accumulates it, `x * 10 + d` in float64. While
/// the digits stay within 2^53 every step is exact, so they add as an
/// integer.
#[derive(Default)]
struct PandasSignificand {
    exact: u64,
    float: f64,
    rounding: bool,
    digits: usize,
}

impl PandasSignificand {
    fn push(&mut self, digit: u8) {
        self.digits += 1;
        if !self.rounding {
            let next = self.exact * 10 + u64::from(digit);
            if next <= 1 << 53 {
                self.exact = next;
                return;
            }
            self.rounding = true;
            #[allow(clippy::cast_precision_loss)] // at most 2^53: exact
            let exact = self.exact as f64;
            self.float = exact;
        }
        self.float = self.float * 10.0 + f64::from(digit);
    }

    #[allow(clippy::cast_precision_loss)] // at most 2^53: exact
    fn value(&self) -> f64 {
        if self.rounding {
            self.float
        } else {
            self.exact as f64
        }
    }
}

/// pandas' scaling table: the float64 nearest each `1e0 ..= 1e308`.
static PANDAS_POW10: std::sync::LazyLock<[f64; 309]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|power| format!("1e{power}").parse().unwrap_or(f64::INFINITY))
});

/// pandas' default text-to-float64 conversion of `token` (no surrounding
/// space). It is not correctly rounded: the first 17 digits - leading zeros
/// count - accumulate as `x * 10 + d` in float64 (digits past them in the
/// integer part raise the exponent, in the fraction they are dropped), the
/// exponent is a wrapping 32-bit integer of at most 17 digits, and the value
/// is scaled ONCE by a float64 power of ten: `x * 1e{e}` for `e` up to 308,
/// `x / 1e{-e}` down to -308, `x / 1e{-308-e} / 1e308` down to -616, `+0.0`
/// below that; past 308, or overflowing to infinity, the token is not a
/// float. The sign applies last. Measured against live pandas 2.2.3 over
/// 180k tokens (repr / `%.20e` / `%.25f` / 1-30 digit fractions / leading
/// zeros / exponents to +-640 / wrapping exponents), 0 mismatches;
/// `float()` misses about a third of them.
#[must_use]
pub fn pandas_decimal_to_f64(token: &[u8]) -> PandasDecimal {
    let (negative, body) = match token.first() {
        Some(b'-') => (true, &token[1..]),
        Some(b'+') => (false, &token[1..]),
        _ => (false, token),
    };
    let mut significand = PandasSignificand::default();
    let mut exponent = 0_i32;
    let mut pos = 0;
    while let Some(&byte @ b'0'..=b'9') = body.get(pos) {
        if significand.digits < PANDAS_DECIMAL_DIGITS {
            significand.push(byte - b'0');
        } else {
            exponent = exponent.wrapping_add(1);
        }
        pos += 1;
    }
    let mut seen_digit = pos > 0;
    if body.get(pos) == Some(&b'.') {
        pos += 1;
        while let Some(&byte @ b'0'..=b'9') = body.get(pos) {
            if significand.digits < PANDAS_DECIMAL_DIGITS {
                significand.push(byte - b'0');
                exponent = exponent.wrapping_sub(1);
            }
            seen_digit = true;
            pos += 1;
        }
    }
    if !seen_digit {
        return PandasDecimal::NotDecimal;
    }
    if let Some(b'e' | b'E') = body.get(pos) {
        pos += 1;
        let negative_exponent = match body.get(pos) {
            Some(b'-') => {
                pos += 1;
                true
            }
            Some(b'+') => {
                pos += 1;
                false
            }
            _ => false,
        };
        let start = pos;
        let mut written = 0_i32;
        while pos - start < PANDAS_DECIMAL_DIGITS
            && let Some(&byte @ b'0'..=b'9') = body.get(pos)
        {
            written = written
                .wrapping_mul(10)
                .wrapping_add(i32::from(byte - b'0'));
            pos += 1;
        }
        if pos == start {
            return PandasDecimal::Rejected;
        }
        exponent = exponent.wrapping_add(if negative_exponent {
            written.wrapping_neg()
        } else {
            written
        });
    }
    if pos != body.len() {
        return PandasDecimal::Rejected;
    }
    let value = significand.value();
    let pow10 = |power: i32| PANDAS_POW10[power.unsigned_abs() as usize];
    let magnitude = match exponent {
        309.. => return PandasDecimal::Rejected,
        0.. => value * pow10(exponent),
        -308.. => value / pow10(exponent),
        -616.. => value / pow10(-308 - exponent) / pow10(308),
        _ => return PandasDecimal::Value(0.0),
    };
    if magnitude.is_infinite() {
        return PandasDecimal::Rejected;
    }
    PandasDecimal::Value(if negative { -magnitude } else { magnitude })
}

/// An integer cell of a column pandas reads as float64 (one of its cells is
/// fractional): the integer's digits through [`pandas_decimal_to_f64`],
/// exact up to 2^53.
#[must_use]
#[allow(clippy::cast_precision_loss)] // at most 2^53, or 19 digits: a value
pub fn pandas_int_to_f64(value: i64) -> f64 {
    if value.unsigned_abs() <= 1 << 53 {
        return value as f64;
    }
    match pandas_decimal_to_f64(value.to_string().as_bytes()) {
        PandasDecimal::Value(parsed) => parsed,
        // 19 digits at most: always a value.
        PandasDecimal::Rejected | PandasDecimal::NotDecimal => value as f64,
    }
}

/// A numeric column's numpy dtype as numpy's promotion sees it: kind and
/// bits. The 64-bit ones are a column without a [`NumericWidth`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumpyNumeric {
    Bool,
    Int(u8),
    UInt(u8),
    Float(u8),
}

impl NumpyNumeric {
    /// The numpy dtype of a column of `dtype` carrying `width`; `None` for a
    /// column that is not bool, integer or float (or a width its storage
    /// cannot carry).
    #[must_use]
    pub const fn of(dtype: &DType, width: Option<NumericWidth>) -> Option<Self> {
        match (dtype, width) {
            (DType::Bool | DType::BoolNullable, None) => Some(Self::Bool),
            (DType::Int64 | DType::Int64Nullable, None) => Some(Self::Int(64)),
            (DType::Float64 | DType::Float64Nullable, None) => Some(Self::Float(64)),
            (DType::Int64 | DType::Int64Nullable, Some(width)) if !width.is_float() => {
                Some(Self::of_width(width))
            }
            (DType::Float64 | DType::Float64Nullable, Some(NumericWidth::Float32)) => {
                Some(Self::Float(32))
            }
            _ => None,
        }
    }

    #[must_use]
    pub const fn of_width(width: NumericWidth) -> Self {
        match width {
            NumericWidth::Int8 => Self::Int(8),
            NumericWidth::Int16 => Self::Int(16),
            NumericWidth::Int32 => Self::Int(32),
            NumericWidth::UInt8 => Self::UInt(8),
            NumericWidth::UInt16 => Self::UInt(16),
            NumericWidth::UInt32 => Self::UInt(32),
            NumericWidth::UInt64 => Self::UInt(64),
            NumericWidth::Float32 => Self::Float(32),
        }
    }

    /// The width a column of this numpy dtype carries: `None` for bool,
    /// int64 and float64.
    #[must_use]
    pub const fn width(self) -> Option<NumericWidth> {
        match self {
            Self::Int(8) => Some(NumericWidth::Int8),
            Self::Int(16) => Some(NumericWidth::Int16),
            Self::Int(32) => Some(NumericWidth::Int32),
            Self::UInt(8) => Some(NumericWidth::UInt8),
            Self::UInt(16) => Some(NumericWidth::UInt16),
            Self::UInt(32) => Some(NumericWidth::UInt32),
            Self::UInt(64) => Some(NumericWidth::UInt64),
            Self::Float(32) => Some(NumericWidth::Float32),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::Float(_))
    }

    /// numpy's `result_type` of two arrays: the smallest dtype holding both
    /// (bool yields to anything; int8 + uint8 is int16, int64 + uint64
    /// float64; float32 holds integers of up to 16 bits, a wider integer
    /// makes it float64).
    #[must_use]
    pub const fn result_type(self, other: Self) -> Self {
        const fn wider(a: u8, b: u8) -> u8 {
            if a > b { a } else { b }
        }
        match (self, other) {
            (Self::Bool, x) | (x, Self::Bool) => x,
            (Self::Int(a), Self::Int(b)) => Self::Int(wider(a, b)),
            (Self::UInt(a), Self::UInt(b)) => Self::UInt(wider(a, b)),
            (Self::Int(signed), Self::UInt(unsigned))
            | (Self::UInt(unsigned), Self::Int(signed)) => {
                if signed > unsigned {
                    Self::Int(signed)
                } else if unsigned < 64 {
                    Self::Int(wider(signed, unsigned * 2))
                } else {
                    Self::Float(64)
                }
            }
            (Self::Float(a), Self::Float(b)) => Self::Float(wider(a, b)),
            (Self::Float(bits), Self::Int(int_bits) | Self::UInt(int_bits))
            | (Self::Int(int_bits) | Self::UInt(int_bits), Self::Float(bits)) => {
                if int_bits <= 16 {
                    Self::Float(bits)
                } else {
                    Self::Float(64)
                }
            }
        }
    }

    /// The dtype of this array combined with a Python `int` (NEP 50: the
    /// Python scalar is weak, the array's dtype wins; bool becomes int64).
    /// Whether the int fits that dtype is the caller's check.
    #[must_use]
    pub const fn with_python_int(self) -> Self {
        match self {
            Self::Bool => Self::Int(64),
            other => other,
        }
    }

    /// The dtype of this array combined with a Python `float`: a float
    /// array keeps its dtype (float32 + 0.2 is float32), anything else is
    /// float64.
    #[must_use]
    pub const fn with_python_float(self) -> Self {
        match self {
            Self::Float(bits) => Self::Float(bits),
            _ => Self::Float(64),
        }
    }
}

/// Trait for types that carry or represent a [`DType`].
pub trait AsDType {
    /// Return the corresponding [`DType`].
    fn as_dtype(&self) -> DType;
}

impl AsDType for DType {
    fn as_dtype(&self) -> DType {
        self.clone()
    }
}

impl AsDType for &DType {
    fn as_dtype(&self) -> DType {
        (*self).clone()
    }
}

impl AsDType for &str {
    fn as_dtype(&self) -> DType {
        self.parse::<DType>().unwrap_or(DType::Utf8)
    }
}

impl AsDType for String {
    fn as_dtype(&self) -> DType {
        self.as_str().as_dtype()
    }
}

pub mod api {
    //! Public pandas API modules (`pandas.api.*`).

    pub mod types {
        //! Dtype inspection and conversion functions (`pandas.api.types`).

        use crate::{AsDType, DType, Scalar, TypeError};

        /// Matches `pd.api.types.is_bool_dtype`.
        #[must_use]
        pub fn is_bool_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_bool()
        }

        /// Matches `pd.api.types.is_numeric_dtype`.
        #[must_use]
        pub fn is_numeric_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_numeric()
        }

        /// Matches `pd.api.types.is_integer_dtype`.
        #[must_use]
        pub fn is_integer_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_integer()
        }

        /// Matches `pd.api.types.is_signed_integer_dtype`.
        #[must_use]
        pub fn is_signed_integer_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_signed_integer()
        }

        /// Matches `pd.api.types.is_unsigned_integer_dtype`.
        #[must_use]
        pub fn is_unsigned_integer_dtype(_dtype: &impl AsDType) -> bool {
            false
        }

        /// Matches `pd.api.types.is_float_dtype`.
        #[must_use]
        pub fn is_float_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_floating()
        }

        /// Matches `pd.api.types.is_string_dtype`.
        #[must_use]
        pub fn is_string_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_string_dtype()
        }

        /// Matches `pd.api.types.is_datetime64_any_dtype`.
        #[must_use]
        pub fn is_datetime64_any_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_datetime()
        }

        /// Matches `pd.api.types.is_datetime64_dtype`.
        #[must_use]
        pub fn is_datetime64_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_datetime()
        }

        /// Matches `pd.api.types.is_datetime64_ns_dtype`.
        #[must_use]
        pub fn is_datetime64_ns_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_datetime()
        }

        /// Matches `pd.api.types.is_timedelta64_dtype`.
        #[must_use]
        pub fn is_timedelta64_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_timedelta()
        }

        /// Matches `pd.api.types.is_timedelta64_ns_dtype`.
        #[must_use]
        pub fn is_timedelta64_ns_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_timedelta()
        }

        /// Matches `pd.api.types.is_period_dtype`.
        #[must_use]
        pub fn is_period_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_period()
        }

        /// Matches `pd.api.types.is_categorical_dtype`.
        #[must_use]
        pub fn is_categorical_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_categorical()
        }

        /// Matches `pd.api.types.is_interval_dtype`.
        #[must_use]
        pub fn is_interval_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_interval()
        }

        /// Matches `pd.api.types.is_sparse`.
        #[must_use]
        pub fn is_sparse(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_sparse()
        }

        /// Matches `pd.api.types.is_extension_array_dtype`.
        #[must_use]
        pub fn is_extension_array_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_extension()
        }

        /// Matches `pd.api.types.is_object_dtype`.
        #[must_use]
        pub fn is_object_dtype(dtype: &impl AsDType) -> bool {
            dtype.as_dtype().is_object()
        }

        /// Matches `pd.api.types.is_int64_dtype`.
        #[must_use]
        pub fn is_int64_dtype(dtype: &impl AsDType) -> bool {
            matches!(dtype.as_dtype(), DType::Int64 | DType::Int64Nullable)
        }

        /// Matches `pd.api.types.is_dtype_equal`.
        #[must_use]
        pub fn is_dtype_equal(source: &impl AsDType, target: &impl AsDType) -> bool {
            source.as_dtype() == target.as_dtype()
        }

        /// Matches `pd.api.types.is_scalar`.
        #[must_use]
        pub const fn is_scalar(_scalar: &Scalar) -> bool {
            true
        }

        /// Convert a string specification into a pandas DType. Matches `pd.api.types.pandas_dtype`.
        ///
        /// # Errors
        ///
        /// Returns [`TypeError::ValueNotParseable`] if the string cannot be parsed as a valid dtype.
        pub fn pandas_dtype(name: &str) -> Result<DType, TypeError> {
            name.parse::<DType>()
        }

        /// Infer the dtype kind of a slice of scalars. Matches `pd.api.types.infer_dtype`.
        #[must_use]
        pub fn infer_dtype(scalars: &[Scalar], skipna: bool) -> &'static str {
            if scalars.is_empty() {
                return "empty";
            }
            let mut has_int = false;
            let mut has_float = false;
            let mut has_bool = false;
            let mut has_str = false;
            let mut has_ts = false;
            let mut has_td = false;
            let mut has_period = false;
            let mut count = 0;

            for s in scalars {
                if s.is_null() {
                    if !skipna {
                        return "mixed";
                    }
                    continue;
                }
                count += 1;
                match s {
                    Scalar::Bool(_) => has_bool = true,
                    Scalar::Int64(_) => has_int = true,
                    Scalar::Float64(_) => has_float = true,
                    Scalar::Utf8(_) => has_str = true,
                    Scalar::Datetime64(_) => has_ts = true,
                    Scalar::Timedelta64(_) => has_td = true,
                    Scalar::Period(_) => has_period = true,
                    _ => {}
                }
            }

            if count == 0 {
                return "empty";
            }
            if has_bool && !has_int && !has_float && !has_str && !has_ts && !has_td && !has_period {
                return "boolean";
            }
            if has_int && !has_float && !has_bool && !has_str && !has_ts && !has_td && !has_period {
                return "integer";
            }
            if (has_float || (has_int && has_float))
                && !has_bool
                && !has_str
                && !has_ts
                && !has_td
                && !has_period
            {
                return "floating";
            }
            if has_str && !has_int && !has_float && !has_bool && !has_ts && !has_td && !has_period {
                return "string";
            }
            if has_ts && !has_int && !has_float && !has_bool && !has_str && !has_td && !has_period {
                return "datetime64";
            }
            if has_td && !has_int && !has_float && !has_bool && !has_str && !has_ts && !has_period {
                return "timedelta64";
            }
            if has_period && !has_int && !has_float && !has_bool && !has_str && !has_ts && !has_td {
                return "period";
            }
            "mixed"
        }

        /// Convenience helper for 64-bit float types (`pd.api.types.is_float64_dtype` does NOT exist in pandas; see [`is_float_dtype`]).
        #[must_use]
        pub fn is_float64_dtype(dtype: &impl AsDType) -> bool {
            matches!(dtype.as_dtype(), DType::Float64 | DType::Float64Nullable)
        }

        /// Convenience helper for 32-bit integer types (`pd.api.types.is_int32_dtype` does NOT exist in pandas; see [`is_integer_dtype`]).
        #[must_use]
        pub fn is_int32_dtype(_dtype: &impl AsDType) -> bool {
            false
        }

        /// Matches `pd.api.types.is_number`.
        #[must_use]
        pub fn is_number(scalar: &Scalar) -> bool {
            scalar.is_numeric() || matches!(scalar, Scalar::Bool(_))
        }

        /// Matches `pd.api.types.is_bool`.
        #[must_use]
        pub fn is_bool(scalar: &Scalar) -> bool {
            matches!(scalar, Scalar::Bool(_))
        }

        /// Matches `pd.api.types.is_integer`.
        #[must_use]
        pub fn is_integer(scalar: &Scalar) -> bool {
            matches!(scalar, Scalar::Int64(_))
        }

        /// Matches `pd.api.types.is_float`.
        #[must_use]
        pub fn is_float(scalar: &Scalar) -> bool {
            matches!(scalar, Scalar::Float64(_))
        }
    }

    pub mod extensions {
        //! Extension arrays and accessor registration hooks (`pandas.api.extensions`).

        /// Compatibility registration hook for DataFrame accessors matching `pd.api.extensions.register_dataframe_accessor`.
        pub fn register_dataframe_accessor(_name: &str) {}

        /// Compatibility registration hook for Series accessors matching `pd.api.extensions.register_series_accessor`.
        pub fn register_series_accessor(_name: &str) {}

        /// Compatibility registration hook for Index accessors matching `pd.api.extensions.register_index_accessor`.
        pub fn register_index_accessor(_name: &str) {}
    }

    pub mod indexers {
        //! Custom window and rolling indexers (`pandas.api.indexers`).

        /// Base specification for window indexers, matching `pd.api.indexers.BaseIndexer`.
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct BaseIndexer {
            pub window_size: usize,
            pub step: usize,
        }

        impl BaseIndexer {
            #[must_use]
            pub const fn new(window_size: usize, step: usize) -> Self {
                Self { window_size, step }
            }
        }

        /// Fixed forward-looking window indexer, matching `pd.api.indexers.FixedForwardWindowIndexer`.
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct FixedForwardWindowIndexer {
            pub window_size: usize,
        }

        impl FixedForwardWindowIndexer {
            #[must_use]
            pub const fn new(window_size: usize) -> Self {
                Self { window_size }
            }
        }

        /// Variable offset window indexer, matching `pd.api.indexers.VariableOffsetWindowIndexer`.
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct VariableOffsetWindowIndexer {
            pub index_offset: i64,
        }

        impl VariableOffsetWindowIndexer {
            #[must_use]
            pub const fn new(index_offset: i64) -> Self {
                Self { index_offset }
            }
        }
    }
}

pub use api::types::pandas_dtype;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SparseDType {
    pub value_dtype: DType,
    pub fill_value: Scalar,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<NumericWidth>,
    /// Numpy scalar type of the fill, when it is not a Python scalar.
    /// Kept with the descriptor so arithmetic, snapshots and gathers retain
    /// the fill's boxing and numpy promotion behavior independently of the
    /// stored subtype (e.g. float32 values with a numpy.float64 fill).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_numpy_dtype: Option<String>,
}

impl SparseDType {
    /// Construct a pandas-style sparse dtype descriptor.
    ///
    /// This records the logical dense value dtype plus the scalar value that is
    /// elided from storage. The concrete sparse column representation lives in
    /// fp-columnar; this descriptor is the shared public contract.
    pub fn new(value_dtype: DType, fill_value: Scalar) -> Result<Self, TypeError> {
        if matches!(value_dtype, DType::Null | DType::Sparse) {
            return Err(TypeError::InvalidSparseValueDType { dtype: value_dtype });
        }

        let fill_value = if fill_value.is_missing() {
            Scalar::missing_for_dtype(value_dtype.clone())
        } else {
            cast_scalar_owned(fill_value, value_dtype.clone())?
        };

        Ok(Self {
            value_dtype,
            fill_value,
            width: None,
            fill_numpy_dtype: None,
        })
    }

    /// Render the pandas dtype name, `Sparse[<subtype>, <fill>]`.
    ///
    /// br-frankenpandas-3gxc6. [`DType::name`] can only answer `"Sparse"`: it
    /// is a `const fn` returning `&'static str` and `DType::Sparse` carries no
    /// payload, so the subtype and fill value — which live here — are lost by
    /// the time a caller has a bare [`DType`]. pandas never spells the bare
    /// form; even `pd.Series([1.5, 0.0]).astype("Sparse")` resolves to
    /// `Sparse[float64, nan]`.
    ///
    /// MEASURED, live pandas 2.2.3, `str(dtype)` / `dtype.name`:
    ///
    /// ```text
    ///   SparseDtype("int64",   0)     -> Sparse[int64, 0]
    ///   SparseDtype("int64",   7)     -> Sparse[int64, 7]
    ///   SparseDtype("float64", nan)   -> Sparse[float64, nan]
    ///   SparseDtype("float64", 0.0)   -> Sparse[float64, 0.0]
    ///   SparseDtype("bool",    False) -> Sparse[bool, False]
    ///   SparseDtype(object,    nan)   -> Sparse[object, nan]
    /// ```
    ///
    /// The fill is rendered by `scalar_to_string_for_astype`, which already
    /// spells every one of those cases the way pandas does in this position:
    /// `True`/`False` capitalised, integers bare, lowercase `nan`, and the
    /// trailing `.0` preserved on whole floats. Deliberately reusing it rather
    /// than writing a second float formatter — a divergence between the two
    /// would surface as a dtype name that no longer round-trips.
    #[must_use]
    pub fn pandas_name(&self) -> String {
        let subtype = self
            .width
            .map_or(self.value_dtype.name(), |width| width.name(false));
        let fill = match &self.fill_value {
            Scalar::Utf8(value) if value.contains('\'') && !value.contains('"') => {
                format!("{value:?}")
            }
            Scalar::Utf8(value) => format!(
                "'{}'",
                value
                    .replace('\\', "\\\\")
                    .replace('\'', "\\'")
                    .replace('\n', "\\n")
                    .replace('\r', "\\r")
                    .replace('\t', "\\t")
            ),
            value => scalar_to_string_for_astype(value.clone()),
        };
        format!("Sparse[{}, {}]", subtype, fill)
    }
}

impl AsDType for SparseDType {
    fn as_dtype(&self) -> DType {
        DType::Sparse
    }
}

/// Pandas-equivalent categorical dtype descriptor (`pd.CategoricalDtype`).
///
/// Encapsulates the optional category vocabulary and ordering semantics.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct CategoricalDtype {
    pub categories: Option<Vec<String>>,
    pub ordered: bool,
}

pub type CategoricalDType = CategoricalDtype;

impl CategoricalDtype {
    /// Construct a new `CategoricalDtype`.
    #[must_use]
    pub const fn new(categories: Option<Vec<String>>, ordered: bool) -> Self {
        Self {
            categories,
            ordered,
        }
    }

    /// Return categories if known.
    #[must_use]
    pub fn categories(&self) -> Option<&[String]> {
        self.categories.as_deref()
    }

    /// Return whether this categorical is ordered.
    #[must_use]
    pub const fn ordered(&self) -> bool {
        self.ordered
    }

    /// Return the pandas dtype string name (`"category"`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        "category"
    }

    /// Return the pandas kind character (`"O"`).
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        "O"
    }
}

impl AsDType for CategoricalDtype {
    fn as_dtype(&self) -> DType {
        DType::Categorical
    }
}

impl std::fmt::Display for CategoricalDtype {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ord_str = if self.ordered { "True" } else { "False" };
        match &self.categories {
            Some(cats) => write!(
                f,
                "CategoricalDtype(categories={cats:?}, ordered={ord_str})"
            ),
            None => write!(f, "CategoricalDtype(categories=None, ordered={ord_str})"),
        }
    }
}

/// Pandas-equivalent period dtype descriptor (`pd.PeriodDtype`).
///
/// Represents time period durations with a specific frequency (default `"D"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PeriodDtype {
    pub freq: String,
}

pub type PeriodDType = PeriodDtype;

impl PeriodDtype {
    /// Construct a new `PeriodDtype` with given frequency.
    #[must_use]
    pub fn new(freq: impl Into<String>) -> Self {
        Self { freq: freq.into() }
    }

    /// Return the period frequency string.
    #[must_use]
    pub fn freq(&self) -> &str {
        &self.freq
    }

    /// Return the pandas dtype string name (`period[<freq>]`).
    #[must_use]
    pub fn name(&self) -> String {
        format!("period[{}]", self.freq)
    }

    /// Return the pandas kind character (`"O"`).
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        "O"
    }
}

impl Default for PeriodDtype {
    fn default() -> Self {
        Self {
            freq: "D".to_string(),
        }
    }
}

impl AsDType for PeriodDtype {
    fn as_dtype(&self) -> DType {
        DType::Period
    }
}

impl std::fmt::Display for PeriodDtype {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "period[{}]", self.freq)
    }
}

/// Pandas-equivalent interval dtype descriptor (`pd.IntervalDtype`).
///
/// Encapsulates the interval subtype and endpoint closure behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntervalDtype {
    pub subtype: DType,
    pub closed: Option<IntervalClosed>,
}

pub type IntervalDType = IntervalDtype;

impl IntervalDtype {
    /// Construct a new `IntervalDtype`.
    #[must_use]
    pub const fn new(subtype: DType, closed: Option<IntervalClosed>) -> Self {
        Self { subtype, closed }
    }

    /// Return the interval subtype.
    #[must_use]
    pub const fn subtype(&self) -> &DType {
        &self.subtype
    }

    /// Return the endpoint closure convention.
    #[must_use]
    pub const fn closed(&self) -> Option<IntervalClosed> {
        self.closed
    }

    /// Return the pandas dtype string name (`"interval"`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        "interval"
    }

    /// Return the pandas kind character (`"O"`).
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        "O"
    }
}

impl Default for IntervalDtype {
    fn default() -> Self {
        Self {
            subtype: DType::Float64,
            closed: Some(IntervalClosed::Right),
        }
    }
}

impl AsDType for IntervalDtype {
    fn as_dtype(&self) -> DType {
        DType::Interval
    }
}

impl std::fmt::Display for IntervalDtype {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.closed {
            Some(c) => write!(f, "interval[{}, {c}]", self.subtype.display_name()),
            None => write!(f, "interval[{}]", self.subtype.display_name()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NullKind {
    Null,
    NaN,
    NaT,
}

/// JSON spelling of a `Scalar::Float64` payload. JSON has no infinity:
/// serde_json writes a non-finite `f64` as `null` and cannot read that back,
/// so a division-by-zero answer could not travel through a fixture or the
/// oracle at all. ±inf is spelled `"inf"` / `"-inf"` (the pandas oracle emits
/// the same strings); finite values and NaN serialize exactly as before, and
/// the `null` serde_json writes for NaN now reads back as NaN.
/// (br-frankenpandas-rc0923-epic-rust-parity-bugs-4qg5w.3)
mod float64_json {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        if value.is_infinite() {
            serializer.serialize_str(if value.is_sign_positive() {
                "inf"
            } else {
                "-inf"
            })
        } else {
            serializer.serialize_f64(*value)
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Number(f64),
        Text(String),
        Null(()),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        match Repr::deserialize(deserializer)? {
            Repr::Number(value) => Ok(value),
            Repr::Text(text) => match text.as_str() {
                "inf" => Ok(f64::INFINITY),
                "-inf" => Ok(f64::NEG_INFINITY),
                other => Err(D::Error::custom(format!(
                    "float64 value must be a number, \"inf\" or \"-inf\", got {other:?}"
                ))),
            },
            Repr::Null(()) => Ok(f64::NAN),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Scalar {
    Null(NullKind),
    Bool(bool),
    Int64(i64),
    Float64(#[serde(with = "float64_json")] f64),
    #[serde(alias = "string", alias = "str")]
    Utf8(String),
    Timedelta64(i64),
    /// Nanoseconds since Unix epoch. Matches pandas `datetime64[ns]`.
    /// Uses `Timestamp::NAT` (i64::MIN) for missing values.
    Datetime64(i64),
    /// Period value (ordinal + frequency). A `Period` whose `ordinal` is
    /// `i64::MIN` is NaT (missing). The frequency is carried so writers can
    /// render the pandas calendar string (`2024Q1`, `2024-03`, ...) — the
    /// calendar string is not recoverable from the ordinal alone, since
    /// different frequencies share overlapping ordinal axes.
    Period(Period),
    /// Numeric interval value. Missing values remain `Scalar::Null`.
    Interval(Interval),
    /// A pandas object cell none of the kinds above holds: a list
    /// (`str.split`'s cells, `Series([[1, 2], [3]])`) or a host-language
    /// value the core only carries (fvsao.33).
    Object(ObjectValue),
}

/// A pandas object cell that is not one of [`Scalar`]'s value kinds: a list,
/// or a value of the host language (a Python `datetime.date`, dict, numpy
/// dtype) that the core carries without reading (fvsao.33).
#[derive(Clone)]
pub enum ObjectValue {
    /// A list of values, compared and printed as Python's list.
    List(std::sync::Arc<[Scalar]>),
    /// A bytes value, compared and printed as Python's bytes (`b'ab'`):
    /// `str.encode`'s cells. The core reads it, so a bytes column needs no
    /// host (4qg5w.8).
    Bytes(std::sync::Arc<[u8]>),
    /// A host-language value, opaque to the core.
    Host(HostValue),
}

/// A host-language value an object cell carries - the Python binding's
/// objects: compared and printed by the host itself.
pub trait HostObject: Send + Sync {
    /// `self == other` in the host language.
    fn host_eq(&self, other: &dyn HostObject) -> bool;
    /// The host's `repr` (`datetime.date(2024, 1, 5)`).
    fn host_repr(&self) -> String;
    /// The host's `str` (`2024-01-05`), what `astype(str)` makes of it.
    fn host_str(&self) -> String;
    /// The cell as pandas displays it in a repr (`pprint_thing`), where that
    /// differs from its `str`: a tuple's or array's items unquoted (`(a, 1)`,
    /// `[1, 2]`); by default its `str`.
    fn host_pprint(&self) -> String {
        self.host_str()
    }
    /// The host's hash, None for an unhashable value (a dict).
    fn host_hash(&self) -> Option<u64>;
    /// `self` ordered against `other` in the host language (Python's `<` /
    /// `>` / `==`), None where the host cannot order them (a date against a
    /// time, two dicts).
    fn host_cmp(&self, other: &dyn HostObject) -> Option<std::cmp::Ordering>;
    /// `self == other` in the host language for a plain value (numpy's
    /// `dtype('float64') == 'float64'` is True); false unless the host says so.
    fn host_eq_scalar(&self, _other: &Scalar) -> bool {
        false
    }
    /// The value's type as the host's own errors name it (`datetime.date`,
    /// `dict`), for a refusal pandas lets the host raise.
    fn host_type_name(&self) -> String {
        "object".to_owned()
    }
    /// The value itself, for the host that made it to take back.
    fn as_any(&self) -> &dyn std::any::Any;
    /// A number standing for the value where the host's values of its kind
    /// are equal exactly when their numbers are, and equal to no value
    /// without one (a date's day): [`HostValue`] keeps it, and equal cells
    /// with one are found and hashed without the host (br-frankenpandas-jq8qb). None by
    /// default.
    fn host_number(&self) -> Option<i64> {
        None
    }
}

/// How many host objects are alive (see [`host_values_block_workers`]).
static LIVE_HOST_VALUES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether this process's callers may hold a host lock (see
/// [`declare_host_lock`]).
static HOST_LOCK_DECLARED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Declare that callers into the core may hold a host lock that host objects
/// need - the Python binding, whose every call holds the GIL, declares it
/// when its module loads. Without it no worker is ever blocked.
pub fn declare_host_lock() {
    HOST_LOCK_DECLARED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a parallel kernel must run inline (one worker): a host value
/// compares, hashes and prints through its host (Python), which a worker
/// thread reaches only by taking the host's lock (the GIL); when the thread
/// that spawned the worker holds that lock while it waits for the worker,
/// both wait forever - `DataFrame.groupby(dates).rank()` hung that way
/// (4qg5w.13). So while any host object is alive in a process whose callers
/// may hold that lock, kernels size themselves to one worker.
#[must_use]
pub fn host_values_block_workers() -> bool {
    workers_blocked(
        HOST_LOCK_DECLARED.load(std::sync::atomic::Ordering::Relaxed),
        LIVE_HOST_VALUES.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// The rule of [`host_values_block_workers`], free of process state.
const fn workers_blocked(host_lock_declared: bool, live_host_values: usize) -> bool {
    host_lock_declared && live_host_values > 0
}

/// A host object, counted alive while any handle to it exists. The object
/// lives in the slot itself (one allocation a host value, where a boxed
/// object in a slot made two; br-frankenpandas-jq8qb).
struct HostSlot<T: ?Sized> {
    /// The object's [`HostObject::host_number`], read once.
    number: Option<i64>,
    object: T,
}

impl<T: ?Sized> Drop for HostSlot<T> {
    fn drop(&mut self) {
        LIVE_HOST_VALUES.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A shared handle on a [`HostObject`].
#[derive(Clone)]
pub struct HostValue(std::sync::Arc<HostSlot<dyn HostObject>>);

impl HostValue {
    #[must_use]
    pub fn new(object: impl HostObject + 'static) -> Self {
        LIVE_HOST_VALUES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(std::sync::Arc::new(HostSlot {
            number: object.host_number(),
            object,
        }))
    }

    #[must_use]
    pub fn object(&self) -> &dyn HostObject {
        &self.0.object
    }

    /// The object's [`HostObject::host_number`].
    #[must_use]
    pub fn number(&self) -> Option<i64> {
        self.0.number
    }
}

impl PartialEq for HostValue {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
            || match (self.number(), other.number()) {
                // Two numbered values: equal as their numbers, the host not
                // asked (a call into it and a downcast a compare; br-frankenpandas-jq8qb).
                (Some(left), Some(right)) => left == right,
                _ => self.object().host_eq(other.object()),
            }
    }
}

impl std::fmt::Debug for HostValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.object().host_repr())
    }
}

impl ObjectValue {
    /// A list cell of `items`.
    #[must_use]
    pub fn list(items: Vec<Scalar>) -> Self {
        Self::List(items.into())
    }

    /// The items of a list cell.
    #[must_use]
    pub fn as_list(&self) -> Option<&[Scalar]> {
        match self {
            Self::List(items) => Some(items),
            Self::Bytes(_) | Self::Host(_) => None,
        }
    }

    /// A bytes cell of `data`.
    #[must_use]
    pub fn bytes(data: Vec<u8>) -> Self {
        Self::Bytes(data.into())
    }

    /// The bytes of a bytes cell.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(data) => Some(data),
            Self::List(_) | Self::Host(_) => None,
        }
    }

    /// The cell as Python's `repr` spells it (`[1, 'a', None]`, `b'ab'`).
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            Self::List(items) => {
                let parts: Vec<String> = items.iter().map(Scalar::python_repr).collect();
                format!("[{}]", parts.join(", "))
            }
            Self::Bytes(data) => python_bytes_repr(data),
            Self::Host(value) => value.object().host_repr(),
        }
    }

    /// The cell as pandas displays it in a repr (pandas' `pprint_thing`): a
    /// list's items unquoted (`[1, a]`), a host value as the host pprints it.
    #[must_use]
    pub fn pprint(&self) -> String {
        match self {
            Self::List(items) => {
                let parts: Vec<String> = items
                    .iter()
                    .map(|item| match item {
                        Scalar::Utf8(text) => text.clone(),
                        Scalar::Object(object) => object.pprint(),
                        other => other.python_repr(),
                    })
                    .collect();
                format!("[{}]", parts.join(", "))
            }
            Self::Bytes(data) => python_bytes_repr(data),
            Self::Host(value) => value.object().host_pprint(),
        }
    }

    /// The cell's Python type as Python's errors name it (`list`, `bytes`,
    /// `datetime.date`).
    #[must_use]
    pub fn type_name(&self) -> String {
        match self {
            Self::List(_) => "list".to_owned(),
            Self::Bytes(_) => "bytes".to_owned(),
            Self::Host(value) => value.object().host_type_name(),
        }
    }

    /// Python's `==` between this cell and a plain value: a host value asks
    /// the host (a dtype equals its name), a list or bytes never equals one
    /// (`b'a' == 'a'` is False).
    #[must_use]
    pub fn python_eq_scalar(&self, other: &Scalar) -> bool {
        match self {
            Self::Host(value) => value.object().host_eq_scalar(other),
            Self::List(_) | Self::Bytes(_) => false,
        }
    }

    /// Python's ordering of two cells, None where Python raises: host values
    /// by the host, lists item by item (a shorter prefix first), bytes by
    /// byte, and cells of different kinds unordered.
    #[must_use]
    pub fn python_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Bytes(left), Self::Bytes(right)) => Some(left.cmp(right)),
            (Self::Host(left), Self::Host(right)) => {
                if left == right {
                    Some(std::cmp::Ordering::Equal)
                } else {
                    left.object().host_cmp(right.object())
                }
            }
            (Self::List(left), Self::List(right)) => {
                for (a, b) in left.iter().zip(right.iter()) {
                    if a != b {
                        let ordering = a.python_cmp(b)?;
                        if ordering.is_ne() {
                            return Some(ordering);
                        }
                    }
                }
                Some(left.len().cmp(&right.len()))
            }
            _ => None,
        }
    }

    /// A total order over cells, for sorted labels and ordered maps: Python's
    /// ordering where it has one; otherwise a list before a host value, then
    /// the reprs, then identity - so two unequal cells are never Equal and
    /// equal cells always are.
    #[must_use]
    pub fn total_cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if self == other {
            return Ordering::Equal;
        }
        if let Some(ordering) = self.python_cmp(other).filter(|ordering| ordering.is_ne()) {
            return ordering;
        }
        let rank = |cell: &Self| match cell {
            Self::List(_) => 0_u8,
            Self::Bytes(_) => 1,
            Self::Host(_) => 2,
        };
        rank(self)
            .cmp(&rank(other))
            .then_with(|| self.repr().cmp(&other.repr()))
            .then_with(|| self.address().cmp(&other.address()))
    }

    /// Where the cell's shared data lives: the last tie-break of
    /// [`Self::total_cmp`] between unequal cells that print alike.
    fn address(&self) -> usize {
        match self {
            Self::List(items) => items.as_ptr().addr(),
            Self::Bytes(data) => data.as_ptr().addr(),
            Self::Host(value) => std::sync::Arc::as_ptr(&value.0).cast::<()>().addr(),
        }
    }
}

/// Python's `repr` of a bytes value: `b'...'` (double quotes when it holds a
/// `'` and no `"`), printable ASCII as itself, `\\`, `\t`, `\n`, `\r` and
/// the quote escaped, every other byte as `\xNN`.
#[must_use]
pub fn python_bytes_repr(data: &[u8]) -> String {
    let quote = if data.contains(&b'\'') && !data.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let mut out = String::with_capacity(data.len() + 3);
    out.push('b');
    out.push(char::from(quote));
    for &byte in data {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            _ if byte == quote => {
                out.push('\\');
                out.push(char::from(byte));
            }
            0x20..=0x7e => out.push(char::from(byte)),
            _ => out.push_str(&format!("\\x{byte:02x}")),
        }
    }
    out.push(char::from(quote));
    out
}

impl PartialOrd for ObjectValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// [`ObjectValue::total_cmp`], so a cell can be an ordered label.
impl Ord for ObjectValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.total_cmp(other)
    }
}

impl PartialEq for ObjectValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::List(left), Self::List(right)) => left == right,
            (Self::Bytes(left), Self::Bytes(right)) => left == right,
            (Self::Host(left), Self::Host(right)) => left == right,
            _ => false,
        }
    }
}

/// So a cell can key a hash map (groupby, unique, isin): lists by their
/// items' reprs, host values by the host's hash (their repr when the host
/// has none).
impl Eq for ObjectValue {}

impl std::hash::Hash for ObjectValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::List(items) => {
                0_u8.hash(state);
                for item in items.iter() {
                    item.python_repr().hash(state);
                }
            }
            Self::Bytes(data) => {
                2_u8.hash(state);
                data.hash(state);
            }
            Self::Host(value) => {
                1_u8.hash(state);
                // A numbered value hashes as its number, as it compares
                // (br-frankenpandas-jq8qb).
                if let Some(number) = value.number() {
                    number.hash(state);
                    return;
                }
                match value.object().host_hash() {
                    Some(hash) => hash.hash(state),
                    None => value.object().host_repr().hash(state),
                }
            }
        }
    }
}

impl std::fmt::Debug for ObjectValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.repr())
    }
}

/// Python's `str` of the cell - what `astype(str)` and the writers produce:
/// a list or bytes as its repr (`['a', 1]`, `b'ab'`), a host value as its
/// str.
impl std::fmt::Display for ObjectValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::List(_) | Self::Bytes(_) => formatter.write_str(&self.repr()),
            Self::Host(value) => formatter.write_str(&value.object().host_str()),
        }
    }
}

/// A list cell serializes as the sequence of its items, a bytes cell as
/// `{"bytes": [..]}`; a host value has no serialized form.
impl Serialize for ObjectValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::List(items) => items.as_ref().serialize(serializer),
            Self::Bytes(data) => SerializedObject::Bytes {
                bytes: data.to_vec(),
            }
            .serialize(serializer),
            Self::Host(_) => Err(serde::ser::Error::custom(
                "a host-language object cell cannot be serialized",
            )),
        }
    }
}

/// The serialized forms of an object cell: a list's items, or a bytes
/// value's bytes.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SerializedObject {
    List(Vec<Scalar>),
    Bytes { bytes: Vec<u8> },
}

impl<'de> Deserialize<'de> for ObjectValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match SerializedObject::deserialize(deserializer)? {
            SerializedObject::List(items) => Self::list(items),
            SerializedObject::Bytes { bytes } => Self::bytes(bytes),
        })
    }
}

impl std::fmt::Display for Scalar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Null(NullKind::NaN) => write!(f, "NaN"),
            Self::Null(NullKind::NaT) => write!(f, "NaT"),
            Self::Null(NullKind::Null) => write!(f, "None"),
            Self::Bool(b) => write!(f, "{}", if *b { "True" } else { "False" }),
            Self::Int64(v) => write!(f, "{v}"),
            Self::Float64(v) => write!(f, "{v}"),
            Self::Utf8(s) => write!(f, "{s}"),
            Self::Timedelta64(nanos) => write!(f, "{}", Timedelta::format(*nanos)),
            Self::Datetime64(nanos) => {
                if *nanos == Timestamp::NAT {
                    write!(f, "NaT")
                } else {
                    write!(f, "Timestamp[{nanos}]")
                }
            }
            Self::Period(p) => {
                if p.ordinal == i64::MIN {
                    write!(f, "NaT")
                } else {
                    write!(f, "{}", p.calendar_string())
                }
            }
            Self::Interval(interval) => write!(f, "{interval}"),
            Self::Object(object) => write!(f, "{object}"),
        }
    }
}

impl Scalar {
    /// Python's ordering of two values: numbers by value, text by code
    /// point, instants, durations and same-frequency periods by their
    /// payload, intervals by (left, right), object cells by
    /// [`ObjectValue::python_cmp`]; None where
    /// Python raises (a number against text, a list against a tuple, two
    /// dicts).
    #[must_use]
    pub fn python_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        let numeric =
            |value: &Self| matches!(value, Self::Bool(_) | Self::Int64(_) | Self::Float64(_));
        match (self, other) {
            (Self::Utf8(a), Self::Utf8(b)) => Some(a.cmp(b)),
            (Self::Datetime64(a), Self::Datetime64(b))
            | (Self::Timedelta64(a), Self::Timedelta64(b)) => Some(a.cmp(b)),
            (Self::Period(a), Self::Period(b)) if a.freq == b.freq => {
                Some(a.ordinal.cmp(&b.ordinal))
            }
            (Self::Interval(a), Self::Interval(b)) => a.python_cmp(b),
            (Self::Object(a), Self::Object(b)) => a.python_cmp(b),
            _ if numeric(self) && numeric(other) => {
                self.to_f64().ok()?.partial_cmp(&other.to_f64().ok()?)
            }
            _ => None,
        }
    }

    /// The two types Python's TypeError names when it cannot order `self`
    /// against `other` (see [`Self::python_cmp`]): two lists by the first
    /// unequal items they hold (`[1] < ['a']` names 'int' and 'str'), any
    /// other pair by their own types.
    #[must_use]
    pub fn python_cmp_type_names(&self, other: &Self) -> (String, String) {
        if let (Self::Object(ObjectValue::List(left)), Self::Object(ObjectValue::List(right))) =
            (self, other)
            && let Some((a, b)) = left.iter().zip(right.iter()).find(|(a, b)| a != b)
        {
            return a.python_cmp_type_names(b);
        }
        (self.python_type_name(), other.python_type_name())
    }

    /// The value's Python type as Python's errors name it (`str`, `int`,
    /// `Timestamp`, `list`), for a TypeError pandas lets Python raise.
    #[must_use]
    pub fn python_type_name(&self) -> String {
        match self {
            Self::Null(NullKind::NaN) | Self::Float64(_) => "float",
            Self::Null(NullKind::NaT) => "NaTType",
            Self::Null(NullKind::Null) => "NoneType",
            Self::Bool(_) => "bool",
            Self::Int64(_) => "int",
            Self::Utf8(_) => "str",
            Self::Timedelta64(_) => "Timedelta",
            Self::Datetime64(_) => "Timestamp",
            Self::Period(_) => "Period",
            Self::Interval(_) => "Interval",
            Self::Object(object) => return object.type_name(),
        }
        .to_owned()
    }

    /// The value as Python's `repr` spells it inside a container (`'a'`,
    /// `1`, `1.5`, `None`, `nan`, `[1, 2]`) - how a list cell prints its
    /// items.
    #[must_use]
    pub fn python_repr(&self) -> String {
        match self {
            Self::Null(NullKind::NaN) => "nan".to_owned(),
            Self::Null(NullKind::NaT) => "NaT".to_owned(),
            Self::Null(NullKind::Null) => "None".to_owned(),
            Self::Utf8(text) => {
                let quote = if text.contains('\'') && !text.contains('"') {
                    '"'
                } else {
                    '\''
                };
                let mut out = String::with_capacity(text.len() + 2);
                out.push(quote);
                for ch in text.chars() {
                    match ch {
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        c if c == quote => {
                            out.push('\\');
                            out.push(c);
                        }
                        c => out.push(c),
                    }
                }
                out.push(quote);
                out
            }
            Self::Float64(value) => {
                if value.is_nan() {
                    "nan".to_owned()
                } else if value.is_infinite() {
                    if *value > 0.0 { "inf" } else { "-inf" }.to_owned()
                } else if value.fract() == 0.0 && value.abs() < 1e16 {
                    format!("{value:.1}")
                } else {
                    format!("{value}")
                }
            }
            Self::Object(object) => object.repr(),
            other => other.to_string(),
        }
    }
}

/// Pandas `pd.NA` singleton representing missing data in nullable dtypes.
pub const NA: Scalar = Scalar::Null(NullKind::Null);

/// Pandas `pd.NaT` singleton representing Not-a-Time in datetime/timedelta data.
pub const NAT: Scalar = Scalar::Null(NullKind::NaT);

/// Alias for [`NAT`] matching pandas capitalization `pd.NaT`.
#[allow(non_upper_case_globals)]
pub const NaT: Scalar = NAT;

// Ergonomic From impls (br-frankenpandas-esjjy / fd90.182). Mirrors
// IndexLabel's From<i64>/From<&str>/From<String> so users can write
//   let v: Vec<Scalar> = vec![1i64.into(), 2.0.into(), "three".into()];
// instead of the explicit Scalar::Int64(...)/Scalar::Float64(...) form.
//
// i64 maps to Int64 (more common than Timedelta64 in pandas-style code).
// Users wanting Timedelta64 should construct it explicitly with
// Scalar::Timedelta64(nanos) or via Timedelta::parse / to_timedelta.

impl From<bool> for Scalar {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Scalar {
    fn from(value: i64) -> Self {
        Self::Int64(value)
    }
}

impl From<f64> for Scalar {
    fn from(value: f64) -> Self {
        Self::Float64(value)
    }
}

impl From<&str> for Scalar {
    fn from(value: &str) -> Self {
        Self::Utf8(value.to_owned())
    }
}

impl From<String> for Scalar {
    fn from(value: String) -> Self {
        Self::Utf8(value)
    }
}

impl Scalar {
    #[inline]
    const fn debug_variant_name(&self) -> &'static str {
        match self {
            Self::Null(_) => "Null",
            Self::Bool(_) => "Bool",
            Self::Int64(_) => "Int64",
            Self::Float64(_) => "Float64",
            Self::Utf8(_) => "Utf8",
            Self::Timedelta64(_) => "Timedelta64",
            Self::Datetime64(_) => "Datetime64",
            Self::Period(_) => "Period",
            Self::Interval(_) => "Interval",
            Self::Object(_) => "Object",
        }
    }

    #[must_use]
    pub fn dtype(&self) -> DType {
        match self {
            Self::Null(_) => DType::Null,
            Self::Bool(_) => DType::Bool,
            Self::Int64(_) => DType::Int64,
            Self::Float64(_) => DType::Float64,
            Self::Utf8(_) => DType::Utf8,
            Self::Timedelta64(_) => DType::Timedelta64,
            Self::Datetime64(_) => DType::datetime64_naive(),
            Self::Period(_) => DType::Period,
            Self::Interval(_) => DType::Interval,
            // pandas' object dtype, which this crate spells Utf8.
            Self::Object(_) => DType::Utf8,
        }
    }

    #[must_use]
    pub fn is_missing(&self) -> bool {
        match self {
            Self::Null(_) => true,
            Self::Float64(v) => v.is_nan(),
            Self::Timedelta64(v) => *v == Timedelta::NAT,
            Self::Datetime64(v) => *v == Timestamp::NAT,
            Self::Period(p) => p.ordinal == i64::MIN,
            _ => false,
        }
    }

    #[must_use]
    pub fn is_nan(&self) -> bool {
        matches!(self, Self::Null(NullKind::NaN)) || matches!(self, Self::Float64(v) if v.is_nan())
    }

    /// Returns true if this is a Bool scalar.
    #[must_use]
    pub const fn is_bool(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    /// Returns true if this is an Int64 scalar.
    #[must_use]
    pub const fn is_integer(&self) -> bool {
        matches!(self, Self::Int64(_))
    }

    /// Returns true if this is a Float64 scalar.
    #[must_use]
    pub const fn is_float(&self) -> bool {
        matches!(self, Self::Float64(_))
    }

    /// Returns true if this is a numeric scalar (Int64 or Float64).
    #[must_use]
    pub const fn is_numeric(&self) -> bool {
        matches!(self, Self::Int64(_) | Self::Float64(_))
    }

    /// Returns true if this is a Utf8 (string) scalar.
    #[must_use]
    pub const fn is_string(&self) -> bool {
        matches!(self, Self::Utf8(_))
    }

    /// Returns true if this is a Datetime64 scalar.
    #[must_use]
    pub const fn is_datetime(&self) -> bool {
        matches!(self, Self::Datetime64(_))
    }

    /// Returns true if this is a Timedelta64 scalar.
    #[must_use]
    pub const fn is_timedelta(&self) -> bool {
        matches!(self, Self::Timedelta64(_))
    }

    /// Returns true if this is a Period scalar.
    #[must_use]
    pub const fn is_period(&self) -> bool {
        matches!(self, Self::Period(_))
    }

    /// Returns true if this is an Interval scalar.
    #[must_use]
    pub const fn is_interval(&self) -> bool {
        matches!(self, Self::Interval(_))
    }

    /// Returns the wrapped i64 if this is an [`Scalar::Int64`] variant.
    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int64(v) => Some(*v),
            _ => None,
        }
    }

    /// Alias for [`Scalar::as_i64`].
    #[must_use]
    pub const fn as_int(&self) -> Option<i64> {
        self.as_i64()
    }

    /// Returns the wrapped f64 if this is a [`Scalar::Float64`] variant.
    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float64(v) => Some(*v),
            _ => None,
        }
    }

    /// Alias for [`Scalar::as_f64`].
    #[must_use]
    pub const fn as_float(&self) -> Option<f64> {
        self.as_f64()
    }

    /// Returns the wrapped bool if this is a [`Scalar::Bool`] variant.
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns a string slice if this is a [`Scalar::Utf8`] variant.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Utf8(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns the raw nanoseconds timestamp if this is a [`Scalar::Datetime64`] variant.
    #[must_use]
    pub const fn as_datetime_nanos(&self) -> Option<i64> {
        match self {
            Self::Datetime64(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns the raw nanoseconds duration if this is a [`Scalar::Timedelta64`] variant.
    #[must_use]
    pub const fn as_timedelta_nanos(&self) -> Option<i64> {
        match self {
            Self::Timedelta64(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns the period ordinal if this is a [`Scalar::Period`] variant.
    #[must_use]
    pub const fn as_period_ordinal(&self) -> Option<i64> {
        match self {
            Self::Period(p) => Some(p.ordinal),
            _ => None,
        }
    }

    /// Returns the [`Interval`] if this is a [`Scalar::Interval`] variant.
    #[must_use]
    pub fn as_interval(&self) -> Option<Interval> {
        match self {
            Self::Interval(i) => Some(i.clone()),
            _ => None,
        }
    }

    #[must_use]
    pub fn missing_for_dtype(dtype: DType) -> Self {
        match dtype {
            DType::Float64 => Self::Null(NullKind::NaN),
            // NOT NaN, and this is the whole reason the dtype exists. MEASURED,
            // live pandas 2.2.3: a Float64 lane stores pd.NA, and it coerces an
            // explicit NaN INPUT to pd.NA —
            //     pd.Series([float("nan")], dtype="Float64")[0]  ->  <NA>
            // whereas the numpy lane above keeps a real NaN. Giving this dtype
            // NullKind::NaN would make the two flavours indistinguishable, which
            // is exactly the gap br-frankenpandas-qkqfb was filed for.
            DType::Float64Nullable => Self::Null(NullKind::Null),
            DType::Timedelta64 => Self::Timedelta64(Timedelta::NAT),
            DType::Datetime64 { .. } => Self::Datetime64(Timestamp::NAT),
            DType::Period => Self::Period(Period::new(i64::MIN, PeriodFreq::Daily)),
            DType::Null => Self::Null(NullKind::Null),
            DType::Bool
            | DType::BoolNullable
            | DType::Int64
            | DType::Int64Nullable
            | DType::Utf8
            | DType::Categorical
            | DType::Interval
            | DType::Sparse => Self::Null(NullKind::Null),
        }
    }

    #[must_use]
    pub fn semantic_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float64(a), Self::Float64(b)) => {
                if a.is_nan() && b.is_nan() {
                    return true;
                }
                if *a == *b {
                    return true;
                }
                let diff = (*a - *b).abs();
                let max_abs = a.abs().max(b.abs());
                if max_abs == 0.0 {
                    diff < f64::EPSILON
                } else {
                    diff / max_abs < 1e-14
                }
            }
            (Self::Null(_), Self::Float64(v)) | (Self::Float64(v), Self::Null(_)) => v.is_nan(),
            // All Null kinds (Null / NaN / NaT) mark missingness; they are
            // semantically indistinguishable for oracle-parity checks even
            // though derived PartialEq would reject a cross-kind pair.
            // fp-frame normalizes Float64 column missing cells to
            // Null(NaN) at Column::new time, while fixture oracles encode
            // the canonical missing marker as Null(Null).
            (Self::Null(_), Self::Null(_)) => true,
            // The DTYPE-SENTINEL missings are missing too, and this function
            // already says so for every other flavour. `missing_for_dtype`
            // DEFINES the canonical missing for Timedelta64 as
            // `Timedelta64(Timedelta::NAT)`, for Datetime64 as
            // `Datetime64(Timestamp::NAT)` and for Period as ordinal
            // `i64::MIN`, and `is_missing()` returns true for all three — but
            // without this arm none of them could ever equal the `Null` marker
            // an oracle records for pandas' NaT, so a parity check compared a
            // raw i64::MIN bit pattern against a null and called it a value
            // mismatch.
            //
            // OBSERVED on fp_p2d_021_series_to_timedelta_negative_null_hardened:
            //   FP     timedelta64:-9223372036854775808
            //   pandas null           (the format has no `na_t` marker, so
            //                          `null` IS NaT there)
            //
            // `compare_join_expected` in fp-conformance already carried this as
            // a manual `|| (left.is_missing() && right.is_missing())`; putting
            // it here makes that clause redundant instead of special, and
            // covers the series and dataframe comparators that lacked it.
            //
            // This is a COMPARISON rule only. It deliberately does not touch
            // `missing_for_dtype`: fp-columnar's 2026-07-14 NullKind TRAP note
            // records that the sentinel and `Null(NaT)` representations coexist
            // inside one column and a uniform gather cannot reproduce the mix,
            // which is a storage-model question. (br-frankenpandas-xwxci)
            _ if self.is_missing() && other.is_missing() => true,
            // An Interval's `==` ignores its subtype (pandas' Interval(0, 3)
            // == Interval(0.0, 3.0)), but interval[int64] and
            // interval[float64] are different pandas dtypes - '(0, 3]' and
            // '(0.0, 3.0]' (fvsao.54).
            (Self::Interval(a), Self::Interval(b)) => {
                a == b && a.subtype_name() == b.subtype_name()
            }
            _ => self == other,
        }
    }

    #[must_use]
    pub fn semantic_le(&self, other: &Self) -> bool {
        match self.semantic_cmp(other) {
            std::cmp::Ordering::Less | std::cmp::Ordering::Equal => true,
            std::cmp::Ordering::Greater => false,
        }
    }

    #[must_use]
    pub fn semantic_ge(&self, other: &Self) -> bool {
        match self.semantic_cmp(other) {
            std::cmp::Ordering::Greater | std::cmp::Ordering::Equal => true,
            std::cmp::Ordering::Less => false,
        }
    }

    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null(_))
    }

    #[must_use]
    pub fn is_na(&self) -> bool {
        self.is_missing()
    }

    /// Return `true` if this scalar is NA/missing (alias for [`Self::is_na`]).
    #[must_use]
    pub fn isna(&self) -> bool {
        self.is_missing()
    }

    /// Return `true` if this scalar is null (alias for [`Self::is_null`]).
    #[must_use]
    pub fn isnull(&self) -> bool {
        self.is_null()
    }

    /// Return `true` if this scalar is not NA/missing (matches pandas `notna`).
    #[must_use]
    pub fn notna(&self) -> bool {
        !self.is_missing()
    }

    /// Return `true` if this scalar is not null/missing (matches pandas `notnull`).
    #[must_use]
    pub fn notnull(&self) -> bool {
        !self.is_missing()
    }

    /// Return `true` if this scalar is not NA/missing.
    #[must_use]
    pub fn is_not_na(&self) -> bool {
        !self.is_missing()
    }

    /// Return `true` if this scalar is not NA/missing.
    #[must_use]
    pub fn not_na(&self) -> bool {
        !self.is_missing()
    }

    #[must_use]
    pub fn coalesce(&self, other: &Self) -> Self {
        if self.is_missing() {
            other.clone()
        } else {
            self.clone()
        }
    }

    #[must_use]
    pub fn semantic_cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Int64(a), Self::Int64(b)) => a.cmp(b),
            (Self::Float64(a), Self::Float64(b)) => {
                a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
            }
            (Self::Utf8(a), Self::Utf8(b)) => a.cmp(b),
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Null(a), Self::Null(b)) => a.cmp(b),
            (Self::Timedelta64(a), Self::Timedelta64(b)) => {
                if *a == Timedelta::NAT || *b == Timedelta::NAT {
                    std::cmp::Ordering::Equal
                } else {
                    a.cmp(b)
                }
            }
            (Self::Datetime64(a), Self::Datetime64(b)) => {
                if *a == Timestamp::NAT || *b == Timestamp::NAT {
                    std::cmp::Ordering::Equal
                } else {
                    a.cmp(b)
                }
            }
            (Self::Period(a), Self::Period(b)) => {
                if a.ordinal == i64::MIN || b.ordinal == i64::MIN {
                    std::cmp::Ordering::Equal
                } else {
                    a.ordinal.cmp(&b.ordinal)
                }
            }
            (Self::Interval(a), Self::Interval(b)) => a.cmp(b),
            // Object cells (dates, lists) in Python's order (fvsao.66).
            (Self::Object(a), Self::Object(b)) => a.cmp(b),
            // Cross-numeric comparison
            (Self::Int64(a), Self::Float64(b)) => (*a as f64)
                .partial_cmp(b)
                .unwrap_or(std::cmp::Ordering::Equal),
            (Self::Float64(a), Self::Int64(b)) => a
                .partial_cmp(&(*b as f64))
                .unwrap_or(std::cmp::Ordering::Equal),
            // Derived Debug starts every variant with its static variant name.
            // Different variants therefore order by that name before either
            // payload is observed; compare those names without allocating.
            (a, b) => a.debug_variant_name().cmp(b.debug_variant_name()),
        }
    }

    pub fn to_f64(&self) -> Result<f64, TypeError> {
        match self {
            Self::Bool(v) => Ok(if *v { 1.0 } else { 0.0 }),
            Self::Int64(v) => Ok(*v as f64),
            Self::Float64(v) => Ok(*v),
            Self::Null(kind) => Err(TypeError::ValueIsMissing { kind: *kind }),
            Self::Utf8(v) => Err(TypeError::NonNumericValue {
                value: v.clone(),
                dtype: DType::Utf8,
            }),
            Self::Timedelta64(v) if *v == Timedelta::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Timedelta64(v) => Err(TypeError::NonNumericValue {
                value: Timedelta::format(*v),
                dtype: DType::Timedelta64,
            }),
            Self::Datetime64(v) if *v == Timestamp::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Datetime64(v) => Err(TypeError::NonNumericValue {
                value: format!("Timestamp[{v}]"),
                dtype: DType::datetime64_naive(),
            }),
            Self::Period(p) if p.ordinal == i64::MIN => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Period(p) => Err(TypeError::NonNumericValue {
                value: p.calendar_string(),
                dtype: DType::Period,
            }),
            Self::Interval(v) => Err(TypeError::NonNumericValue {
                value: v.to_string(),
                dtype: DType::Interval,
            }),
            Self::Object(object) => Err(TypeError::NonNumericValue {
                value: object.repr(),
                dtype: DType::Utf8,
            }),
        }
    }

    /// Try to convert to i64. Returns error for missing or non-numeric values.
    pub fn to_i64(&self) -> Result<i64, TypeError> {
        match self {
            Self::Bool(v) => Ok(if *v { 1 } else { 0 }),
            Self::Int64(v) => Ok(*v),
            Self::Float64(v) => Ok(*v as i64),
            Self::Null(kind) => Err(TypeError::ValueIsMissing { kind: *kind }),
            Self::Utf8(v) => Err(TypeError::NonNumericValue {
                value: v.clone(),
                dtype: DType::Utf8,
            }),
            Self::Timedelta64(v) if *v == Timedelta::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Timedelta64(v) => Ok(*v),
            Self::Datetime64(v) if *v == Timestamp::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Datetime64(v) => Ok(*v),
            Self::Period(p) if p.ordinal == i64::MIN => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Period(p) => Ok(p.ordinal),
            Self::Interval(v) => Err(TypeError::NonNumericValue {
                value: v.to_string(),
                dtype: DType::Interval,
            }),
            Self::Object(object) => Err(TypeError::NonNumericValue {
                value: object.repr(),
                dtype: DType::Utf8,
            }),
        }
    }

    /// Try to convert to bool. Returns error for missing values.
    pub fn to_bool(&self) -> Result<bool, TypeError> {
        match self {
            Self::Bool(v) => Ok(*v),
            Self::Int64(v) => Ok(*v != 0),
            Self::Float64(v) => Ok(*v != 0.0 && !v.is_nan()),
            Self::Null(kind) => Err(TypeError::ValueIsMissing { kind: *kind }),
            Self::Utf8(v) => Ok(!v.is_empty()),
            Self::Timedelta64(v) if *v == Timedelta::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Timedelta64(v) => Ok(*v != 0),
            Self::Datetime64(v) if *v == Timestamp::NAT => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Datetime64(v) => Ok(*v != 0),
            Self::Period(p) if p.ordinal == i64::MIN => Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            }),
            Self::Period(p) => Ok(p.ordinal != 0),
            Self::Interval(_) => Ok(true),
            // Python's truth: a list or bytes is true when it has items, any
            // other object true.
            Self::Object(ObjectValue::List(items)) => Ok(!items.is_empty()),
            Self::Object(ObjectValue::Bytes(data)) => Ok(!data.is_empty()),
            Self::Object(ObjectValue::Host(_)) => Ok(true),
        }
    }

    /// Try to convert to string representation.
    pub fn to_str(&self) -> String {
        match self {
            Self::Bool(v) => if *v { "True" } else { "False" }.to_string(),
            Self::Int64(v) => v.to_string(),
            Self::Float64(v) => {
                if v.is_nan() {
                    "nan".to_string()
                } else if v.is_infinite() {
                    if *v > 0.0 { "inf" } else { "-inf" }.to_string()
                } else {
                    v.to_string()
                }
            }
            Self::Null(_) => "NaN".to_string(),
            Self::Utf8(v) => v.clone(),
            Self::Timedelta64(v) => Timedelta::format(*v),
            Self::Datetime64(v) if *v == Timestamp::NAT => "NaT".to_string(),
            Self::Datetime64(v) => Timestamp::from_nanos(*v).isoformat(),
            Self::Period(p) if p.ordinal == i64::MIN => "NaT".to_string(),
            Self::Period(p) => p.calendar_string(),
            Self::Interval(v) => v.to_string(),
            Self::Object(object) => object.to_string(),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum TypeError {
    #[error("dtype coercion from {left:?} to {right:?} has no compatible common type")]
    IncompatibleDtypes { left: DType, right: DType },
    #[error("cannot cast scalar of dtype {from:?} to {to:?}")]
    InvalidCast { from: DType, to: DType },
    #[error("cannot cast float {value} to int64 without loss")]
    LossyFloatToInt { value: f64 },
    #[error("expected 0/1 for bool cast from int64 but found {value}")]
    InvalidBoolInt { value: i64 },
    #[error("expected 0.0/1.0 for bool cast from float64 but found {value}")]
    InvalidBoolFloat { value: f64 },
    #[error("value {value:?} has non-numeric dtype {dtype:?}")]
    NonNumericValue { value: String, dtype: DType },
    #[error("value is missing ({kind:?})")]
    ValueIsMissing { kind: NullKind },
    #[error("sparse value dtype cannot be {dtype:?}")]
    InvalidSparseValueDType { dtype: DType },
    #[error("interval_range step must be finite, positive, and not NaN (got {step})")]
    InvalidIntervalStep { step: f64 },
    #[error("interval_range step {step} does not evenly divide range end-start={span}")]
    IntervalStepDoesNotDivide { step: f64, span: f64 },
    #[error("interval_range requires exactly 3 of (start, end, periods, freq) to be specified")]
    IntervalRangeParameterCount,
    #[error("{0}")]
    InvalidInterval(String),
    #[error("cannot parse '{value}' as {target}")]
    ValueNotParseable { value: String, target: String },
    #[error("{0}")]
    TimeZone(#[from] TimeZoneError),
    #[error("Cannot localize tz-aware Timestamp, use tz_convert for conversions")]
    AlreadyTzAware,
    #[error("Cannot convert tz-naive Timestamp, use tz_localize to localize")]
    TzNaiveCannotConvert,
}

pub fn common_dtype(left: DType, right: DType) -> Result<DType, TypeError> {
    use DType::{
        Bool, BoolNullable, Categorical, Float64, Float64Nullable, Int64, Int64Nullable, Null,
        Sparse, Timedelta64,
    };

    let out = match (&left, &right) {
        (a, b) if a == b => a.clone(),
        (Null, other) | (other, Null) => other.clone(),
        (Categorical, Categorical) => Categorical,

        // Bool promotions (nullable absorbs non-nullable)
        (Bool, Int64) | (Int64, Bool) => Int64,
        (Bool, Int64Nullable) | (Int64Nullable, Bool) => Int64Nullable,
        (BoolNullable, Int64) | (Int64, BoolNullable) => Int64Nullable,
        (BoolNullable, Int64Nullable) | (Int64Nullable, BoolNullable) => Int64Nullable,
        (Bool, BoolNullable) | (BoolNullable, Bool) => BoolNullable,
        (Bool, Float64) | (Float64, Bool) => Float64,
        // MEASURED, live pandas 2.2.3:
        //     pd.Series([True,None],dtype="boolean") + pd.Series([1.5,2.5,3.5])
        //         -> Float64        (the EXTENSION dtype, not numpy float64)
        // Flipped together with the Int64Nullable arm below; see the
        // associativity note there for why they cannot move independently.
        (BoolNullable, Float64) | (Float64, BoolNullable) => Float64Nullable,

        // Int64 promotions (nullable absorbs non-nullable)
        (Int64, Float64) | (Float64, Int64) => Float64,
        // MEASURED, live pandas 2.2.3, both spellings agree:
        //     find_common_type([Int64, float64])                        -> Float64
        //     pd.Series([1,None],dtype="Int64") + pd.Series([1.5,2.5])  -> Float64
        // i.e. the NULLABLE flavour wins, so the answer is Float64Nullable.
        //
        // ⚠ THIS ARM AND THE BoolNullable ARM ABOVE ARE ONE ATOMIC CHANGE. The
        // lattice is checked for associativity over ALL dtypes by
        // `common_dtype_lattice_axioms_be314`, and flipping only this arm breaks
        // it on (BoolNullable, Int64, Float64):
        //     (BN ∨ I64) ∨ F64 = Int64Nullable ∨ Float64 = Float64Nullable
        //     BN ∨ (I64 ∨ F64) = BN ∨ Float64            = Float64      ✗
        // Both arms flip, or neither does. (br-frankenpandas-qkqfb, unblocks
        // br-frankenpandas-f0aaa)
        (Int64Nullable, Float64) | (Float64, Int64Nullable) => Float64Nullable,
        (Int64, Int64Nullable) | (Int64Nullable, Int64) => Int64Nullable,

        // Float64Nullable promotions. These are now REACHABLE: the two arms
        // above produce Float64Nullable, so anything that folds a dtype list
        // (melt's try_fold, combine_first's target_dtype) can feed it back in
        // here. They are what makes that fold associative.
        //
        // MEASURED, live pandas 2.2.3 ARITHMETIC (which is what this function
        // models -- see the Bool arms above, which follow arithmetic rather than
        // find_common_type, since find_common_type answers `object` for every
        // bool+numeric pair and FrankenPandas has no object dtype yet, that
        // being br-frankenpandas-hlcgl):
        //     Float64(ext) + float64(numpy)          -> Float64
        //     Int64(ext)   + Float64(ext)            -> Float64
        //     boolean(ext) + Float64(ext)            -> Float64
        // The nullable float absorbs every other numeric flavour, which also
        // makes it the top of the numeric lattice and keeps promotion
        // associative.
        (Float64Nullable, Float64) | (Float64, Float64Nullable) => Float64Nullable,
        (Float64Nullable, Int64) | (Int64, Float64Nullable) => Float64Nullable,
        (Float64Nullable, Int64Nullable) | (Int64Nullable, Float64Nullable) => Float64Nullable,
        (Float64Nullable, Bool) | (Bool, Float64Nullable) => Float64Nullable,
        (Float64Nullable, BoolNullable) | (BoolNullable, Float64Nullable) => Float64Nullable,

        // Datetime/Timedelta
        (Timedelta64, Timedelta64) => Timedelta64,
        (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
            if left_tz == right_tz =>
        {
            DType::Datetime64 {
                tz: left_tz.clone(),
            }
        }

        (Sparse, _) | (_, Sparse) => {
            return Err(TypeError::IncompatibleDtypes {
                left: left.clone(),
                right: right.clone(),
            });
        }
        _ => {
            return Err(TypeError::IncompatibleDtypes { left, right });
        }
    };

    Ok(out)
}

pub fn infer_dtype(values: &[Scalar]) -> Result<DType, TypeError> {
    let mut current = DType::Null;
    let mut saw_utf8 = false;
    let mut saw_timedelta = false;
    let mut saw_datetime = false;
    let mut saw_non_utf8_non_null = false;
    // br-frankenpandas-rh1od: pandas constructs OBJECT columns whenever a
    // Python bool mixes with any numeric scalar ([True, 2] -> object,
    // measured live 2.2.3); numpy's bool<int common-type never fires at the
    // constructor. FrankenPandas coerced to Int64 here, which no pandas
    // constructor path produces. Strings already take the object bucket
    // below (DISC-005); bool+numeric joins them.
    let mut saw_bool = false;
    let mut saw_numeric = false;
    // A PeriodArray holds one freq: periods of two are incompatible, pandas'
    // object column of the periods as they are (their column held the first
    // freq, and a copy read the others in it - 2024-01 came back 2132Q1;
    // br-frankenpandas-h4bak).
    let mut period_freq: Option<PeriodFreq> = None;

    // NOTE (br-frankenpandas-nywa8): inferring Float64 from a NaN-KIND missing
    // looks like the right central fix for pandas' int64 -> float64 promotion,
    // and it is NOT. `NullKind::NaN` is used throughout FrankenPandas as the
    // GENERIC missing marker, not specifically as "a float NaN" — e.g. short-row
    // padding and `missing_for_dtype(Float64)` both produce it. Promoting on it
    // broke 19 pre-existing fp-columnar tests (ffill returning Float64(1.0)
    // where Int64(1) was pinned, isin flipping a bool) because those columns are
    // legitimately Int64 with a generic missing. Measured, then reverted.
    //
    // The promotion has to be applied where a gap is INTRODUCED and the
    // introducer knows it is inventing one — see `concat_dataframes_*`, which
    // promotes locally. Do not move it back here without first giving
    // "pandas-introduced gap" a marker distinct from generic missingness.
    for value in values {
        if let Scalar::Period(period) = value
            && period.ordinal != i64::MIN
        {
            match period_freq {
                None => period_freq = Some(period.freq),
                Some(freq) if freq != period.freq => {
                    return Err(TypeError::IncompatibleDtypes {
                        left: DType::Period,
                        right: DType::Period,
                    });
                }
                Some(_) => {}
            }
        }
        match value.dtype() {
            DType::Null => {}
            DType::Utf8 => saw_utf8 = true,
            DType::Bool => {
                saw_bool = true;
                saw_non_utf8_non_null = true;
                current = common_dtype(current, DType::Bool)?;
            }
            DType::Int64 | DType::Float64 => {
                saw_numeric = true;
                saw_non_utf8_non_null = true;
                current = common_dtype(current, value.dtype())?;
            }
            DType::Timedelta64 => {
                saw_timedelta = true;
                if current == DType::Null {
                    current = DType::Timedelta64;
                } else if current != DType::Timedelta64 {
                    return Err(TypeError::IncompatibleDtypes {
                        left: current,
                        right: DType::Timedelta64,
                    });
                }
            }
            DType::Datetime64 { .. } => {
                saw_datetime = true;
                if current == DType::Null {
                    current = DType::datetime64_naive();
                } else if !current.is_datetime() {
                    return Err(TypeError::IncompatibleDtypes {
                        left: current,
                        right: DType::datetime64_naive(),
                    });
                }
            }
            other => {
                saw_non_utf8_non_null = true;
                current = common_dtype(current, other)?;
            }
        }

        if saw_bool && saw_numeric {
            // Constructor inference follows pandas object-dtype behavior for
            // heterogeneous string/scalar payloads while arithmetic coercion
            // remains governed by the stricter common_dtype lattice.
            return Ok(DType::Utf8);
        }
        if saw_utf8 && saw_non_utf8_non_null {
            // Constructor inference follows pandas object-dtype behavior for
            // heterogeneous string/scalar payloads while arithmetic coercion
            // remains governed by the stricter common_dtype lattice.
            return Ok(DType::Utf8);
        }
        if saw_timedelta && saw_non_utf8_non_null {
            return Err(TypeError::IncompatibleDtypes {
                left: DType::Timedelta64,
                right: current,
            });
        }
        if saw_datetime && saw_non_utf8_non_null {
            return Err(TypeError::IncompatibleDtypes {
                left: DType::datetime64_naive(),
                right: current,
            });
        }
    }

    if saw_utf8 {
        Ok(DType::Utf8)
    } else {
        Ok(current)
    }
}

/// Cast a scalar to a target dtype, taking ownership to avoid redundant clones
/// when the value already has the correct type (AG-03: identity-cast skip).
pub fn cast_scalar_owned(value: Scalar, target: DType) -> Result<Scalar, TypeError> {
    let from = value.dtype();
    if from == target {
        return Ok(value);
    }
    // Int64 <-> Int64Nullable: same representation, just different dtype tracking
    if (from == DType::Int64 && target == DType::Int64Nullable)
        || (from == DType::Int64Nullable && target == DType::Int64)
    {
        return Ok(value);
    }
    // Bool <-> BoolNullable: same representation
    if (from == DType::Bool && target == DType::BoolNullable)
        || (from == DType::BoolNullable && target == DType::Bool)
    {
        return Ok(value);
    }
    // Float64 <-> Float64Nullable: same 8-byte payload, and a PRESENT value
    // round-trips unchanged in both directions. MEASURED, live pandas 2.2.3:
    //     pd.Series([1.5, None], dtype="Float64").astype("float64") -> [1.5, nan]
    //     pd.Series([1.5, None]).astype("Float64")                  -> [1.5, <NA>]
    // Only the MISSING marker differs, and a missing input never reaches here --
    // `value.is_missing()` below routes it to `missing_for_dtype(target)`, which
    // is what converts NaN <-> pd.NA. (br-frankenpandas-qkqfb)
    if (from == DType::Float64 && target == DType::Float64Nullable)
        || (from == DType::Float64Nullable && target == DType::Float64)
    {
        return Ok(value);
    }
    // A datetime scalar is an instant and a zone is its column's metadata, so
    // it takes any datetime64 dtype as it is (a fill or set value on a
    // tz-aware column was refused as an invalid cast).
    if from.is_datetime() && target.is_datetime() {
        return Ok(value);
    }
    if target == DType::Utf8 {
        return Ok(Scalar::Utf8(scalar_to_string_for_astype(value)));
    }
    // Per br-frankenpandas-cyi4h: pandas astype(bool) (the numpy bool dtype)
    // treats a float NaN as truthy -> True (bool(nan) is True), unlike the
    // nullable 'boolean' dtype which keeps NA. FP's NaN=missing model would
    // otherwise fall through to the missing branch below and yield a null.
    // Verified vs live pandas 2.2.3.
    if target == DType::Bool
        && let Scalar::Float64(v) = &value
        && v.is_nan()
    {
        return Ok(Scalar::Bool(true));
    }
    // TEMPORAL -> NUMPY bool IS NONZERO-TRUTHY ON THE RAW NANOSECONDS, and it
    // sits here for exactly the reason the NaN check above does: FP's
    // missing-value model would otherwise swallow NaT below, and pandas does not
    // treat it as missing here.
    //
    // MEASURED, live pandas 2.2.3, `.astype('bool')` beside `.astype('int64')`
    // so the rule is visible as one rule rather than four cases:
    //
    //   value                                 nanos                  bool
    //   Timestamp(0)                              0                 False
    //   Timestamp('2024-03-15 10:30:45.123..')  1.71e18               True
    //   Timestamp('1969-12-31 23:59:59.999..')       -1               True
    //   NaT (either dtype)          -9223372036854775808              True
    //   Timedelta(0)                              0                 False
    //   Timedelta('1 days')          86400000000000                   True
    //   Timedelta('-1 ns')                       -1                   True
    //
    // So `nanos != 0` is the whole rule, and NaT needs no case of its own: it IS
    // i64::MIN, which is nonzero. Only the epoch and a zero duration are False.
    //
    // ⚠️ THE NULLABLE `boolean` REFUSES ALL OF THESE, including the ones whose
    // nanos are 0 or 1 — `.astype('boolean')` raises "Need to pass bool-like
    // values" for EVERY row above, so it is the dtype it rejects, not the value.
    // That is why this is guarded on `DType::Bool` alone and why the strict
    // `BoolNullable` arm below is left without a temporal case.
    if target == DType::Bool {
        match &value {
            Scalar::Datetime64(nanos) | Scalar::Timedelta64(nanos) => {
                return Ok(Scalar::Bool(*nanos != 0));
            }
            _ => {}
        }
    }
    // TEMPORAL -> NUMPY int64 IS RAW NANOSECONDS, and this sits ABOVE the
    // missing-value branch on purpose.
    //
    // MEASURED, live pandas 2.2.3:
    //     pd.Series([Timestamp('2024-03-15 10:30:45.123456789')]).astype('int64')
    //       -> 1710498645123456789
    //     pd.Series([Timedelta('1 days 02:03:04.005006007')]).astype('int64')
    //       -> 93784005006007
    //     pd.Series([pd.NaT], dtype='datetime64[ns]').astype('int64')
    //       -> -9223372036854775808        <- THE SENTINEL, not a missing value
    //
    // ⚠️ NaT IS WHY THE ORDER MATTERS. Below this point `value.is_missing()`
    // would turn NaT into `Null(Null)`, and pandas emphatically does not: it
    // hands back i64::MIN, which is the same bit pattern NaT already IS. Doing
    // the cast here makes the sentinel round-trip by construction rather than by
    // a second special case.
    //
    // ⚠️ NUMPY `int64` ONLY — the NULLABLE `Int64` REFUSES this, and so must we:
    //     .astype('Int64')   -> TypeError: datetime64[ns] cannot be converted
    //                          to IntegerDtype
    //     .astype('float64') -> TypeError: Cannot cast DatetimeArray to dtype
    //                          float64
    // which is why this is guarded on the exact target rather than folded into
    // the `Int64 | Int64Nullable` arm below, and why no Float64 arm is added.
    if target == DType::Int64 {
        match &value {
            Scalar::Datetime64(nanos) | Scalar::Timedelta64(nanos) => {
                return Ok(Scalar::Int64(*nanos));
            }
            _ => {}
        }
    }
    if value.is_missing() {
        return Ok(Scalar::missing_for_dtype(target));
    }

    // Note: identity casts (from == target) are handled above, so same-type
    // arms are omitted from the match below.
    match target {
        DType::Null => Ok(Scalar::Null(NullKind::Null)),
        DType::Bool => match &value {
            // numpy bool: zero -> False, ANY nonzero -> True (it does not
            // restrict to 0/1). e.g. bool of -3 / 2.5 is True.
            Scalar::Int64(v) => Ok(Scalar::Bool(*v != 0)),
            // 0.0 and -0.0 -> False; every other value, INCLUDING NaN, -> True
            // (NaN != 0.0 is true), matching numpy/pandas truthiness.
            Scalar::Float64(v) => Ok(Scalar::Bool(*v != 0.0)),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::BoolNullable => match &value {
            // pandas nullable Boolean ('boolean') is STRICT: only 0/1 (or
            // True/False) are accepted — any other value raises "Need to pass
            // bool-like values", UNLIKE numpy bool which is nonzero-truthy.
            // (br-frankenpandas-tjomg)
            Scalar::Bool(b) => Ok(Scalar::Bool(*b)),
            Scalar::Int64(0) => Ok(Scalar::Bool(false)),
            Scalar::Int64(1) => Ok(Scalar::Bool(true)),
            Scalar::Int64(v) => Err(TypeError::InvalidBoolInt { value: *v }),
            Scalar::Float64(v) if *v == 0.0 => Ok(Scalar::Bool(false)),
            Scalar::Float64(v) if *v == 1.0 => Ok(Scalar::Bool(true)),
            Scalar::Float64(v) => Err(TypeError::InvalidBoolFloat { value: *v }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Int64 | DType::Int64Nullable => match &value {
            Scalar::Bool(v) => Ok(Scalar::Int64(i64::from(*v))),
            Scalar::Float64(v) => {
                // pandas astype(int64) truncates a finite float toward zero
                // (1.9 -> 1, -1.9 -> -1, 2.5 -> 2); only non-finite (NaN/±inf)
                // or out-of-i64-range values raise. Verified vs pandas 2.2.3
                // (br-frankenpandas-qcutc). NaN is handled as missing above, so
                // here non-finite means ±inf. `as i64` performs the toward-zero
                // truncation for in-range finite values.
                if !v.is_finite() {
                    return Err(TypeError::LossyFloatToInt { value: *v });
                }
                if *v < i64::MIN as f64 || *v >= 9223372036854775808.0 {
                    return Err(TypeError::LossyFloatToInt { value: *v });
                }
                Ok(Scalar::Int64(*v as i64))
            }
            Scalar::Utf8(s) => {
                // Try direct int parse first, then try float parse + truncate
                // (pandas accepts "1.0" as valid int via float intermediate)
                if let Ok(v) = s.parse::<i64>() {
                    return Ok(Scalar::Int64(v));
                }
                if let Ok(f) = s.parse::<f64>()
                    && f.is_finite()
                    && f.fract() == 0.0
                    && f >= i64::MIN as f64
                    && f < 9223372036854775808.0
                {
                    return Ok(Scalar::Int64(f as i64));
                }
                Err(TypeError::InvalidCast { from, to: target })
            }
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        // Both float flavours accept the same source values; they differ only in
        // the missing marker, which is handled above. MEASURED:
        //     pd.Series([1,None],dtype="Int64").astype("Float64") -> [1.0, <NA>]
        DType::Float64 | DType::Float64Nullable => match &value {
            Scalar::Bool(v) => Ok(Scalar::Float64(if *v { 1.0 } else { 0.0 })),
            Scalar::Int64(v) => Ok(Scalar::Float64(*v as f64)),
            Scalar::Utf8(s) => s
                .parse::<f64>()
                .map(Scalar::Float64)
                .map_err(|_| TypeError::InvalidCast { from, to: target }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Utf8 => Ok(Scalar::Utf8(scalar_to_string_for_astype(value))),
        DType::Categorical => Err(TypeError::InvalidCast { from, to: target }),
        DType::Timedelta64 => match &value {
            // A BOOL IS 0 OR 1 NANOSECONDS on the astype path. Measured:
            //     pd.Series([True]).astype('timedelta64[ns]') -> 1ns
            //     pd.Series([True]).astype('datetime64[ns]')  -> 1970-01-01 ...001
            // ⚠️ The CONSTRUCTOR refuses the same thing —
            //     pd.DataFrame([[True]], dtype='datetime64[ns]')
            //       -> TypeError: dtype bool cannot be converted to datetime64[ns]
            // -- the same astype/constructor split `float_to_temporal_nanos`
            // documents for non-finite input. This cast is shared, so it takes
            // astype's answer and the constructor's refusal belongs in
            // `DataFrame::with_constructor_dtype`.
            Scalar::Bool(v) => Ok(Scalar::Timedelta64(i64::from(*v))),
            Scalar::Int64(v) => Ok(Scalar::Timedelta64(*v)),
            Scalar::Float64(v) => Ok(Scalar::Timedelta64(float_to_temporal_nanos(*v))),
            Scalar::Utf8(s) => Timedelta::parse(s)
                .map(Scalar::Timedelta64)
                .map_err(|_| TypeError::InvalidCast { from, to: target }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Datetime64 { .. } => match &value {
            // See the Timedelta64 arm above for the measurement and for why the
            // constructor's stricter refusal is not encoded here.
            Scalar::Bool(v) => Ok(Scalar::Datetime64(i64::from(*v))),
            Scalar::Int64(v) => Ok(Scalar::Datetime64(*v)),
            Scalar::Float64(v) => Ok(Scalar::Datetime64(float_to_temporal_nanos(*v))),
            Scalar::Utf8(s) => Timestamp::parse(s)
                .map(|timestamp| Scalar::Datetime64(timestamp.nanos))
                .map_err(|_| TypeError::InvalidCast { from, to: target }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Period => match &value {
            // Int cast to a freq-less DType::Period: default to Daily (pandas
            // requires an explicit freq in the dtype; ours is freq-less).
            Scalar::Int64(v) => Ok(Scalar::Period(Period::new(*v, PeriodFreq::Daily))),
            Scalar::Utf8(s) => Period::parse(s)
                .map(Scalar::Period)
                .map_err(|_| TypeError::InvalidCast { from, to: target }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Interval => match &value {
            Scalar::Utf8(s) => Interval::parse(s)
                .map(Scalar::Interval)
                .map_err(|_| TypeError::InvalidCast { from, to: target }),
            _ => Err(TypeError::InvalidCast { from, to: target }),
        },
        DType::Sparse => Err(TypeError::InvalidCast { from, to: target }),
    }
}

/// A float reinterpreted as integer NANOSECONDS, the way pandas casts to
/// `datetime64[ns]` / `timedelta64[ns]`.
///
/// ⚠️ THIS IS NOT THE `int64` RULE, and the difference is the whole reason this
/// helper exists rather than a reuse. The explicit constructor REFUSES a lossy
/// float -> int64 (`TypeError::LossyFloatToInt`, mirroring pandas' "Trying to
/// coerce float values to integers"), but the temporal dtypes silently truncate.
/// MEASURED side by side, live pandas 2.2.3, on the single value `1.5`:
///
/// ```text
/// pd.DataFrame([[1.5]], dtype="int64")           -> ValueError
/// pd.DataFrame([[1.5]], dtype="datetime64[ns]")  -> 1ns
/// pd.DataFrame([[1.5]], dtype="timedelta64[ns]") -> 1ns
/// ```
///
/// TRUNCATION IS TOWARD ZERO, NOT FLOOR. Measured on both signs, where the two
/// disagree: 0.9 -> 0 and -0.9 -> 0; 1.5 -> 1 and -1.5 -> -1; -2.5 -> -2 (a
/// floor would give -1, -2 and -3). Rust's `as i64` is exactly this truncation.
///
/// ANYTHING NOT REPRESENTABLE AS `i64` BECOMES NaT, which is why this cannot be
/// a bare `as` — Rust's saturating cast would hand back `i64::MAX` where pandas
/// hands back NaT, and would map NaN to 0, i.e. the epoch. Measured, all NaT:
/// NaN, +inf, -inf, 1e30, -1e30, 9.3e18, and exactly 2^63 and -2^63; while
/// 2^63 - 1024 IS representable and converts (2262-04-11 23:47:16.854774784).
/// The bounds are therefore strict on both ends — `i64::MIN as f64` is exactly
/// -2^63, which pandas already reads as NaT because it IS the NaT sentinel.
///
/// ⚠️ ONE KNOWN DIVERGENCE, RECORDED RATHER THAN GUESSED. For `timedelta64[ns]`
/// pandas' two paths disagree on the non-finite input: `astype` yields NaT but
/// the constructor raises OverflowError. `datetime64[ns]` has no such split —
/// both give NaT. This cast is shared by both paths, so it takes the behaviour
/// they agree on for datetimes and `astype`'s for timedeltas; the constructor's
/// stricter refusal belongs in `DataFrame::with_constructor_dtype`, which is
/// already where the constructor-only `int64`-rejects-NA check lives, and for
/// the same reason.
fn float_to_temporal_nanos(value: f64) -> i64 {
    // Strict on both ends: `i64::MIN as f64` and `i64::MAX as f64` are -2^63 and
    // 2^63, and pandas reads both of those as NaT.
    if value.is_finite() && value > (i64::MIN as f64) && value < (i64::MAX as f64) {
        // Truncates toward zero, and the guard above means it cannot saturate.
        value as i64
    } else {
        // `Timestamp::NAT` and `Timedelta::NAT` are the same value (`i64::MIN`),
        // so this one sentinel is correct for both callers.
        Timestamp::NAT
    }
}

fn scalar_to_string_for_astype(value: Scalar) -> String {
    match value {
        Scalar::Null(NullKind::Null) => "None".to_owned(),
        Scalar::Null(NullKind::NaN) => "nan".to_owned(),
        Scalar::Null(NullKind::NaT) => "NaT".to_owned(),
        Scalar::Bool(true) => "True".to_owned(),
        Scalar::Bool(false) => "False".to_owned(),
        Scalar::Int64(v) => v.to_string(),
        Scalar::Float64(v) => float_to_string_for_astype(v),
        Scalar::Utf8(s) => s,
        Scalar::Timedelta64(v) if v == Timedelta::NAT => "NaT".to_owned(),
        Scalar::Timedelta64(v) => Timedelta::format(v),
        Scalar::Datetime64(v) if v == Timestamp::NAT => "NaT".to_owned(),
        Scalar::Datetime64(v) => timestamp_text(v),
        Scalar::Period(p) if p.ordinal == i64::MIN => "NaT".to_owned(),
        Scalar::Period(p) => p.calendar_string(),
        Scalar::Interval(v) => v.to_string(),
        // astype(str) of a list cell is its repr, of a host value its str.
        Scalar::Object(object) => object.to_string(),
    }
}

pub fn float_to_string_for_astype(value: f64) -> String {
    use std::fmt::Write as _;

    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return value.to_string(); // "inf" / "-inf"
    }
    // pandas astype(str) renders floats via Python str(float): whole numbers
    // keep ".0", decimals use the shortest round-trip, and extreme magnitudes use
    // scientific notation ("1e+16", "1e-05"). Rust's Debug formatter matches this
    // (shortest round-trip, ".0" on whole numbers, scientific at Python's
    // boundaries); only the exponent spelling differs (Rust "1e16"/"1e-5" vs
    // Python "1e+16"/"1e-05"), so normalize that. The old `{:.1}` whole / Display
    // decimal path lost scientific notation (1e16 -> "10000000000000000.0").
    // Leave enough spare capacity for the positive sign and one exponent pad
    // digit, then normalize the formatter output in place. The former branch
    // allocated a second String and copied the mantissa solely to change
    // `e16`/`e-5` into pandas' `e+16`/`e-05` spelling.
    let mut rendered = String::with_capacity(32);
    let _ = write!(rendered, "{value:?}");
    let Some(exponent_marker) = rendered.find('e') else {
        return rendered;
    };

    let sign_position = exponent_marker + 1;
    let digits_position = match rendered.as_bytes().get(sign_position) {
        Some(b'+' | b'-') => sign_position + 1,
        _ => {
            rendered.insert(sign_position, '+');
            sign_position + 1
        }
    };
    if rendered.len() - digits_position == 1 {
        rendered.insert(digits_position, '0');
    }
    rendered
}

static ENG_FLOAT_ACCURACY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(3);
static ENG_FLOAT_USE_PREFIX: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static ENG_FLOAT_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Format float values according to engineering format, matching pandas `EngFormatter`.
pub fn eng_float_format(num: f64, accuracy: Option<usize>, use_eng_prefix: bool) -> String {
    if num.is_nan() {
        return "NaN".to_string();
    }
    if num.is_infinite() {
        return if num < 0.0 {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }

    let sign = if num < 0.0 { -1.0 } else { 1.0 };
    let abs_num = num.abs();

    let pow10 = if abs_num != 0.0 {
        let p = (abs_num.log10() / 3.0).floor() as i32 * 3;
        p.clamp(-24, 24)
    } else {
        0
    };

    let prefix = if use_eng_prefix {
        match pow10 {
            -24 => "y",
            -21 => "z",
            -18 => "a",
            -15 => "f",
            -12 => "p",
            -9 => "n",
            -6 => "u",
            -3 => "m",
            0 => "",
            3 => "k",
            6 => "M",
            9 => "G",
            12 => "T",
            15 => "P",
            18 => "E",
            21 => "Z",
            24 => "Y",
            _ => "",
        }
        .to_string()
    } else if pow10 < 0 {
        format!("E-{:02}", -pow10)
    } else {
        format!("E+{:02}", pow10)
    };

    let mant = (sign * abs_num) / 10f64.powi(pow10);

    if let Some(acc) = accuracy {
        format!("{mant:.acc$}{prefix}", acc = acc)
    } else {
        format!("{mant}{prefix}")
    }
}

/// Set pandas-compatible engineering float formatting option.
/// Matches `pd.set_eng_float_format(accuracy=3, use_eng_prefix=False)`.
pub fn set_eng_float_format(accuracy: usize, use_eng_prefix: bool) {
    use std::sync::atomic::Ordering;
    ENG_FLOAT_ACCURACY.store(accuracy, Ordering::Relaxed);
    ENG_FLOAT_USE_PREFIX.store(use_eng_prefix, Ordering::Relaxed);
    ENG_FLOAT_ACTIVE.store(true, Ordering::Relaxed);
}

/// Reset engineering float formatting back to default.
pub fn reset_eng_float_format() {
    use std::sync::atomic::Ordering;
    ENG_FLOAT_ACTIVE.store(false, Ordering::Relaxed);
}

/// Get the current engineering float format configuration if active.
pub fn get_eng_float_format() -> Option<(usize, bool)> {
    use std::sync::atomic::Ordering;
    if ENG_FLOAT_ACTIVE.load(Ordering::Relaxed) {
        Some((
            ENG_FLOAT_ACCURACY.load(Ordering::Relaxed),
            ENG_FLOAT_USE_PREFIX.load(Ordering::Relaxed),
        ))
    } else {
        None
    }
}

// ── Global Configuration Options (matching pd.options) ───────────────────

/// Error encountered when inspecting or modifying configuration options.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OptionError {
    #[error("no such option: '{pat}'")]
    NotFound { pat: String },
    #[error("option pattern '{pat}' matches multiple options: {matches:?}")]
    Ambiguous { pat: String, matches: Vec<String> },
    #[error("invalid option value for '{pat}': {reason}")]
    InvalidValue { pat: String, reason: String },
}

/// Represents a configuration option value, matching pandas `pd.options`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OptionValue {
    None,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

impl OptionValue {
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    #[must_use]
    pub const fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_float(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

impl std::fmt::Display for OptionValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Float(fl) => write!(f, "{fl}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Str(s) => write!(f, "{s}"),
        }
    }
}

impl From<i64> for OptionValue {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<i32> for OptionValue {
    fn from(v: i32) -> Self {
        Self::Int(i64::from(v))
    }
}

impl From<usize> for OptionValue {
    fn from(v: usize) -> Self {
        Self::Int(i64::try_from(v).unwrap_or(i64::MAX))
    }
}

impl From<f64> for OptionValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl From<bool> for OptionValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<&str> for OptionValue {
    fn from(v: &str) -> Self {
        Self::Str(v.to_string())
    }
}

impl From<String> for OptionValue {
    fn from(v: String) -> Self {
        Self::Str(v)
    }
}

impl From<()> for OptionValue {
    fn from(_: ()) -> Self {
        Self::None
    }
}

fn default_options_map() -> std::collections::BTreeMap<String, OptionValue> {
    let mut m = std::collections::BTreeMap::new();
    m.insert("display.max_rows".to_string(), OptionValue::Int(60));
    m.insert("display.min_rows".to_string(), OptionValue::Int(10));
    m.insert("display.max_columns".to_string(), OptionValue::Int(0));
    m.insert("display.width".to_string(), OptionValue::Int(80));
    m.insert("display.precision".to_string(), OptionValue::Int(6));
    m.insert("display.max_colwidth".to_string(), OptionValue::Int(50));
    m.insert(
        "display.show_dimensions".to_string(),
        OptionValue::Bool(true),
    );
    m.insert("display.float_format".to_string(), OptionValue::None);
    m.insert(
        "display.large_repr".to_string(),
        OptionValue::Str("truncate".to_string()),
    );
    m.insert(
        "display.max_info_columns".to_string(),
        OptionValue::Int(100),
    );
    m.insert(
        "display.max_info_rows".to_string(),
        OptionValue::Int(1690785),
    );
    m.insert("display.memory_usage".to_string(), OptionValue::Bool(true));
    m.insert(
        "display.colheader_justify".to_string(),
        OptionValue::Str("right".to_string()),
    );
    m.insert("display.chop_threshold".to_string(), OptionValue::None);
    m.insert(
        "display.date_dayfirst".to_string(),
        OptionValue::Bool(false),
    );
    m.insert(
        "display.date_yearfirst".to_string(),
        OptionValue::Bool(false),
    );
    m.insert(
        "display.encoding".to_string(),
        OptionValue::Str("utf-8".to_string()),
    );
    m.insert("mode.sim_interactive".to_string(), OptionValue::Bool(false));
    m.insert(
        "mode.chained_assignment".to_string(),
        OptionValue::Str("warn".to_string()),
    );
    m.insert("mode.use_inf_as_na".to_string(), OptionValue::Bool(false));
    m.insert("mode.copy_on_write".to_string(), OptionValue::Bool(false));
    m.insert(
        "mode.data_manager".to_string(),
        OptionValue::Str("block".to_string()),
    );
    m.insert(
        "compute.use_bottleneck".to_string(),
        OptionValue::Bool(true),
    );
    m.insert("compute.use_numba".to_string(), OptionValue::Bool(false));
    m.insert(
        "io.excel.zip.reader".to_string(),
        OptionValue::Str("zipfile".to_string()),
    );
    m.insert(
        "io.parquet.engine".to_string(),
        OptionValue::Str("auto".to_string()),
    );
    m.insert(
        "io.sql.engine".to_string(),
        OptionValue::Str("auto".to_string()),
    );
    m.insert(
        "plotting.backend".to_string(),
        OptionValue::Str("matplotlib".to_string()),
    );
    m.insert(
        "plotting.matplotlib.register_converters".to_string(),
        OptionValue::Bool(true),
    );
    m
}

static GLOBAL_OPTIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, OptionValue>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(default_options_map()));

fn resolve_option_key(
    pat: &str,
    map: &std::collections::BTreeMap<String, OptionValue>,
) -> Result<String, OptionError> {
    if map.contains_key(pat) {
        return Ok(pat.to_string());
    }
    let matches: Vec<String> = map
        .keys()
        .filter(|k| k.ends_with(pat) || k.contains(pat))
        .cloned()
        .collect();
    if matches.len() == 1 {
        Ok(matches[0].clone())
    } else if matches.is_empty() {
        Err(OptionError::NotFound {
            pat: pat.to_string(),
        })
    } else {
        Err(OptionError::Ambiguous {
            pat: pat.to_string(),
            matches,
        })
    }
}

/// Retrieve the current value of a configuration option, matching `pd.get_option(pat)`.
///
/// # Errors
/// Returns [`OptionError::NotFound`] if `pat` does not match any known option,
/// or [`OptionError::Ambiguous`] if it matches multiple options.
pub fn get_option(pat: &str) -> Result<OptionValue, OptionError> {
    let map = GLOBAL_OPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = resolve_option_key(pat, &map)?;
    Ok(map.get(&key).cloned().unwrap_or(OptionValue::None))
}

/// Set the value of a configuration option, matching `pd.set_option(pat, value)`.
///
/// # Errors
/// Returns [`OptionError::NotFound`] if `pat` does not match any known option,
/// or [`OptionError::Ambiguous`] if it matches multiple options.
pub fn set_option(pat: &str, val: impl Into<OptionValue>) -> Result<(), OptionError> {
    let mut map = GLOBAL_OPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = resolve_option_key(pat, &map)?;
    let v = val.into();
    map.insert(key, v);
    Ok(())
}

/// Reset one or all configuration options to their defaults, matching `pd.reset_option(pat)`.
///
/// If `pat` is `None` or `"all"`, all options are reset to defaults.
///
/// # Errors
/// Returns [`OptionError::NotFound`] or [`OptionError::Ambiguous`] if `pat` does not uniquely match an option.
pub fn reset_option(pat: Option<&str>) -> Result<(), OptionError> {
    let mut map = GLOBAL_OPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let defaults = default_options_map();
    let p = pat.unwrap_or("all");
    if p == "all" {
        *map = defaults;
        return Ok(());
    }
    let key = resolve_option_key(p, &defaults)?;
    if let Some(def_val) = defaults.get(&key) {
        map.insert(key, def_val.clone());
    }
    Ok(())
}

/// Return formatted descriptions of one or all options, matching `pd.describe_option(pat)`.
///
/// # Errors
/// Returns [`OptionError::NotFound`] if `pat` is provided but matches no options.
pub fn describe_option(pat: Option<&str>) -> Result<String, OptionError> {
    use std::fmt::Write as _;
    let map = GLOBAL_OPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut out = String::with_capacity(map.len() * 40);
    let mut matched = 0;
    for (k, v) in map.iter() {
        if let Some(p) = pat
            && !k.contains(p)
        {
            continue;
        }
        if matched > 0 {
            out.push('\n');
        }
        let _ = write!(out, "{k} : [currently: {v}]");
        matched += 1;
    }
    if matched == 0
        && let Some(p) = pat
    {
        return Err(OptionError::NotFound { pat: p.to_string() });
    }
    Ok(out)
}

/// RAII scope guard that restores options to their prior values when dropped.
#[derive(Debug)]
pub struct OptionContextGuard {
    saved: Vec<(String, OptionValue)>,
}

impl Drop for OptionContextGuard {
    fn drop(&mut self) {
        let mut map = GLOBAL_OPTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (k, old) in self.saved.drain(..) {
            map.insert(k, old);
        }
    }
}

/// Temporarily override options within a scoped context, matching `pd.option_context(...)`.
///
/// # Errors
/// Returns [`OptionError::NotFound`] or [`OptionError::Ambiguous`] if any pattern is invalid.
pub fn option_context(entries: &[(&str, OptionValue)]) -> Result<OptionContextGuard, OptionError> {
    let mut map = GLOBAL_OPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut saved = Vec::with_capacity(entries.len());
    for (pat, new_val) in entries {
        let key = resolve_option_key(pat, &map)?;
        if let Some(old) = map.get(&key) {
            saved.push((key.clone(), old.clone()));
        }
        map.insert(key, new_val.clone());
    }
    Ok(OptionContextGuard { saved })
}

/// Cast a scalar reference to a target dtype (clones only when conversion is needed).
pub fn cast_scalar(value: &Scalar, target: DType) -> Result<Scalar, TypeError> {
    cast_scalar_owned(value.clone(), target)
}

// ── Timedelta support ──────────────────────────────────────────────────

#[derive(Debug, Error, Clone, PartialEq)]
pub enum TimedeltaError {
    #[error("invalid timedelta string: {0}")]
    InvalidFormat(String),
    #[error("overflow in timedelta computation")]
    Overflow,
}

impl TimedeltaError {
    /// The pandas exception class this corresponds to, per
    /// br-frankenpandas-fyr1z-strict-raise-arms-t7ht2.
    ///
    /// Returns `None` for [`Self::InvalidFormat`], which is a parse failure
    /// rather than a member of the temporal-arithmetic taxonomy.
    #[must_use]
    pub const fn pandas_error(&self) -> Option<PandasTemporalError> {
        match self {
            // Probed: pd.Timedelta(float('inf'), 's') raises
            // OutOfBoundsTimedelta, NOT a bare OverflowError.
            Self::Overflow => Some(PandasTemporalError::OutOfBoundsTimedelta),
            Self::InvalidFormat(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoricalMetadata {
    /// The unique category values, in order.
    pub categories: Vec<Scalar>,
    /// Whether the categories have a meaningful total ordering.
    pub ordered: bool,
}

impl CategoricalMetadata {
    #[must_use]
    pub fn new(categories: Vec<Scalar>, ordered: bool) -> Self {
        Self {
            categories,
            ordered,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TimedeltaComponents {
    pub days: i64,
    pub hours: i64,
    pub minutes: i64,
    pub seconds: i64,
    pub milliseconds: i64,
    pub microseconds: i64,
    pub nanoseconds: i64,
}

/// The pandas-side exception class a failed temporal operation corresponds to.
///
/// Introduced by br-frankenpandas-fyr1z-policy-carrier-f29nz and completed by
/// fyr1z.3, which established that pandas uses FIVE distinct classes here — so
/// a STRICT arm must raise the RIGHT one per op rather than a blanket type.
/// Every mapping below was probed against live pandas 2.2.3, not inferred.
///
/// Named `...TemporalError` rather than `...OverflowError` because
/// [`Self::ZeroDivision`] is not an overflow; a type whose name promised
/// "overflow" while carrying divide-by-zero would be exactly the kind of stale
/// label this codebase keeps having to correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PandasTemporalError {
    /// `OverflowError`. e.g. `pd.Timedelta.max + pd.Timedelta('1ns')`, and
    /// `Series + Timedelta` / `Series - Series` / `.diff()` which report
    /// "Overflow in int64 addition".
    Overflow,
    /// `OutOfBoundsDatetime`. e.g. `pd.Timestamp.max + pd.Timedelta('1ns')`
    /// and `pd.Timestamp.min - pd.Timestamp.max`.
    OutOfBoundsDatetime,
    /// `OutOfBoundsTimedelta`. Raised by the `pd.Timedelta(value, unit=...)`
    /// constructor path (see br-frankenpandas-8v92m), not by the six
    /// arithmetic helpers below. Probed: `pd.Timedelta(float('inf'), 's')` ->
    /// "Cannot cast inf from s to 'ns' without overflow."
    OutOfBoundsTimedelta,
    /// `ValueError("overflow in timedelta operation")`. Raised by the
    /// REDUCTIONS `Series.sum()` and `Series.std()` over timedelta64.
    OverflowInTimedeltaOperation,
    /// `ZeroDivisionError`. Raised by SCALAR `Timedelta // 0`, `Timedelta / 0`
    /// and `Timedelta // 0.0` ONLY.
    ///
    /// ⚠ The VECTORIZED division family does NOT raise: probed,
    /// `Series([Timedelta]) // 0` and `/ 0` both return NaT. A STRICT arm must
    /// not widen this class to the vectorized surface — doing so would create
    /// divergence where FrankenPandas is already bit-for-bit correct, which is
    /// the central finding of br-frankenpandas-fyr1z (see DISC-018).
    ZeroDivision,
}

/// A temporal overflow, naming the operation that overflowed and the pandas
/// exception it corresponds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TemporalFailure {
    /// The FrankenPandas operation, e.g. `"Timedelta::add"`.
    pub op: &'static str,
    /// What pandas raises for this operation.
    pub pandas_error: PandasTemporalError,
    /// The operand pair whose exact result left the representable range, when
    /// the failing operation had one. Carried for the HARDENED audit trail
    /// (br-frankenpandas-fyr1z-hardened-audit-vllv6) so a recovery entry can
    /// name the range violation rather than merely that one occurred.
    pub operands: Option<(i64, i64)>,
}

impl TemporalFailure {
    #[must_use]
    pub const fn new(op: &'static str, pandas_error: PandasTemporalError) -> Self {
        Self {
            op,
            pandas_error,
            operands: None,
        }
    }

    /// Attach the operands that produced this failure.
    #[must_use]
    pub const fn with_operands(mut self, lhs: i64, rhs: i64) -> Self {
        self.operands = Some((lhs, rhs));
        self
    }
}

/// A bounded defensive recovery that HARDENED mode performed, recorded so a run
/// can be audited after the fact.
///
/// br-frankenpandas-fyr1z-hardened-audit-vllv6. AGENTS.md's security doctrine
/// requires "deterministic audit logs for recoveries and policy overrides", and
/// overflow-to-NaT is exactly a bounded defensive recovery. Until now it was
/// SILENT: a caller could not distinguish a NaT produced by an overflow from a
/// NaT that was already in the input, which is the whole substance of the
/// DISC-018 impact statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TemporalRecovery {
    /// The operation that overflowed.
    pub op: &'static str,
    /// The pandas exception this would have been under STRICT.
    pub pandas_error: PandasTemporalError,
    /// The operands whose exact result was unrepresentable, when known.
    pub operands: Option<(i64, i64)>,
    /// The value actually returned. Always the family's NaT sentinel today.
    pub recovered_as: i64,
}

/// Deterministic, opt-in audit trail for HARDENED-mode recoveries.
///
/// Disabled by default and costs one `Option` check when off, so the default
/// path is unchanged. The log is THREAD-LOCAL: FrankenPandas parallelises many
/// kernels, and a shared log would impose a lock on hot arithmetic and make the
/// entry ORDER nondeterministic — which would defeat the point. Each worker
/// therefore accumulates its own deterministic sequence; a caller auditing a
/// parallel op drains per thread.
pub mod overflow_audit {
    use std::cell::RefCell;

    use super::TemporalRecovery;

    thread_local! {
        static LOG: RefCell<Option<Vec<TemporalRecovery>>> = const { RefCell::new(None) };
    }

    /// Begin recording on THIS thread, discarding anything already buffered.
    pub fn enable() {
        LOG.with(|log| *log.borrow_mut() = Some(Vec::new()));
    }

    /// Stop recording on this thread and discard the buffer.
    pub fn disable() {
        LOG.with(|log| *log.borrow_mut() = None);
    }

    /// Whether recording is active on this thread.
    #[must_use]
    pub fn is_enabled() -> bool {
        LOG.with(|log| log.borrow().is_some())
    }

    /// Take the recorded recoveries, leaving recording enabled and empty.
    #[must_use]
    pub fn drain() -> Vec<TemporalRecovery> {
        LOG.with(|log| match log.borrow_mut().as_mut() {
            Some(entries) => std::mem::take(entries),
            None => Vec::new(),
        })
    }

    /// Record a recovery. A no-op — and allocation-free — when disabled.
    pub(super) fn record(entry: TemporalRecovery) {
        LOG.with(|log| {
            if let Some(entries) = log.borrow_mut().as_mut() {
                entries.push(entry);
            }
        });
    }
}

/// How a temporal overflow should be surfaced.
///
/// br-frankenpandas-fyr1z-policy-carrier-f29nz adds this carrier WITHOUT
/// changing any default behavior: every existing call site is on
/// [`OverflowPolicy::SurfaceNat`], which is exactly what the codebase did
/// before. `Strict` exists so fyr1z.3 can wire per-op raise arms in a separate,
/// reviewable step, and NOTHING routes to it yet.
///
/// Note DISC-018: a blanket "STRICT raises everywhere" is NOT pandas parity —
/// pandas silently wraps on `Series * int` and `.cumsum()`, and returns NaT for
/// `.mean()`. The strict arm therefore needs a per-op table, which is why the
/// policy is carried per operation rather than set globally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverflowPolicy {
    /// Today's behavior, and the only arm currently wired up: overflow becomes
    /// the family's NaT sentinel.
    #[default]
    SurfaceNat,
    /// Reserved for fyr1z.3. Surfaces the [`TemporalFailure`] to the caller.
    Strict,
    /// HARDENED mode (br-frankenpandas-fyr1z-hardened-audit-vllv6): returns the
    /// SAME NaT as [`Self::SurfaceNat`], bit-for-bit, and additionally records a
    /// [`TemporalRecovery`] into [`overflow_audit`] when that log is enabled.
    ///
    /// This adds observability, never semantics. AGENTS.md defines hardened
    /// mode as "bounded defensive recovery" and requires a deterministic audit
    /// log for exactly that.
    HardenedNat,
}

impl OverflowPolicy {
    /// Resolve a fallible temporal result under this policy.
    ///
    /// `SurfaceNat` discards the overflow and yields `nat`, reproducing the
    /// pre-f29nz behavior bit-for-bit. `Strict` propagates the overflow.
    ///
    /// # Errors
    /// Returns the [`TemporalFailure`] unchanged under [`Self::Strict`].
    pub fn resolve<T>(
        self,
        outcome: Result<T, TemporalFailure>,
        nat: T,
    ) -> Result<T, TemporalFailure> {
        self.resolve_recording(outcome, nat, i64::MIN)
    }

    /// [`Self::resolve`] plus the sentinel value to record in the audit trail.
    ///
    /// Split out because the recovered value is generic (`T`) but the audit
    /// entry needs its i64 backing; `recovered_as` supplies that without
    /// constraining `T`.
    ///
    /// # Errors
    /// Returns the [`TemporalFailure`] unchanged under [`Self::Strict`].
    pub fn resolve_recording<T>(
        self,
        outcome: Result<T, TemporalFailure>,
        nat: T,
        recovered_as: i64,
    ) -> Result<T, TemporalFailure> {
        match (self, outcome) {
            (_, Ok(value)) => Ok(value),
            (Self::SurfaceNat, Err(_)) => Ok(nat),
            (Self::Strict, Err(failure)) => Err(failure),
            (Self::HardenedNat, Err(failure)) => {
                // Same value as SurfaceNat; the ONLY difference is the record.
                overflow_audit::record(TemporalRecovery {
                    op: failure.op,
                    pandas_error: failure.pandas_error,
                    operands: failure.operands,
                    recovered_as,
                });
                Ok(nat)
            }
        }
    }
}

pub struct Timedelta;

impl Timedelta {
    pub const NANOS_PER_MICRO: i64 = 1_000;
    pub const NANOS_PER_MILLI: i64 = 1_000_000;
    pub const NANOS_PER_SEC: i64 = 1_000_000_000;
    pub const NANOS_PER_MIN: i64 = 60 * Self::NANOS_PER_SEC;
    pub const NANOS_PER_HOUR: i64 = 60 * Self::NANOS_PER_MIN;
    pub const NANOS_PER_DAY: i64 = 24 * Self::NANOS_PER_HOUR;
    pub const NANOS_PER_WEEK: i64 = 7 * Self::NANOS_PER_DAY;

    pub const NAT: i64 = i64::MIN;

    pub fn parse(s: &str) -> Result<i64, TimedeltaError> {
        let s = s.trim();

        if s.eq_ignore_ascii_case("nat") {
            return Ok(Self::NAT);
        }

        let (negative, s) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest.trim())
        } else {
            (false, s)
        };

        if let Some(nanos) = Self::try_parse_time_format(s) {
            return Ok(if negative { -nanos } else { nanos });
        }

        if let Some(nanos) = Self::try_parse_iso8601_duration(s) {
            return Ok(if negative { -nanos } else { nanos });
        }

        // pandas' leading '-' negates the unit values but not an HH:MM:SS
        // part that follows one: "-1 days +02:03:04" (how pandas prints a
        // negative Timedelta) is -1 day + 2:03:04. Negating the whole
        // compound read it as -(1 day 2:03:04), so a printed Timedelta did
        // not parse back to itself.
        let (units, clock) = Self::parse_compound(s)?;
        let units = if negative { -units } else { units };
        units.checked_add(clock).ok_or(TimedeltaError::Overflow)
    }

    /// Parse an ISO-8601 duration the way pandas `Timedelta` accepts it:
    /// a leading uppercase `P`, an optional `T` separator that is otherwise
    /// ignored, and unit letters `W`/`D`/`H`/`M`/`S` in any position. `M` is
    /// always MINUTES (never months), and only seconds may be fractional —
    /// years/months and lowercase units are rejected, matching pandas.
    /// (pandas mis-handles fractional non-second components; those are rejected
    /// here rather than reproducing the buggy value.) (br-frankenpandas-c3p8b)
    fn try_parse_iso8601_duration(s: &str) -> Option<i64> {
        let mut rest = s.strip_prefix('P')?;
        if rest.is_empty() {
            return None;
        }
        let mut total: i64 = 0;
        let mut saw_component = false;
        while !rest.is_empty() {
            if let Some(after_t) = rest.strip_prefix('T') {
                rest = after_t;
                continue;
            }
            let num_end = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
            if num_end == 0 {
                return None;
            }
            let num_str = &rest[..num_end];
            let unit = rest.as_bytes()[num_end];
            let is_fractional = num_str.contains('.');
            rest = &rest[num_end + 1..];

            let (multiplier, frac_ok) = match unit {
                b'W' => (Self::NANOS_PER_WEEK, false),
                b'D' => (Self::NANOS_PER_DAY, false),
                b'H' => (Self::NANOS_PER_HOUR, false),
                b'M' => (Self::NANOS_PER_MIN, false),
                b'S' => (Self::NANOS_PER_SEC, true),
                _ => return None,
            };
            if is_fractional {
                if !frac_ok {
                    return None;
                }
                let value: f64 = num_str.parse().ok()?;
                let product = value * multiplier as f64;
                if !product.is_finite() || product.abs() >= 9223372036854775808.0 {
                    return None;
                }
                total = total.checked_add(product.round() as i64)?;
            } else {
                let value: i64 = num_str.parse().ok()?;
                total = total.checked_add(value.checked_mul(multiplier)?)?;
            }
            saw_component = true;
        }
        saw_component.then_some(total)
    }

    fn try_parse_time_format(s: &str) -> Option<i64> {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return None;
        }

        let hours: i64 = parts[0].parse().ok()?;
        let minutes: i64 = parts[1].parse().ok()?;

        let (seconds, frac_nanos) = if parts.len() == 3 {
            if let Some((sec_str, frac_str)) = parts[2].split_once('.') {
                let sec: i64 = sec_str.parse().ok()?;
                if !frac_str.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let mut frac = 0_i64;
                let taken = frac_str.len().min(9);
                for byte in frac_str.bytes().take(9) {
                    frac = frac * 10 + i64::from(byte - b'0');
                }
                for _ in taken..9 {
                    frac *= 10;
                }
                (sec, frac)
            } else {
                let sec: i64 = parts[2].parse().ok()?;
                (sec, 0)
            }
        } else {
            (0, 0)
        };

        hours
            .checked_mul(Self::NANOS_PER_HOUR)?
            .checked_add(minutes.checked_mul(Self::NANOS_PER_MIN)?)?
            .checked_add(seconds.checked_mul(Self::NANOS_PER_SEC)?)?
            .checked_add(frac_nanos)
    }

    /// The number-and-unit values of a compound Timedelta string, and the
    /// HH:MM:SS part that may end it (which the leading sign does not
    /// negate; see [`Self::parse`]). A sign inside the string is pandas'
    /// "only leading negative signs are allowed" error ("1 days -02:00:00"
    /// read as 22 hours).
    fn parse_compound(s: &str) -> Result<(i64, i64), TimedeltaError> {
        let mut total: i64 = 0;
        let mut clock: i64 = 0;
        let mut remaining = s;

        while !remaining.is_empty() {
            remaining = remaining.trim_start();
            if remaining.is_empty() {
                break;
            }
            if remaining.starts_with('-') {
                return Err(TimedeltaError::InvalidFormat(format!(
                    "only leading negative signs are allowed: {s}"
                )));
            }

            // Per br-frankenpandas-i9bah: check if remaining is a time format
            // (HH:MM:SS) which can appear after "N days " in pandas timedelta strings.
            if remaining.contains(':')
                && let Some(time_nanos) = Self::try_parse_time_format(remaining)
            {
                clock = time_nanos;
                break;
            }

            let num_end = remaining
                .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
                .unwrap_or(remaining.len());

            if num_end == 0 {
                return Err(TimedeltaError::InvalidFormat(s.to_string()));
            }

            let num_str = &remaining[..num_end];
            let num: f64 = num_str
                .parse()
                .map_err(|_| TimedeltaError::InvalidFormat(s.to_string()))?;

            remaining = remaining[num_end..].trim_start();

            let unit_end = remaining
                .find(|c: char| c.is_ascii_digit() || c.is_whitespace())
                .unwrap_or(remaining.len());

            let unit = &remaining[..unit_end];
            remaining = &remaining[unit_end..];

            let multiplier = Self::unit_to_nanos(unit)
                .ok_or_else(|| TimedeltaError::InvalidFormat(s.to_string()))?;

            // Per br-frankenpandas-zw3mg: pandas raises OverflowError on
            // huge scientific-notation Timedeltas like "1e100 days". The
            // raw `as i64` cast silently saturated to i64::MAX, masking
            // overflow before checked_add could catch it.
            let product = num * multiplier as f64;
            if !product.is_finite() || product.abs() >= 9223372036854775808.0 {
                return Err(TimedeltaError::Overflow);
            }
            let nanos = product.round() as i64;
            total = total.checked_add(nanos).ok_or(TimedeltaError::Overflow)?;
        }

        // NOTE: there is deliberately no "total == 0 is suspicious" guard here.
        // One used to live at this spot and rejected every legitimately-zero
        // compound -- `to_timedelta("0 seconds")` raised while `"1 second"` and
        // `"10 seconds"` parsed, because the only exemption was the literal
        // string "0". pandas 2.2.3 accepts all of `0 seconds` / `0 days` / `0s`
        // / `0.0 hours` / `-0 seconds` as a zero Timedelta. The guard was also
        // unnecessary: the loop above returns `InvalidFormat` on an unparseable
        // number AND on an unknown unit, so the only way to reach here with
        // `total == 0` is an input whose components genuinely sum to zero.
        Ok((total, clock))
    }

    /// Map a pandas-style frequency-alias string to a nanosecond-count.
    ///
    /// Recognizes pandas's offset alias core set plus common word forms:
    /// W/week(s), D/day(s), H/hr/hour(s), m/T/min/minute(s), s/sec/second(s),
    /// ms/milli/millisecond(s)/L, us/µs/micro/microsecond(s)/U, ns/nano/
    /// nanosecond(s)/N. Empty string maps to days (matches pandas default).
    /// Returns `None` for unrecognized aliases — callers can choose to map
    /// that to NaT (consistent with the rest of fp-types) or surface as a
    /// typed error.
    ///
    /// Per br-frankenpandas-lbsx (9p0u Phase 2.6): public surface so
    /// downstream crates can consume the same alias map fp-types uses for
    /// `Timedelta::from_unit` / `Timestamp::*_to_unit`.
    #[must_use]
    pub fn unit_to_nanos(unit: &str) -> Option<i64> {
        match unit.to_lowercase().as_str() {
            "w" | "week" | "weeks" => Some(Self::NANOS_PER_WEEK),
            "d" | "day" | "days" => Some(Self::NANOS_PER_DAY),
            "h" | "hr" | "hour" | "hours" => Some(Self::NANOS_PER_HOUR),
            "m" | "min" | "minute" | "minutes" | "t" => Some(Self::NANOS_PER_MIN),
            "s" | "sec" | "second" | "seconds" => Some(Self::NANOS_PER_SEC),
            "ms" | "milli" | "millis" | "millisecond" | "milliseconds" | "l" => {
                Some(Self::NANOS_PER_MILLI)
            }
            "us" | "µs" | "micro" | "micros" | "microsecond" | "microseconds" | "u" => {
                Some(Self::NANOS_PER_MICRO)
            }
            "ns" | "nano" | "nanos" | "nanosecond" | "nanoseconds" | "n" => Some(1),
            "" => Some(Self::NANOS_PER_DAY),
            _ => None,
        }
    }

    pub fn components(nanos: i64) -> TimedeltaComponents {
        if nanos == Self::NAT {
            return TimedeltaComponents::default();
        }

        // pandas/Python normalize via FLOOR division (like format()): the days
        // component can be negative while the time-of-day remainder is always in
        // [0, 1 day). So pd.Timedelta(-1,'s').components == (-1, 23, 59, 59, 0, 0, 0),
        // NOT the abs-based (0, 0, 0, 1, 0, 0, 0).
        let days = nanos.div_euclid(Self::NANOS_PER_DAY);
        let rem = nanos.rem_euclid(Self::NANOS_PER_DAY);

        let hours = rem / Self::NANOS_PER_HOUR;
        let rem = rem % Self::NANOS_PER_HOUR;

        let minutes = rem / Self::NANOS_PER_MIN;
        let rem = rem % Self::NANOS_PER_MIN;

        let seconds = rem / Self::NANOS_PER_SEC;
        let rem = rem % Self::NANOS_PER_SEC;

        let milliseconds = rem / Self::NANOS_PER_MILLI;
        let rem = rem % Self::NANOS_PER_MILLI;

        let microseconds = rem / Self::NANOS_PER_MICRO;
        let nanoseconds = rem % Self::NANOS_PER_MICRO;

        TimedeltaComponents {
            days,
            hours,
            minutes,
            seconds,
            milliseconds,
            microseconds,
            nanoseconds,
        }
    }

    pub fn total_seconds(nanos: i64) -> f64 {
        if nanos == Self::NAT {
            f64::NAN
        } else {
            nanos as f64 / Self::NANOS_PER_SEC as f64
        }
    }

    /// Convert to specified time unit.
    ///
    /// Matches pd.Timedelta.as_unit(). Supported units: ns, us, ms, s, m, h, D.
    #[must_use]
    pub fn as_unit(nanos: i64, unit: &str) -> f64 {
        if nanos == Self::NAT {
            return f64::NAN;
        }
        let nanos_f = nanos as f64;
        match unit {
            "ns" | "nanoseconds" => nanos_f,
            "us" | "microseconds" => nanos_f / Self::NANOS_PER_MICRO as f64,
            "ms" | "milliseconds" => nanos_f / Self::NANOS_PER_MILLI as f64,
            "s" | "seconds" => nanos_f / Self::NANOS_PER_SEC as f64,
            "m" | "minutes" => nanos_f / Self::NANOS_PER_MIN as f64,
            "h" | "hours" => nanos_f / Self::NANOS_PER_HOUR as f64,
            "D" | "days" => nanos_f / Self::NANOS_PER_DAY as f64,
            _ => f64::NAN,
        }
    }

    /// Return the days component, or `None` for `NaT`. Matches
    /// `pd.Timedelta.days`.
    ///
    /// ⚠️ `None`, NOT `0`, AND THE TYPE IS THE FIX
    /// (br-frankenpandas-timedelta-nat-days-returns-zero-406ni). All four
    /// component helpers used to return `0` for `NaT`, one of them behind a
    /// comment asserting "pandas returns 0 for NaT.days (no error)". MEASURED,
    /// live pandas 2.2.3: `pd.NaT.days` is **nan**, and
    /// `pd.to_timedelta([1, None, -1], unit='s').dt.days` is float64
    /// `[0.0, nan, -1.0]` — pandas promotes the whole column because NaN cannot
    /// live in int64.
    ///
    /// An `i64` return cannot express that, so correctness depended on every
    /// caller remembering to test `NAT` first. It did — `timedelta_component`
    /// checked in three separate arms — but that is a convention, and the bead
    /// filed it as a landmine for the next person to wire a `.dt` accessor: a
    /// function whose doc says "matches pandas" handing back a plausible integer
    /// where pandas has a missing value. `Option<i64>` moves the fact into the
    /// type, so a caller cannot forget and the duplicated `NAT` tests go away.
    #[must_use]
    pub fn days(nanos: i64) -> Option<i64> {
        if nanos == Self::NAT {
            return None;
        }
        // FLOOR division like pandas: pd.Timedelta(-1,'s').days == -1, not 0.
        Some(nanos.div_euclid(Self::NANOS_PER_DAY))
    }

    /// Return the seconds component (0-86399), or `None` for `NaT`. Matches
    /// `pd.Timedelta.seconds`. See [`Self::days`] for why this is an `Option`.
    #[must_use]
    pub fn seconds(nanos: i64) -> Option<i64> {
        if nanos == Self::NAT {
            return None;
        }
        // Floor-normalized time-of-day remainder: pd.Timedelta(-1,'s').seconds == 86399.
        Some(nanos.rem_euclid(Self::NANOS_PER_DAY) / Self::NANOS_PER_SEC)
    }

    /// Return the microseconds component (0-999999), or `None` for `NaT`.
    /// Matches `pd.Timedelta.microseconds`. See [`Self::days`].
    #[must_use]
    pub fn microseconds(nanos: i64) -> Option<i64> {
        if nanos == Self::NAT {
            return None;
        }
        Some(nanos.rem_euclid(Self::NANOS_PER_SEC) / Self::NANOS_PER_MICRO)
    }

    /// Return the nanoseconds component (0-999), or `None` for `NaT`. Matches
    /// `pd.Timedelta.nanoseconds`. See [`Self::days`].
    #[must_use]
    pub fn nanoseconds(nanos: i64) -> Option<i64> {
        if nanos == Self::NAT {
            return None;
        }
        Some(nanos.rem_euclid(Self::NANOS_PER_MICRO))
    }

    /// The coarsest [`TimedeltaStringResolution`] that renders `nanos`
    /// losslessly. Fold over a column with `max`.
    ///
    /// `NaT` reports `Days`, the identity of that fold, because pandas excludes
    /// it from the scan: `[1 days, NaT]` still renders `['1 days', 'NaT']`.
    #[must_use]
    pub const fn string_resolution(nanos: i64) -> TimedeltaStringResolution {
        if nanos == Self::NAT || nanos.rem_euclid(Self::NANOS_PER_DAY) == 0 {
            TimedeltaStringResolution::Days
        } else {
            TimedeltaStringResolution::Full
        }
    }

    /// Render `nanos` the way `astype(str)` does, at a resolution chosen for the
    /// whole column by [`Self::string_resolution`].
    ///
    /// The `Full` arm is [`Self::format`] verbatim — the per-value sub-second
    /// width was already right. Only the `Days` arm is new, and it exists
    /// because a column of whole days drops its time part completely:
    /// `'1 days'`, not `'1 days 00:00:00'`.
    #[must_use]
    pub fn format_at_resolution(nanos: i64, resolution: TimedeltaStringResolution) -> String {
        if nanos == Self::NAT {
            return "NaT".to_string();
        }
        match resolution {
            TimedeltaStringResolution::Full => Self::format(nanos),
            // Euclidean division, so a negative whole-day value keeps pandas'
            // spelling: -2 days is "-2 days", never "-1 days -24:00:00".
            TimedeltaStringResolution::Days => {
                format!("{} days", nanos.div_euclid(Self::NANOS_PER_DAY))
            }
        }
    }

    pub fn format(nanos: i64) -> String {
        use std::fmt::Write as _;

        if nanos == Self::NAT {
            return "NaT".to_string();
        }

        // pandas / Python timedelta normalize via FLOOR division: the days
        // component can be negative while the time-of-day remainder is always
        // non-negative, and a negative-days value prints a '+' before the time
        // (e.g. -1s -> "-1 days +23:59:59", not "-0 days 00:00:01"). Compute the
        // components with Euclidean div/rem so the remainder is in [0, 1 day).
        let days = nanos.div_euclid(Self::NANOS_PER_DAY);
        let rem = nanos.rem_euclid(Self::NANOS_PER_DAY);
        let hours = rem / Self::NANOS_PER_HOUR;
        let minutes = (rem % Self::NANOS_PER_HOUR) / Self::NANOS_PER_MIN;
        let seconds = (rem % Self::NANOS_PER_MIN) / Self::NANOS_PER_SEC;
        let frac = rem % Self::NANOS_PER_SEC;

        // Build directly into the returned allocation. The former path first
        // allocated an `HH:MM:SS` string, then copied it into the result.
        let mut result = String::with_capacity(32);
        let _ = write!(result, "{days} days ");
        // '+' joins the negative day count to the positive time remainder.
        if days < 0 {
            result.push('+');
        }
        let _ = write!(result, "{hours:02}:{minutes:02}:{seconds:02}");
        if frac > 0 {
            // pandas renders the sub-second part with microsecond precision
            // (6 digits) unless a sub-microsecond (nanosecond) component is
            // present, in which case it widens to 9 digits.
            if frac % 1_000 == 0 {
                let _ = write!(result, ".{:06}", frac / 1_000);
            } else {
                let _ = write!(result, ".{frac:09}");
            }
        }
        result
    }

    /// Build a nanosecond Timedelta from a float quantity of `unit`.
    ///
    /// Matches `pd.Timedelta(value, unit=...)`:
    /// - `NaN` → `NAT`. pandas returns `NaT`, and `NAT` is how NaT is spelled
    ///   in this i64 representation. Rust's float→int `as` maps `NaN` to
    ///   **0**, so the unguarded cast used to hand back a ZERO DURATION for a
    ///   missing value (br-frankenpandas-8v92m).
    /// - non-finite or out-of-range product → [`TimedeltaError::Overflow`].
    ///   pandas raises `OutOfBoundsTimedelta` ("Cannot cast inf from s to 'ns'
    ///   without overflow"); the `as` cast used to SATURATE to `i64::MAX`,
    ///   returning a finite, plausible ~106751-day duration instead.
    /// - unknown unit → [`TimedeltaError::InvalidFormat`], unchanged.
    ///
    /// The overflow guard is the same one `parse` and the component parser
    /// already use (added by br-frankenpandas-zw3mg, which fixed two of the
    /// three sites sharing this expression and missed this one).
    pub fn from_unit(value: f64, unit: &str) -> Result<i64, TimedeltaError> {
        let multiplier = Self::unit_to_nanos(unit)
            .ok_or_else(|| TimedeltaError::InvalidFormat(unit.to_string()))?;
        if value.is_nan() {
            return Ok(Self::NAT);
        }
        let product = value * multiplier as f64;
        if !product.is_finite() || product.abs() >= 9223372036854775808.0 {
            return Err(TimedeltaError::Overflow);
        }
        Ok(product.round() as i64)
    }

    // ── Arithmetic (br-frankenpandas-4r56 Phase 1) ──────────────────────
    //
    // NaT propagation: any arithmetic with `NAT` returns `NAT`. Matches
    // pandas `pd.NaT + anything == NaT`, `pd.NaT - anything == NaT`, etc.
    //
    // Overflow (br-frankenpandas-lgyy8): i64 overflow yields `NAT` in BOTH
    // directions. It never wraps and never fabricates a finite value.
    //
    // These previously used `saturating_*`, which was asymmetric and failed
    // OPEN on one side. Because `NAT == i64::MIN`, negative overflow clamped
    // onto the sentinel and already surfaced as missing — but POSITIVE
    // overflow clamped to `i64::MAX`, a perfectly valid, finite, plausible
    // duration (and, for `Timestamp`, a ~year-2262 instant) returned as if it
    // were real data. Live pandas 2.2.3 never does that, in either the scalar
    // or the vectorized path:
    //
    //   pd.Timedelta.min + Timedelta('-1ns')      -> NaT  (lands on the sentinel)
    //   pd.Series[datetime64] + Timedelta('-1ns') -> [NaT, ...]
    //   pd.Timedelta.max + Timedelta('1ns')       -> raises OverflowError
    //   pd.Timestamp.max + Timedelta('1ns')       -> raises OutOfBoundsDatetime
    //   pd.Series[datetime64] + Timedelta('1ns')  -> raises OverflowError
    //   pd.Timestamp.min - pd.Timestamp.max       -> raises OutOfBoundsDatetime
    //   pd.Timedelta.max * 2                      -> raises OverflowError
    //
    // We surface NaT where pandas raises, rather than making these infallible
    // `#[must_use]` helpers fallible: that is the SAME documented divergence
    // `div_scalar` already takes for divide-by-zero ("matches pandas, which
    // raises, but we surface as NaT to avoid panics at the type-system
    // boundary"). Every input whose exact result is representable is
    // unaffected bit-for-bit; only overflow moves.

    /// Add two Timedelta nanosecond values, reporting overflow.
    ///
    /// br-frankenpandas-fyr1z-policy-carrier-f29nz. NaT propagation is NOT an
    /// overflow — a NaT operand yields `Ok(NAT)`, exactly as before. Only an
    /// unrepresentable result is an `Err`.
    ///
    /// # Errors
    /// [`PandasTemporalError::Overflow`] when the sum exceeds i64.
    pub fn try_add(a: i64, b: i64) -> Result<i64, TemporalFailure> {
        if a == Self::NAT || b == Self::NAT {
            return Ok(Self::NAT);
        }
        a.checked_add(b).ok_or(
            TemporalFailure::new("Timedelta::add", PandasTemporalError::Overflow)
                .with_operands(a, b),
        )
    }

    /// Add two Timedelta nanosecond values. NaT propagates; overflow → NaT.
    #[must_use]
    pub fn add(a: i64, b: i64) -> i64 {
        Self::try_add(a, b).unwrap_or(Self::NAT)
    }

    /// Subtract two Timedelta nanosecond values, reporting overflow.
    ///
    /// # Errors
    /// [`PandasTemporalError::Overflow`] when the difference exceeds i64.
    pub fn try_sub(a: i64, b: i64) -> Result<i64, TemporalFailure> {
        if a == Self::NAT || b == Self::NAT {
            return Ok(Self::NAT);
        }
        a.checked_sub(b).ok_or(
            TemporalFailure::new("Timedelta::sub", PandasTemporalError::Overflow)
                .with_operands(a, b),
        )
    }

    /// Subtract two Timedelta nanosecond values. NaT propagates; overflow → NaT.
    #[must_use]
    pub fn sub(a: i64, b: i64) -> i64 {
        Self::try_sub(a, b).unwrap_or(Self::NAT)
    }

    /// Negate a Timedelta value. NaT stays NaT.
    ///
    /// There is no overflow case to handle, and the `saturating_` call is a
    /// belt-and-braces no-op: the only `i64` whose negation overflows is
    /// `i64::MIN`, and `i64::MIN` IS the NaT sentinel, so it is consumed by
    /// the guard above. The representable range is `[i64::MIN + 1, i64::MAX]`,
    /// which is symmetric about zero.
    ///
    /// CORRECTED br-frankenpandas-fyr1z: this used to claim "pandas:
    /// `-pd.Timedelta.min` is NaT since min == -max - 1 cannot be negated".
    /// That is false in both halves. pandas' `Timedelta.min.value` is
    /// `-9223372036854775807` == `-Timedelta.max.value`, NOT `-max - 1`
    /// (`-max - 1` is `i64::MIN`, which pandas also reserves for NaT), and
    /// live pandas 2.2.3 returns `Timedelta('106751 days 23:47:16.854775807')`
    /// — i.e. `Timedelta.max` — for `-pd.Timedelta.min`, `abs(pd.Timedelta
    /// .min)`, and the vectorized `-Series[timedelta64]` / `.abs()` forms.
    /// Do not "fix" this to return NaT; that would be the parity regression.
    #[must_use]
    pub fn neg(a: i64) -> i64 {
        if a == Self::NAT {
            return Self::NAT;
        }
        a.saturating_neg()
    }

    /// Absolute value of a Timedelta. NaT stays NaT.
    ///
    /// As with [`Timedelta::neg`], no overflow is reachable: `i64::MIN` is the
    /// NaT sentinel and is consumed by the guard, and `|i64::MIN + 1|` is
    /// exactly `i64::MAX`. pandas agrees — `abs(pd.Timedelta.min)` is
    /// `Timedelta.max`, not NaT.
    #[must_use]
    pub fn abs(a: i64) -> i64 {
        if a == Self::NAT {
            return Self::NAT;
        }
        a.saturating_abs()
    }

    /// Multiply a Timedelta value by an integer factor. NaT propagates;
    /// overflow → NaT (see the overflow note above).
    ///
    /// Matches pandas `pd.Timedelta(...) * int`, which raises `OverflowError`
    /// rather than returning a saturated duration.
    #[must_use]
    pub fn mul_scalar(a: i64, factor: i64) -> i64 {
        Self::try_mul_scalar(a, factor).unwrap_or(Self::NAT)
    }

    /// Multiply a Timedelta by an integer factor under an explicit policy.
    ///
    /// br-frankenpandas-fyr1z-wrap-signoff-s4lkx, DECIDED BY THE MAINTAINER:
    /// **STRICT REPRODUCES PANDAS' SILENT WRAP.** The rationale is that this is
    /// a PORT — STRICT means bit-for-bit observable parity with the incumbent
    /// *including its quirks*, so the wrap is a deliberately reproduced pandas
    /// behaviour, not a defect of ours.
    ///
    /// Verified against live pandas 2.2.3: `Series([Timedelta.max]) * 2` returns
    /// `-2` ns (displayed `-1 days +23:59:59.999999998`), which is exactly
    /// `i64::MAX.wrapping_mul(2)`. Rust's wrapping arithmetic reproduces numpy's
    /// int64 wraparound bit-for-bit, so no emulation is needed.
    ///
    /// The wrap is INTEGER-MULTIPLIER ONLY: `Series * 2.0` returns NaT in
    /// pandas, so a float multiplier must not route here.
    ///
    /// Every other policy keeps today's behaviour — NaT, with HARDENED also
    /// recording the recovery. So the fail-open shape br-frankenpandas-lgyy8
    /// removed is reachable ONLY when a caller explicitly asks for STRICT
    /// incumbent parity, never by default. See DISC-020.
    #[must_use]
    pub fn mul_scalar_with_policy(a: i64, factor: i64, policy: OverflowPolicy) -> i64 {
        if a == Self::NAT {
            return Self::NAT;
        }
        if matches!(policy, OverflowPolicy::Strict) {
            return a.wrapping_mul(factor);
        }
        policy
            .resolve_recording(Self::try_mul_scalar(a, factor), Self::NAT, Self::NAT)
            .unwrap_or(Self::NAT)
    }

    /// Multiply a Timedelta value by an integer factor, reporting overflow.
    ///
    /// # Errors
    /// [`PandasTemporalError::Overflow`] when the product exceeds i64 — which
    /// is what the SCALAR `pd.Timedelta.max * 2` raises. Note DISC-018: the
    /// VECTORIZED `Series * int` wraps silently instead, so a strict arm for
    /// this op must decide per-surface rather than inherit this class blindly.
    pub fn try_mul_scalar(a: i64, factor: i64) -> Result<i64, TemporalFailure> {
        if a == Self::NAT {
            return Ok(Self::NAT);
        }
        a.checked_mul(factor).ok_or(
            TemporalFailure::new("Timedelta::mul_scalar", PandasTemporalError::Overflow)
                .with_operands(a, factor),
        )
    }

    /// Floor-divide a Timedelta value by an integer divisor. NaT propagates.
    /// Returns NaT on divide-by-zero (matches pandas, which raises, but we
    /// surface as NaT to avoid panics at the type-system boundary).
    ///
    /// Matches pandas / Python `pd.Timedelta(...) // int`: floor division,
    /// not truncation toward zero. `-100 // 3 == -34`, and `100 // -3 ==
    /// -34`. Rust's `/` truncates toward zero and `div_euclid` keeps the
    /// remainder non-negative — neither matches pandas when the divisor is
    /// negative. This helper adjusts trunc-toward-zero into floor.
    #[must_use]
    pub fn div_scalar(a: i64, divisor: i64) -> i64 {
        Self::try_div_scalar(a, divisor).unwrap_or(Self::NAT)
    }

    /// Floor-divide a Timedelta by an integer divisor, reporting divide-by-zero.
    ///
    /// br-frankenpandas-fyr1z-strict-raise-arms-t7ht2. NaT propagation is not a
    /// failure and yields `Ok(NAT)`; only a zero divisor is an `Err`.
    ///
    /// ⚠ SCALAR SEMANTICS ONLY. pandas raises `ZeroDivisionError` for the
    /// scalar `pd.Timedelta('1s') // 0`, but the VECTORIZED
    /// `Series([Timedelta]) // 0` returns NaT (both probed on 2.2.3). The
    /// infallible [`Self::div_scalar`] above keeps the NaT behavior that the
    /// vectorized callers depend on, and a STRICT arm must route only the
    /// scalar surface here.
    ///
    /// # Errors
    /// [`PandasTemporalError::ZeroDivision`] when `divisor == 0`.
    pub fn try_div_scalar(a: i64, divisor: i64) -> Result<i64, TemporalFailure> {
        if divisor == 0 {
            return Err(TemporalFailure::new(
                "Timedelta::div_scalar",
                PandasTemporalError::ZeroDivision,
            )
            .with_operands(a, divisor));
        }
        if a == Self::NAT {
            return Ok(Self::NAT);
        }
        Ok(Self::div_scalar_inner(a, divisor))
    }

    fn div_scalar_inner(a: i64, divisor: i64) -> i64 {
        // NAT == i64::MIN so the classic `i64::MIN / -1` overflow path is
        // already handled by the NAT check above. `(i64::MIN + 1) / -1`
        // equals `i64::MAX` with no overflow, so we never need a
        // saturation branch here.
        let q = a / divisor;
        let r = a % divisor;
        // If remainder is non-zero and has opposite sign from divisor,
        // Rust's trunc-toward-zero `/` is one step above the floor. Adjust
        // down by 1 to match Python/pandas floor division.
        if r != 0 && (r < 0) != (divisor < 0) {
            q - 1
        } else {
            q
        }
    }

    /// Divide two Timedelta values, returning the ratio as f64.
    /// Matches pandas `pd.Timedelta(...) / pd.Timedelta(...)` → float.
    /// NaT in either operand → NaN. Zero divisor → ±Inf (per IEEE 754).
    #[must_use]
    pub fn div_timedelta(a: i64, b: i64) -> f64 {
        if a == Self::NAT || b == Self::NAT {
            return f64::NAN;
        }
        (a as f64) / (b as f64)
    }

    /// Returns ISO 8601 duration format string.
    ///
    /// Matches pandas `pd.Timedelta.isoformat()`. Returns format like
    /// "P1DT2H3M4.567890123S" for 1 day, 2 hours, 3 minutes, 4.567890123 seconds.
    /// A negative duration is pandas' components form: whole days rounded
    /// down, then a non-negative clock (-1 day -1 hour is "P-2DT23H0M0S";
    /// it was "-P1DT1H0M0S"). NaT returns "NaT".
    #[must_use]
    pub fn isoformat(nanos: i64) -> String {
        use std::fmt::Write as _;

        if nanos == Self::NAT {
            return "NaT".to_string();
        }

        let days = nanos.div_euclid(Self::NANOS_PER_DAY);
        let remaining = nanos.rem_euclid(Self::NANOS_PER_DAY);

        let hours = remaining / Self::NANOS_PER_HOUR;
        let remaining = remaining % Self::NANOS_PER_HOUR;

        let minutes = remaining / Self::NANOS_PER_MIN;
        let remaining = remaining % Self::NANOS_PER_MIN;

        let seconds = remaining / Self::NANOS_PER_SEC;
        let sub_sec_nanos = remaining % Self::NANOS_PER_SEC;

        // Build directly into the returned allocation. The former sequence of
        // `format!` calls allocated two temporary strings for integral values
        // and three for fractional values before copying them into `result`.
        let mut result = String::with_capacity(40);
        // `fmt::Write for String` is infallible.
        let _ = write!(result, "P{days}DT{hours}H{minutes}M{seconds}");
        if sub_sec_nanos != 0 {
            result.push('.');
            let _ = write!(result, "{sub_sec_nanos:09}");
            while result.ends_with('0') {
                result.pop();
            }
        }
        result.push('S');
        result
    }

    /// Rounds down to the nearest frequency unit.
    ///
    /// Matches pandas `pd.Timedelta.floor(freq)`. NaT is preserved.
    #[must_use]
    pub fn floor(nanos: i64, freq: &str) -> i64 {
        if nanos == Self::NAT {
            return Self::NAT;
        }
        let Some(unit_nanos) = Self::unit_to_nanos(freq) else {
            return Self::NAT;
        };
        if unit_nanos == 0 {
            return Self::NAT;
        }
        nanos
            .div_euclid(unit_nanos)
            .checked_mul(unit_nanos)
            .unwrap_or(Self::NAT)
    }

    /// Rounds up to the nearest frequency unit.
    ///
    /// Matches pandas `pd.Timedelta.ceil(freq)`. NaT is preserved; overflow
    /// → NaT (`pd.Timedelta.max.ceil('D')` raises `OutOfBoundsTimedelta:
    /// Cannot round ... without overflow`, so a clamped `i64::MAX` would be a
    /// fabricated finite duration — see br-frankenpandas-kyd16).
    #[must_use]
    pub fn ceil(nanos: i64, freq: &str) -> i64 {
        if nanos == Self::NAT {
            return Self::NAT;
        }
        let Some(unit_nanos) = Self::unit_to_nanos(freq) else {
            return Self::NAT;
        };
        if unit_nanos == 0 {
            return Self::NAT;
        }
        let remainder = nanos.rem_euclid(unit_nanos);
        if remainder == 0 {
            nanos
        } else {
            nanos
                .checked_add(unit_nanos - remainder)
                .unwrap_or(Self::NAT)
        }
    }

    /// Rounds to the nearest frequency unit.
    ///
    /// Matches pandas `pd.Timedelta.round(freq)`. Uses banker's rounding
    /// (round half to even). NaT is preserved.
    #[must_use]
    pub fn round(nanos: i64, freq: &str) -> i64 {
        if nanos == Self::NAT {
            return Self::NAT;
        }
        let Some(unit_nanos) = Self::unit_to_nanos(freq) else {
            return Self::NAT;
        };
        if unit_nanos == 0 {
            return Self::NAT;
        }
        let negative = nanos < 0;
        let abs_nanos = nanos.saturating_abs();

        let quotient = abs_nanos / unit_nanos;
        let remainder = abs_nanos % unit_nanos;
        let half = unit_nanos / 2;

        // Round-UP must be checked (br-frankenpandas-kyd16). `quotient *
        // unit_nanos` is always <= abs_nanos and cannot overflow, but
        // `(quotient + 1) * unit_nanos` can exceed i64::MAX — and this used
        // UNCHECKED arithmetic, so it panicked in debug and WRAPPED to a
        // large-negative duration in release. pandas raises
        // OutOfBoundsTimedelta ("Cannot round ... without overflow"); we
        // surface NaT, consistent with the rest of this block.
        let round_up = || {
            quotient
                .checked_add(1)
                .and_then(|q| q.checked_mul(unit_nanos))
        };
        let rounded = if remainder > half {
            round_up()
        } else if remainder < half {
            Some(quotient * unit_nanos)
        } else {
            // Exactly half: round to even
            if quotient % 2 == 0 {
                Some(quotient * unit_nanos)
            } else {
                round_up()
            }
        };

        match rounded {
            // Negating is safe: `rounded` is non-negative and at most i64::MAX,
            // so `-rounded` is at worst i64::MIN + 1 — never the NaT sentinel.
            Some(rounded) => {
                if negative {
                    -rounded
                } else {
                    rounded
                }
            }
            None => Self::NAT,
        }
    }
}

// ── Time zones ──────────────────────────────────────────────────────────
//
// A tz-aware value is a UTC instant plus a zone name; what the zone adds is
// the wall clock the instant shows there. These are the conversions every
// crate shares (Timestamp, DatetimeIndex, datetime columns).

/// Why a time-zone conversion failed, as pandas (pytz) classifies it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimeZoneError {
    /// Neither 'UTC', a fixed offset ('+05:30') nor an IANA name - pandas'
    /// `UnknownTimeZoneError`, a `KeyError` whose message is the quoted name.
    #[error("'{0}'")]
    Unknown(String),
    /// A wall-clock time a DST change skips - pandas' `NonExistentTimeError`,
    /// whose message is the wall time.
    #[error("{0}")]
    NonExistent(String),
    /// A wall-clock time a DST change repeats - pandas' `AmbiguousTimeError`.
    #[error("Cannot infer dst time from {0}, try using the 'ambiguous' argument")]
    Ambiguous(String),
}

/// A parsed zone: UTC or a fixed offset, or an IANA zone with DST rules.
enum Zone {
    Fixed(chrono::FixedOffset),
    Named(chrono_tz::Tz),
}

impl Zone {
    /// pandas' zone spellings: 'UTC' / 'Z', a `+HH:MM` / `-HH:MM` offset (also
    /// as `UTC+HH:MM`, how a fixed-offset dtype names its zone), or an IANA
    /// name ('US/Eastern', 'Asia/Tokyo', 'Etc/GMT+5').
    fn parse(tz: &str) -> Result<Self, TimeZoneError> {
        use chrono::Offset;
        let name = tz.trim();
        if name == "UTC" || name == "Z" {
            return Ok(Self::Fixed(chrono::Utc.fix()));
        }
        let offset = name
            .strip_prefix("UTC")
            .filter(|rest| rest.starts_with(['+', '-']))
            .unwrap_or(name);
        let bytes = offset.as_bytes();
        if bytes.len() == 6
            && matches!(bytes[0], b'+' | b'-')
            && bytes[3] == b':'
            && [1, 2, 4, 5].iter().all(|&i| bytes[i].is_ascii_digit())
        {
            let hours: i32 = offset[1..3].parse().unwrap_or(24);
            let minutes: i32 = offset[4..6].parse().unwrap_or(60);
            let sign = if bytes[0] == b'-' { -1 } else { 1 };
            return (hours <= 23 && minutes <= 59)
                .then(|| chrono::FixedOffset::east_opt(sign * (hours * 3_600 + minutes * 60)))
                .flatten()
                .map(Self::Fixed)
                .ok_or_else(|| TimeZoneError::Unknown(name.to_owned()));
        }
        name.parse::<chrono_tz::Tz>()
            .map(Self::Named)
            .map_err(|_| TimeZoneError::Unknown(name.to_owned()))
    }

    /// Seconds east of UTC this zone is at the UTC instant `utc_nanos`.
    fn offset_seconds(&self, utc_nanos: i64) -> i32 {
        use chrono::{Offset, TimeZone};
        match self {
            Self::Fixed(offset) => offset.local_minus_utc(),
            Self::Named(zone) => {
                let utc = chrono::DateTime::from_timestamp_nanos(utc_nanos).naive_utc();
                zone.offset_from_utc_datetime(&utc).fix().local_minus_utc()
            }
        }
    }
}

/// Whether `tz` names a zone pandas accepts ('UTC', `+HH:MM`, an IANA name).
pub fn tz_validate(tz: &str) -> Result<(), TimeZoneError> {
    Zone::parse(tz).map(|_| ())
}

/// The name pandas gives the zone `tz`: a fixed offset is `UTC+HH:MM`
/// ('+05:30' and 'UTC+05:30' alike; a zero offset or 'Z' is 'UTC'), an
/// IANA name stays as given.
pub fn tz_canonical_name(tz: &str) -> Result<String, TimeZoneError> {
    Ok(match Zone::parse(tz)? {
        Zone::Fixed(offset) if offset.local_minus_utc() == 0 => "UTC".to_owned(),
        Zone::Fixed(offset) => format!("UTC{offset}"),
        Zone::Named(_) => tz.trim().to_owned(),
    })
}

/// The zone's name at the UTC instant `utc_nanos` as `strftime('%Z')` prints
/// it: an IANA zone's abbreviation then ('EST' / 'EDT'), a fixed offset's
/// `UTC+HH:MM` ('UTC' for zero).
pub fn tz_abbreviation(tz: &str, utc_nanos: i64) -> Result<String, TimeZoneError> {
    use chrono::TimeZone;
    match Zone::parse(tz)? {
        Zone::Named(zone) => {
            let utc = chrono::DateTime::from_timestamp_nanos(utc_nanos).naive_utc();
            let offset = zone.offset_from_utc_datetime(&utc);
            Ok(chrono_tz::OffsetName::abbreviation(&offset)
                .map_or_else(|| tz.trim().to_owned(), str::to_owned))
        }
        Zone::Fixed(_) => tz_canonical_name(tz),
    }
}

/// The UTC offset, in seconds east of UTC, that `tz` has at the UTC instant
/// `utc_nanos` - what a tz-aware timestamp adds to its instant to show its
/// wall clock.
pub fn tz_offset_seconds(tz: &str, utc_nanos: i64) -> Result<i32, TimeZoneError> {
    Ok(Zone::parse(tz)?.offset_seconds(utc_nanos))
}

/// The wall clock the UTC instant `utc_nanos` shows in `tz`, as naive
/// nanoseconds (NaT, `i64::MIN`, stays NaT).
pub fn tz_utc_to_wall_nanos(tz: &str, utc_nanos: i64) -> Result<i64, TimeZoneError> {
    if utc_nanos == i64::MIN {
        return Ok(utc_nanos);
    }
    let offset = Zone::parse(tz)?.offset_seconds(utc_nanos);
    Ok(utc_nanos.saturating_add(i64::from(offset) * 1_000_000_000))
}

/// The UTC instant of the wall-clock time `wall_nanos` in `tz`, as pandas'
/// `tz_localize` with ambiguous / nonexistent = 'raise': a wall time a DST
/// change skips is [`TimeZoneError::NonExistent`], one it repeats
/// [`TimeZoneError::Ambiguous`]. NaT (`i64::MIN`) stays NaT.
pub fn tz_wall_to_utc_nanos(tz: &str, wall_nanos: i64) -> Result<i64, TimeZoneError> {
    tz_wall_to_utc_nanos_with(tz, wall_nanos, AmbiguousTime::Raise, NonexistentTime::Raise)
}

/// What `tz_localize` does with a wall time a DST change repeats (pandas'
/// `ambiguous=`, for one value): refuse it, take its first occurrence (DST,
/// pandas' `True`) or its second (standard time, `False`), or make it NaT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbiguousTime {
    Raise,
    Earliest,
    Latest,
    NaT,
}

/// What `tz_localize` does with a wall time a DST change skips (pandas'
/// `nonexistent=`): refuse it, move it to the first instant after the gap
/// (`shift_forward`) or the last nanosecond before it (`shift_backward`),
/// make it NaT, or move the wall time by a duration (nanoseconds) and
/// localize that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonexistentTime {
    Raise,
    ShiftForward,
    ShiftBackward,
    NaT,
    Shift(i64),
}

/// [`tz_wall_to_utc_nanos`] under pandas' `ambiguous` / `nonexistent`
/// policies; NaT (`i64::MIN`) where a policy says NaT.
pub fn tz_wall_to_utc_nanos_with(
    tz: &str,
    wall_nanos: i64,
    ambiguous: AmbiguousTime,
    nonexistent: NonexistentTime,
) -> Result<i64, TimeZoneError> {
    if wall_nanos == i64::MIN {
        return Ok(wall_nanos);
    }
    wall_to_utc_in(&Zone::parse(tz)?, wall_nanos, ambiguous, nonexistent)
}

const NANOS_PER_HOUR: i64 = 3_600_000_000_000;
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// Each of `utc`'s instants' wall clock in `tz` (NaT stays NaT), as
/// [`tz_utc_to_wall_nanos`] makes one: the zone parsed once, and an hour's
/// offset reused while the instants stay in an hour holding one offset -
/// the per-instant call parsed the zone's name and looked its offset up for
/// every instant (a zoned index's tz_localize(None) of a million 44 ms,
/// pandas 11; br-frankenpandas-6pqf3).
///
/// # Errors
/// An unknown zone.
pub fn tz_utc_to_wall_nanos_all(tz: &str, utc: &[i64]) -> Result<Vec<i64>, TimeZoneError> {
    let zone = Zone::parse(tz)?;
    let mut offsets = HourOffsets::new(&zone);
    Ok(utc
        .iter()
        .map(|&nanos| {
            if nanos == i64::MIN {
                nanos
            } else {
                nanos.saturating_add(i64::from(offsets.at(nanos)) * NANOS_PER_SECOND)
            }
        })
        .collect())
}

/// Each of `walls`' wall-clock times placed in `tz` as
/// [`tz_wall_to_utc_nanos_with`] places one (the same `ambiguous` /
/// `nonexistent` rules; NaT stays NaT): the zone parsed once, and a local
/// hour holding no DST change mapped with its one offset while the times
/// stay in it (br-frankenpandas-6pqf3).
///
/// # Errors
/// An unknown zone, or a wall time the rules refuse.
pub fn tz_wall_to_utc_nanos_all(
    tz: &str,
    walls: &[i64],
    ambiguous: AmbiguousTime,
    nonexistent: NonexistentTime,
) -> Result<Vec<i64>, TimeZoneError> {
    let zone = Zone::parse(tz)?;
    let mut hour = i64::MIN;
    let mut checked = false;
    let mut simple: Option<i32> = None;
    walls
        .iter()
        .map(|&wall| {
            if wall == i64::MIN {
                return Ok(wall);
            }
            let at = wall.div_euclid(NANOS_PER_HOUR);
            if at == hour {
                if !checked {
                    checked = true;
                    simple = simple_local_hour(&zone, at);
                }
                if let Some(offset) = simple
                    && let Some(utc) = wall.checked_sub(i64::from(offset) * NANOS_PER_SECOND)
                {
                    return Ok(utc);
                }
            } else {
                hour = at;
                checked = false;
                simple = None;
            }
            wall_to_utc_in(&zone, wall, ambiguous, nonexistent)
        })
        .collect()
}

/// The UTC offsets of a run of instants in one zone: the offset of the hour
/// the last instant fell in, kept while the next ones fall in it too and
/// the hour holds that one offset (checked once, at its first and last
/// nanosecond - a DST change inside makes them differ); any other instant's
/// looked up (br-frankenpandas-6pqf3). An instant run with no locality pays one lookup each,
/// as before.
struct HourOffsets<'a> {
    zone: &'a Zone,
    hour: i64,
    offset: i32,
    /// Whether `hour` holds `offset` throughout, once known.
    uniform: Option<bool>,
}

impl<'a> HourOffsets<'a> {
    fn new(zone: &'a Zone) -> Self {
        Self {
            zone,
            hour: i64::MIN,
            offset: 0,
            uniform: None,
        }
    }

    fn at(&mut self, utc: i64) -> i32 {
        if let Zone::Fixed(fixed) = self.zone {
            return fixed.local_minus_utc();
        }
        let hour = utc.div_euclid(NANOS_PER_HOUR);
        if hour != self.hour {
            self.hour = hour;
            self.uniform = None;
            self.offset = self.zone.offset_seconds(utc);
            return self.offset;
        }
        let uniform = *self.uniform.get_or_insert_with(|| {
            hour.checked_mul(NANOS_PER_HOUR).is_some_and(|start| {
                self.zone.offset_seconds(start) == self.offset
                    && start
                        .checked_add(NANOS_PER_HOUR - 1)
                        .is_some_and(|end| self.zone.offset_seconds(end) == self.offset)
            })
        });
        if uniform {
            self.offset
        } else {
            self.zone.offset_seconds(utc)
        }
    }
}

/// The offset every wall time of local hour `hour` maps to UTC with, when
/// the hour holds no DST change: its first and last nanosecond each map to
/// one instant, at one offset (a gap or an overlap inside makes one of them
/// map otherwise or the offsets differ); None otherwise (br-frankenpandas-6pqf3).
fn simple_local_hour(zone: &Zone, hour: i64) -> Option<i32> {
    let start = hour.checked_mul(NANOS_PER_HOUR)?;
    let end = start.checked_add(NANOS_PER_HOUR - 1)?;
    let first = single_local_offset(zone, start)?;
    (single_local_offset(zone, end)? == first).then_some(first)
}

/// The offset the wall time `wall_nanos` maps to UTC with when it maps to
/// exactly one instant.
fn single_local_offset(zone: &Zone, wall_nanos: i64) -> Option<i32> {
    use chrono::{LocalResult, Offset, TimeZone};
    let naive = chrono::DateTime::from_timestamp_nanos(wall_nanos).naive_utc();
    match zone {
        Zone::Fixed(offset) => Some(offset.local_minus_utc()),
        Zone::Named(zone) => match zone.from_local_datetime(&naive) {
            LocalResult::Single(at) => Some(at.offset().fix().local_minus_utc()),
            _ => None,
        },
    }
}

/// A wall time as pandas names one it refuses to place: seconds, then the
/// microseconds as six digits when it has any and the nanoseconds as nine
/// when finer (chrono's text trimmed '.500000' to '.500'; br-frankenpandas-6pqf3).
fn wall_text(wall_nanos: i64) -> String {
    let naive = chrono::DateTime::from_timestamp_nanos(wall_nanos).naive_utc();
    let seconds = naive.format("%Y-%m-%d %H:%M:%S");
    let nanos = wall_nanos.rem_euclid(NANOS_PER_SECOND);
    if nanos == 0 {
        format!("{seconds}")
    } else if nanos % 1_000 == 0 {
        format!("{seconds}.{:06}", nanos / 1_000)
    } else {
        format!("{seconds}.{nanos:09}")
    }
}

/// The offset pandas places a moved skipped wall time with: pytz's table
/// bisected at `moved` read as a UTC instant - the offset in force there
/// when moving forward onto an offset at or east of UTC, or when the zone's
/// first (local mean time) offset lies east and the move is forward or west
/// and it is backward; else the one after the next change (br-frankenpandas-6pqf3).
fn pandas_shift_offset(zone: &Zone, moved: i64, forward: bool) -> i32 {
    const DAY: i64 = 86_400 * NANOS_PER_SECOND;
    let here = zone.offset_seconds(moved);
    let first = zone.offset_seconds(i64::MIN + 1);
    let in_force = if forward {
        here >= 0 || first > 0
    } else {
        first < 0
    };
    if in_force {
        return here;
    }
    // The next change: the first day on whose offset differs (changes are
    // months apart), within three years.
    (1..=1_100_i64)
        .filter_map(|day| moved.checked_add(day * DAY))
        .map(|at| zone.offset_seconds(at))
        .find(|&offset| offset != here)
        .unwrap_or(here)
}

/// [`tz_wall_to_utc_nanos_with`] in a zone already parsed.
fn wall_to_utc_in(
    zone: &Zone,
    wall_nanos: i64,
    ambiguous: AmbiguousTime,
    nonexistent: NonexistentTime,
) -> Result<i64, TimeZoneError> {
    use chrono::{LocalResult, TimeZone};
    let naive = chrono::DateTime::from_timestamp_nanos(wall_nanos).naive_utc();
    let local = match zone {
        Zone::Fixed(offset) => offset
            .from_local_datetime(&naive)
            .map(|at| at.fixed_offset()),
        Zone::Named(zone) => zone.from_local_datetime(&naive).map(|at| at.fixed_offset()),
    };
    let nanos_of = |at: chrono::DateTime<chrono::FixedOffset>| {
        at.timestamp_nanos_opt()
            .ok_or_else(|| TimeZoneError::NonExistent(wall_text(wall_nanos)))
    };
    match local {
        LocalResult::Single(at) => nanos_of(at),
        LocalResult::Ambiguous(earliest, latest) => match ambiguous {
            AmbiguousTime::Raise => Err(TimeZoneError::Ambiguous(wall_text(wall_nanos))),
            AmbiguousTime::Earliest => nanos_of(earliest),
            AmbiguousTime::Latest => nanos_of(latest),
            AmbiguousTime::NaT => Ok(i64::MIN),
        },
        LocalResult::None => match nonexistent {
            NonexistentTime::Raise => Err(TimeZoneError::NonExistent(wall_text(wall_nanos))),
            NonexistentTime::NaT => Ok(i64::MIN),
            NonexistentTime::Shift(delta) => {
                let shifted = wall_nanos
                    .checked_add(delta)
                    .ok_or_else(|| TimeZoneError::NonExistent(wall_text(wall_nanos)))?;
                if shifted == i64::MIN {
                    return Ok(shifted);
                }
                wall_to_utc_in(zone, shifted, ambiguous, NonexistentTime::Raise)
            }
            NonexistentTime::ShiftForward | NonexistentTime::ShiftBackward => {
                // pandas (pytz's tz_localize_to_utc) moves a skipped wall
                // time up to the next whole hour (shift_forward) or to a
                // nanosecond before its own hour (shift_backward), then
                // places that with the offset its table answers (see
                // [`pandas_shift_offset`]): the change's own instant for a
                // change on the hour, 03:00 (+11:00) where Lord Howe's
                // half-hour gap ends at 02:30 - this placed the gap's end
                // (br-frankenpandas-6pqf3).
                let forward = nonexistent == NonexistentTime::ShiftForward;
                let into_hour = wall_nanos.rem_euclid(NANOS_PER_HOUR);
                let moved = if forward {
                    wall_nanos.checked_add(NANOS_PER_HOUR - into_hour)
                } else {
                    wall_nanos.checked_sub(into_hour + 1)
                };
                moved
                    .and_then(|moved| {
                        let offset = pandas_shift_offset(zone, moved, forward);
                        moved.checked_sub(i64::from(offset) * NANOS_PER_SECOND)
                    })
                    .ok_or_else(|| TimeZoneError::NonExistent(wall_text(wall_nanos)))
            }
        },
    }
}

/// `wall_nanos` formatted as Python's (glibc's) `strftime` does - what
/// pandas' `Timestamp.strftime` / `Series.dt.strftime` / `to_csv(date_format=)`
/// run per value: the C-locale directives (`%a %A %b %B %c %d %e %f %H %I
/// %j %m %M %p %S %U %w %W %x %X %y %Y %z %Z %%`), glibc's (`%C %D %F %g %G
/// %h %k %l %n %P %r %R %t %T %u %V`) and its `-` (no padding), `_` (space
/// padding), `0` and `^` (upper case) flags. An unknown directive is echoed
/// as written, as glibc does. `zone` is a tz-aware value's UTC offset (in
/// seconds) and abbreviation at that instant, which `%z` / `%Z` print (empty
/// for a naive value).
#[must_use]
pub fn strftime_python(wall_nanos: i64, format: &str, zone: Option<(i32, &str)>) -> String {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    // Floor both boundaries so a pre-epoch instant keeps a consistent date
    // and time (1969-12-31 23:59:59.999999 for -1 ns).
    let total_secs = wall_nanos.div_euclid(1_000_000_000);
    let sub_nanos = wall_nanos.rem_euclid(1_000_000_000);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (
        secs_of_day / 3_600,
        (secs_of_day % 3_600) / 60,
        secs_of_day % 60,
    );
    let hour12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let weekday = (days + 4).rem_euclid(7); // 0 = Sunday
    let yday = days - days_from_civil(year, 1, 1); // 0-based
    let iso_weekday = if weekday == 0 { 7 } else { weekday };
    let (iso_year, iso_week) = {
        let week = (yday + 1 - iso_weekday + 10).div_euclid(7);
        if week < 1 {
            (year - 1, iso_weeks_in_year(year - 1))
        } else if week > iso_weeks_in_year(year) {
            (year + 1, 1)
        } else {
            (year, week)
        }
    };
    let month_name = MONTHS[(month as usize).saturating_sub(1) % 12];
    let day_name = DAYS[weekday as usize];

    let mut out = String::with_capacity(format.len().saturating_add(16));
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let flag = chars.next_if(|c| matches!(c, '-' | '_' | '0' | '^'));
        let Some(conversion) = chars.next() else {
            out.push('%');
            if let Some(flag) = flag {
                out.push(flag);
            }
            break;
        };
        // A number `width` wide, padded with `pad` unless a flag says
        // otherwise.
        let number = |value: i64, width: usize, pad: char| -> String {
            match flag.unwrap_or(pad) {
                '-' => value.to_string(),
                '_' | ' ' => format!("{value:>width$}"),
                _ => format!("{value:0width$}"),
            }
        };
        let text = |value: &str| -> String {
            if flag == Some('^') {
                value.to_uppercase()
            } else {
                value.to_owned()
            }
        };
        let piece = match conversion {
            'a' => text(&day_name[..3]),
            'A' => text(day_name),
            'b' | 'h' => text(&month_name[..3]),
            'B' => text(month_name),
            'c' => text(&strftime_python(wall_nanos, "%a %b %e %H:%M:%S %Y", zone)),
            'C' => number(year.div_euclid(100), 2, '0'),
            'd' => number(i64::from(day), 2, '0'),
            'D' | 'x' => strftime_python(wall_nanos, "%m/%d/%y", zone),
            'e' => number(i64::from(day), 2, ' '),
            'f' => number(sub_nanos / 1_000, 6, '0'),
            'F' => strftime_python(wall_nanos, "%Y-%m-%d", zone),
            'g' => number(iso_year.rem_euclid(100), 2, '0'),
            'G' => number(iso_year, 1, '0'),
            'H' => number(hour, 2, '0'),
            'I' => number(hour12, 2, '0'),
            'j' => number(yday + 1, 3, '0'),
            'k' => number(hour, 2, ' '),
            'l' => number(hour12, 2, ' '),
            'm' => number(i64::from(month), 2, '0'),
            'M' => number(minute, 2, '0'),
            'n' => "\n".to_owned(),
            'p' => text(if hour < 12 { "AM" } else { "PM" }),
            'P' => (if hour < 12 { "am" } else { "pm" }).to_owned(),
            'r' => strftime_python(wall_nanos, "%I:%M:%S %p", zone),
            'R' => strftime_python(wall_nanos, "%H:%M", zone),
            'S' => number(second, 2, '0'),
            't' => "\t".to_owned(),
            'T' | 'X' => strftime_python(wall_nanos, "%H:%M:%S", zone),
            'u' => number(iso_weekday, 1, '0'),
            'U' => number((yday + 7 - weekday).div_euclid(7), 2, '0'),
            'V' => number(iso_week, 2, '0'),
            'w' => number(weekday, 1, '0'),
            'W' => number(
                (yday + 7 - (weekday + 6).rem_euclid(7)).div_euclid(7),
                2,
                '0',
            ),
            'y' => number(year.rem_euclid(100), 2, '0'),
            'Y' => number(year, 1, '0'),
            'z' => zone.map_or_else(String::new, |(offset, _)| {
                let sign = if offset < 0 { '-' } else { '+' };
                let offset = offset.unsigned_abs();
                let (h, m, s) = (offset / 3_600, (offset % 3_600) / 60, offset % 60);
                if s == 0 {
                    format!("{sign}{h:02}{m:02}")
                } else {
                    format!("{sign}{h:02}{m:02}{s:02}")
                }
            }),
            'Z' => zone.map_or_else(String::new, |(_, name)| text(name)),
            '%' => "%".to_owned(),
            other => {
                // glibc echoes a conversion it does not know.
                out.push('%');
                if let Some(flag) = flag {
                    out.push(flag);
                }
                out.push(other);
                continue;
            }
        };
        out.push_str(&piece);
    }
    out
}

/// The instant `nanos` formatted by [`strftime_python`]: a naive value as
/// it is; in `tz` (a tz-aware value, `nanos` its UTC instant) on the zone's
/// wall clock with the offset and abbreviation of that instant.
#[must_use]
pub fn strftime_in_zone(nanos: i64, format: &str, tz: Option<&str>) -> String {
    let aware = tz.and_then(|zone| {
        let offset = tz_offset_seconds(zone, nanos).ok()?;
        let name = tz_abbreviation(zone, nanos).ok()?;
        Some((offset, name))
    });
    match aware {
        Some((offset, name)) => strftime_python(
            nanos.saturating_add(i64::from(offset) * 1_000_000_000),
            format,
            Some((offset, &name)),
        ),
        None => strftime_python(nanos, format, None),
    }
}

/// `str(Timestamp)` of the naive instant `nanos`: its wall clock
/// 'YYYY-MM-DD HH:MM:SS' and its own fraction when it has one (six digits,
/// nine for nanoseconds) - how pandas prints a naive Timestamp an object
/// column holds (`astype(str)` spelled it 'Timestamp[<nanos>]';
/// br-frankenpandas-srzqw).
#[must_use]
pub fn timestamp_text(nanos: i64) -> String {
    let mut text = strftime_python(nanos, "%Y-%m-%d %H:%M:%S", None);
    let fraction = nanos.rem_euclid(1_000_000_000);
    if fraction % 1_000 != 0 {
        text.push_str(&format!(".{fraction:09}"));
    } else if fraction != 0 {
        text.push_str(&format!(".{:06}", fraction / 1_000));
    }
    text
}

/// `str(Timestamp)` of the instant `nanos` in `tz`, as pandas prints a
/// tz-aware value (repr cells, `astype(str)`): its [`timestamp_text`] wall
/// clock and the zone's `+HH:MM` offset then.
#[must_use]
pub fn timestamp_text_in_zone(nanos: i64, tz: &str) -> String {
    let offset = tz_offset_seconds(tz, nanos).unwrap_or(0);
    let mut text = timestamp_text(nanos.saturating_add(i64::from(offset) * 1_000_000_000));
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs() / 60;
    text.push_str(&format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60));
    text
}

/// `nanos` (datetime64[ns]) plus `months` calendar months, the day clipped
/// to the target month's last day and the time of day kept - dateutil's
/// relativedelta, which pandas' `DateOffset(years=, months=)` applies (Jan
/// 31 + 1 month is Feb 29 in 2024). Civil-date arithmetic on the day count:
/// a chrono date made and read back a row was most of
/// s + DateOffset(months=1) (300k 12.9 ms, pandas 7.9; br-frankenpandas-4g57c).
/// None when the result leaves datetime64[ns].
#[must_use]
pub fn add_calendar_months_nanos(nanos: i64, months: i64) -> Option<i64> {
    const DAY: i64 = 86_400_000_000_000;
    let moved = add_calendar_months_days(nanos.div_euclid(DAY), months)?;
    i64::try_from(i128::from(moved) * i128::from(DAY) + i128::from(nanos.rem_euclid(DAY))).ok()
}

/// The day (days since 1970-01-01) `months` calendar months after `day`,
/// the day of the month clipped to the target month's last day - the date
/// part of [`add_calendar_months_nanos`], which a column moving instants
/// that share a day computes once. None a million years out.
#[must_use]
pub fn add_calendar_months_days(day: i64, months: i64) -> Option<i64> {
    // No date is a million years out (and the day counts below would
    // overflow there).
    if day.unsigned_abs() > 365_000_000 {
        return None;
    }
    let (year, month, day) = civil_from_days(day);
    let total = year
        .checked_mul(12)?
        .checked_add(i64::from(month) - 1)?
        .checked_add(months)?;
    let year = total.div_euclid(12);
    if year.unsigned_abs() > 1_000_000 {
        return None;
    }
    let month = u32::try_from(total.rem_euclid(12)).ok()? + 1;
    let day = day.min(days_in_month(year, month)?);
    Some(days_from_civil(year, month, day))
}

/// Days since 1970-01-01 of the proleptic-Gregorian date `(year, month,
/// day)` (Howard Hinnant's days-from-civil; the inverse of
/// `civil_from_days`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let (month, day) = (i64::from(month), i64::from(day));
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// ── Timestamp types (br-frankenpandas-9p0u — 4r56 Phase 2) ─────────────
//
// Nanosecond-precision i64 since Unix epoch + optional IANA tz name. The
// zone's DST-aware conversions are the time-zone functions above
// (`tz_offset_seconds`, `tz_wall_to_utc_nanos`); arithmetic here stays on
// the absolute nanos axis.

/// Number of days in a given month (1-12) of a given year.
fn days_in_month(year: i64, month: u32) -> Option<u32> {
    if !(1..=12).contains(&month) {
        return None;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days: [u32; 12] = [
        31,
        if is_leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    Some(days[(month - 1) as usize])
}

/// Number of ISO-8601 weeks in a year (52 or 53).
///
/// A year has 53 ISO weeks iff its first day falls on a Thursday, or it is a
/// leap year whose first day is a Wednesday — captured by the dominical
/// closed form `p(year) == 4 || p(year - 1) == 3`, where
/// `p(y) = (y + ⌊y/4⌋ − ⌊y/100⌋ + ⌊y/400⌋) mod 7` is the weekday of Dec 31.
fn iso_weeks_in_year(year: i64) -> i64 {
    fn p(y: i64) -> i64 {
        (y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400)).rem_euclid(7)
    }
    if p(year) == 4 || p(year - 1) == 3 {
        53
    } else {
        52
    }
}

/// A nanosecond-precision point in time, Unix-epoch anchored.
///
/// Phase 2 scope: construction, arithmetic, equality, ordering, serde.
/// TZ semantics (IANA tz lookup, DST-aware shift) are deferred to Phase
/// 3 — see br-frankenpandas-4r56.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Timestamp {
    /// Nanoseconds since Unix epoch. `i64::MIN` is NaT.
    pub nanos: i64,
    /// Optional IANA time-zone name (e.g. `"US/Eastern"`). `None` means
    /// naive / UTC-anchored. Phase 2 treats this as opaque metadata;
    /// Phase 3 wires chrono_tz interpretation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
}

/// How `astype(str)` renders a `timedelta64[ns]` COLUMN.
///
/// ⚠️ THE TIMEDELTA LADDER IS NOT THE DATETIME ONE, and copying the sibling
/// across is the mistake this type exists to prevent. It has exactly TWO rungs,
/// and — unlike [`DatetimeStringResolution`] — THE SUB-SECOND WIDTH IS PER
/// VALUE, not per column. MEASURED, live pandas 2.2.3:
///
/// ```text
/// [1 days, 2 days]              -> ['1 days', '2 days']
/// [1 days, 5 ms]                -> ['1 days 00:00:00', '0 days 00:00:00.005000']
/// [1 days 02:03:04.005, 1 ns]   -> ['1 days 02:03:04.005000',
///                                   '0 days 00:00:00.000000001']
/// ```
///
/// That last row is the whole distinction: a millisecond value keeps its SIX
/// digits while its neighbour prints NINE. On the datetime side the same pair
/// would have been widened to a common nine. So the only column-wide question
/// here is whether the time-of-day part can be dropped entirely, which is what
/// [`Timedelta::string_resolution`] answers; [`Timedelta::format`] already gets
/// the per-value part right and is reused unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TimedeltaStringResolution {
    /// `1 days` / `-2 days` / `0 days` — every value is a whole day.
    Days,
    /// `1 days 02:03:04.005000` — the full rendering, sub-second width per value.
    Full,
}

/// How wide `astype(str)` renders a `datetime64[ns]` value.
///
/// ⚠️ THIS IS A PROPERTY OF THE COLUMN, NOT OF THE VALUE, which is the whole
/// reason it is a separate type rather than a branch inside a per-scalar
/// formatter. MEASURED, live pandas 2.2.3 — the SAME midnight timestamp renders
/// three different ways depending only on what it shares a column with:
///
/// ```text
/// Series([midnight, midnight]).astype(str)   -> '2024-03-15'
/// Series([midnight, one_nanosecond]).astype(str)
///                                            -> '2024-03-15 00:00:00.000000000'
/// str(Timestamp(midnight))                   -> '2024-03-15 00:00:00'
/// ```
///
/// pandas picks the coarsest rung that is lossless for EVERY element and
/// imposes it on all of them. The `Ord` derive is the fold: scan the column
/// with `max` over [`Timestamp::string_resolution`], then format every value at
/// the winner. Variants are declared coarsest-first so that `max` means
/// "finest needed".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatetimeStringResolution {
    /// `2024-03-15` — every value in the column is midnight.
    Date,
    /// `2024-03-15 10:30:45` — every value is a whole second.
    Second,
    /// `2024-03-15 10:30:45.123`
    Milli,
    /// `2024-03-15 10:30:45.123456`
    Micro,
    /// `2024-03-15 10:30:45.123456789`
    Nano,
}

impl Timestamp {
    /// NaT sentinel, parallel to `Timedelta::NAT`.
    pub const NAT: i64 = i64::MIN;

    /// Construct a UTC-anchored (tz=None) Timestamp from nanoseconds
    /// since Unix epoch.
    #[must_use]
    pub const fn from_nanos(nanos: i64) -> Self {
        Self { nanos, tz: None }
    }

    /// Construct a Timestamp tagged with an IANA tz name.
    ///
    /// Phase 2 doesn't interpret the tz — it only carries the name
    /// through arithmetic + serde. Phase 3 wires chrono_tz conversion.
    #[must_use]
    pub fn from_nanos_tz(nanos: i64, tz_name: impl Into<String>) -> Self {
        Self {
            nanos,
            tz: Some(tz_name.into()),
        }
    }

    /// Returns the current UTC timestamp.
    ///
    /// ⚠️ THIS MATCHES `pd.Timestamp.utcnow()`, NOT `pd.Timestamp.now()`, and the
    /// old doc claimed both. They are different functions: pandas' `now()` returns
    /// LOCAL time with no timezone attached, while `utcnow()` returns UTC.
    /// MEASURED, live pandas 2.2.3 (CrimsonPine 2026-08-19) on a UTC-4 host:
    /// ```text
    ///   pd.Timestamp.now()    2026-08-19 07:17:07.266940        tz None
    ///   pd.Timestamp.utcnow() 2026-08-19 11:17:07.267100+00:00  tz UTC
    ///   difference: 14400 s
    /// ```
    /// A caller who trusted the old claim and ran on a non-UTC host would be off by
    /// their whole UTC offset — four hours here — with no error and no NaT to notice.
    /// This crate has no local-timezone concept, so the UTC answer is the only one it
    /// can give; only the false half of the claim is removed.
    #[must_use]
    pub fn now() -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};
        let duration = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let nanos = duration.as_nanos() as i64;
        Self { nanos, tz: None }
    }

    /// Alias for `now()`. Matches `pd.Timestamp.utcnow()`.
    #[must_use]
    pub fn utcnow() -> Self {
        Self::now()
    }

    /// Returns today's date at midnight UTC.
    ///
    /// Matches `pd.Timestamp.today()`.
    #[must_use]
    pub fn today() -> Self {
        let now = Self::now();
        now.normalize()
    }

    /// The NaT sentinel value for a Timestamp.
    #[must_use]
    pub const fn nat() -> Self {
        Self {
            nanos: Self::NAT,
            tz: None,
        }
    }

    /// True iff this Timestamp is NaT.
    #[must_use]
    pub const fn is_nat(&self) -> bool {
        self.nanos == Self::NAT
    }

    /// Nanoseconds since Unix epoch, matching `pd.Timestamp.value`.
    #[must_use]
    pub const fn value(&self) -> i64 {
        self.nanos
    }

    /// Stored resolution unit, matching `pd.Timestamp.unit`.
    ///
    /// FrankenPandas `Timestamp` stores nanoseconds internally, so non-NaT
    /// values report `ns`. `NaT` has no unit.
    #[must_use]
    pub const fn unit(&self) -> Option<&'static str> {
        if self.is_nat() { None } else { Some("ns") }
    }

    /// Return the resolution of the timestamp (always "ns" for nanoseconds).
    ///
    /// Matches `pd.Timestamp.resolution`. Returns None for NaT.
    #[must_use]
    pub const fn resolution(&self) -> Option<&'static str> {
        if self.is_nat() { None } else { Some("ns") }
    }

    /// Numpy datetime64 scalar payload, matching `pd.Timestamp.asm8`.
    #[must_use]
    pub const fn asm8(&self) -> i64 {
        self.value()
    }

    /// Convert to a datetime64 payload, matching `pd.Timestamp.to_datetime64()`.
    #[must_use]
    pub const fn to_datetime64(&self) -> i64 {
        self.value()
    }

    /// Convert to a numpy scalar payload, matching `pd.Timestamp.to_numpy()`.
    #[must_use]
    pub const fn to_numpy(&self) -> i64 {
        self.value()
    }

    /// POSIX timestamp in seconds, matching `pd.Timestamp.timestamp()`.
    ///
    /// Pandas exposes this through Python's datetime surface, so sub-microsecond
    /// nanoseconds are rounded to six decimal places. `NaT` raises in pandas;
    /// fp-types surfaces the same condition as a missing-value error.
    pub fn timestamp(&self) -> Result<f64, TypeError> {
        if self.is_nat() {
            return Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            });
        }
        let seconds = self.nanos as f64 / 1_000_000_000.0;
        let rounded = format!("{seconds:.6}").parse().unwrap_or(seconds);
        Ok(rounded)
    }

    /// Add a Timedelta. NaT in either operand → NaT; overflow → NaT.
    /// TZ is preserved from `self`.
    ///
    /// Overflow is NaT in both directions (br-frankenpandas-lgyy8) — see the
    /// overflow note on [`Timedelta::add`]. A saturated `i64::MAX` would be a
    /// finite, plausible ~year-2262 instant returned as if it were real data;
    /// `pd.Timestamp.max + pd.Timedelta('1ns')` raises `OutOfBoundsDatetime`.
    #[must_use]
    pub fn add_timedelta(&self, td_nanos: i64) -> Self {
        self.try_add_timedelta(td_nanos)
            .unwrap_or_else(|_| Self::nat())
    }

    /// Shift by a Timedelta, reporting overflow.
    ///
    /// br-frankenpandas-fyr1z-policy-carrier-f29nz. A NaT operand is
    /// propagation, not overflow, so it yields `Ok(nat())`. On overflow the
    /// caller gets the error INSTEAD of the tz-dropped NaT; the infallible
    /// `add_timedelta` above still produces that NaT, unchanged.
    ///
    /// # Errors
    /// [`PandasTemporalError::OutOfBoundsDatetime`], matching
    /// `pd.Timestamp.max + pd.Timedelta('1ns')`.
    pub fn try_add_timedelta(&self, td_nanos: i64) -> Result<Self, TemporalFailure> {
        if self.is_nat() || td_nanos == Timedelta::NAT {
            return Ok(Self::nat());
        }
        match self.nanos.checked_add(td_nanos) {
            Some(nanos) => Ok(Self {
                nanos,
                tz: self.tz.clone(),
            }),
            // Overflow drops the tz with the value: an out-of-range instant has
            // no zone, and `Self::nat()` is the one canonical NaT (matching the
            // NaT-operand arms above, which also return an untagged NaT).
            None => Err(TemporalFailure::new(
                "Timestamp::add_timedelta",
                PandasTemporalError::OutOfBoundsDatetime,
            )
            .with_operands(self.nanos, td_nanos)),
        }
    }

    /// Subtract a Timedelta. NaT propagation; overflow → NaT. TZ preserved.
    #[must_use]
    pub fn sub_timedelta(&self, td_nanos: i64) -> Self {
        self.try_sub_timedelta(td_nanos)
            .unwrap_or_else(|_| Self::nat())
    }

    /// Shift back by a Timedelta, reporting overflow. See
    /// [`Self::try_add_timedelta`].
    ///
    /// # Errors
    /// [`PandasTemporalError::OutOfBoundsDatetime`].
    pub fn try_sub_timedelta(&self, td_nanos: i64) -> Result<Self, TemporalFailure> {
        if self.is_nat() || td_nanos == Timedelta::NAT {
            return Ok(Self::nat());
        }
        match self.nanos.checked_sub(td_nanos) {
            Some(nanos) => Ok(Self {
                nanos,
                tz: self.tz.clone(),
            }),
            None => Err(TemporalFailure::new(
                "Timestamp::sub_timedelta",
                PandasTemporalError::OutOfBoundsDatetime,
            )
            .with_operands(self.nanos, td_nanos)),
        }
    }

    /// Subtract another Timestamp. Returns a Timedelta (i64 nanos).
    /// NaT in either → `Timedelta::NAT`; overflow → `Timedelta::NAT`
    /// (`pd.Timestamp.min - pd.Timestamp.max` raises `OutOfBoundsDatetime`).
    #[must_use]
    pub fn sub_timestamp(&self, other: &Self) -> i64 {
        self.try_sub_timestamp(other).unwrap_or(Timedelta::NAT)
    }

    /// Elapsed nanoseconds between two Timestamps, reporting overflow.
    ///
    /// # Errors
    /// [`PandasTemporalError::OutOfBoundsDatetime`], matching
    /// `pd.Timestamp.min - pd.Timestamp.max`.
    pub fn try_sub_timestamp(&self, other: &Self) -> Result<i64, TemporalFailure> {
        if self.is_nat() || other.is_nat() {
            return Ok(Timedelta::NAT);
        }
        self.nanos.checked_sub(other.nanos).ok_or(
            TemporalFailure::new(
                "Timestamp::sub_timestamp",
                PandasTemporalError::OutOfBoundsDatetime,
            )
            .with_operands(self.nanos, other.nanos),
        )
    }

    /// NaT-aware semantic equality: two NaT Timestamps are equal to each
    /// other (matches pandas `pd.NaT == pd.NaT` under `equals()`, though
    /// pandas's `==` operator returns False for NaT==NaT — we follow the
    /// `semantic_eq` convention used elsewhere in fp-types).
    #[must_use]
    pub fn semantic_eq(&self, other: &Self) -> bool {
        if self.is_nat() && other.is_nat() {
            return true;
        }
        if self.is_nat() || other.is_nat() {
            return false;
        }
        self.nanos == other.nanos && self.tz == other.tz
    }

    // ── Rounding to a Timedelta unit (br-frankenpandas-5h6n) ────────────
    //
    // Pure i64 arithmetic on the nanos axis. tz is preserved. Phase 3
    // chrono_tz integration will add a tz-aware variant that handles DST
    // boundaries correctly; these methods operate on the absolute time
    // axis, matching pandas's tz-naive `.floor` / `.ceil` / `.round`
    // semantics for unit values smaller than a day.

    /// Round down to the nearest multiple of `unit_nanos`.
    ///
    /// Matches `pd.Timestamp(...).floor(unit)`. NaT in `self` or a
    /// non-positive `unit_nanos` returns NaT.
    #[must_use]
    pub fn floor_to(&self, unit_nanos: i64) -> Self {
        if self.is_nat() || unit_nanos <= 0 {
            return Self::nat();
        }
        let Some(nanos) = self.nanos.div_euclid(unit_nanos).checked_mul(unit_nanos) else {
            return Self::nat();
        };
        Self {
            nanos,
            tz: self.tz.clone(),
        }
    }

    /// Round up to the nearest multiple of `unit_nanos`.
    ///
    /// Matches `pd.Timestamp(...).ceil(unit)`. NaT or non-positive
    /// `unit_nanos` returns NaT. Already-multiple inputs return self.
    #[must_use]
    pub fn ceil_to(&self, unit_nanos: i64) -> Self {
        if self.is_nat() || unit_nanos <= 0 {
            return Self::nat();
        }
        let rem = self.nanos.rem_euclid(unit_nanos);
        let nanos = if rem == 0 {
            self.nanos
        } else {
            // Checked, matching the sibling `floor_to` directly above
            // (br-frankenpandas-kyd16). A clamped i64::MAX would be a finite,
            // plausible ~year-2262 instant; `pd.Timestamp.max.ceil('D')`
            // raises OutOfBoundsDatetime "Cannot round ... without overflow".
            let Some(nanos) = self.nanos.checked_add(unit_nanos - rem) else {
                return Self::nat();
            };
            nanos
        };
        Self {
            nanos,
            tz: self.tz.clone(),
        }
    }

    /// Round to the nearest multiple of `unit_nanos`, banker's rounding
    /// (half-to-even) on ties.
    ///
    /// Matches `pd.Timestamp(...).round(unit)`. NaT or non-positive
    /// `unit_nanos` returns NaT.
    #[must_use]
    pub fn round_to(&self, unit_nanos: i64) -> Self {
        if self.is_nat() || unit_nanos <= 0 {
            return Self::nat();
        }
        let floor = self.nanos.div_euclid(unit_nanos);
        let rem = self.nanos.rem_euclid(unit_nanos);
        let half = unit_nanos / 2;
        let chosen_floor = if rem < half {
            floor
        } else if rem > half {
            floor + 1
        } else if unit_nanos % 2 != 0 {
            // Odd unit can't have a true half; treat as round-up.
            floor + 1
        } else {
            // Tie: pick the even multiple.
            if floor % 2 == 0 { floor } else { floor + 1 }
        };
        // Checked, matching the sibling `floor_to` (br-frankenpandas-kyd16):
        // `pd.Timestamp.max.round('D')` raises OutOfBoundsDatetime rather than
        // returning the clamped i64::MAX instant.
        let Some(nanos) = chosen_floor.checked_mul(unit_nanos) else {
            return Self::nat();
        };
        Self {
            nanos,
            tz: self.tz.clone(),
        }
    }

    // ── String-unit rounding (br-frankenpandas-lbsx) ────────────────────
    //
    // Pandas convenience: `.floor('H')` / `.ceil('1D')` / `.round('15min')`.
    // These read the frequency with `fixed_freq_nanos`, then delegate to
    // the nanos-based `floor_to`/`ceil_to`/`round_to`. Unknown unit strings
    // return NaT, matching the rest of fp-types' "missing-input → missing-
    // output" convention.

    /// A fixed frequency's length: a bare unit (`Timedelta::unit_to_nanos`)
    /// or a multiple of one ('15min', '1D', '30s' - they were unknown, so
    /// `round('15min')` was NaT); None for anything else.
    fn fixed_freq_nanos(freq: &str) -> Option<i64> {
        Timedelta::unit_to_nanos(freq).or_else(|| Timedelta::parse(freq).ok())
    }

    /// Round down to the nearest multiple of the named unit.
    ///
    /// Matches `pd.Timestamp(...).floor(unit)`. Unknown unit → NaT.
    #[must_use]
    pub fn floor_to_unit(&self, unit: &str) -> Self {
        match Self::fixed_freq_nanos(unit) {
            Some(unit_nanos) => self.floor_to(unit_nanos),
            None => Self::nat(),
        }
    }

    /// Round up to the nearest multiple of the named unit.
    ///
    /// Matches `pd.Timestamp(...).ceil(unit)`. Unknown unit → NaT.
    #[must_use]
    pub fn ceil_to_unit(&self, unit: &str) -> Self {
        match Self::fixed_freq_nanos(unit) {
            Some(unit_nanos) => self.ceil_to(unit_nanos),
            None => Self::nat(),
        }
    }

    /// Round to the nearest multiple of the named unit, banker's rounding.
    ///
    /// Matches `pd.Timestamp(...).round(unit)`. Unknown unit → NaT.
    #[must_use]
    pub fn round_to_unit(&self, unit: &str) -> Self {
        match Self::fixed_freq_nanos(unit) {
            Some(unit_nanos) => self.round_to(unit_nanos),
            None => Self::nat(),
        }
    }

    /// Pandas-named alias for [`floor_to_unit`](Self::floor_to_unit).
    #[must_use]
    pub fn floor(&self, freq: &str) -> Self {
        self.floor_to_unit(freq)
    }

    /// Pandas-named alias for [`ceil_to_unit`](Self::ceil_to_unit).
    #[must_use]
    pub fn ceil(&self, freq: &str) -> Self {
        self.ceil_to_unit(freq)
    }

    /// Pandas-named alias for [`round_to_unit`](Self::round_to_unit).
    #[must_use]
    pub fn round(&self, freq: &str) -> Self {
        self.round_to_unit(freq)
    }

    /// Return the local wall-clock nanoseconds for this timestamp.
    ///
    /// For tz-naive or NaT timestamps, returns `self.nanos`. For tz-aware
    /// timestamps, adds the timezone's UTC offset at `self.nanos` (falling
    /// back to `self.nanos` on overflow or if `self.tz` is not a recognized
    /// timezone).
    #[must_use]
    pub fn wall_nanos(&self) -> i64 {
        if self.is_nat() {
            return Self::NAT;
        }
        let Some(tz) = self.tz.as_deref() else {
            return self.nanos;
        };
        tz_offset_seconds(tz, self.nanos)
            .ok()
            .and_then(|offset_secs| {
                self.nanos
                    .checked_add(i64::from(offset_secs) * Timedelta::NANOS_PER_SEC)
            })
            .unwrap_or(self.nanos)
    }

    /// Extract the year component from the timestamp.
    ///
    /// Matches `pd.Timestamp.year`. Returns None for NaT.
    #[must_use]
    pub fn year(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // Floor (not truncate) so pre-1970 instants with a sub-day part map to
        // the correct calendar day (br-frankenpandas-wkjtw); div_euclid == `/`
        // for the post-1970 positive case.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let days = days_since_epoch + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        Some(if m <= 2 { y + 1 } else { y })
    }

    /// Extract the month component (1-12) from the timestamp.
    ///
    /// Matches `pd.Timestamp.month`. Returns None for NaT.
    #[must_use]
    pub fn month(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // Floor (not truncate) so pre-1970 instants with a sub-day part map to
        // the correct calendar day (br-frankenpandas-wkjtw); div_euclid == `/`
        // for the post-1970 positive case.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let days = days_since_epoch + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        Some(if mp < 10 { mp + 3 } else { mp - 9 })
    }

    /// Extract the day component (1-31) from the timestamp.
    ///
    /// Matches `pd.Timestamp.day`. Returns None for NaT.
    #[must_use]
    pub fn day(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // Floor (not truncate) so pre-1970 instants with a sub-day part map to
        // the correct calendar day (br-frankenpandas-wkjtw); div_euclid == `/`
        // for the post-1970 positive case.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let days = days_since_epoch + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        Some(doy - (153 * mp + 2) / 5 + 1)
    }

    /// Extract the hour component (0-23) from the timestamp.
    ///
    /// Matches `pd.Timestamp.hour`. Returns None for NaT.
    #[must_use]
    pub fn hour(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // rem_euclid keeps the seconds-of-day in [0, 86400) even for negative
        // (pre-1970) nanos with a sub-second part (br-frankenpandas-wkjtw);
        // rem_euclid == `%` for the post-1970 positive case.
        let secs_of_day =
            self.wall_nanos().rem_euclid(Timedelta::NANOS_PER_DAY) / Timedelta::NANOS_PER_SEC;
        Some(secs_of_day / 3600)
    }

    /// Extract the minute component (0-59) from the timestamp.
    ///
    /// Matches `pd.Timestamp.minute`. Returns None for NaT.
    #[must_use]
    pub fn minute(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // rem_euclid keeps the seconds-of-day in [0, 86400) even for negative
        // (pre-1970) nanos with a sub-second part (br-frankenpandas-wkjtw);
        // rem_euclid == `%` for the post-1970 positive case.
        let secs_of_day =
            self.wall_nanos().rem_euclid(Timedelta::NANOS_PER_DAY) / Timedelta::NANOS_PER_SEC;
        Some((secs_of_day % 3600) / 60)
    }

    /// Extract the second component (0-59) from the timestamp.
    ///
    /// Matches `pd.Timestamp.second`. Returns None for NaT.
    #[must_use]
    pub fn second(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // rem_euclid keeps the seconds-of-day in [0, 86400) even for negative
        // (pre-1970) nanos with a sub-second part (br-frankenpandas-wkjtw);
        // rem_euclid == `%` for the post-1970 positive case.
        let secs_of_day =
            self.wall_nanos().rem_euclid(Timedelta::NANOS_PER_DAY) / Timedelta::NANOS_PER_SEC;
        Some(secs_of_day % 60)
    }

    /// Extract the microsecond component (0-999999) from the timestamp.
    ///
    /// Matches `pd.Timestamp.microsecond`. Returns None for NaT.
    #[must_use]
    pub fn microsecond(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // rem_euclid keeps the sub-second part in [0, 1e9) for negative nanos
        // (br-frankenpandas-wkjtw); == `%` for the post-1970 positive case.
        let sub_nanos = self.wall_nanos().rem_euclid(Timedelta::NANOS_PER_SEC) as u64;
        Some((sub_nanos / 1000) as i64)
    }

    /// Extract the nanosecond component (0-999) from the timestamp.
    ///
    /// Matches `pd.Timestamp.nanosecond`. Returns None for NaT.
    #[must_use]
    pub fn nanosecond(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // rem_euclid keeps the sub-second part in [0, 1e9) for negative nanos
        // (br-frankenpandas-wkjtw); == `%` for the post-1970 positive case.
        let sub_nanos = self.wall_nanos().rem_euclid(Timedelta::NANOS_PER_SEC) as u64;
        Some((sub_nanos % 1000) as i64)
    }

    /// Return the day of the week (Monday=0, Sunday=6).
    ///
    /// Matches `pd.Timestamp.dayofweek`. Returns None for NaT.
    #[must_use]
    pub fn dayofweek(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        // Floor days for pre-1970 (br-frankenpandas-wkjtw); == `/` for positive.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let dow = ((days_since_epoch + 3) % 7 + 7) % 7;
        Some(dow)
    }

    /// Alias for dayofweek(). Matches `pd.Timestamp.weekday`.
    #[must_use]
    pub fn weekday(&self) -> Option<i64> {
        self.dayofweek()
    }

    /// Alias for dayofweek(). Matches `pd.Timestamp.day_of_week`.
    #[must_use]
    pub fn day_of_week(&self) -> Option<i64> {
        self.dayofweek()
    }

    /// Return the day of the year (1-366).
    ///
    /// Matches `pd.Timestamp.dayofyear`. Returns None for NaT.
    #[must_use]
    pub fn dayofyear(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        let m = self.month()?;
        let d = self.day()?;
        let y = self.year()?;
        let is_leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days_before: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
        let base = days_before[(m - 1) as usize] + d;
        if is_leap && m > 2 {
            Some(base + 1)
        } else {
            Some(base)
        }
    }

    /// Alias for dayofyear(). Matches `pd.Timestamp.day_of_year`.
    #[must_use]
    pub fn day_of_year(&self) -> Option<i64> {
        self.dayofyear()
    }

    /// Return the proleptic Gregorian ordinal (number of days since Jan 1, year 1).
    ///
    /// Matches `pd.Timestamp.toordinal()`. Returns None for NaT.
    #[must_use]
    pub fn toordinal(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        let y = self.year()?;
        let m = self.month()?;
        let d = self.day()?;
        // Algorithm: count days from year 1 to the start of the given year,
        // add days in the months before the given month, add the day of month.
        // Account for leap years.
        let y_minus_1 = y - 1;
        let mut ordinal = y_minus_1 * 365 + y_minus_1 / 4 - y_minus_1 / 100 + y_minus_1 / 400;
        let is_leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days_before: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
        ordinal += days_before[(m - 1) as usize];
        if is_leap && m > 2 {
            ordinal += 1;
        }
        ordinal += d;
        Some(ordinal)
    }

    /// Construct a Timestamp from a proleptic Gregorian ordinal.
    ///
    /// Matches `pd.Timestamp.fromordinal(ordinal)`. Returns NaT for invalid ordinals.
    #[must_use]
    pub fn fromordinal(ordinal: i64) -> Self {
        if ordinal <= 0 {
            return Self {
                nanos: Self::NAT,
                tz: None,
            };
        }
        // Convert y/m/d to days since Unix epoch, then to nanos
        // Unix epoch is 1970-01-01, which is ordinal 719163
        let days_since_epoch = ordinal - 719163;
        match days_since_epoch.checked_mul(Timedelta::NANOS_PER_DAY) {
            Some(nanos) => Self { nanos, tz: None },
            None => Self::nat(),
        }
    }

    /// Return the Julian Date (astronomical day number).
    ///
    /// Matches `pd.Timestamp.to_julian_date()`. Returns NaN for NaT.
    /// The Julian Date is the continuous count of days since the beginning
    /// of the Julian Period (January 1, 4713 BC in the proleptic Julian calendar).
    #[must_use]
    pub fn to_julian_date(&self) -> f64 {
        if self.is_nat() {
            return f64::NAN;
        }
        // Gregorian ordinal 1 (Jan 1, year 1) corresponds to Julian Day 1721425.5
        // (at noon, since JD starts at noon)
        // For a timestamp at midnight, we subtract 0.5
        let ordinal = match self.toordinal() {
            Some(o) => o,
            None => return f64::NAN,
        };
        // Fractional day from time components
        let h = self.hour().unwrap_or(0) as f64;
        let m = self.minute().unwrap_or(0) as f64;
        let s = self.second().unwrap_or(0) as f64;
        let us = self.microsecond().unwrap_or(0) as f64;
        let ns = self.nanosecond().unwrap_or(0) as f64;
        let frac_day =
            (h + m / 60.0 + s / 3600.0 + us / 3_600_000_000.0 + ns / 3_600_000_000_000.0) / 24.0;
        // Julian day at midnight of ordinal 1 is 1721424.5
        1721424.5 + ordinal as f64 + frac_day
    }

    /// Return the quarter (1-4) of the year.
    ///
    /// Matches `pd.Timestamp.quarter`. Returns None for NaT.
    #[must_use]
    pub fn quarter(&self) -> Option<i64> {
        self.month().map(|m| (m - 1) / 3 + 1)
    }

    /// Return the ISO week number (1-53).
    ///
    /// Matches `pd.Timestamp.week`. Returns None for NaT.
    #[must_use]
    pub fn weekofyear(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        let doy = self.dayofyear()?;
        let dow = self.dayofweek()?;
        let year = self.year()?;
        let iso_dow = if dow == 6 { 7 } else { dow + 1 };
        let week = (doy - iso_dow + 10) / 7;
        // ISO-8601 has 53-week years, so the clamps must consult the actual
        // week count, not hardcode 52/1: a week<1 belongs to the LAST week of
        // the previous year (52 OR 53), and a week beyond this year's count
        // wraps to week 1 of the next year. pandas isocalendar().week agrees:
        // 2021-01-01 -> 53 (2020 is a 53-week year), 2026-12-31 -> 53.
        if week < 1 {
            Some(iso_weeks_in_year(year - 1))
        } else if week > iso_weeks_in_year(year) {
            Some(1)
        } else {
            Some(week)
        }
    }

    /// Alias for weekofyear(). Matches `pd.Timestamp.week`.
    #[must_use]
    pub fn week(&self) -> Option<i64> {
        self.weekofyear()
    }

    /// Return the timestamp value in the specified unit.
    ///
    /// Matches `pd.Timestamp.value` when unit is nanoseconds.
    /// Supported units: "ns", "us", "ms", "s".
    #[must_use]
    pub fn to_unit(&self, unit: &str) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        match unit {
            "ns" | "nanosecond" | "nanoseconds" => Some(self.nanos),
            "us" | "microsecond" | "microseconds" => Some(self.nanos / 1_000),
            "ms" | "millisecond" | "milliseconds" => Some(self.nanos / 1_000_000),
            "s" | "second" | "seconds" => Some(self.nanos / 1_000_000_000),
            _ => None,
        }
    }

    /// Whether the year is a leap year.
    ///
    /// Matches `pd.Timestamp.is_leap_year`. Returns None for NaT.
    #[must_use]
    pub fn is_leap_year(&self) -> Option<bool> {
        self.year()
            .map(|y| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0)
    }

    /// Whether the day is the first day of the month.
    ///
    /// Matches `pd.Timestamp.is_month_start`. Returns None for NaT.
    #[must_use]
    pub fn is_month_start(&self) -> Option<bool> {
        self.day().map(|d| d == 1)
    }

    /// Whether the day is the last day of the month.
    ///
    /// Matches `pd.Timestamp.is_month_end`. Returns None for NaT.
    #[must_use]
    pub fn is_month_end(&self) -> Option<bool> {
        let y = self.year()?;
        let m = self.month()?;
        let d = self.day()?;
        let is_leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days_in_month: [i64; 12] = [
            31,
            if is_leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];
        Some(d == days_in_month[(m - 1) as usize])
    }

    /// Whether the day is the first day of a quarter.
    ///
    /// Matches `pd.Timestamp.is_quarter_start`. Returns None for NaT.
    #[must_use]
    pub fn is_quarter_start(&self) -> Option<bool> {
        let m = self.month()?;
        let d = self.day()?;
        Some(d == 1 && (m == 1 || m == 4 || m == 7 || m == 10))
    }

    /// Whether the day is the last day of a quarter.
    ///
    /// Matches `pd.Timestamp.is_quarter_end`. Returns None for NaT.
    #[must_use]
    pub fn is_quarter_end(&self) -> Option<bool> {
        let m = self.month()?;
        let d = self.day()?;
        Some(
            (m == 3 && d == 31)
                || (m == 6 && d == 30)
                || (m == 9 && d == 30)
                || (m == 12 && d == 31),
        )
    }

    /// Whether the day is the first day of the year (Jan 1).
    ///
    /// Matches `pd.Timestamp.is_year_start`. Returns None for NaT.
    #[must_use]
    pub fn is_year_start(&self) -> Option<bool> {
        let m = self.month()?;
        let d = self.day()?;
        Some(m == 1 && d == 1)
    }

    /// Whether the day is the last day of the year (Dec 31).
    ///
    /// Matches `pd.Timestamp.is_year_end`. Returns None for NaT.
    #[must_use]
    pub fn is_year_end(&self) -> Option<bool> {
        let m = self.month()?;
        let d = self.day()?;
        Some(m == 12 && d == 31)
    }

    /// Return the number of days in the month of this timestamp.
    ///
    /// Matches `pd.Timestamp.days_in_month`. Returns None for NaT.
    #[must_use]
    pub fn days_in_month(&self) -> Option<i64> {
        let y = self.year()?;
        let m = self.month()?;
        let is_leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days: [i64; 12] = [
            31,
            if is_leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];
        Some(days[(m - 1) as usize])
    }

    /// Alias for days_in_month(). Matches `pd.Timestamp.daysinmonth`.
    #[must_use]
    pub fn daysinmonth(&self) -> Option<i64> {
        self.days_in_month()
    }

    /// Normalize to midnight/day boundary, matching `pd.Timestamp.normalize()`.
    #[must_use]
    pub fn normalize(&self) -> Self {
        self.floor_to(Timedelta::NANOS_PER_DAY)
    }

    /// Replace timestamp components with new values.
    ///
    /// Matches pd.Timestamp.replace(). None values keep the existing component.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn replace(
        &self,
        year: Option<i64>,
        month: Option<i64>,
        day: Option<i64>,
        hour: Option<i64>,
        minute: Option<i64>,
        second: Option<i64>,
        microsecond: Option<i64>,
        nanosecond: Option<i64>,
    ) -> Self {
        if self.is_nat() {
            return self.clone();
        }
        let cur_year = self.year().unwrap_or(1970);
        let cur_month = self.month().unwrap_or(1);
        let cur_day = self.day().unwrap_or(1);
        let cur_hour = self.hour().unwrap_or(0);
        let cur_minute = self.minute().unwrap_or(0);
        let cur_second = self.second().unwrap_or(0);
        let cur_micro = self.microsecond().unwrap_or(0);
        let cur_nano = self.nanosecond().unwrap_or(0);

        let y = year.unwrap_or(cur_year);
        let mo = month.unwrap_or(cur_month);
        let d = day.unwrap_or(cur_day);
        let h = hour.unwrap_or(cur_hour);
        let mi = minute.unwrap_or(cur_minute);
        let s = second.unwrap_or(cur_second);
        let us = microsecond.unwrap_or(cur_micro);
        let ns = nanosecond.unwrap_or(cur_nano);

        if !(1..=12).contains(&mo)
            || !(1..=days_in_month(y, mo as u32).unwrap_or(0) as i64).contains(&d)
            || !(0..=23).contains(&h)
            || !(0..=59).contains(&mi)
            || !(0..=59).contains(&s)
            || !(0..=999_999).contains(&us)
            || !(0..=999).contains(&ns)
        {
            return Self::nat();
        }

        // Checked nanosecond arithmetic (br-frankenpandas-dzz6x). The component
        // validation above rejects an out-of-range month/day/hour/... but says
        // nothing about the YEAR, and i64 nanoseconds run out at
        // `i64::MAX / NANOS_PER_DAY` = 106_751 days from the epoch — about year
        // 2262, the same bound pandas documents for ns-resolution Timestamps.
        // Unchecked, `replace(year=3000)` wrapped in release mode and returned a
        // silently wrong, plausible-looking in-range instant. Overflow now folds
        // to NaT, matching both the validation arm above and the sibling
        // constructors `fromordinal` / `floor_to`, which already fail this way.
        // In-range results are unchanged: the checked ops return exactly the
        // value the plain operators produced whenever no overflow occurred.
        let days_from_epoch = Self::days_from_ymd(y, mo, d);
        let secs = h * 3600 + mi * 60 + s;
        let Some(total_nanos) = days_from_epoch
            .checked_mul(Timedelta::NANOS_PER_DAY)
            .and_then(|nanos| {
                secs.checked_mul(Timedelta::NANOS_PER_SEC)
                    .and_then(|s_nanos| nanos.checked_add(s_nanos))
            })
            .and_then(|nanos| {
                us.checked_mul(Timedelta::NANOS_PER_MICRO)
                    .and_then(|us_nanos| nanos.checked_add(us_nanos))
            })
            .and_then(|nanos| nanos.checked_add(ns))
        else {
            return Self::nat();
        };

        let utc_nanos = match self.tz.as_deref() {
            Some(tz) => match tz_wall_to_utc_nanos(tz, total_nanos) {
                Ok(utc) => utc,
                Err(TimeZoneError::Unknown(_)) => total_nanos,
                Err(TimeZoneError::NonExistent(_) | TimeZoneError::Ambiguous(_)) => {
                    return Self::nat();
                }
            },
            None => total_nanos,
        };

        Self {
            nanos: utc_nanos,
            tz: self.tz.clone(),
        }
    }

    fn days_from_ymd(year: i64, month: i64, day: i64) -> i64 {
        let y = if month <= 2 { year - 1 } else { year };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }

    /// Return an ISO 8601 string representation of the timestamp.
    ///
    /// Matches `pd.Timestamp.isoformat()`. NaT returns "NaT".
    #[must_use]
    pub fn isoformat(&self) -> String {
        use std::fmt::Write as _;

        if self.is_nat() {
            return "NaT".to_string();
        }
        let resolved_offset = self
            .tz
            .as_deref()
            .and_then(|tz| tz_offset_seconds(tz, self.nanos).ok())
            .and_then(|offset_secs| {
                self.nanos
                    .checked_add(i64::from(offset_secs) * Timedelta::NANOS_PER_SEC)
                    .map(|wall_nanos| (wall_nanos, offset_secs))
            });
        let display_nanos = resolved_offset.map_or(self.nanos, |(wall_nanos, _)| wall_nanos);
        // rem_euclid keeps the sub-second part in [0, 1e9) for negative nanos
        // (br-frankenpandas-wkjtw); == `%` for the post-1970 positive case.
        let days_since_epoch = display_nanos.div_euclid(Timedelta::NANOS_PER_DAY);
        let nanos_of_day = display_nanos.rem_euclid(Timedelta::NANOS_PER_DAY);
        let secs_of_day = nanos_of_day / Timedelta::NANOS_PER_SEC;
        let sub_nanos = nanos_of_day.rem_euclid(Timedelta::NANOS_PER_SEC) as u64;

        let days = days_since_epoch + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if m <= 2 { y + 1 } else { y };

        let hour = secs_of_day / 3600;
        let minute = (secs_of_day % 3600) / 60;
        let second = secs_of_day % 60;

        // Build the timestamp and its optional timezone suffix in the returned
        // allocation. The former timezone-aware path first allocated `base`,
        // then allocated again to copy `base` into the suffixed result.
        let suffix_capacity = match (&self.tz, resolved_offset) {
            (Some(_), Some(_)) => 6,
            (Some(tz), None) => tz.len() + 2,
            (None, _) => 0,
        };
        let mut result = String::with_capacity(29 + suffix_capacity);
        if sub_nanos == 0 {
            let _ = write!(
                result,
                "{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}"
            );
        } else if sub_nanos.is_multiple_of(1_000) {
            let _ = write!(
                result,
                "{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{:06}",
                sub_nanos / 1_000
            );
        } else {
            let _ = write!(
                result,
                "{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{sub_nanos:09}"
            );
        }
        match (&self.tz, resolved_offset) {
            (Some(_), Some((_, offset_secs))) => {
                let sign = if offset_secs < 0 { '-' } else { '+' };
                let total_minutes = offset_secs.unsigned_abs() / 60;
                let _ = write!(
                    result,
                    "{sign}{:02}:{:02}",
                    total_minutes / 60,
                    total_minutes % 60
                );
            }
            (Some(tz), None) => {
                result.push('[');
                result.push_str(tz);
                result.push(']');
            }
            (None, _) => {}
        }
        result
    }

    /// Alias for isoformat.
    #[must_use]
    pub fn to_iso8601(&self) -> String {
        self.isoformat()
    }

    /// The coarsest [`DatetimeStringResolution`] that renders `nanos` losslessly.
    ///
    /// Fold this over a column with `max` to get the column's width — see
    /// [`DatetimeStringResolution`] for why the width is a property of the
    /// COLUMN and not of the value. `NaT` reports [`DatetimeStringResolution`]
    /// `::Date`, the identity for that fold, because pandas excludes it from the
    /// scan entirely: a column of one midnight plus one NaT still renders
    /// `['2024-03-15', 'NaT']`.
    #[must_use]
    pub const fn string_resolution(nanos: i64) -> DatetimeStringResolution {
        if nanos == Self::NAT {
            return DatetimeStringResolution::Date;
        }
        if nanos.rem_euclid(Timedelta::NANOS_PER_DAY) == 0 {
            DatetimeStringResolution::Date
        } else if nanos.rem_euclid(Timedelta::NANOS_PER_SEC) == 0 {
            DatetimeStringResolution::Second
        } else if nanos.rem_euclid(Timedelta::NANOS_PER_MILLI) == 0 {
            DatetimeStringResolution::Milli
        } else if nanos.rem_euclid(Timedelta::NANOS_PER_MICRO) == 0 {
            DatetimeStringResolution::Micro
        } else {
            DatetimeStringResolution::Nano
        }
    }

    /// Render `nanos` the way `astype(str)` does, at a resolution chosen for the
    /// whole column by [`Self::string_resolution`].
    ///
    /// ⚠️ NOT [`Self::isoformat`]. That one is `pd.Timestamp.isoformat()` — a `T`
    /// separator, and a width chosen per VALUE. This is the array formatter:
    /// a SPACE separator, and a width imposed on every element alike. MEASURED,
    /// live pandas 2.2.3, one column per rung:
    ///
    /// ```text
    /// all midnight       -> '2024-03-15'
    /// all whole seconds  -> '2024-03-15 10:30:45'
    /// all whole millis   -> '2024-03-15 10:30:45.123'
    /// all whole micros   -> '2024-03-15 10:30:45.123456'
    /// anything finer     -> '2024-03-15 10:30:45.123456789'
    /// NaT                -> 'NaT'          (a STRING, not a missing value)
    /// ```
    ///
    /// There is NO minute rung: a column of whole minutes still renders its
    /// seconds (`'2024-01-01 00:05:00'`).
    #[must_use]
    pub fn format_at_resolution(nanos: i64, resolution: DatetimeStringResolution) -> String {
        use std::fmt::Write as _;

        if nanos == Self::NAT {
            return "NaT".to_string();
        }
        // rem_euclid keeps the sub-second part in [0, 1e9) for negative nanos,
        // the same correction isoformat makes (br-frankenpandas-wkjtw): a
        // pre-epoch value must render 1969-12-31 23:59:59.999999999, not a
        // negative fraction.
        let days_since_epoch = nanos.div_euclid(Timedelta::NANOS_PER_DAY);
        let nanos_of_day = nanos.rem_euclid(Timedelta::NANOS_PER_DAY);
        let secs_of_day = nanos_of_day / Timedelta::NANOS_PER_SEC;
        let sub_nanos = nanos_of_day.rem_euclid(Timedelta::NANOS_PER_SEC);
        // The crate's existing Hinnant civil-from-days, NOT a second copy: two
        // implementations of a calendar algorithm are two chances to drift.
        let (year, month, day) = civil_from_days(days_since_epoch);

        // pandas' datetime64[ns] range is 1677..=2262, so the year is always
        // four digits and `{:04}` never truncates.
        let mut result = String::with_capacity(30);
        // `fmt::Write for String` is infallible.
        let _ = write!(result, "{year:04}-{month:02}-{day:02}");
        if matches!(resolution, DatetimeStringResolution::Date) {
            return result;
        }
        let _ = write!(
            result,
            " {:02}:{:02}:{:02}",
            secs_of_day / 3600,
            (secs_of_day % 3600) / 60,
            secs_of_day % 60
        );
        let (fraction, width) = match resolution {
            DatetimeStringResolution::Date | DatetimeStringResolution::Second => return result,
            DatetimeStringResolution::Milli => (sub_nanos / Timedelta::NANOS_PER_MILLI, 3_usize),
            DatetimeStringResolution::Micro => (sub_nanos / Timedelta::NANOS_PER_MICRO, 6_usize),
            DatetimeStringResolution::Nano => (sub_nanos, 9_usize),
        };
        let _ = write!(result, ".{fraction:0width$}", width = width);
        result
    }

    /// Parse a datetime string into a Timestamp.
    ///
    /// Supports ISO 8601 formats:
    /// - "2024-01-15" (date only, time defaults to 00:00:00)
    /// - "2024-01-15T10:30:00" (datetime)
    /// - "2024-01-15 10:30:00" (space separator)
    /// - "2024-01-15T10:30:00.123456" (with fractional seconds)
    /// - "2024-01-15T10:30:00Z" (UTC timezone)
    /// - "2024-01-15T10:30:00+05:30" (offset timezone)
    /// - "NaT" (Not a Timestamp)
    ///
    /// Matches `pd.Timestamp()` constructor behavior.
    pub fn parse(s: &str) -> Result<Self, TypeError> {
        let s = s.trim();

        if s.eq_ignore_ascii_case("nat") {
            return Ok(Self::nat());
        }

        let Some((datetime_part, tz)) = Self::split_timezone(s) else {
            return Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Timestamp".to_string(),
            });
        };

        let (date_part, time_part) = if datetime_part.contains('T') {
            datetime_part
                .split_once('T')
                .ok_or_else(|| TypeError::ValueNotParseable {
                    value: s.to_string(),
                    target: "Timestamp".to_string(),
                })?
        } else if datetime_part.contains(' ')
            && datetime_part.chars().filter(|&c| c == ' ').count() == 1
        {
            datetime_part
                .split_once(' ')
                .ok_or_else(|| TypeError::ValueNotParseable {
                    value: s.to_string(),
                    target: "Timestamp".to_string(),
                })?
        } else {
            (datetime_part, "00:00:00")
        };

        let (year, month, day) =
            Self::parse_date(date_part).ok_or_else(|| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Timestamp".to_string(),
            })?;

        let (hour, minute, second, nanos) =
            Self::parse_time(time_part).ok_or_else(|| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Timestamp".to_string(),
            })?;

        // br-frankenpandas-94o1u: an unrepresentable instant is a parse
        // failure, not a wrapped value.
        let wall_nanos = Self::ymd_hms_to_nanos(year, month, day, hour, minute, second, nanos)
            .ok_or_else(|| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Timestamp".to_string(),
            })?;
        // The digits are the wall clock at the offset; the instant is that
        // wall time less the offset ('10:00+09:00' is 01:00 UTC - it was
        // read as 10:00 UTC, so it showed as 19:00+09:00).
        let offset = tz
            .as_deref()
            .and_then(Self::fixed_utc_offset_seconds)
            .unwrap_or(0);
        let total_nanos = offset
            .checked_mul(1_000_000_000)
            .and_then(|offset| wall_nanos.checked_sub(offset))
            .ok_or_else(|| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Timestamp".to_string(),
            })?;

        Ok(if let Some(tz_name) = tz {
            Self::from_nanos_tz(total_nanos, tz_name)
        } else {
            Self::from_nanos(total_nanos)
        })
    }

    fn split_timezone(s: &str) -> Option<(&str, Option<String>)> {
        if let Some(stripped) = s.strip_suffix('Z') {
            Some((stripped, Some("UTC".to_string())))
        } else if let Some(idx) = s.rfind('+') {
            if idx > 10 && Self::is_timezone_offset(&s[idx..]) {
                Some((&s[..idx], Some(s[idx..].to_string())))
            } else if idx > 10 {
                None
            } else {
                Some((s, None))
            }
        } else if let Some(idx) = s.rfind('-') {
            if idx > 10 && Self::is_timezone_offset(&s[idx..]) {
                Some((&s[..idx], Some(s[idx..].to_string())))
            } else if idx > 10 {
                None
            } else {
                Some((s, None))
            }
        } else {
            Some((s, None))
        }
    }

    fn fixed_utc_offset_seconds(tz: &str) -> Option<i64> {
        if tz == "UTC" {
            return Some(0);
        }
        let offset = tz.strip_prefix("UTC").unwrap_or(tz);
        if !Self::is_timezone_offset(offset) {
            return None;
        }
        let sign = if offset.starts_with('+') { 1 } else { -1 };
        let hours = offset[1..3].parse::<i64>().ok()?;
        let minutes = offset[4..6].parse::<i64>().ok()?;
        Some(sign * (hours * 3_600 + minutes * 60))
    }

    fn is_timezone_offset(s: &str) -> bool {
        let bytes = s.as_bytes();
        if bytes.len() != 6 || !matches!(bytes[0], b'+' | b'-') || bytes[3] != b':' {
            return false;
        }
        if !bytes[1..3].iter().all(u8::is_ascii_digit)
            || !bytes[4..6].iter().all(u8::is_ascii_digit)
        {
            return false;
        }
        let hour = u32::from(bytes[1] - b'0') * 10 + u32::from(bytes[2] - b'0');
        let minute = u32::from(bytes[4] - b'0') * 10 + u32::from(bytes[5] - b'0');
        hour <= 23 && minute <= 59
    }

    fn parse_date(s: &str) -> Option<(i64, u32, u32)> {
        let parts: Vec<&str> = s.split('-').collect();
        if parts.len() != 3 {
            return None;
        }
        let year: i64 = parts[0].parse().ok()?;
        let month: u32 = parts[1].parse().ok()?;
        let day: u32 = parts[2].parse().ok()?;
        if !(1..=days_in_month(year, month)?).contains(&day) {
            return None;
        }
        Some((year, month, day))
    }

    fn parse_time(s: &str) -> Option<(u32, u32, u32, u64)> {
        let (time_str, frac_str) = match s.split_once('.') {
            Some((time, frac)) => (time, Some(frac)),
            None => (s, None),
        };
        let parts: Vec<&str> = time_str.split(':').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let hour: u32 = parts.first().and_then(|p| p.parse().ok())?;
        let minute: u32 = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
        let second: u32 = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);

        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }

        let nanos = match frac_str {
            None => 0,
            Some(frac) => {
                if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let digits = frac.len().min(9);
                let mut nanos = 0_u64;
                for byte in frac.bytes().take(digits) {
                    nanos = nanos * 10 + u64::from(byte - b'0');
                }
                for _ in digits..9 {
                    nanos *= 10;
                }
                nanos
            }
        };

        Some((hour, minute, second, nanos))
    }

    /// Compose a civil date-time into i64 nanoseconds since the epoch, or
    /// `None` when the instant is not representable.
    ///
    /// Checked composition (br-frankenpandas-94o1u). `parse_date` validates the
    /// month and the day-of-month but parses the YEAR as an unbounded `i64`,
    /// and i64 nanoseconds top out around year 2262 — the bound pandas
    /// documents for ns-resolution Timestamps. Unchecked, the two multiplies
    /// below wrapped in release, so `Timestamp::parse("300000-01-01")` returned
    /// `Ok` holding a silently wrong, plausible-looking in-range instant.
    /// pandas raises `OutOfBoundsDatetime`.
    ///
    /// This is the ingestion path — CSV/JSON date columns and user strings —
    /// so failing OPEN with corrupt data is the failure mode the security
    /// doctrine specifically forbids. `None` here becomes the same
    /// `ValueNotParseable` the caller already returns for any other
    /// unparseable input, so no new error variant and no API change.
    ///
    /// The day-count arithmetic above the multiplies cannot overflow for any
    /// `year` that survives `str::parse::<i64>` minus the era arithmetic's own
    /// bounds, but it is routed through checked ops anyway so an extreme year
    /// is rejected rather than wrapped before it ever reaches the seconds step.
    fn ymd_hms_to_nanos(
        year: i64,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        sub_nanos: u64,
    ) -> Option<i64> {
        let m = month as i64;
        let d = day as i64;

        let y = if m <= 2 { year.checked_sub(1)? } else { year };
        let era = if y >= 0 { y } else { y.checked_sub(399)? } / 400;
        let yoe = y.checked_sub(era.checked_mul(400)?)?;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe
            .checked_mul(365)?
            .checked_add(yoe / 4 - yoe / 100)?
            .checked_add(doy)?;
        let days_since_epoch = era
            .checked_mul(146_097)?
            .checked_add(doe)?
            .checked_sub(719_468)?;

        let total_seconds = days_since_epoch
            .checked_mul(86400)?
            .checked_add(i64::from(hour) * 3600)?
            .checked_add(i64::from(minute) * 60)?
            .checked_add(i64::from(second))?;
        total_seconds
            .checked_mul(Timedelta::NANOS_PER_SEC)?
            .checked_add(sub_nanos as i64)
    }

    /// Format timestamp using strftime directives.
    ///
    /// Matches `pd.Timestamp.strftime(format)`: Python's (glibc's) directive
    /// set, see [`strftime_python`] (it knew only %Y %m %d %H %M %S %f and
    /// printed `%%Y` as `%2024`). A tz-aware Timestamp formats its wall clock,
    /// `%z` / `%Z` its zone's offset and abbreviation then. NaT returns "NaT".
    #[must_use]
    pub fn strftime(&self, format: &str) -> String {
        if self.is_nat() {
            return "NaT".to_string();
        }
        strftime_in_zone(self.nanos, format, self.tz.as_deref())
    }

    /// Return the day of the week as a string (e.g., "Monday").
    ///
    /// Matches `pd.Timestamp.day_name()`. NaT returns "NaT".
    #[must_use]
    pub fn day_name(&self) -> String {
        const NAMES: [&str; 7] = [
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
        ];
        if self.is_nat() {
            return "NaT".to_string();
        }
        // Floor days for pre-1970 (br-frankenpandas-wkjtw); == `/` for positive.
        // Truncating `/` rounds a negative, non-midnight instant TOWARD zero, so
        // it lands on the following day and names the wrong weekday: pandas 2.2.3
        // gives 1969-07-20T20:17:40 -> "Sunday", truncation gave "Monday". The
        // wkjtw fix was applied to `dayofweek` but never here.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let dow = ((days_since_epoch % 7) + 7) % 7;
        NAMES[dow as usize].to_string()
    }

    /// Return the month name as a string (e.g., "January").
    ///
    /// Matches `pd.Timestamp.month_name()`. NaT returns "NaT".
    #[must_use]
    pub fn month_name(&self) -> String {
        const NAMES: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        if self.is_nat() {
            return "NaT".to_string();
        }
        // Floor (not truncate) so pre-1970 instants with a sub-day part map to
        // the correct calendar day (br-frankenpandas-wkjtw); div_euclid == `/`
        // for the post-1970 positive case.
        let days_since_epoch = self.wall_nanos().div_euclid(Timedelta::NANOS_PER_DAY);
        let days = days_since_epoch + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        NAMES[(m - 1) as usize].to_string()
    }

    /// Localize a naive timestamp to a timezone, or strip the timezone from a
    /// timezone-aware timestamp while preserving its local wall clock (`tz = None`),
    /// under explicit `ambiguous` and `nonexistent` DST policies.
    ///
    /// Matches `pd.Timestamp.tz_localize(tz, ambiguous=..., nonexistent=...)`.
    pub fn try_tz_localize_with(
        &self,
        tz: Option<&str>,
        ambiguous: AmbiguousTime,
        nonexistent: NonexistentTime,
    ) -> Result<Self, TypeError> {
        match (tz, &self.tz) {
            (Some(_), Some(_)) => Err(TypeError::AlreadyTzAware),
            (None, _) => {
                if self.is_nat() {
                    return Ok(Self::nat());
                }
                Ok(Self::from_nanos(self.wall_nanos()))
            }
            (Some(zone), None) => {
                if self.is_nat() {
                    return Ok(Self::nat());
                }
                let nanos = tz_wall_to_utc_nanos_with(zone, self.nanos, ambiguous, nonexistent)?;
                if nanos == Self::NAT {
                    return Ok(Self::nat());
                }
                Ok(Self {
                    nanos,
                    tz: Some(zone.to_owned()),
                })
            }
        }
    }

    /// Localize a naive timestamp to a timezone, or strip the timezone from a
    /// timezone-aware timestamp while preserving its local wall clock (`tz = None`).
    ///
    /// Matches `pd.Timestamp.tz_localize(tz)` with default `ambiguous='raise'`
    /// and `nonexistent='raise'`.
    pub fn try_tz_localize(&self, tz: Option<&str>) -> Result<Self, TypeError> {
        self.try_tz_localize_with(tz, AmbiguousTime::Raise, NonexistentTime::Raise)
    }

    /// Localize a naive timestamp to a timezone (infallible convenience wrapper
    /// around [`Self::try_tz_localize`]; errors fold to `NaT`).
    #[must_use]
    pub fn tz_localize(&self, tz: Option<&str>) -> Self {
        self.try_tz_localize(tz).unwrap_or_else(|_| Self::nat())
    }

    /// Convert a timezone-aware timestamp to another timezone (or `None` to
    /// convert to UTC and remove the timezone), preserving the absolute UTC
    /// instant.
    ///
    /// Matches `pd.Timestamp.tz_convert(tz)`. Returns `Err(TypeError::TzNaiveCannotConvert)`
    /// if `self` is timezone-naive.
    pub fn try_tz_convert(&self, tz: Option<&str>) -> Result<Self, TypeError> {
        if self.is_nat() {
            return Ok(Self::nat());
        }
        if self.tz.is_none() {
            return Err(TypeError::TzNaiveCannotConvert);
        }
        match tz {
            Some(zone) => {
                tz_validate(zone)?;
                Ok(Self {
                    nanos: self.nanos,
                    tz: Some(zone.to_owned()),
                })
            }
            None => Ok(Self {
                nanos: self.nanos,
                tz: None,
            }),
        }
    }

    /// Convert timezone-aware timestamp to another timezone (infallible
    /// convenience wrapper around [`Self::try_tz_convert`]; errors fold to `NaT`).
    #[must_use]
    pub fn tz_convert(&self, tz: &str) -> Self {
        self.try_tz_convert(Some(tz))
            .unwrap_or_else(|_| Self::nat())
    }

    /// Create a Timestamp from a Unix timestamp (seconds since epoch).
    ///
    /// Matches `pd.Timestamp.fromtimestamp(ts)`. The optional `tz` parameter
    /// specifies the timezone to localize to.
    #[must_use]
    pub fn fromtimestamp(ts: f64, tz: Option<&str>) -> Self {
        if ts.is_nan() || ts.is_infinite() {
            return Self::nat();
        }
        let nanos_f64 = ts * 1_000_000_000.0;
        // Check for overflow before casting - i64 range is roughly ±9.2e18
        const MAX_NANOS: f64 = i64::MAX as f64;
        const MIN_NANOS: f64 = i64::MIN as f64;
        if !(MIN_NANOS..=MAX_NANOS).contains(&nanos_f64) {
            return Self::nat();
        }
        Self {
            nanos: nanos_f64 as i64,
            tz: tz.map(String::from),
        }
    }

    /// Create a Timestamp from milliseconds since epoch.
    ///
    /// Convenience constructor complementing fromtimestamp. An `ms` outside
    /// the representable nanosecond range → NaT, matching `fromtimestamp`
    /// directly above (br-frankenpandas-kyd16); the previous
    /// `saturating_mul` handed back a finite ~year-2262 instant instead.
    #[must_use]
    pub fn from_millis(ms: i64, tz: Option<&str>) -> Self {
        let Some(nanos) = ms.checked_mul(1_000_000) else {
            return Self::nat();
        };
        Self {
            nanos,
            tz: tz.map(String::from),
        }
    }

    /// Create a Timestamp from microseconds since epoch.
    ///
    /// Convenience constructor complementing fromtimestamp.
    #[must_use]
    pub fn from_micros(us: i64, tz: Option<&str>) -> Self {
        let Some(nanos) = us.checked_mul(1_000) else {
            return Self::nat();
        };
        Self {
            nanos,
            tz: tz.map(String::from),
        }
    }

    /// Return the timezone string, or None if naive.
    #[must_use]
    pub fn tzinfo(&self) -> Option<&str> {
        self.tz.as_deref()
    }

    /// Return the timezone abbreviation at this timestamp's instant (e.g.,
    /// `"EST"` / `"EDT"` / `"UTC"` / `"UTC+05:30"`), or `None` if naive or `NaT`.
    ///
    /// Matches `pd.Timestamp.tzname()`.
    #[must_use]
    pub fn tzname(&self) -> Option<String> {
        if self.is_nat() {
            return None;
        }
        let tz = self.tz.as_deref()?;
        Some(tz_abbreviation(tz, self.nanos).unwrap_or_else(|_| tz.to_owned()))
    }

    /// Convert this Timestamp to a [`Period`] at the given frequency, matching
    /// `pd.Timestamp.to_period(freq)`. Timezone-aware timestamps convert their
    /// local wall-clock instant and drop the timezone.
    pub fn to_period(&self, freq: &str) -> Result<Period, TypeError> {
        if self.is_nat() {
            return Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            });
        }
        let target_freq = PeriodFreq::parse(freq).ok_or_else(|| TypeError::ValueNotParseable {
            value: freq.to_owned(),
            target: "PeriodFreq".to_owned(),
        })?;
        let offset_secs = self
            .tz
            .as_deref()
            .and_then(|tz| {
                tz_offset_seconds(tz, self.nanos)
                    .ok()
                    .map(i64::from)
                    .or_else(|| Self::fixed_utc_offset_seconds(tz))
            })
            .unwrap_or(0);
        let wall_nanos = offset_secs
            .checked_mul(Timedelta::NANOS_PER_SEC)
            .and_then(|offset_nanos| self.nanos.checked_add(offset_nanos))
            .ok_or_else(|| TypeError::ValueNotParseable {
                value: self.to_string(),
                target: format!("Period[{target_freq}]"),
            })?;
        Period::from_timestamp_nanos(wall_nanos, target_freq).ok_or_else(|| {
            TypeError::ValueNotParseable {
                value: self.to_string(),
                target: format!("Period[{target_freq}]"),
            }
        })
    }
}

impl std::fmt::Display for Timestamp {
    /// Phase 2 debug-style format; Phase 3 replaces with pandas ISO-8601
    /// notation once chrono interpretation lands.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_nat() {
            return f.write_str("NaT");
        }
        match &self.tz {
            Some(tz) => write!(f, "Timestamp[{}, {}]", self.nanos, tz),
            None => write!(f, "Timestamp[{}, UTC]", self.nanos),
        }
    }
}

impl PartialOrd for Timestamp {
    /// Orders by nanos axis; NaT is incomparable (`None`). Tz difference
    /// does not affect ordering — two Timestamps at the same absolute
    /// nanos compare equal regardless of tz label (Phase 3 will revisit
    /// whether tz affects ordering semantics).
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        if self.is_nat() || other.is_nat() {
            return None;
        }
        Some(self.nanos.cmp(&other.nanos))
    }
}

// ── Missingness utilities ──────────────────────────────────────────────

pub fn isna(values: &[Scalar]) -> Vec<bool> {
    values.iter().map(Scalar::is_missing).collect()
}

pub fn isnull(values: &[Scalar]) -> Vec<bool> {
    isna(values)
}

pub fn notna(values: &[Scalar]) -> Vec<bool> {
    values.iter().map(|v| !v.is_missing()).collect()
}

pub fn notnull(values: &[Scalar]) -> Vec<bool> {
    notna(values)
}

pub fn count_na(values: &[Scalar]) -> usize {
    values.iter().filter(|v| v.is_missing()).count()
}

pub fn fill_na(values: &[Scalar], fill: &Scalar) -> Vec<Scalar> {
    values
        .iter()
        .map(|v| {
            if v.is_missing() {
                fill.clone()
            } else {
                v.clone()
            }
        })
        .collect()
}

pub fn dropna(values: &[Scalar]) -> Vec<Scalar> {
    values.iter().filter(|v| !v.is_missing()).cloned().collect()
}

// ── Nanops: null-skipping numeric reductions ───────────────────────────

fn collect_finite(values: &[Scalar]) -> Vec<f64> {
    values
        .iter()
        .filter(|v| !v.is_missing())
        .filter_map(|v| v.to_f64().ok())
        .collect()
}

/// Per br-frankenpandas-620mj: if a column is uniformly Timedelta64
/// (with optional NAT/Null missing), sum/mean preserve Timedelta dtype
/// matching pandas — instead of silently coercing to Float64(0.0) via
/// the collect_finite path (which drops Timedelta64 because to_f64
/// errors). A NaT-only input remains a Timedelta family so sum returns
/// zero Timedelta and mean returns NaT. Returns Some(sum_in_ns,
/// observed_count) when applicable.
fn collect_timedelta_ns(values: &[Scalar]) -> Option<(i128, usize)> {
    let mut sum: i128 = 0;
    let mut count: usize = 0;
    let mut saw_timedelta = false;
    for v in values {
        match v {
            Scalar::Timedelta64(ns) => {
                saw_timedelta = true;
                if v.is_missing() {
                    continue;
                }
                sum += i128::from(*ns);
                count += 1;
            }
            _ if v.is_missing() => continue,
            // Any non-Timedelta non-missing value bails out to the
            // existing Float64 path, preserving cross-type behavior.
            _ => return None,
        }
    }
    if saw_timedelta {
        Some((sum, count))
    } else {
        None
    }
}

/// Narrow an exact `i128` nanosecond quantity back to a `Timedelta64` scalar,
/// surfacing NaT when the value is not representable.
///
/// Per br-frankenpandas-opz27, this replaces the `clamp(i64::MIN, i64::MAX)`
/// the reduction paths used to do, which failed open twice over:
///
/// - a positive overflow became `i64::MAX`, a fabricated finite ~106751-day
///   Timedelta presented as real data (the br-frankenpandas-lgyy8 class);
/// - `Timedelta::NAT` *is* `i64::MIN`, so the clamp's lower bound landed
///   exactly on the missing sentinel — a negative overflow silently became
///   NaT by accident, and the bound was off by one against the true minimum.
///
/// The representable range is therefore `[i64::MIN + 1, i64::MAX]`, and both
/// overflow directions now yield NaT deliberately. Live pandas 2.2.3 raises
/// (`OverflowError` / `ValueError: overflow in timedelta operation`) where
/// these reductions overflow; FP surfaces NaT instead, matching the
/// infallible-helper convention established by `Timedelta::div_scalar` and
/// br-frankenpandas-lgyy8. Every exactly-representable result is unaffected.
fn timedelta_ns_to_scalar(ns: i128) -> Scalar {
    if ns > i128::from(i64::MAX) || ns <= i128::from(i64::MIN) {
        return Scalar::Timedelta64(Timedelta::NAT);
    }
    Scalar::Timedelta64(ns as i64)
}

pub fn nansum(values: &[Scalar]) -> Scalar {
    if let Some((sum, _)) = collect_timedelta_ns(values) {
        return timedelta_ns_to_scalar(sum);
    }
    // Fused single-pass fold: filter missing / non-f64-coercible and accumulate
    // in one scan, avoiding the intermediate `collect_finite` Vec<f64> and its
    // second pass. Bit-identical to `collect_finite(..).iter().sum()`: same
    // finite values in the same order, same left-fold f64 `+` (empty -> 0.0).
    let mut sum = 0.0_f64;
    for v in values {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            sum += x;
        }
    }
    Scalar::Float64(sum)
}

/// Sum of a STRING group: pandas concatenates, skipping missing entries.
///
/// br-frankenpandas-a7faz. `nansum` cannot serve this: it coerces through
/// `to_f64`, which fails for every `Utf8`, so a string column sums to
/// `Float64(0.0)` — a wrong value rather than a refusal. This is a separate
/// reducer rather than a branch inside `nansum` on purpose: the SUM SURFACES
/// DISAGREE in pandas and a shared change would silently move the others.
///
/// MEASURED, live pandas 2.2.3 (CrimsonPine 2026-08-18):
/// ```text
///   Series(['a','b','c']).sum()              -> 'abc'
///   Series(['a',None,'c']).sum()             -> TypeError: can only concatenate str
///   DataFrame({'v':['a',None]}).sum()        -> TypeError (same)
///   df.groupby(k)['v'].sum()  with a None    -> 'a'      SKIPS, does not raise
///   s.resample('ME').sum()    with a None    -> 'ps'     SKIPS, does not raise
/// ```
/// So the REDUCTION surfaces raise on a missing entry while the GROUPED surfaces
/// skip it. This function implements the grouped rule and must not be wired into
/// `Series::sum`/`DataFrame::sum` without implementing their raise.
///
/// ⚠️ AND AN EMPTY OR ALL-MISSING GROUP IS INTEGER `0`, NOT `""`. Measured:
/// ```text
///   Series(['p','q'], index=[Jan-01, Mar-01]).resample('ME').sum()
///     -> ['p', 0, 'q']        <- the empty February bucket is int 0
///   Series([None,None,'r','u'], ...).resample('ME').sum()
///     -> [0, 'ru']            <- an all-missing bucket is int 0 too
///   types: ['int', 'str']     <- the output column is genuinely MIXED
/// ```
/// That is pandas' `sum()` identity element leaking through unchanged, and it is
/// why this returns `Scalar::Int64(0)` rather than an empty string: matching the
/// incumbent here means reproducing a mixed-dtype column.
///
/// Concatenation is POSITIONAL, not sorted — `Series(['z','a','m']).sum()` is
/// `'zam'`. Callers that bucket by time therefore hand the values over in index
/// order, which is what produced `'psq'` for a Jan bucket holding Jan-01 'p',
/// Jan-05 's', Jan-15 'q'.
#[must_use]
pub fn nansum_utf8(values: &[Scalar]) -> Scalar {
    let mut out: Option<String> = None;
    for v in values {
        if v.is_missing() {
            continue;
        }
        if let Scalar::Utf8(part) = v {
            out.get_or_insert_with(String::new).push_str(part);
        }
    }
    match out {
        Some(joined) => Scalar::Utf8(joined),
        // Not `Utf8(String::new())`: pandas yields the integer identity here.
        None => Scalar::Int64(0),
    }
}

pub fn nanmean(values: &[Scalar]) -> Scalar {
    if let Some((sum, count)) = collect_timedelta_ns(values) {
        if count == 0 {
            return Scalar::Timedelta64(Timedelta::NAT);
        }
        // |sum / count| <= max|ns| for count >= 1, so the mean of representable
        // inputs is always representable; the narrowing is defensive only.
        return timedelta_ns_to_scalar(sum / count as i128);
    }
    // br-frankenpandas-adv58: Datetime64 mean is the mean of the epoch-ns
    // backing, re-read as an instant. Accumulated in i128 and divided with
    // Rust's toward-zero integer division, which is exactly the rounding pandas
    // shows where it is exact ([0,1] -> 0, [0,3] -> 1, [-3,0] -> -1; floor and
    // ties-to-even are both refuted). Where pandas is NOT exact it snaps to its
    // f64 grid — even for a constant series — and FP stays exact. See DISC-019.
    if let Some((sum, count)) = collect_datetime_ns(values) {
        if count == 0 {
            return Scalar::Datetime64(Timestamp::NAT);
        }
        let mean = sum / count as i128;
        if mean > i128::from(i64::MAX) || mean <= i128::from(i64::MIN) {
            return Scalar::Datetime64(Timestamp::NAT);
        }
        return Scalar::Datetime64(mean as i64);
    }
    // Fused single-pass fold (see `nansum`): accumulate sum + count of finite
    // values in one scan. Bit-identical to the prior `collect_finite` two-pass:
    // count == nums.len(), sum folds the same values in the same order.
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for v in values {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            sum += x;
            count += 1;
        }
    }
    if count == 0 {
        return Scalar::Null(NullKind::NaN);
    }
    Scalar::Float64(sum / count as f64)
}

pub fn nanany(values: &[Scalar]) -> Scalar {
    for v in values {
        if v.is_missing() {
            continue;
        }
        match v {
            Scalar::Bool(flag) if *flag => return Scalar::Bool(true),
            Scalar::Int64(val) if *val != 0 => return Scalar::Bool(true),
            Scalar::Float64(val) if !val.is_nan() && *val != 0.0 => return Scalar::Bool(true),
            Scalar::Utf8(val) if !val.is_empty() => return Scalar::Bool(true),
            // pandas Series([td]).any() returns True for any non-zero
            // Timedelta. NaT is already filtered by is_missing() above.
            Scalar::Timedelta64(ns) if *ns != 0 => return Scalar::Bool(true),
            _ => continue,
        }
    }
    Scalar::Bool(false)
}

pub fn nanall(values: &[Scalar]) -> Scalar {
    for v in values {
        if v.is_missing() {
            continue;
        }
        match v {
            Scalar::Bool(flag) if !*flag => return Scalar::Bool(false),
            Scalar::Int64(val) if *val == 0 => return Scalar::Bool(false),
            Scalar::Float64(val) if val.is_nan() || *val == 0.0 => return Scalar::Bool(false),
            Scalar::Utf8(val) if val.is_empty() => return Scalar::Bool(false),
            // pandas Series([td(0)]).all() returns False; any non-zero
            // Timedelta is truthy. NaT is already filtered by is_missing.
            Scalar::Timedelta64(ns) if *ns == 0 => return Scalar::Bool(false),
            _ => continue,
        }
    }
    Scalar::Bool(true)
}

pub fn nancount(values: &[Scalar]) -> Scalar {
    let n = values.iter().filter(|v| !v.is_missing()).count();
    Scalar::Int64(n as i64)
}

pub fn nanmin(values: &[Scalar]) -> Scalar {
    let mut min: Option<&Scalar> = None;
    for v in values {
        if v.is_missing() {
            continue;
        }
        match (min, v) {
            (None, _) => min = Some(v),
            (Some(Scalar::Int64(a)), Scalar::Int64(b)) => {
                if b < a {
                    min = Some(v)
                }
            }
            (Some(Scalar::Float64(a)), Scalar::Float64(b)) => {
                if *b < *a {
                    min = Some(v)
                }
            }
            (Some(Scalar::Utf8(a)), Scalar::Utf8(b)) => {
                if b < a {
                    min = Some(v)
                }
            }
            (Some(Scalar::Bool(a)), Scalar::Bool(b)) => {
                if b < a {
                    min = Some(v)
                }
            }
            // Per br-frankenpandas-yic5m: Timedelta64.to_f64() errors, so
            // the catch-all below would silently return NaN. Compare ns
            // representations directly; NAT is already filtered by
            // is_missing() above.
            (Some(Scalar::Timedelta64(a)), Scalar::Timedelta64(b)) => {
                if b < a {
                    min = Some(v)
                }
            }
            // br-frankenpandas-axhhk: Datetime64 needs the same arm for the
            // same reason — its to_f64() errors too. Without it a 2+-element
            // datetime column returned Null(NaN), while a 1-element one
            // returned the right answer via the (None, _) seed above.
            (Some(Scalar::Datetime64(a)), Scalar::Datetime64(b)) => {
                if b < a {
                    min = Some(v)
                }
            }
            // br-frankenpandas-qoabs: Period, third dtype with the same
            // to_f64() failure. Ordinals are ONLY comparable within one freq —
            // pandas refuses mixed freq outright (IncompatibleFrequency), so a
            // differing freq must NOT be ordered here. Comparing the raw
            // ordinals across freqs would invent an ordering pandas rejects
            // (monthly 2020-01 is ordinal 600, daily 2020-01-05 is 18267).
            // br-frankenpandas-qoabs: Period, third dtype with the same
            // to_f64() failure. Ordinals are ONLY comparable within one freq —
            // pandas refuses mixed freq outright (IncompatibleFrequency), so a
            // differing freq must NOT be ordered here. Comparing the raw
            // ordinals across freqs would invent an ordering pandas rejects
            // (monthly 2020-01 is ordinal 600, daily 2020-01-05 is 18267).
            (Some(Scalar::Period(a)), Scalar::Period(b)) => {
                if a.freq != b.freq {
                    return Scalar::Null(NullKind::NaN);
                }
                if b.ordinal < a.ordinal {
                    min = Some(v)
                }
            }
            // br-frankenpandas-srqdo: Interval, fourth dtype whose to_f64()
            // errors. pandas orders Intervals by (left, right) — a tie on left
            // falls through to right. `closed` is NOT part of the comparison:
            // pandas does order scalar Intervals that tie on both bounds by an
            // internal `closed` ordering, but a real IntervalArray requires a
            // UNIFORM closed, so that case cannot arise from an Interval
            // column, and guessing an undocumented enum order would be worse
            // than keeping the first on an exact tie.
            //
            // A NaN bound is not orderable and has no pandas counterpart —
            // IntervalArray refuses to build one ("missing values must be
            // missing in the same location both left and right") — so bail to
            // missing rather than impose an arbitrary order. Note this avoids
            // `partial_cmp().unwrap()`, which would be a panic in library code.
            (Some(Scalar::Interval(a)), Scalar::Interval(b)) => {
                if a.left.is_nan() || a.right.is_nan() || b.left.is_nan() || b.right.is_nan() {
                    return Scalar::Null(NullKind::NaN);
                }
                if b.python_cmp(a).is_some_and(std::cmp::Ordering::is_lt) {
                    min = Some(v)
                }
            }
            (Some(a), b) => match (a.to_f64(), b.to_f64()) {
                (Ok(af), Ok(bf)) if bf < af => min = Some(v),
                (Ok(_), Ok(_)) => {}
                _ => return Scalar::Null(NullKind::NaN),
            },
        }
    }
    match min {
        Some(v) => v.clone(),
        None => Scalar::Null(NullKind::NaN),
    }
}

pub fn nanmax(values: &[Scalar]) -> Scalar {
    let mut max: Option<&Scalar> = None;
    for v in values {
        if v.is_missing() {
            continue;
        }
        match (max, v) {
            (None, _) => max = Some(v),
            (Some(Scalar::Int64(a)), Scalar::Int64(b)) => {
                if b > a {
                    max = Some(v)
                }
            }
            (Some(Scalar::Float64(a)), Scalar::Float64(b)) => {
                if *b > *a {
                    max = Some(v)
                }
            }
            (Some(Scalar::Utf8(a)), Scalar::Utf8(b)) => {
                if b > a {
                    max = Some(v)
                }
            }
            (Some(Scalar::Bool(a)), Scalar::Bool(b)) => {
                if b > a {
                    max = Some(v)
                }
            }
            // Per br-frankenpandas-yic5m: Timedelta64.to_f64() errors, so
            // the catch-all below would silently return NaN. Compare ns
            // representations directly; NAT is already filtered above.
            (Some(Scalar::Timedelta64(a)), Scalar::Timedelta64(b)) => {
                if b > a {
                    max = Some(v)
                }
            }
            // br-frankenpandas-axhhk: Datetime64 sibling of the arm above.
            (Some(Scalar::Datetime64(a)), Scalar::Datetime64(b)) => {
                if b > a {
                    max = Some(v)
                }
            }
            // br-frankenpandas-qoabs: Period, freq-guarded — see `nanmin`.
            (Some(Scalar::Period(a)), Scalar::Period(b)) => {
                if a.freq != b.freq {
                    return Scalar::Null(NullKind::NaN);
                }
                if b.ordinal > a.ordinal {
                    max = Some(v)
                }
            }
            // br-frankenpandas-srqdo: Interval, ordered by (left, right) with
            // NaN bounds refused — see `nanmin` for the full reasoning.
            (Some(Scalar::Interval(a)), Scalar::Interval(b)) => {
                if a.left.is_nan() || a.right.is_nan() || b.left.is_nan() || b.right.is_nan() {
                    return Scalar::Null(NullKind::NaN);
                }
                if b.python_cmp(a).is_some_and(std::cmp::Ordering::is_gt) {
                    max = Some(v)
                }
            }
            (Some(a), b) => match (a.to_f64(), b.to_f64()) {
                (Ok(af), Ok(bf)) if bf > af => max = Some(v),
                (Ok(_), Ok(_)) => {}
                _ => return Scalar::Null(NullKind::NaN),
            },
        }
    }
    match max {
        Some(v) => v.clone(),
        None => Scalar::Null(NullKind::NaN),
    }
}

/// Which temporal family a uniformly-temporal input belongs to, and everything
/// needed to rebuild a `Scalar` of it from a raw i64 backing.
///
/// br-frankenpandas-d7zjp replaced the previous `fn(i64) -> Scalar` constructor
/// with this enum for one reason: a plain fn pointer CANNOT CARRY A FREQ, and a
/// `Period` is `{ordinal, freq}`. That limitation is what blocked Period from
/// joining median/quantile/cummax/cummin when Datetime64 did.
///
/// The i64 payload is nanoseconds for Timedelta64/Datetime64 and an ORDINAL for
/// Period — different units, but every operation here is pure ordering or an
/// average over that backing, which is meaningful in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemporalFamily {
    Timedelta,
    Datetime,
    /// Periods only compare within ONE freq; see [`collect_temporal_backing`].
    Period(PeriodFreq),
}

impl TemporalFamily {
    /// Rebuild a scalar of this family from its raw backing.
    fn make(self, raw: i64) -> Scalar {
        match self {
            Self::Timedelta => Scalar::Timedelta64(raw),
            Self::Datetime => Scalar::Datetime64(raw),
            Self::Period(freq) => Scalar::Period(Period::new(raw, freq)),
        }
    }

    /// The family's missing sentinel, dtype preserved.
    fn nat(self) -> Scalar {
        self.make(i64::MIN)
    }
}

/// Per br-frankenpandas-j8ntk: harvest the raw backing of a uniformly-temporal
/// input as f64 (53 bits of mantissa, exact for ns spans up to ~104 days;
/// beyond that pandas itself loses precision the same way), together with the
/// family to rebuild results in. A NaT-only input keeps its family.
///
/// Returns `None` unless every non-missing value belongs to ONE family — which
/// for Period means one FREQ as well, because pandas refuses to order Periods
/// of differing freq at all (`IncompatibleFrequency`) and their ordinals are
/// not comparable across freqs.
///
/// br-frankenpandas-adv58 widened this to Datetime64 and d7zjp to Period. The
/// f64 hop is inherited deliberately: quantile interpolates by a fractional
/// weight, so the newer families keep the SAME accuracy contract the Timedelta
/// arm already had rather than inventing a stricter one per dtype.
fn collect_temporal_backing(values: &[Scalar]) -> Option<(Vec<f64>, TemporalFamily)> {
    let mut out = Vec::with_capacity(values.len());
    let mut family: Option<TemporalFamily> = None;
    for v in values {
        let (raw, this) = match v {
            Scalar::Timedelta64(ns) => (*ns, TemporalFamily::Timedelta),
            Scalar::Datetime64(ns) => (*ns, TemporalFamily::Datetime),
            Scalar::Period(p) => (p.ordinal, TemporalFamily::Period(p.freq)),
            _ if v.is_missing() => continue,
            _ => return None,
        };
        // Mixing families — or, for Period, mixing freqs — is not one family.
        match family {
            Some(existing) if existing != this => return None,
            _ => family = Some(this),
        }
        if v.is_missing() {
            continue;
        }
        out.push(raw as f64);
    }
    family.map(|f| (out, f))
}

/// Timedelta64-ONLY view of [`collect_temporal_backing`].
///
/// var/sem keep this narrower gate on purpose: live pandas 2.2.3 RAISES
/// `TypeError: 'DatetimeArray' ... does not support reduction 'var'` (and the
/// same for 'sem', and for every one of them on Period), so widening them would
/// invent a value pandas refuses to produce.
fn collect_timedelta_ns_f64(values: &[Scalar]) -> Option<Vec<f64>> {
    match collect_temporal_backing(values) {
        Some((out, TemporalFamily::Timedelta)) => Some(out),
        _ => None,
    }
}

/// Clamp an f64 result into i64 range and wrap as Scalar::Timedelta64.
fn float_ns_to_timedelta(value: f64) -> Scalar {
    float_ns_to_temporal(value, TemporalFamily::Timedelta)
}

/// Family-generic form of [`float_ns_to_timedelta`], per br-frankenpandas-adv58:
/// NaT for a non-finite input, otherwise the value in the caller's family.
fn float_ns_to_temporal(value: f64, make: TemporalFamily) -> Scalar {
    if !value.is_finite() {
        return make.nat();
    }
    let clamped = value.clamp(i64::MIN as f64, i64::MAX as f64);
    make.make(clamped as i64)
}

pub fn nanmedian(values: &[Scalar]) -> Scalar {
    // Preserve exact nanosecond ordering for uniformly-temporal input.
    // Converting to f64 loses distinct ticks beyond the 53-bit boundary.
    //
    // br-frankenpandas-adv58: Datetime64 joins Timedelta64 here, and keeps the
    // SAME exact i128 treatment its Timedelta sibling already had. Note that
    // this makes FP strictly more precise than pandas 2.2.3, which routes
    // datetime median through f64 and therefore snaps to a 256 ns grid at
    // 2020-era timestamps — returning, for an odd-count input, a Timestamp that
    // is not even one of the supplied values. See DISC-019.
    // br-frankenpandas-d7zjp: Period joins via the family enum, which — unlike
    // the fn-pointer constructor this replaced — can carry its freq. A
    // mixed-freq input is not one family, so it falls through rather than
    // being ordered by raw ordinal, matching pandas refusing it outright.
    let Some((_, make)) = collect_temporal_backing(values) else {
        // Not uniformly temporal: fall through to the numeric arm below.
        return nanmedian_numeric(values);
    };
    let mut td: Vec<i64> = values
        .iter()
        .filter(|value| !value.is_missing())
        .filter_map(|value| match value {
            Scalar::Timedelta64(ns) | Scalar::Datetime64(ns) => Some(*ns),
            Scalar::Period(p) => Some(p.ordinal),
            _ => None,
        })
        .collect();
    if td.is_empty() {
        // All-missing temporal input falls through to the numeric arm, which
        // yields Null(NaN). Do NOT "improve" this to a family-typed NaT: the
        // Null(NaN) result is pinned by the oracle test
        // `nanmedian_matches_numeric_and_timedelta_oracle_oabhi`, and the old
        // `is_timedelta_input` gate produced it by returning false for an
        // all-missing input. `collect_temporal_backing` marks the family on
        // seeing the VARIANT instead, so the fall-through has to be explicit.
        return nanmedian_numeric(values);
    }
    // O(n) selection instead of a full sort: order statistics depend only
    // on values, so the unstable partition yields the same middle values.
    let n = td.len();
    let mid = n / 2;
    let (left, mid_ref, _right) = td.select_nth_unstable(mid);
    let mid_val = *mid_ref;
    let median_ns = if n.is_multiple_of(2) {
        let lower = left.iter().copied().fold(i64::MIN, i64::max);
        // Toward-zero division, matching pandas where pandas is exact.
        (i128::from(lower) + i128::from(mid_val)) / 2
    } else {
        i128::from(mid_val)
    };
    make.make(median_ns as i64)
}

/// Numeric (f64) median arm, split out of [`nanmedian`] by
/// br-frankenpandas-adv58 so the temporal arm can return early. Also the
/// fall-through for non-uniform input, e.g. mixed Datetime64 + Int64.
fn nanmedian_numeric(values: &[Scalar]) -> Scalar {
    let mut nums = collect_finite(values);
    if nums.is_empty() {
        return Scalar::Null(NullKind::NaN);
    }
    // O(n) selection instead of an O(n log n) full sort: select_nth_unstable_by
    // places the `mid`-th smallest at index `mid` with all smaller elements
    // (unordered) in the left partition. For even n the (mid-1)-th smallest is
    // the MAX of that left partition. Bit-identical to the sort path: order
    // statistics depend only on VALUES, and ties share a value, so the
    // unstable partition yields the same nums[mid-1]/nums[mid] the sort did.
    let n = nums.len();
    let mid = n / 2;
    let cmp = |a: &f64, b: &f64| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
    let (left, mid_ref, _right) = nums.select_nth_unstable_by(mid, cmp);
    let mid_val = *mid_ref;
    if n.is_multiple_of(2) {
        let lower = left.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        Scalar::Float64((lower + mid_val) / 2.0)
    } else {
        Scalar::Float64(mid_val)
    }
}

pub fn nanvar(values: &[Scalar], ddof: usize) -> Scalar {
    // Per br-frankenpandas-j8ntk: Timedelta64 var preserves dtype — pandas
    // returns Timedelta even though variance is ns² conceptually; matching.
    if let Some(td) = collect_timedelta_ns_f64(values) {
        if td.len() <= ddof {
            return Scalar::Timedelta64(Timedelta::NAT);
        }
        let mean: f64 = td.iter().sum::<f64>() / td.len() as f64;
        let sum_sq: f64 = td.iter().map(|x| (x - mean).powi(2)).sum();
        return float_ns_to_timedelta(sum_sq / (td.len() - ddof) as f64);
    }
    let nums = collect_finite(values);
    if nums.len() <= ddof {
        return Scalar::Null(NullKind::NaN);
    }
    let mean: f64 = nums.iter().sum::<f64>() / nums.len() as f64;
    let sum_sq: f64 = nums.iter().map(|x| (x - mean).powi(2)).sum();
    Scalar::Float64(sum_sq / (nums.len() - ddof) as f64)
}

pub fn nanstd(values: &[Scalar], ddof: usize) -> Scalar {
    // Per br-frankenpandas-j8ntk: Timedelta64 std preserves dtype.
    //
    // br-frankenpandas-40ujm: Datetime64 is accepted here too, and the family
    // constructor is deliberately DISCARDED — the dispersion of a set of
    // instants is a DURATION, so datetime std returns a Timedelta, exactly as
    // pandas does. Verified against the oracle: pandas gives the identical
    // value for a Datetime64 series and a Timedelta64 series built from the
    // same ns (both 2592479955563784 for [0, 60d, 31d]).
    //
    // This is the ONLY reduction in the std/var/sem group that widens. pandas
    // RAISES for datetime64 var and sem ("does not support reduction"), so
    // those keep the Timedelta-only `collect_timedelta_ns_f64` gate rather than
    // inventing a value pandas refuses to produce.
    //
    // br-frankenpandas-d7zjp: PERIOD IS EXCLUDED HERE. pandas raises
    // "'PeriodArray' with dtype period[M] does not support reduction 'std'",
    // so widening std to Period alongside Datetime64 would invent a value —
    // and the family enum makes that mistake one line away, hence the guard.
    if let Some((td, family)) = collect_temporal_backing(values)
        && !matches!(family, TemporalFamily::Period(_))
    {
        if td.len() <= ddof {
            return Scalar::Timedelta64(Timedelta::NAT);
        }
        let mean: f64 = td.iter().sum::<f64>() / td.len() as f64;
        let sum_sq: f64 = td.iter().map(|x| (x - mean).powi(2)).sum();
        let var = sum_sq / (td.len() - ddof) as f64;
        return float_ns_to_timedelta(var.sqrt());
    }
    match nanvar(values, ddof) {
        Scalar::Float64(v) => Scalar::Float64(v.sqrt()),
        other => other,
    }
}

/// Standard error of the mean over non-missing values.
///
/// Matches `pd.Series.sem(ddof=1)` / `scipy.stats.sem`. Computed as
/// `std(values, ddof) / sqrt(n)` where `n` is the non-missing count.
/// Returns `Null(NaN)` when `n <= ddof`.
pub fn nansem(values: &[Scalar], ddof: usize) -> Scalar {
    // Per br-frankenpandas-j8ntk: Timedelta64 sem preserves dtype.
    if let Some(td) = collect_timedelta_ns_f64(values) {
        if td.len() <= ddof {
            return Scalar::Timedelta64(Timedelta::NAT);
        }
        let mean: f64 = td.iter().sum::<f64>() / td.len() as f64;
        let sum_sq: f64 = td.iter().map(|x| (x - mean).powi(2)).sum();
        let var = sum_sq / (td.len() - ddof) as f64;
        let std = var.sqrt();
        return float_ns_to_timedelta(std / (td.len() as f64).sqrt());
    }
    let nums = collect_finite(values);
    if nums.len() <= ddof {
        return Scalar::Null(NullKind::NaN);
    }
    let n = nums.len();
    let mean = nums.iter().sum::<f64>() / n as f64;
    let sum_sq = nums.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
    let var = sum_sq / (n - ddof) as f64;
    let std = var.sqrt();
    Scalar::Float64(std / (n as f64).sqrt())
}

/// Standard error of the mean as pandas' groupby, resample and pivot_table
/// compute it: `sqrt(var / n)` (libgroupby's `group_var(name="sem")`), which
/// can differ in the last bit from [`nansem`]'s `std / sqrt(n)` (Series.sem):
/// for `[1.0, 4.0]` this is `1.5` and nansem `1.4999999999999998`
/// (br-frankenpandas-7hxqv). Timedelta input keeps [`nansem`].
pub fn nansem_grouped(values: &[Scalar], ddof: usize) -> Scalar {
    if collect_timedelta_ns_f64(values).is_some() {
        return nansem(values, ddof);
    }
    grouped_moments(values)
        .sem(ddof)
        .map_or(Scalar::Null(NullKind::NaN), Scalar::Float64)
}

/// pandas' compensated running sum: its cython `group_sum`, `group_mean`
/// and `group_cumsum` add each float as `y = v - comp; t = sum + y;
/// comp = t - sum - y; sum = t` (Kahan), `comp` reset to 0 where it is NaN
/// (an inf added; GH#53606). A plain `+=` fold differs from it in the last
/// bits - groupby sum of ten 0.1 is 1.0 in pandas, 0.9999999999999999
/// naively (br-frankenpandas-xhogl).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KahanSum {
    sum: f64,
    compensation: f64,
}

impl KahanSum {
    /// `value` added, as pandas' group kernels add it.
    #[inline]
    pub fn add(&mut self, value: f64) {
        let y = value - self.compensation;
        let t = self.sum + y;
        self.compensation = t - self.sum - y;
        if self.compensation.is_nan() {
            self.compensation = 0.0;
        }
        self.sum = t;
    }

    /// The sum so far.
    #[inline]
    #[must_use]
    pub fn sum(self) -> f64 {
        self.sum
    }
}

/// pandas' online variance: its cython `group_var` folds each float as
/// Welford (`mean += (v - old) / n; m2 += (v - mean) * (v - old)`) and
/// answers `m2 / (n - ddof)`, std its square root and sem
/// `sqrt(m2 / (n - ddof) / n)` - where the two-pass form differs in the
/// last bits (a constant group's var is 0.0, not 1e-34;
/// br-frankenpandas-xhogl).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WelfordVar {
    count: usize,
    mean: f64,
    m2: f64,
}

impl WelfordVar {
    /// `value` folded in.
    #[inline]
    pub fn add(&mut self, value: f64) {
        self.count += 1;
        let old = self.mean;
        self.mean += (value - old) / self.count as f64;
        self.m2 += (value - self.mean) * (value - old);
    }

    /// The values folded in.
    #[must_use]
    pub fn count(self) -> usize {
        self.count
    }

    /// `m2 / (n - ddof)`; None while `n <= ddof`.
    #[must_use]
    pub fn var(self, ddof: usize) -> Option<f64> {
        (self.count > ddof).then(|| self.m2 / (self.count - ddof) as f64)
    }

    /// The square root of [`Self::var`].
    #[must_use]
    pub fn std(self, ddof: usize) -> Option<f64> {
        self.var(ddof).map(f64::sqrt)
    }

    /// `sqrt(var / n)`, pandas' grouped sem.
    #[must_use]
    pub fn sem(self, ddof: usize) -> Option<f64> {
        self.var(ddof).map(|var| (var / self.count as f64).sqrt())
    }
}

/// pandas' online skewness: its cython `group_skew` folds each float into
/// running moments (`delta = v - m1; delta_n = delta / n; term1 = delta *
/// delta_n * (n - 1); m1 += delta_n; m3 += term1 * delta_n * (n - 2) -
/// 3 * delta_n * m2; m2 += term1`) and answers
/// `n * (n - 1) ** 0.5 / (n - 2) * (m3 / m2 ** 1.5)` - 0 when `m2` is 0,
/// missing below 3 values - where the two-pass [`nanskew`] (Series.skew)
/// differs in the last bits (br-frankenpandas-vjfq9).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkewMoments {
    count: usize,
    m1: f64,
    m2: f64,
    m3: f64,
}

impl SkewMoments {
    /// `value` folded in.
    #[inline]
    pub fn add(&mut self, value: f64) {
        let before = self.count as f64;
        self.count += 1;
        let n = self.count as f64;
        let delta = value - self.m1;
        let delta_n = delta / n;
        let term1 = delta * delta_n * before;
        self.m1 += delta_n;
        self.m3 += term1 * delta_n * (n - 2.0) - 3.0 * delta_n * self.m2;
        self.m2 += term1;
    }

    /// The values folded in.
    #[must_use]
    pub fn count(self) -> usize {
        self.count
    }

    /// The bias-corrected skewness; None below 3 values.
    #[must_use]
    pub fn skew(self) -> Option<f64> {
        if self.count < 3 {
            return None;
        }
        if self.m2 == 0.0 {
            return Some(0.0);
        }
        let n = self.count as f64;
        // pandas raises with libm pow: pow(n - 1, 0.5) is not always sqrt's
        // correctly rounded answer (n = 2922 differs), and a constant 0.5
        // exponent would let LLVM substitute sqrt.
        let half = std::hint::black_box(0.5);
        Some((n * (n - 1.0).powf(half) / (n - 2.0)) * (self.m3 / self.m2.powf(1.5)))
    }
}

/// [`nanskew`] as pandas' grouped skew: [`SkewMoments`] over the present
/// values.
#[must_use]
pub fn nanskew_grouped(values: &[Scalar]) -> Scalar {
    let mut moments = SkewMoments::default();
    for value in values {
        if value.is_missing() {
            continue;
        }
        if let Ok(x) = value.to_f64() {
            moments.add(x);
        }
    }
    moments
        .skew()
        .map_or(Scalar::Null(NullKind::NaN), Scalar::Float64)
}

/// The present values' Welford moments, as [`nanvar_grouped`] reads them.
fn grouped_moments(values: &[Scalar]) -> WelfordVar {
    let mut moments = WelfordVar::default();
    for value in values {
        if value.is_missing() {
            continue;
        }
        if let Ok(x) = value.to_f64() {
            moments.add(x);
        }
    }
    moments
}

/// [`nansum`] as pandas' groupby / resample / pivot_table add floats: the
/// compensated [`KahanSum`] (br-frankenpandas-xhogl). Timedelta input keeps
/// [`nansum`]'s exact integer sum.
#[must_use]
pub fn nansum_grouped(values: &[Scalar]) -> Scalar {
    if collect_timedelta_ns(values).is_some() {
        return nansum(values);
    }
    let mut sum = KahanSum::default();
    for value in values {
        if value.is_missing() {
            continue;
        }
        if let Ok(x) = value.to_f64() {
            sum.add(x);
        }
    }
    Scalar::Float64(sum.sum())
}

/// [`nanmean`] as pandas' grouped mean: the [`KahanSum`] over the count.
/// Temporal input keeps [`nanmean`].
#[must_use]
pub fn nanmean_grouped(values: &[Scalar]) -> Scalar {
    if collect_timedelta_ns(values).is_some() || collect_datetime_ns(values).is_some() {
        return nanmean(values);
    }
    let mut sum = KahanSum::default();
    let mut count = 0_usize;
    for value in values {
        if value.is_missing() {
            continue;
        }
        if let Ok(x) = value.to_f64() {
            sum.add(x);
            count += 1;
        }
    }
    if count == 0 {
        return Scalar::Null(NullKind::NaN);
    }
    Scalar::Float64(sum.sum() / count as f64)
}

/// [`nanvar`] as pandas' grouped var: [`WelfordVar`]. Timedelta input keeps
/// [`nanvar`].
#[must_use]
pub fn nanvar_grouped(values: &[Scalar], ddof: usize) -> Scalar {
    if collect_timedelta_ns_f64(values).is_some() {
        return nanvar(values, ddof);
    }
    grouped_moments(values)
        .var(ddof)
        .map_or(Scalar::Null(NullKind::NaN), Scalar::Float64)
}

/// [`nanstd`] as pandas' grouped std: [`WelfordVar`]. Temporal input keeps
/// [`nanstd`].
#[must_use]
pub fn nanstd_grouped(values: &[Scalar], ddof: usize) -> Scalar {
    if collect_temporal_backing(values).is_some() {
        return nanstd(values, ddof);
    }
    grouped_moments(values)
        .std(ddof)
        .map_or(Scalar::Null(NullKind::NaN), Scalar::Float64)
}

/// Peak-to-peak range of non-missing values (max − min).
///
/// Matches `np.ptp` behavior on nan-safe inputs. Returns `Null(NaN)`
/// for empty or all-missing inputs.
pub fn nanptp(values: &[Scalar]) -> Scalar {
    // br-frankenpandas-axhhk: Datetime64 ptp is NOT a dtype-preserving sibling
    // of the Timedelta64 arm below — the span between two instants is a
    // DURATION, so pandas returns a Timedelta here (`s.max() - s.min()` on a
    // datetime64 Series). Subtract in i128 and narrow through the shared
    // opz27 helper so an unrepresentable span becomes NaT rather than a
    // fabricated extreme. Previously to_f64() errored on every element, `seen`
    // stayed false, and this returned Null(NaN).
    if is_datetime_input(values) {
        let (mut lo, mut hi) = (i64::MAX, i64::MIN);
        for value in values {
            if value.is_missing() {
                continue;
            }
            if let Scalar::Datetime64(ns) = value {
                lo = lo.min(*ns);
                hi = hi.max(*ns);
            }
        }
        return timedelta_ns_to_scalar(i128::from(hi) - i128::from(lo));
    }
    // Preserve every nanosecond in the uniformly-Timedelta64 case. Converting
    // to f64 before subtracting loses ranges below one f64 ULP beyond 104 days.
    // The Scalar fallback below retains mixed-family behavior.
    let (mut td_lo, mut td_hi) = (i64::MAX, i64::MIN);
    let mut saw_timedelta = false;
    let mut all_timedelta = true;
    for value in values {
        if value.is_missing() {
            continue;
        }
        match value {
            Scalar::Timedelta64(ns) => {
                saw_timedelta = true;
                td_lo = td_lo.min(*ns);
                td_hi = td_hi.max(*ns);
            }
            _ => {
                all_timedelta = false;
                break;
            }
        }
    }
    if all_timedelta && saw_timedelta {
        // Subtract in i128: the true range of two representable Timedeltas can
        // exceed i64 (max - min overflows), where live pandas 2.2.3 raises
        // OverflowError. Saturating here fabricated a finite Timedelta.max.
        return timedelta_ns_to_scalar(i128::from(td_hi) - i128::from(td_lo));
    }
    // Fused single-pass min/max (see `nansum`): track lo/hi while filtering, no
    // intermediate Vec<f64>. Bit-identical to the prior collect_finite two-pass:
    // `seen` is true exactly when collect_finite would be non-empty, and the
    // lo/hi comparisons fold the same finite values in the same order.
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut seen = false;
    for v in values {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            seen = true;
            if x < lo {
                lo = x;
            }
            if x > hi {
                hi = x;
            }
        }
    }
    if !seen {
        return Scalar::Null(NullKind::NaN);
    }
    Scalar::Float64(hi - lo)
}

/// Sample skewness (bias-corrected, Fisher-Pearson) over non-missing values.
///
/// Matches `pd.Series.skew()`. Requires at least 3 non-missing values;
/// returns `Null(NaN)` otherwise, and when the sample standard deviation
/// is zero.
pub fn nanskew(values: &[Scalar]) -> Scalar {
    let nums = collect_finite(values);
    let n = nums.len() as f64;
    if n < 3.0 {
        return Scalar::Null(NullKind::NaN);
    }
    let mean = nums.iter().sum::<f64>() / n;
    // Accumulate both central moments while the collected values are hot. Each
    // sum still observes the same terms in the same order as the former two
    // iterator passes, preserving floating-point results bit-for-bit.
    let (mut m2, mut m3) = (0.0_f64, 0.0_f64);
    for x in nums {
        let delta = x - mean;
        // d2 reuse: 2 multiplies per element instead of 3. powi(3) lowers to two
        // multiplies of {delta, delta*delta}, and float MULTIPLY is commutative
        // bit-for-bit, so both sums observe the identical terms — the comment above
        // about preserving results bit-for-bit still holds. No ADDITION order changed.
        // (br-frankenpandas-8s4mb)
        let d2 = delta * delta;
        m2 += d2;
        m3 += d2 * delta;
    }
    let s2 = m2 / (n - 1.0);
    if s2 == 0.0 {
        return Scalar::Float64(0.0);
    }
    let s3 = s2.powf(1.5);
    Scalar::Float64((n / ((n - 1.0) * (n - 2.0))) * (m3 / s3))
}

/// Excess sample kurtosis (Fisher's definition, bias-corrected) over
/// non-missing values.
///
/// Matches `pd.Series.kurt()`. Requires at least 4 non-missing values;
/// returns `Null(NaN)` otherwise, and when the sample standard deviation
/// is zero.
pub fn nankurt(values: &[Scalar]) -> Scalar {
    let nums = collect_finite(values);
    let n = nums.len() as f64;
    if n < 4.0 {
        return Scalar::Null(NullKind::NaN);
    }
    let mean = nums.iter().sum::<f64>() / n;
    // Accumulate both central moments while the collected values are hot. Each
    // sum still observes the same terms in the same order as the former two
    // iterator passes, preserving floating-point results bit-for-bit.
    let (mut m2, mut m4) = (0.0_f64, 0.0_f64);
    for x in nums {
        let delta = x - mean;
        // d2 reuse; see `nanskew`. powi(4) lowers to (d*d)*(d*d), which is exactly
        // d2 * d2, so this is bit-identical.
        let d2 = delta * delta;
        m2 += d2;
        m4 += d2 * d2;
    }
    let s2 = m2 / (n - 1.0);
    if s2 == 0.0 {
        return Scalar::Float64(0.0);
    }
    let adj = (n * (n + 1.0)) / ((n - 1.0) * (n - 2.0) * (n - 3.0));
    let sub = (3.0 * (n - 1.0).powi(2)) / ((n - 2.0) * (n - 3.0));
    Scalar::Float64(adj * (m4 / (s2 * s2)) - sub)
}

/// Product of non-missing values. Returns 1.0 for empty input (matching pandas).
pub fn nanprod(values: &[Scalar]) -> Scalar {
    // Per br-frankenpandas-szq6a: pandas raises TypeError on
    // td_series.prod() because Timedelta² has no dimension. Returning the
    // misleading Float64(1.0) (empty-iterator default after collect_finite
    // drops every Timedelta64) is worse than surfacing missing. NaT
    // propagates the "type-incompatible" signal in lieu of a Result-level
    // error.
    if is_timedelta_input(values) {
        return Scalar::Null(NullKind::NaN);
    }
    // Fused single-pass fold (see `nansum`): filter missing / non-coercible and
    // multiply in one scan, no intermediate Vec<f64>. Bit-identical to
    // `collect_finite(..).iter().product()`: same finite values, same order,
    // same f64 `*` (Product for f64 == fold(1.0, *)); empty -> 1.0.
    let mut prod = 1.0_f64;
    for v in values {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            prod *= x;
        }
    }
    Scalar::Float64(prod)
}

/// Cumulative sum respecting null propagation.
///
/// Per br-frankenpandas-x0x91: detect uniformly-Timedelta64 input
/// (allowing Null/NAT missing markers). Returns true when at least one
/// non-missing value is Timedelta64 and no other dtype appears.
fn is_timedelta_input(values: &[Scalar]) -> bool {
    let mut saw_td = false;
    for v in values {
        if v.is_missing() {
            continue;
        }
        match v {
            Scalar::Timedelta64(_) => saw_td = true,
            _ => return false,
        }
    }
    saw_td
}

/// Datetime64 mirror of [`collect_timedelta_ns`], per br-frankenpandas-adv58.
///
/// Note the deliberate difference from [`is_datetime_input`]: the family is
/// marked on seeing the *variant*, before the missing check, so an ALL-NaT
/// datetime input still reports as the Datetime family with `count == 0`. That
/// is what lets `nanmean` return `Datetime64(NaT)` — preserving dtype the way
/// pandas does — instead of degrading to a numeric NaN. `collect_timedelta_ns`
/// has used this convention all along; matching it keeps the two families
/// symmetric.
fn collect_datetime_ns(values: &[Scalar]) -> Option<(i128, usize)> {
    let mut sum: i128 = 0;
    let mut count: usize = 0;
    let mut saw_datetime = false;
    for v in values {
        match v {
            Scalar::Datetime64(ns) => {
                saw_datetime = true;
                if v.is_missing() {
                    continue;
                }
                sum += i128::from(*ns);
                count += 1;
            }
            _ if v.is_missing() => continue,
            _ => return None,
        }
    }
    if saw_datetime {
        Some((sum, count))
    } else {
        None
    }
}

/// Sibling of [`is_timedelta_input`] for Datetime64, per br-frankenpandas-axhhk.
///
/// `Datetime64::to_f64()` errors exactly like `Timedelta64::to_f64()` does, so
/// every reduction that routed datetimes through the f64 catch-all silently
/// produced `Null(NaN)`. Datetime64 orders exactly like its i64 nanosecond
/// backing, and NaT (`Timestamp::NAT`) is already filtered by `is_missing`.
fn is_datetime_input(values: &[Scalar]) -> bool {
    let mut saw_dt = false;
    for v in values {
        if v.is_missing() {
            continue;
        }
        match v {
            Scalar::Datetime64(_) => saw_dt = true,
            _ => return false,
        }
    }
    saw_dt
}

/// Returns true for uniformly-Int64 input with optional missing markers.
fn is_int64_input(values: &[Scalar]) -> bool {
    let mut saw_int = false;
    for value in values {
        if value.is_missing() {
            continue;
        }
        match value {
            Scalar::Int64(_) => saw_int = true,
            _ => return false,
        }
    }
    saw_int
}

/// First-position arg-extremum over a uniformly i64-backed scalar family.
/// True when every non-missing value is an Interval, per br-frankenpandas-2h9dm.
fn is_interval_input(values: &[Scalar]) -> bool {
    let mut saw_interval = false;
    for v in values {
        if v.is_missing() {
            continue;
        }
        match v {
            Scalar::Interval(_) => saw_interval = true,
            _ => return false,
        }
    }
    saw_interval
}

/// Positional extreme over a uniformly-Interval input, per br-frankenpandas-2h9dm.
///
/// Intervals cannot use [`nanarg_i64`] (they are two f64s, not an i64 newtype)
/// and cannot use the f64 fallback in the callers (`to_f64` errors on them), so
/// they get this dedicated lexicographic (left, right) walk. `closed` is not
/// part of the comparison, for the reasons documented on `nanmin`.
///
/// Returns `None` if any bound is NaN: such an interval is not orderable and
/// pandas will not even construct one, so an arbitrary index would be worse
/// than declining. This is also why the comparison is a plain `<`/`>` on a
/// tuple rather than `partial_cmp().unwrap()`, which would panic.
fn nanarg_interval(values: &[Scalar], find_max: bool) -> Option<usize> {
    let mut best: Option<(usize, &Interval)> = None;
    for (index, value) in values.iter().enumerate() {
        if value.is_missing() {
            continue;
        }
        let Scalar::Interval(iv) = value else {
            continue;
        };
        if iv.left.is_nan() || iv.right.is_nan() {
            return None;
        }
        let key = iv;
        match best {
            None => best = Some((index, key)),
            // Strict comparison keeps the FIRST occurrence of a duplicated
            // extreme, which is what pandas' idxmin/idxmax return.
            Some((_, current)) if (find_max && key > current) || (!find_max && key < current) => {
                best = Some((index, key));
            }
            _ => {}
        }
    }
    best.map(|(index, _)| index)
}

fn nanarg_i64(values: &[Scalar], find_max: bool) -> Option<usize> {
    let mut best: Option<(usize, i64)> = None;
    for (index, value) in values.iter().enumerate() {
        if value.is_missing() {
            continue;
        }
        // br-frankenpandas-axhhk: Datetime64 joins the typed i64 families here.
        // Its ns backing orders identically, and routing it through the f64
        // path instead returned None for any 2+-element datetime input.
        //
        // br-frankenpandas-d7zjp: Period cannot join this or-pattern — it is a
        // STRUCT, not an i64 newtype — so it contributes its ordinal here. The
        // caller has already established a single freq via
        // `collect_temporal_backing`, so these ordinals are comparable.
        let candidate = match value {
            Scalar::Int64(raw) | Scalar::Timedelta64(raw) | Scalar::Datetime64(raw) => raw,
            Scalar::Period(p) => &p.ordinal,
            _ => continue,
        };
        match best {
            None => best = Some((index, *candidate)),
            Some((_, current))
                if (find_max && *candidate > current) || (!find_max && *candidate < current) =>
            {
                best = Some((index, *candidate));
            }
            _ => {}
        }
    }
    best.map(|(index, _)| index)
}

/// Per br-frankenpandas-x0x91: cumulative running aggregation over a
/// uniformly-Timedelta64 input. NaT/Null positions emit NaT and skip
/// the accumulator. Saturating i128 keeps overflow contained at i64
/// bounds when emitting.
fn timedelta_cumulative<F>(values: &[Scalar], init: i128, mut step: F) -> Vec<Scalar>
where
    F: FnMut(i128, i128) -> i128,
{
    let mut out = Vec::with_capacity(values.len());
    let mut running: i128 = init;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaT));
            continue;
        }
        if let Scalar::Timedelta64(ns) = v {
            // `running` is exact: i128 has enough headroom that folding i64
            // nanoseconds cannot overflow it for any constructible input. Only
            // the narrowing to the output element can fail, so a running sum
            // that overflows i64 and later returns to range emits its true
            // value again instead of poisoning the tail — nothing is
            // fabricated at any index.
            running = step(running, i128::from(*ns));
            out.push(timedelta_ns_to_scalar(running));
        } else {
            out.push(Scalar::Null(NullKind::NaT));
        }
    }
    out
}

/// Per br-frankenpandas-x0x91: running extrema (min/max) over a
/// uniformly-Timedelta64 input. `sentinel` is the identity element
/// (i64::MAX for min, i64::MIN for max) used until the first
/// non-missing value initializes the accumulator.
/// `make` builds the output scalar from the running ns value, so the same
/// walk serves Timedelta64 and — per br-frankenpandas-axhhk — Datetime64,
/// whose running extrema are Timestamps rather than durations.
fn timedelta_cumulative_extrema<F>(
    values: &[Scalar],
    sentinel: i64,
    make: TemporalFamily,
    mut step: F,
) -> Vec<Scalar>
where
    F: FnMut(i64, i64) -> i64,
{
    let mut out = Vec::with_capacity(values.len());
    let mut running: Option<i64> = None;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaT));
            continue;
        }
        // br-frankenpandas-d7zjp: a Period contributes its ordinal.
        let raw = match v {
            Scalar::Timedelta64(ns) | Scalar::Datetime64(ns) => Some(*ns),
            Scalar::Period(p) => Some(p.ordinal),
            _ => None,
        };
        if let Some(ns) = raw.as_ref() {
            let new_val = match running {
                Some(prev) => step(prev, *ns),
                None => *ns,
            };
            running = Some(new_val);
            out.push(make.make(new_val));
        } else {
            out.push(Scalar::Null(NullKind::NaT));
        }
    }
    let _ = sentinel; // silence unused warning if closure ignores it
    out
}

/// Matches `np.nancumsum` / `pd.Series.cumsum()`. Missing input positions
/// pass through as `Null(NaN)` in the output; the running sum ignores
/// those positions when accumulating.
/// Cumulative sum under an explicit overflow policy.
///
/// br-frankenpandas-fyr1z-wrap-signoff-s4lkx, DECIDED BY THE MAINTAINER: under
/// [`OverflowPolicy::Strict`] this REPRODUCES pandas' silent int64 wraparound,
/// because STRICT means bit-for-bit observable parity with the incumbent
/// including its quirks.
///
/// Verified against live pandas 2.2.3:
/// `Series([Timedelta.max, Timedelta.max]).cumsum()` returns
/// `[9223372036854775807, -2]` and the three-element case
/// `[max, -2, 9223372036854775805]` — exactly `wrapping_add` accumulation in
/// i64. Note the third element proves the accumulator KEEPS WRAPPING rather
/// than sticking: it is `(-2).wrapping_add(max)`.
///
/// Under every other policy this delegates to [`nancumsum`], which keeps the
/// exact-i128 accumulation and NaT-on-unrepresentable behaviour from
/// br-frankenpandas-opz27. See DISC-020.
#[must_use]
pub fn nancumsum_with_policy(values: &[Scalar], policy: OverflowPolicy) -> Vec<Scalar> {
    if !matches!(policy, OverflowPolicy::Strict) || !is_timedelta_input(values) {
        return nancumsum(values);
    }
    let mut out = Vec::with_capacity(values.len());
    let mut running: i64 = 0;
    for value in values {
        if value.is_missing() {
            out.push(Scalar::Null(NullKind::NaT));
            continue;
        }
        if let Scalar::Timedelta64(ns) = value {
            // Deliberately WRAPPING, not checked: this is the incumbent's
            // observable behaviour and STRICT exists to reproduce it.
            running = running.wrapping_add(*ns);
            out.push(Scalar::Timedelta64(running));
        } else {
            out.push(Scalar::Null(NullKind::NaT));
        }
    }
    out
}

pub fn nancumsum(values: &[Scalar]) -> Vec<Scalar> {
    // Per br-frankenpandas-x0x91: when input is uniformly Timedelta64 (with
    // optional NaT/Null missing markers), preserve Timedelta dtype to match
    // pandas td_series.cumsum() returning Timedelta64.
    if is_timedelta_input(values) {
        return timedelta_cumulative(values, 0_i128, |acc, x| acc.saturating_add(x));
    }
    let mut out = Vec::with_capacity(values.len());
    let mut running = 0.0_f64;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaN));
            continue;
        }
        match v.to_f64() {
            Ok(x) if !x.is_nan() => {
                running += x;
                out.push(Scalar::Float64(running));
            }
            _ => out.push(Scalar::Null(NullKind::NaN)),
        }
    }
    out
}

/// Cumulative product respecting null propagation.
///
/// Matches `np.nancumprod` / `pd.Series.cumprod()`. Missing positions
/// pass through as `Null(NaN)` without advancing the running product.
pub fn nancumprod(values: &[Scalar]) -> Vec<Scalar> {
    let mut out = Vec::with_capacity(values.len());
    let mut running = 1.0_f64;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaN));
            continue;
        }
        match v.to_f64() {
            Ok(x) if !x.is_nan() => {
                running *= x;
                out.push(Scalar::Float64(running));
            }
            _ => out.push(Scalar::Null(NullKind::NaN)),
        }
    }
    out
}

/// Cumulative maximum respecting null propagation.
///
/// Matches `pd.Series.cummax()`. Missing positions pass through as
/// `Null(NaN)` without updating the running maximum. The first
/// non-missing value initializes the running maximum.
pub fn nancummax(values: &[Scalar]) -> Vec<Scalar> {
    // Per br-frankenpandas-x0x91 (Timedelta64), -axhhk (Datetime64) and
    // -d7zjp (Period): every uniformly-temporal family preserves its dtype
    // here. Without this the f64 path below errors on every element and
    // produces an all-NaN column. A mixed-freq Period input is not one family,
    // so it correctly does not take this path.
    if let Some((_, family)) = collect_temporal_backing(values) {
        return timedelta_cumulative_extrema(values, i64::MAX, family, |acc, x| acc.max(x));
    }
    let mut out = Vec::with_capacity(values.len());
    let mut running: Option<f64> = None;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaN));
            continue;
        }
        match v.to_f64() {
            Ok(x) if !x.is_nan() => {
                let new_val = match running {
                    Some(prev) => prev.max(x),
                    None => x,
                };
                running = Some(new_val);
                out.push(Scalar::Float64(new_val));
            }
            _ => out.push(Scalar::Null(NullKind::NaN)),
        }
    }
    out
}

/// Cumulative minimum respecting null propagation.
///
/// Matches `pd.Series.cummin()`. Symmetric to `nancummax`.
pub fn nancummin(values: &[Scalar]) -> Vec<Scalar> {
    // Per br-frankenpandas-x0x91: Timedelta64 preserves dtype.
    if is_timedelta_input(values) {
        return timedelta_cumulative_extrema(
            values,
            i64::MIN,
            TemporalFamily::Timedelta,
            |acc, x| acc.min(x),
        );
    }
    // br-frankenpandas-axhhk / -d7zjp: Datetime64 and Period siblings.
    if let Some((_, family)) = collect_temporal_backing(values) {
        return timedelta_cumulative_extrema(values, i64::MIN, family, |acc, x| acc.min(x));
    }
    let mut out = Vec::with_capacity(values.len());
    let mut running: Option<f64> = None;
    for v in values {
        if v.is_missing() {
            out.push(Scalar::Null(NullKind::NaN));
            continue;
        }
        match v.to_f64() {
            Ok(x) if !x.is_nan() => {
                let new_val = match running {
                    Some(prev) => prev.min(x),
                    None => x,
                };
                running = Some(new_val);
                out.push(Scalar::Float64(new_val));
            }
            _ => out.push(Scalar::Null(NullKind::NaN)),
        }
    }
    out
}

/// Linear-interpolation quantile over non-missing numeric values.
///
/// Matches `np.nanquantile(values, q)` with `interpolation='linear'`.
/// Returns `Null(NaN)` for empty inputs or when `q` is outside
/// `[0.0, 1.0]`.
pub fn nanquantile(values: &[Scalar], q: f64) -> Scalar {
    if !(0.0..=1.0).contains(&q) {
        return Scalar::Null(NullKind::NaN);
    }
    // Per br-frankenpandas-5djk7: pandas td_series.quantile(q) returns
    // Timedelta64 with linear-interpolated ns. Was silently NaN before.
    if let Some((mut td, make)) = collect_temporal_backing(values) {
        if td.is_empty() {
            return make.nat();
        }
        let n = td.len();
        if n == 1 {
            return float_ns_to_temporal(td[0], make);
        }
        let pos = q * (n - 1) as f64;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        // O(n) selection instead of a full sort (see the numeric arm below):
        // select the lo-th order statistic; the (lo+1)-th is the MIN of the
        // right partition. Bit-identical (finite ns, values-only order stats).
        let cmp = |a: &f64, b: &f64| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
        let (_left, lo_ref, right) = td.select_nth_unstable_by(lo, cmp);
        let lo_val = *lo_ref;
        let ns = if lo == hi {
            lo_val
        } else {
            let hi_val = right.iter().copied().fold(f64::INFINITY, f64::min);
            let weight = pos - lo as f64;
            lo_val + (hi_val - lo_val) * weight
        };
        return float_ns_to_temporal(ns, make);
    }
    let mut nums = collect_finite(values);
    if nums.is_empty() {
        return Scalar::Null(NullKind::NaN);
    }
    let n = nums.len();
    if n == 1 {
        return Scalar::Float64(nums[0]);
    }
    let pos = q * (n - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    // O(n) selection instead of a full sort: select the `lo`-th order statistic;
    // when interpolation is needed (hi == lo+1) the (lo+1)-th smallest is the
    // MIN of the right partition. Bit-identical to the sort path (same
    // nums[lo]/nums[hi] values, since order statistics depend only on values).
    let cmp = |a: &f64, b: &f64| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
    let (_left, lo_ref, right) = nums.select_nth_unstable_by(lo, cmp);
    let lo_val = *lo_ref;
    if lo == hi {
        return Scalar::Float64(lo_val);
    }
    let hi_val = right.iter().copied().fold(f64::INFINITY, f64::min);
    let weight = pos - lo as f64;
    Scalar::Float64(lo_val + (hi_val - lo_val) * weight)
}

/// Position (in the original slice) of the non-missing maximum.
///
/// Matches `np.nanargmax`. Returns `None` if every value is missing.
/// Ties resolve to the first position seen (matching numpy).
pub fn nanargmax(values: &[Scalar]) -> Option<usize> {
    // Compare typed 64-bit families directly: f64 coercion loses ordering for
    // adjacent Int64 values beyond the 53-bit exactness boundary.
    // br-frankenpandas-axhhk: Datetime64 belongs here too — it not only loses
    // ordering under f64, its to_f64() errors outright, so it returned None.
    if is_int64_input(values) || collect_temporal_backing(values).is_some() {
        return nanarg_i64(values, true);
    }
    // br-frankenpandas-2h9dm: Intervals order lexicographically by
    // (left, right) and fit neither the i64 walk above nor the f64 fallback
    // below, whose to_f64() errors on them — so they returned None.
    if is_interval_input(values) {
        return nanarg_interval(values, true);
    }
    let mut best: Option<(usize, f64)> = None;
    for (i, v) in values.iter().enumerate() {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            if x.is_nan() {
                continue;
            }
            match best {
                None => best = Some((i, x)),
                Some((_, cur)) if x > cur => best = Some((i, x)),
                _ => {}
            }
        }
    }
    best.map(|(i, _)| i)
}

/// Position (in the original slice) of the non-missing minimum.
///
/// Matches `np.nanargmin`. Returns `None` if every value is missing.
pub fn nanargmin(values: &[Scalar]) -> Option<usize> {
    // See nanargmax: preserve exact ordering for typed 64-bit families
    // (Datetime64 included, per br-frankenpandas-axhhk).
    if is_int64_input(values) || collect_temporal_backing(values).is_some() {
        return nanarg_i64(values, false);
    }
    // br-frankenpandas-2h9dm: Interval sibling of the branch in `nanargmax`.
    if is_interval_input(values) {
        return nanarg_interval(values, false);
    }
    let mut best: Option<(usize, f64)> = None;
    for (i, v) in values.iter().enumerate() {
        if v.is_missing() {
            continue;
        }
        if let Ok(x) = v.to_f64() {
            if x.is_nan() {
                continue;
            }
            match best {
                None => best = Some((i, x)),
                Some((_, cur)) if x < cur => best = Some((i, x)),
                _ => {}
            }
        }
    }
    best.map(|(i, _)| i)
}

/// Count of unique non-missing values.
///
/// Numeric values use Python's object equality: an integer, an exactly
/// equal float and a boolean share one bucket. Host objects use their own
/// equality and hash rather than their display text.
pub fn nannunique(values: &[Scalar]) -> Scalar {
    use rustc_hash::FxHashSet;
    #[derive(Hash, PartialEq, Eq)]
    enum ScalarKey<'a> {
        Int64(i64),
        FloatBits(u64),
        Utf8(&'a str),
        Timedelta64(i64),
        Datetime64(i64),
        Period(i64, PeriodFreq),
        Interval(IntervalKey),
        Object(&'a ObjectValue),
    }

    let mut seen = FxHashSet::default();
    for val in values {
        if val.is_missing() {
            continue;
        }
        let key = match val {
            Scalar::Bool(v) => ScalarKey::Int64(i64::from(*v)),
            Scalar::Int64(v) => ScalarKey::Int64(*v),
            Scalar::Float64(v) => {
                // The upper bound is exclusive: i64::MAX rounds to 2^63
                // as f64, which must not equal the saturated i64 cast.
                if v.fract() == 0.0
                    && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(v)
                {
                    ScalarKey::Int64(*v as i64)
                } else {
                    ScalarKey::FloatBits(v.to_bits())
                }
            }
            Scalar::Utf8(v) => ScalarKey::Utf8(v.as_str()),
            Scalar::Timedelta64(v) => ScalarKey::Timedelta64(*v),
            Scalar::Datetime64(v) => ScalarKey::Datetime64(*v),
            Scalar::Period(p) => ScalarKey::Period(p.ordinal, p.freq),
            Scalar::Interval(v) => ScalarKey::Interval(v.key()),
            Scalar::Object(object) => ScalarKey::Object(object),
            Scalar::Null(_) => continue,
        };
        seen.insert(key);
    }
    Scalar::Int64(seen.len() as i64)
}

fn normalized_float_bits(value: f64) -> u64 {
    let normalized = if value == 0.0 { 0.0 } else { value };
    normalized.to_bits()
}

// ── Interval types (br-frankenpandas-j8k4 Phase 1) ──────────────────────
//
// Scaffolding for pandas `pd.Interval` / `pd.IntervalIndex` / `pd.IntervalDtype`.
//
// Phase 1 ships float-valued intervals only (matches `cut`/`qcut` output on
// numeric bins — the dominant pandas use case). Generic-subtype intervals
// over Int64 / Timestamp are deferred to Phase 2 alongside the DType::Interval
// enum-variant wiring. See br-j8k4 for the phased roadmap.
//
// Semantics mirror pandas: closed tells which endpoints are included.
//   Left    → [left, right)
//   Right   → (left, right]       ← pandas default
//   Both    → [left, right]
//   Neither → (left, right)

/// Endpoint-inclusion policy for an `Interval`.
///
/// Matches pandas `pd.Interval.closed` / `pd.IntervalDtype.closed` string
/// values ("left" / "right" / "both" / "neither").
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IntervalClosed {
    /// `[left, right)` — left-inclusive, right-exclusive.
    Left,
    /// `(left, right]` — left-exclusive, right-inclusive. Pandas default.
    #[default]
    Right,
    /// `[left, right]` — both endpoints included.
    Both,
    /// `(left, right)` — neither endpoint included.
    Neither,
}

impl IntervalClosed {
    /// Left endpoint included?
    #[must_use]
    pub const fn left_closed(self) -> bool {
        matches!(self, Self::Left | Self::Both)
    }

    /// Right endpoint included?
    #[must_use]
    pub const fn right_closed(self) -> bool {
        matches!(self, Self::Right | Self::Both)
    }

    /// pandas compares closure names lexicographically when endpoints tie.
    const fn order_key(self) -> u8 {
        match self {
            Self::Both => 0,
            Self::Left => 1,
            Self::Neither => 2,
            Self::Right => 3,
        }
    }
}

impl std::fmt::Display for IntervalClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Left => write!(f, "left"),
            Self::Right => write!(f, "right"),
            Self::Both => write!(f, "both"),
            Self::Neither => write!(f, "neither"),
        }
    }
}

/// The type of an interval's endpoints, pandas' `interval[int64]` or
/// `interval[float64]` subtype: integer endpoints print without '.0'
/// (`pd.cut(s, [0, 3, 6])` is `(0, 3]`, where float edges are `(0.0, 3.0]`).
/// The endpoints themselves are `f64` either way (fvsao.54).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalSubtype {
    #[default]
    Float64,
    Int64,
}

impl IntervalSubtype {
    /// Whether this is the float subtype (serde skips it, the default).
    #[must_use]
    pub const fn is_float(&self) -> bool {
        matches!(self, Self::Float64)
    }

    /// The subtype's dtype name ('int64' / 'float64').
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Float64 => "float64",
            Self::Int64 => "int64",
        }
    }
}

/// The kind and display zone of exact temporal interval endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TemporalIntervalKind {
    Datetime { tz: Option<String> },
    Timedelta,
}

impl TemporalIntervalKind {
    /// Aware timestamps compare by UTC instant across zones. Naive timestamps,
    /// aware timestamps and durations belong to different comparison domains.
    #[must_use]
    pub fn compatible(&self, other: &Self) -> bool {
        self.rank() == other.rank()
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Timedelta => 1,
            Self::Datetime { tz: None } => 2,
            Self::Datetime { tz: Some(_) } => 3,
        }
    }

    #[must_use]
    pub fn subtype_name(&self) -> String {
        match self {
            Self::Timedelta => "timedelta64[ns]".to_owned(),
            Self::Datetime { tz: None } => "datetime64[ns]".to_owned(),
            Self::Datetime { tz: Some(tz) } => format!("datetime64[ns, {tz}]"),
        }
    }
}

/// Exact nanosecond endpoints. Numeric fields in [`Interval`] are never used
/// for temporal identity, ordering, containment, arithmetic or presentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporalInterval {
    pub left: i64,
    pub right: i64,
    pub kind: TemporalIntervalKind,
}

/// Owned key for interval distinct/grouping operations. Temporal nanoseconds
/// stay integer bits, and their comparison domain cannot collide with numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntervalKey {
    kind: u8,
    left: u64,
    right: u64,
    closed: IntervalClosed,
}

impl Ord for IntervalKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.kind
            .cmp(&other.kind)
            .then_with(|| {
                if self.kind == 0 {
                    f64::from_bits(self.left)
                        .total_cmp(&f64::from_bits(other.left))
                        .then_with(|| {
                            f64::from_bits(self.right).total_cmp(&f64::from_bits(other.right))
                        })
                } else {
                    (self.left as i64)
                        .cmp(&(other.left as i64))
                        .then_with(|| (self.right as i64).cmp(&(other.right as i64)))
                }
            })
            .then_with(|| self.closed.order_key().cmp(&other.closed.order_key()))
    }
}

impl PartialOrd for IntervalKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A bounded numeric or temporal interval.
///
/// Matches `pd.Interval(left, right, closed)` on the numeric-subtype path.
/// Accessors match pandas: `.left`, `.right`, `.closed`, `.length`, `.mid`,
/// `.contains`, `.is_empty`, `.overlaps`. Equality ignores the `subtype`, as
/// pandas' `Interval(0, 3) == Interval(0.0, 3.0)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Interval {
    pub left: f64,
    pub right: f64,
    #[serde(default)]
    pub closed: IntervalClosed,
    /// The endpoints' type as pandas reports and prints it.
    #[serde(default, skip_serializing_if = "IntervalSubtype::is_float")]
    pub subtype: IntervalSubtype,
    /// Boxed only for temporal values, so numeric intervals do not allocate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporal: Option<Box<TemporalInterval>>,
}

impl PartialEq for Interval {
    fn eq(&self, other: &Self) -> bool {
        self.closed == other.closed
            && match (&self.temporal, &other.temporal) {
                (None, None) => self.left == other.left && self.right == other.right,
                (Some(left), Some(right)) => {
                    left.kind.compatible(&right.kind)
                        && left.left == right.left
                        && left.right == right.right
                }
                _ => false,
            }
    }
}

/// An interval as a label (an IntervalIndex's; br-frankenpandas-c27hq): its
/// endpoints compare as floats, so only an interval with a NaN endpoint,
/// which pandas never builds, is unequal to itself.
impl Eq for Interval {}

impl Interval {
    /// An endpoint as it compares: -0.0 is 0.0, as `==` has it.
    fn endpoint_key(value: f64) -> f64 {
        if value == 0.0 { 0.0 } else { value }
    }

    #[must_use]
    pub fn key(&self) -> IntervalKey {
        match &self.temporal {
            Some(value) => IntervalKey {
                kind: value.kind.rank(),
                left: value.left as u64,
                right: value.right as u64,
                closed: self.closed,
            },
            None => IntervalKey {
                kind: 0,
                left: normalized_float_bits(self.left),
                right: normalized_float_bits(self.right),
                closed: self.closed,
            },
        }
    }

    /// pandas' ordering; incompatible temporal domains have no ordering.
    #[must_use]
    pub fn python_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        let order = match (&self.temporal, &other.temporal) {
            (None, None) => self
                .left
                .partial_cmp(&other.left)?
                .then(self.right.partial_cmp(&other.right)?),
            (Some(left), Some(right)) if left.kind.compatible(&right.kind) => left
                .left
                .cmp(&right.left)
                .then(left.right.cmp(&right.right)),
            _ => return None,
        };
        Some(order.then_with(|| self.closed.order_key().cmp(&other.closed.order_key())))
    }
}

/// Hashed as it compares: the endpoints (-0.0 as 0.0) and the closed side;
/// the subtype is not part of the value.
impl std::hash::Hash for Interval {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// pandas' IntervalIndex order: by the left endpoint, then the right, then
/// the closed side.
impl Ord for Interval {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (&self.temporal, &other.temporal) {
            (None, None) => Self::endpoint_key(self.left)
                .total_cmp(&Self::endpoint_key(other.left))
                .then_with(|| {
                    Self::endpoint_key(self.right).total_cmp(&Self::endpoint_key(other.right))
                }),
            (Some(left), Some(right)) => left
                .kind
                .rank()
                .cmp(&right.kind.rank())
                .then(left.left.cmp(&right.left))
                .then(left.right.cmp(&right.right)),
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
        }
        .then_with(|| self.closed.order_key().cmp(&other.closed.order_key()))
    }
}

impl PartialOrd for Interval {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Interval {
    /// Construct an interval. No validation on `left <= right` — pandas also
    /// accepts reversed intervals (they're non-empty only if empty-by-design).
    #[must_use]
    pub const fn new(left: f64, right: f64, closed: IntervalClosed) -> Self {
        Self {
            left,
            right,
            closed,
            subtype: IntervalSubtype::Float64,
            temporal: None,
        }
    }

    /// Exact timestamp endpoints, in UTC nanoseconds for an aware zone.
    pub fn datetime(
        left: i64,
        right: i64,
        tz: Option<String>,
        closed: IntervalClosed,
    ) -> Result<Self, TypeError> {
        let tz = tz.map(|tz| tz_canonical_name(&tz)).transpose()?;
        Self::from_temporal(left, right, TemporalIntervalKind::Datetime { tz }, closed)
    }

    /// Exact duration endpoints in nanoseconds.
    pub fn timedelta(left: i64, right: i64, closed: IntervalClosed) -> Result<Self, TypeError> {
        Self::from_temporal(left, right, TemporalIntervalKind::Timedelta, closed)
    }

    fn from_temporal(
        left: i64,
        right: i64,
        kind: TemporalIntervalKind,
        closed: IntervalClosed,
    ) -> Result<Self, TypeError> {
        if left == i64::MIN || right == i64::MIN {
            return Err(TypeError::InvalidInterval(
                "NaT cannot be an interval endpoint".to_owned(),
            ));
        }
        if left > right {
            return Err(TypeError::InvalidInterval(
                "left side of interval must be <= right side".to_owned(),
            ));
        }
        Ok(Self {
            left: left as f64,
            right: right as f64,
            closed,
            subtype: IntervalSubtype::Float64,
            temporal: Some(Box::new(TemporalInterval { left, right, kind })),
        })
    }

    #[must_use]
    pub fn subtype_name(&self) -> String {
        self.temporal.as_ref().map_or_else(
            || self.subtype.name().to_owned(),
            |value| value.kind.subtype_name(),
        )
    }

    #[must_use]
    pub fn with_closed(&self, closed: IntervalClosed) -> Self {
        Self {
            closed,
            ..self.clone()
        }
    }

    /// Exact midpoint; widened subtraction avoids overflow at timestamp bounds.
    #[must_use]
    pub fn temporal_mid(&self) -> Option<i64> {
        self.temporal.as_ref().map(|value| {
            (i128::from(value.left) + (i128::from(value.right) - i128::from(value.left)) / 2) as i64
        })
    }

    /// Exact nanosecond length, or None for numbers or an overflowing duration.
    #[must_use]
    pub fn temporal_length(&self) -> Option<i64> {
        self.temporal
            .as_ref()
            .and_then(|value| value.right.checked_sub(value.left))
    }

    /// This interval with integer endpoints (pandas' `interval[int64]`)
    /// when both are whole numbers; unchanged otherwise.
    #[must_use]
    pub fn with_int_endpoints(self) -> Self {
        if self.temporal.is_none() && self.left.fract() == 0.0 && self.right.fract() == 0.0 {
            Self {
                subtype: IntervalSubtype::Int64,
                ..self
            }
        } else {
            self
        }
    }

    /// `right - left` (pandas `.length`). Negative for reversed intervals.
    #[must_use]
    pub fn length(&self) -> f64 {
        self.temporal
            .as_ref()
            .map_or(self.right - self.left, |value| {
                (i128::from(value.right) - i128::from(value.left)) as f64
            })
    }

    /// Midpoint `(left + right) / 2` (pandas `.mid`).
    #[must_use]
    pub fn mid(&self) -> f64 {
        self.temporal_mid()
            .map_or((self.left + self.right) / 2.0, |value| value as f64)
    }

    /// Empty iff endpoints coincide AND at least one side is open.
    /// Pandas semantics: `pd.Interval(3, 3, 'right').is_empty → True`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.temporal
            .as_ref()
            .map_or(self.left == self.right, |value| value.left == value.right)
            && !matches!(self.closed, IntervalClosed::Both)
    }

    /// Whether the interval is closed on the left side (`pd.Interval.closed_left`).
    #[must_use]
    pub const fn closed_left(&self) -> bool {
        self.closed.left_closed()
    }

    /// Whether the interval is closed on the right side (`pd.Interval.closed_right`).
    #[must_use]
    pub const fn closed_right(&self) -> bool {
        self.closed.right_closed()
    }

    /// Whether the interval is open on the left side (`pd.Interval.open_left`).
    #[must_use]
    pub const fn open_left(&self) -> bool {
        !self.closed.left_closed()
    }

    /// Whether the interval is open on the right side (`pd.Interval.open_right`).
    #[must_use]
    pub const fn open_right(&self) -> bool {
        !self.closed.right_closed()
    }

    /// Does `value` fall inside this interval?
    ///
    /// NaN always returns false, matching pandas `pd.Interval.__contains__`
    /// behavior (NaN doesn't compare equal to anything).
    #[must_use]
    pub fn contains(&self, value: f64) -> bool {
        if self.temporal.is_some() || value.is_nan() {
            return false;
        }
        let left_ok = if self.closed.left_closed() {
            value >= self.left
        } else {
            value > self.left
        };
        let right_ok = if self.closed.right_closed() {
            value <= self.right
        } else {
            value < self.right
        };
        left_ok && right_ok
    }

    /// Exact temporal containment; incompatible domains never match.
    #[must_use]
    pub fn contains_temporal(&self, point: i64, kind: &TemporalIntervalKind) -> bool {
        let Some(value) = &self.temporal else {
            return false;
        };
        if point == i64::MIN || !value.kind.compatible(kind) {
            return false;
        }
        (if self.closed.left_closed() {
            point >= value.left
        } else {
            point > value.left
        }) && (if self.closed.right_closed() {
            point <= value.right
        } else {
            point < value.right
        })
    }

    /// Do `self` and `other` share any point?
    ///
    /// Matches `pd.Interval.overlaps(other)`. Two intervals overlap iff the
    /// max of their lefts is less than the min of their rights, with
    /// endpoint-inclusion determining the strictness of the comparison when
    /// they touch exactly.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        match (&self.temporal, &other.temporal) {
            (Some(left), Some(right)) => {
                if !left.kind.compatible(&right.kind)
                    || left.left > right.right
                    || right.left > left.right
                {
                    return false;
                }
                if left.right == right.left {
                    return self.closed.right_closed() && other.closed.left_closed();
                }
                if right.right == left.left {
                    return other.closed.right_closed() && self.closed.left_closed();
                }
                return true;
            }
            (None, None) => {}
            _ => return false,
        }
        if self.left > other.right || other.left > self.right {
            return false;
        }
        // Touching-at-a-point: overlap iff both sides at that touchpoint are closed.
        if self.right == other.left {
            return self.closed.right_closed() && other.closed.left_closed();
        }
        if other.right == self.left {
            return other.closed.right_closed() && self.closed.left_closed();
        }
        true
    }

    /// Parse an interval string. Supports bracket notation:
    /// - '[0, 1]' -> closed on both ends
    /// - '(0, 1)' -> open on both ends
    /// - '[0, 1)' -> closed left, open right (pandas default)
    /// - '(0, 1]' -> open left, closed right
    pub fn parse(s: &str) -> Result<Self, TypeError> {
        let s = s.trim();
        let (left_closed, after_left) = if let Some(rest) = s.strip_prefix('[') {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix('(') {
            (false, rest)
        } else {
            return Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            });
        };

        let (right_closed, inner) = if let Some(rest) = after_left.strip_suffix(']') {
            (true, rest)
        } else if let Some(rest) = after_left.strip_suffix(')') {
            (false, rest)
        } else {
            return Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            });
        };

        let closed = match (left_closed, right_closed) {
            (true, true) => IntervalClosed::Both,
            (true, false) => IntervalClosed::Left,
            (false, true) => IntervalClosed::Right,
            (false, false) => IntervalClosed::Neither,
        };

        let Some((left_text, right_text)) = inner.split_once(',') else {
            return Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            });
        };
        if right_text.contains(',') {
            return Err(TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            });
        }

        let left: f64 = left_text
            .trim()
            .parse()
            .map_err(|_| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            })?;

        let right: f64 = right_text
            .trim()
            .parse()
            .map_err(|_| TypeError::ValueNotParseable {
                value: s.to_string(),
                target: "Interval".to_string(),
            })?;

        Ok(Self::new(left, right, closed))
    }
}

impl std::fmt::Display for Interval {
    /// Matches `str(pd.Interval(...))`: `interval[float64]` endpoints render
    /// with Python `str(float)` semantics, so whole numbers KEEP ".0"
    /// (`str(pd.Interval(0.0, 5.0, 'right'))` is `"(0.0, 5.0]"`, not `"(0, 5]"`).
    /// Verified vs pandas 2.2.3 across whole/fractional/negative/scientific
    /// endpoints. (br-frankenpandas-5xw1b) The `interval[int64]` subtype
    /// prints integers (`"(0, 5]"`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let left_bracket = if self.closed.left_closed() { '[' } else { '(' };
        let right_bracket = if self.closed.right_closed() { ']' } else { ')' };
        if let Some(value) = &self.temporal {
            let endpoint = |nanos| match &value.kind {
                TemporalIntervalKind::Timedelta => Timedelta::format(nanos),
                TemporalIntervalKind::Datetime { tz } => Timestamp {
                    nanos,
                    tz: tz.clone(),
                }
                .isoformat()
                .replacen('T', " ", 1),
            };
            return write!(
                f,
                "{left_bracket}{}, {}{right_bracket}",
                endpoint(value.left),
                endpoint(value.right)
            );
        }
        // The int64 subtype prints its endpoints as integers ('(0, 3]').
        #[allow(clippy::cast_possible_truncation)] // whole numbers, checked
        let endpoint = |value: f64| match self.subtype {
            IntervalSubtype::Int64 if value.fract() == 0.0 => format!("{}", value as i64),
            _ => float_to_string_for_astype(value),
        };
        write!(
            f,
            "{left_bracket}{}, {}{right_bracket}",
            endpoint(self.left),
            endpoint(self.right)
        )
    }
}

// ── interval_range builders (br-frankenpandas-xaom — Phase 2 of j8k4) ────

/// Build `periods` equal-width intervals spanning `[start, end]`.
///
/// Matches `pd.interval_range(start, end, periods=N, closed=...)` for the
/// numeric-subtype case. Returns exactly `periods` intervals; when
/// `periods == 0` or `start >= end`, returns an empty vector (matches
/// pandas's empty IntervalIndex).
///
/// ```
/// use fp_types::{interval_range_by_periods, IntervalClosed};
/// let bins = interval_range_by_periods(0.0, 10.0, 5, IntervalClosed::Right);
/// assert_eq!(bins.len(), 5);
/// assert_eq!(bins[0].left, 0.0);
/// assert_eq!(bins[0].right, 2.0);
/// assert_eq!(bins[4].right, 10.0);
/// ```
#[must_use]
pub fn interval_range_by_periods(
    start: f64,
    end: f64,
    periods: usize,
    closed: IntervalClosed,
) -> Vec<Interval> {
    if periods == 0 || !start.is_finite() || !end.is_finite() || start >= end {
        return Vec::new();
    }
    let step = (end - start) / (periods as f64);
    let mut out = Vec::with_capacity(periods);
    for i in 0..periods {
        let left = start + step * (i as f64);
        // Use end exactly for the final right edge to avoid float drift.
        let right = if i + 1 == periods {
            end
        } else {
            start + step * ((i + 1) as f64)
        };
        out.push(Interval::new(left, right, closed));
    }
    out
}

/// Build equal-`step`-width intervals spanning `[start, end]`.
///
/// Matches `pd.interval_range(start, end, freq=step, closed=...)` for the
/// numeric-subtype case. `step` must be finite and positive; `(end - start)`
/// must be an integer multiple of `step` (within float tolerance) — pandas
/// raises `ValueError` otherwise; this fn returns `Err(TypeError::IntervalStepDoesNotDivide)`.
///
/// Returns an empty vector when `start == end` (matches pandas' zero-bin
/// IntervalIndex); returns an empty vector when `start > end` (pandas also
/// returns empty rather than erroring in this case).
pub fn interval_range_by_step(
    start: f64,
    end: f64,
    step: f64,
    closed: IntervalClosed,
) -> Result<Vec<Interval>, TypeError> {
    if !step.is_finite() || !step.is_sign_positive() || step == 0.0 {
        return Err(TypeError::InvalidIntervalStep { step });
    }
    if !start.is_finite() || !end.is_finite() || start >= end {
        return Ok(Vec::new());
    }
    let span = end - start;
    let periods_f = span / step;
    let periods = periods_f.round() as i64;
    if periods <= 0 {
        return Ok(Vec::new());
    }
    let reconstructed = step * (periods as f64);
    // Relative tolerance: allow float-rounding noise proportional to span.
    if (span - reconstructed).abs() > span.abs() * 1e-9 + 1e-12 {
        return Err(TypeError::IntervalStepDoesNotDivide { step, span });
    }
    let periods = periods as usize;
    let mut out = Vec::with_capacity(periods);
    for i in 0..periods {
        let left = start + step * (i as f64);
        let right = if i + 1 == periods {
            end
        } else {
            start + step * ((i + 1) as f64)
        };
        out.push(Interval::new(left, right, closed));
    }
    Ok(out)
}

/// Build equal-width intervals spanning a range, matching `pd.interval_range`.
///
/// Of the four parameters `start`, `end`, `periods`, and `freq`, exactly three must
/// be specified (`Some`). `closed` defaults to `IntervalClosed::Right` when `None`.
///
/// # Errors
/// Returns `TypeError::IntervalRangeParameterCount` if not exactly 3 of the 4 parameters
/// are specified.
/// Returns `TypeError::InvalidIntervalStep` if `freq` is not finite, not positive, or zero.
/// Returns `TypeError::IntervalStepDoesNotDivide` if `start`, `end`, and `freq` are given
/// but `(end - start)` is not an integer multiple of `freq`.
pub fn interval_range(
    start: Option<f64>,
    end: Option<f64>,
    periods: Option<usize>,
    freq: Option<f64>,
    closed: Option<IntervalClosed>,
) -> Result<Vec<Interval>, TypeError> {
    let count = usize::from(start.is_some())
        + usize::from(end.is_some())
        + usize::from(periods.is_some())
        + usize::from(freq.is_some());
    if count != 3 {
        return Err(TypeError::IntervalRangeParameterCount);
    }
    let closed = closed.unwrap_or(IntervalClosed::Right);

    match (start, end, periods, freq) {
        (Some(start), Some(end), Some(periods), None) => {
            Ok(interval_range_by_periods(start, end, periods, closed))
        }
        (Some(start), Some(end), None, Some(freq)) => {
            interval_range_by_step(start, end, freq, closed)
        }
        (Some(start), None, Some(periods), Some(freq)) => {
            if !freq.is_finite() || !freq.is_sign_positive() || freq == 0.0 {
                return Err(TypeError::InvalidIntervalStep { step: freq });
            }
            if !start.is_finite() || periods == 0 {
                return Ok(Vec::new());
            }
            let mut out = Vec::with_capacity(periods);
            for i in 0..periods {
                let left = start + freq * (i as f64);
                let right = start + freq * ((i + 1) as f64);
                out.push(Interval::new(left, right, closed));
            }
            Ok(out)
        }
        (None, Some(end), Some(periods), Some(freq)) => {
            if !freq.is_finite() || !freq.is_sign_positive() || freq == 0.0 {
                return Err(TypeError::InvalidIntervalStep { step: freq });
            }
            if !end.is_finite() || periods == 0 {
                return Ok(Vec::new());
            }
            let start = end - freq * (periods as f64);
            let mut out = Vec::with_capacity(periods);
            for i in 0..periods {
                let left = start + freq * (i as f64);
                let right = if i + 1 == periods {
                    end
                } else {
                    start + freq * ((i + 1) as f64)
                };
                out.push(Interval::new(left, right, closed));
            }
            Ok(out)
        }
        _ => Err(TypeError::IntervalRangeParameterCount),
    }
}

// ── Period types (br-frankenpandas-epoj Phase 1) ────────────────────────
//
// Scaffolding for pandas `pd.Period` / `pd.PeriodIndex` / `pd.PeriodDtype`.
//
// A Period is a calendar *span* (Q1 2024, Jan 2024, 2024-03-15), distinct
// from a Timestamp (an instant). Phase 1 ships the PeriodFreq enum +
// Period struct with ordinal-based arithmetic (Period + n, Period - Period),
// Display in pandas notation, and parse from standard strings. Calendar-
// conversion (ordinal ↔ ymd) and DType::Period wiring land in Phase 2.

/// Period frequency code. Matches pandas offset alias core set.
///
/// The ordinal axis is frequency-specific: for Monthly, ordinal 0 is a
/// fixed anchor (pandas uses months since 1970-01). Phase 1 doesn't
/// commit to a specific epoch yet — the ordinal scheme is opaque until
/// Phase 2 wires calendar arithmetic. What Phase 1 DOES nail down is:
/// same-freq Periods compare + subtract; Period + i64 shifts by `n`
/// periods of the declared frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING-KEBAB-CASE")]
#[non_exhaustive]
pub enum PeriodFreq {
    /// `Y-<MON>` / `A` / `Y` — annual periods of a fiscal year ending in the
    /// month carried (1-12; `Y` is `Y-DEC`). The ordinal counts fiscal years
    /// from 1970: `Period('2024', 'Y-JUN')` spans 2023-07-01..2024-06-30.
    Annual(u8),
    /// `Q-<MON>` / `Q` — quarters of a fiscal year ending in the month
    /// carried (1-12; `Q` is `Q-DEC`): `Period('2025Q1', 'Q-JAN')` spans
    /// 2024-02-01..2024-04-30.
    Quarterly(u8),
    /// `M` — monthly periods.
    Monthly,
    /// `W-<DAY>` / `W` — weeks ending on the weekday carried (0 = Monday ..
    /// 6 = Sunday; `W` is `W-SUN`).
    Weekly(u8),
    /// `D` — daily periods.
    Daily,
    /// `B` — business-day periods.
    Business,
    /// `h` / `H` — hourly periods.
    Hourly,
    /// `min` / `T` — minutely periods.
    Minutely,
    /// `s` / `S` — secondly periods.
    Secondly,
    /// `ms` — millisecond periods. NOT `MS`, which pandas reads as month start.
    Milliseconds,
    /// `us` / `US` — microsecond periods.
    Microseconds,
    /// `ns` / `NS` — nanosecond periods.
    Nanoseconds,
    /// A span of several base periods. Ordinals still count the base unit:
    /// `2D` at ordinal 1 starts on 1970-01-02 and covers two days.
    Multiple(PeriodMultiple),
}

/// The finite base of a multiplied frequency. Keeping it separate from
/// `PeriodFreq` avoids recursive storage and keeps period scalars `Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING-KEBAB-CASE")]
enum PeriodUnit {
    Annual(u8),
    Quarterly(u8),
    Monthly,
    Weekly(u8),
    Daily,
    Business,
    Hourly,
    Minutely,
    Secondly,
    Milliseconds,
    Microseconds,
    Nanoseconds,
}

/// A positive period span, constructed through [`PeriodFreq::with_multiplier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "PeriodMultipleRepr")]
pub struct PeriodMultiple {
    unit: PeriodUnit,
    count: i64,
}

#[derive(Deserialize)]
struct PeriodMultipleRepr {
    unit: PeriodUnit,
    count: i64,
}

impl TryFrom<PeriodMultipleRepr> for PeriodMultiple {
    type Error = &'static str;

    fn try_from(value: PeriodMultipleRepr) -> Result<Self, Self::Error> {
        if value.count <= 1 {
            return Err("a multiplied period frequency must span at least two base periods");
        }
        Ok(Self {
            unit: value.unit,
            count: value.count,
        })
    }
}

/// The month abbreviations pandas anchors annual / quarterly frequencies on.
const PERIOD_MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
/// The weekday abbreviations pandas anchors weekly frequencies on, Monday 0.
const PERIOD_WEEKDAYS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

impl PeriodFreq {
    /// `Y` / `Y-DEC`: calendar years.
    pub const ANNUAL: Self = Self::Annual(12);
    /// `Q` / `Q-DEC`: calendar quarters.
    pub const QUARTERLY: Self = Self::Quarterly(12);
    /// `W` / `W-SUN`: weeks Monday to Sunday.
    pub const WEEKLY: Self = Self::Weekly(6);

    /// The frequency of one base period. A multiplied period's ordinal and
    /// calendar fields use this unit, independently of its span.
    #[must_use]
    pub const fn base(self) -> Self {
        match self {
            Self::Multiple(multiple) => match multiple.unit {
                PeriodUnit::Annual(month) => Self::Annual(month),
                PeriodUnit::Quarterly(month) => Self::Quarterly(month),
                PeriodUnit::Monthly => Self::Monthly,
                PeriodUnit::Weekly(day) => Self::Weekly(day),
                PeriodUnit::Daily => Self::Daily,
                PeriodUnit::Business => Self::Business,
                PeriodUnit::Hourly => Self::Hourly,
                PeriodUnit::Minutely => Self::Minutely,
                PeriodUnit::Secondly => Self::Secondly,
                PeriodUnit::Milliseconds => Self::Milliseconds,
                PeriodUnit::Microseconds => Self::Microseconds,
                PeriodUnit::Nanoseconds => Self::Nanoseconds,
            },
            base => base,
        }
    }

    /// Number of base periods in the span. Always positive.
    #[must_use]
    pub const fn multiplier(self) -> i64 {
        match self {
            Self::Multiple(multiple) => multiple.count,
            _ => 1,
        }
    }

    /// Set the span in units of this frequency's base. Zero and negative
    /// spans are invalid for periods, and a span of one has the base form.
    #[must_use]
    pub const fn with_multiplier(self, count: i64) -> Option<Self> {
        if count < 1 {
            return None;
        }
        let base = self.base();
        if count == 1 {
            return Some(base);
        }
        let unit = match base {
            Self::Annual(month) => PeriodUnit::Annual(month),
            Self::Quarterly(month) => PeriodUnit::Quarterly(month),
            Self::Monthly => PeriodUnit::Monthly,
            Self::Weekly(day) => PeriodUnit::Weekly(day),
            Self::Daily => PeriodUnit::Daily,
            Self::Business => PeriodUnit::Business,
            Self::Hourly => PeriodUnit::Hourly,
            Self::Minutely => PeriodUnit::Minutely,
            Self::Secondly => PeriodUnit::Secondly,
            Self::Milliseconds => PeriodUnit::Milliseconds,
            Self::Microseconds => PeriodUnit::Microseconds,
            Self::Nanoseconds => PeriodUnit::Nanoseconds,
            Self::Multiple(_) => return None,
        };
        Some(Self::Multiple(PeriodMultiple { unit, count }))
    }

    /// Months a date's month count moves forward to land on its fiscal
    /// calendar: a fiscal year ending in month `m` starts in month `m + 1`,
    /// so `(months since 1970-01 + shift)` divided by 12 (3) is the annual
    /// (quarterly) ordinal. 0 for a year ending in December and for every
    /// unanchored frequency.
    #[must_use]
    pub const fn fiscal_month_shift(self) -> i64 {
        match self.base() {
            Self::Annual(month) | Self::Quarterly(month) => (12 - (month as i64 % 12)) % 12,
            _ => 0,
        }
    }

    /// Days a week starts after the Monday of `W-SUN`'s week: a week ending
    /// on weekday `d` (Monday 0) starts on `d + 1`, so `W-MON` weeks start a
    /// day later and `W-SAT` ones six days later (a Sunday). 0 for `W-SUN`
    /// and every other frequency.
    #[must_use]
    pub const fn week_start_shift(self) -> i64 {
        match self.base() {
            Self::Weekly(day) => (day as i64 % 7 + 1) % 7,
            _ => 0,
        }
    }

    /// The anchored form `prefix-ANCHOR` of a frequency alias (`Y-JUN`,
    /// `Q-JAN`, `W-MON`), with pandas' deprecated `A-` annual spelling.
    fn parse_anchored(alias: &str) -> Option<Self> {
        let (prefix, anchor) = alias.split_once('-')?;
        let month = PERIOD_MONTHS.iter().position(|name| *name == anchor);
        let day = PERIOD_WEEKDAYS.iter().position(|name| *name == anchor);
        match (prefix, month, day) {
            ("A" | "Y", Some(month), _) => Some(Self::Annual(month as u8 + 1)),
            ("Q", Some(month), _) => Some(Self::Quarterly(month as u8 + 1)),
            ("W", _, Some(day)) => Some(Self::Weekly(day as u8)),
            _ => None,
        }
    }

    /// Parse a pandas-style frequency alias. Recognizes the common subset
    /// (Y-<MON>/A/Y, Q-<MON>/Q, M, W-<DAY>/W, D, B, h/H, min/T, s/S) plus the
    /// sub-second units ms, us/US, ns/NS.
    ///
    /// Case-insensitive with ONE exception: bare `MS` is month start in pandas,
    /// not milliseconds, and is refused here the way pandas refuses it for
    /// `to_period`. See the check at the top of the body.
    pub fn parse(alias: &str) -> Option<Self> {
        let alias = alias.trim();
        let digits_end = alias
            .char_indices()
            .find(|&(position, ch)| {
                !(ch.is_ascii_digit() || (position == 0 && matches!(ch, '+' | '-')))
            })
            .map_or(alias.len(), |(position, _)| position);
        if digits_end > 0 {
            let count = alias[..digits_end].parse::<i64>().ok()?;
            return Self::parse_base(alias[digits_end..].trim())?.with_multiplier(count);
        }
        Self::parse_base(alias)
    }

    fn parse_base(alias: &str) -> Option<Self> {
        // ⚠️ CASE MATTERS FOR EXACTLY ONE ALIAS, and this parser uppercases
        // everything. MEASURED, live pandas 2.2.3, Timestamp.to_period(f):
        //     'ms' -> millisecond      'Ms' -> millisecond
        //     'MS' -> ValueError       (it is month start, a date_range-only freq)
        //     'us' -> microsecond      'US' -> microsecond
        //     'ns' -> nanosecond       'NS' -> nanosecond
        // So only the fully-capitalised `MS` is excluded; every other casing of
        // "ms" is milliseconds, while us/ns are case-insensitive and belong in
        // the table below. Checked here, before the uppercase collapses it.
        if alias.eq_ignore_ascii_case("ms") && alias != "MS" {
            return Some(Self::Milliseconds);
        }
        match alias.to_ascii_uppercase().as_str() {
            "A" | "Y" | "ANNUAL" | "YEARLY" => Some(Self::ANNUAL),
            "Q" | "QUARTERLY" => Some(Self::QUARTERLY),
            "M" | "MONTHLY" => Some(Self::Monthly),
            "W" | "WEEKLY" => Some(Self::WEEKLY),
            "D" | "DAILY" => Some(Self::Daily),
            "B" | "BUSINESS" => Some(Self::Business),
            "H" | "HOURLY" => Some(Self::Hourly),
            "T" | "MIN" | "MINUTELY" => Some(Self::Minutely),
            "S" | "SECONDLY" => Some(Self::Secondly),
            "US" | "MICROSECOND" | "MICROSECONDS" => Some(Self::Microseconds),
            "NS" | "NANOSECOND" | "NANOSECONDS" => Some(Self::Nanoseconds),
            // The spelled-out form only; bare "MS" is deliberately absent, and
            // every other casing of it was taken above.
            "MILLISECOND" | "MILLISECONDS" => Some(Self::Milliseconds),
            anchored => Self::parse_anchored(anchored),
        }
    }

    /// Canonical pandas alias string.
    #[must_use]
    pub fn alias(self) -> String {
        self.to_string()
    }

    const fn base_alias(self) -> &'static str {
        const ANNUAL: [&str; 12] = [
            "Y-JAN", "Y-FEB", "Y-MAR", "Y-APR", "Y-MAY", "Y-JUN", "Y-JUL", "Y-AUG", "Y-SEP",
            "Y-OCT", "Y-NOV", "Y-DEC",
        ];
        const QUARTERLY: [&str; 12] = [
            "Q-JAN", "Q-FEB", "Q-MAR", "Q-APR", "Q-MAY", "Q-JUN", "Q-JUL", "Q-AUG", "Q-SEP",
            "Q-OCT", "Q-NOV", "Q-DEC",
        ];
        const WEEKLY: [&str; 7] = [
            "W-MON", "W-TUE", "W-WED", "W-THU", "W-FRI", "W-SAT", "W-SUN",
        ];
        match self {
            Self::Annual(month) => ANNUAL[(month as usize + 11) % 12],
            Self::Quarterly(month) => QUARTERLY[(month as usize + 11) % 12],
            Self::Monthly => "M",
            Self::Weekly(day) => WEEKLY[day as usize % 7],
            Self::Daily => "D",
            Self::Business => "B",
            Self::Hourly => "h",
            Self::Minutely => "min",
            Self::Secondly => "s",
            Self::Milliseconds => "ms",
            Self::Microseconds => "us",
            Self::Nanoseconds => "ns",
            Self::Multiple(_) => self.base().base_alias(),
        }
    }

    /// Resolution word for `PeriodIndex.resolution`, or `None` where pandas has
    /// no answer.
    ///
    /// ⚠️ THIS IS NOT THE ALIAS TABLE. pandas' `.resolution` names the period's
    /// *component*, in the same vocabulary `DatetimeIndex::resolution` already
    /// uses here -- it is not the frequency string, which is what
    /// [`PeriodFreq::alias`] is for. MEASURED, live pandas 2.2.3, one-element
    /// `PeriodIndex` per freq:
    ///     Y   -> 'year'        Q   -> 'quarter'     M  -> 'month'
    ///     D   -> 'day'         h   -> 'hour'        min-> 'minute'
    ///     s   -> 'second'
    ///     W   -> raises AttributeError
    ///     B   -> raises AttributeError
    /// Every arm below previously returned the alias instead ("A-DEC", "M", "H",
    /// "T", "S", ...), so all nine disagreed with the incumbent; W and B answered
    /// where pandas refuses. The refusal is modelled as `None` rather than a
    /// wrong word, because the caller already returns `Option` for the empty
    /// index and pandas' own failure there is an absence, not a value.
    #[must_use]
    pub const fn resolution(self) -> Option<&'static str> {
        match self {
            Self::Annual(_) => Some("year"),
            Self::Quarterly(_) => Some("quarter"),
            Self::Monthly => Some("month"),
            Self::Daily => Some("day"),
            Self::Hourly => Some("hour"),
            Self::Minutely => Some("minute"),
            Self::Secondly => Some("second"),
            Self::Milliseconds => Some("millisecond"),
            Self::Microseconds => Some("microsecond"),
            Self::Nanoseconds => Some("nanosecond"),
            // pandas' Week and BusinessDay offsets carry no `_resolution_obj`,
            // so `.resolution` raises AttributeError rather than answering.
            Self::Weekly(_) | Self::Business => None,
            Self::Multiple(_) => None,
        }
    }
}

impl std::fmt::Display for PeriodFreq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.multiplier() != 1 {
            write!(f, "{}", self.multiplier())?;
        }
        f.write_str(self.base_alias())
    }
}

/// A single pandas-style Period value.
///
/// Stored as an integer ordinal on a frequency-specific axis plus the
/// frequency code. Two Periods with different `freq` are incompatible —
/// arithmetic and comparison require same-freq operands. The derived order
/// (ordinal, then freq) is a total one for index labels (45fzr): within one
/// freq it is the periods' own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Period {
    pub ordinal: i64,
    pub freq: PeriodFreq,
}

impl Period {
    #[must_use]
    pub const fn new(ordinal: i64, freq: PeriodFreq) -> Self {
        Self { ordinal, freq }
    }

    /// Whether this is NaT: the missing period, ordinal `i64::MIN` (what a
    /// missing element of a PeriodIndex holds and what renders `NaT`).
    #[must_use]
    pub const fn is_nat(&self) -> bool {
        self.ordinal == i64::MIN
    }

    /// Integer position on this period's frequency axis, matching
    /// `pd.Period.ordinal`.
    #[must_use]
    pub const fn ordinal(&self) -> i64 {
        self.ordinal
    }

    /// Frequency code for this period, matching `pd.Period.freq`.
    #[must_use]
    pub const fn freq(&self) -> PeriodFreq {
        self.freq
    }

    /// Canonical pandas frequency alias, matching `pd.Period.freqstr`.
    #[must_use]
    pub fn freqstr(&self) -> String {
        self.freq.alias()
    }

    /// Same-freq ordinal comparison. Returns `None` if `freq` differs —
    /// caller decides whether that's an error or a panic site.
    #[must_use]
    pub fn cmp_same_freq(&self, other: &Self) -> Option<std::cmp::Ordering> {
        if self.freq != other.freq {
            return None;
        }
        Some(self.ordinal.cmp(&other.ordinal))
    }

    /// Shift by `n` periods of the current frequency.
    /// Matches `pd.Period + n` and `pd.Period - n`.
    #[must_use]
    pub fn shift(&self, n: i64) -> Self {
        if self.is_nat() {
            return *self;
        }
        let ordinal = i128::from(self.ordinal) + i128::from(n) * i128::from(self.freq.multiplier());
        Self {
            ordinal: ordinal.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
            freq: self.freq,
        }
    }

    /// Period-difference in units of the shared frequency.
    /// Returns `None` if `freq` differs (pandas raises IncompatibleFrequency).
    #[must_use]
    pub fn diff(&self, other: &Self) -> Option<i64> {
        if self.freq != other.freq {
            return None;
        }
        Some(self.ordinal.saturating_sub(other.ordinal))
    }

    const fn fixed_span_nanos(freq: PeriodFreq) -> Option<i64> {
        match freq.base() {
            PeriodFreq::Daily => Some(Timedelta::NANOS_PER_DAY),
            PeriodFreq::Hourly => Some(Timedelta::NANOS_PER_HOUR),
            PeriodFreq::Minutely => Some(Timedelta::NANOS_PER_MIN),
            PeriodFreq::Secondly => Some(Timedelta::NANOS_PER_SEC),
            PeriodFreq::Milliseconds => Some(Timedelta::NANOS_PER_MILLI),
            PeriodFreq::Microseconds => Some(Timedelta::NANOS_PER_MICRO),
            PeriodFreq::Nanoseconds => Some(1),
            _ => None,
        }
    }

    /// Construct a `Period` at `freq` containing the wall-clock instant `nanos`.
    /// Returns `None` if `nanos` is `Timestamp::NAT` or overflows the ordinal axis.
    #[must_use]
    pub fn from_timestamp_nanos(nanos: i64, freq: PeriodFreq) -> Option<Self> {
        Self::from_timestamp_nanos_with_business_roll(nanos, freq, true)
    }

    fn from_timestamp_nanos_with_business_roll(
        nanos: i64,
        freq: PeriodFreq,
        roll_business_forward: bool,
    ) -> Option<Self> {
        if nanos == Timestamp::NAT {
            return None;
        }
        let days = nanos.div_euclid(Timedelta::NANOS_PER_DAY);
        let (year, month, _day) = civil_from_days(days);
        let ordinal = match freq.base() {
            PeriodFreq::Annual(_) => {
                let months = year
                    .checked_sub(1970)?
                    .checked_mul(12)?
                    .checked_add(i64::from(month) - 1)?
                    .checked_add(freq.fiscal_month_shift())?;
                months.div_euclid(12)
            }
            PeriodFreq::Quarterly(_) => {
                let months = year
                    .checked_sub(1970)?
                    .checked_mul(12)?
                    .checked_add(i64::from(month) - 1)?
                    .checked_add(freq.fiscal_month_shift())?;
                months.div_euclid(3)
            }
            PeriodFreq::Monthly => year
                .checked_sub(1970)?
                .checked_mul(12)?
                .checked_add(i64::from(month) - 1)?,
            PeriodFreq::Weekly(_) => {
                const WEEK_ANCHOR_DAY: i64 = -10;
                days.checked_sub(WEEK_ANCHOR_DAY + freq.week_start_shift())?
                    .div_euclid(7)
            }
            PeriodFreq::Daily => days,
            PeriodFreq::Business => {
                let dow = (days + 3).rem_euclid(7);
                let adjusted_days = match (dow, roll_business_forward) {
                    (5, true) => days.checked_add(2)?,
                    (6, true) => days.checked_add(1)?,
                    (5, false) => days.checked_sub(1)?,
                    (6, false) => days.checked_sub(2)?,
                    _ => days,
                };
                let rem_ordinal = match adjusted_days.rem_euclid(7) {
                    0 => 0,
                    1 => 1,
                    4 => 2,
                    5 => 3,
                    6 => 4,
                    _ => return None,
                };
                adjusted_days
                    .div_euclid(7)
                    .checked_mul(5)?
                    .checked_add(rem_ordinal)?
            }
            PeriodFreq::Hourly => nanos.div_euclid(Timedelta::NANOS_PER_HOUR),
            PeriodFreq::Minutely => nanos.div_euclid(Timedelta::NANOS_PER_MIN),
            PeriodFreq::Secondly => nanos.div_euclid(Timedelta::NANOS_PER_SEC),
            PeriodFreq::Milliseconds => nanos.div_euclid(Timedelta::NANOS_PER_MILLI),
            PeriodFreq::Microseconds => nanos.div_euclid(Timedelta::NANOS_PER_MICRO),
            PeriodFreq::Nanoseconds => nanos,
            PeriodFreq::Multiple(_) => return None,
        };
        (ordinal != i64::MIN).then_some(Self::new(ordinal, freq))
    }

    /// Return the current UTC period for `freq`, matching `pd.Period.now(freq)`.
    pub fn now(freq: &str) -> Result<Self, TypeError> {
        Timestamp::now().to_period(freq)
    }

    /// Epoch nanoseconds of this period's inclusive start boundary (`pd.Period.start_time`).
    /// Returns `None` for `NaT` or out-of-range ordinals.
    #[must_use]
    pub fn start_nanos(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        let nanos = match self.freq.base() {
            PeriodFreq::Annual(_) | PeriodFreq::Quarterly(_) => {
                let months = if matches!(self.freq.base(), PeriodFreq::Annual(_)) {
                    12_i64
                } else {
                    3_i64
                };
                let month_ordinal = self
                    .ordinal
                    .checked_mul(months)?
                    .checked_sub(self.freq.fiscal_month_shift())?;
                let year = 1970_i64.checked_add(month_ordinal.div_euclid(12))?;
                let month = u32::try_from(month_ordinal.rem_euclid(12) + 1).ok()?;
                days_from_civil(year, month, 1).checked_mul(Timedelta::NANOS_PER_DAY)?
            }
            PeriodFreq::Monthly => {
                let year = 1970_i64.checked_add(self.ordinal.div_euclid(12))?;
                let month = u32::try_from(self.ordinal.rem_euclid(12) + 1).ok()?;
                days_from_civil(year, month, 1).checked_mul(Timedelta::NANOS_PER_DAY)?
            }
            PeriodFreq::Weekly(_) => {
                const WEEK_ANCHOR_DAY: i64 = -10;
                let days = self
                    .ordinal
                    .checked_mul(7)?
                    .checked_add(WEEK_ANCHOR_DAY + self.freq.week_start_shift())?;
                days.checked_mul(Timedelta::NANOS_PER_DAY)?
            }
            PeriodFreq::Daily => self.ordinal.checked_mul(Timedelta::NANOS_PER_DAY)?,
            PeriodFreq::Business => {
                const WEEKDAY_OFFSET: [i64; 5] = [0, 1, 4, 5, 6];
                let offset = WEEKDAY_OFFSET[self.ordinal.rem_euclid(5) as usize];
                let days = self
                    .ordinal
                    .div_euclid(5)
                    .checked_mul(7)?
                    .checked_add(offset)?;
                days.checked_mul(Timedelta::NANOS_PER_DAY)?
            }
            PeriodFreq::Hourly => self.ordinal.checked_mul(Timedelta::NANOS_PER_HOUR)?,
            PeriodFreq::Minutely => self.ordinal.checked_mul(Timedelta::NANOS_PER_MIN)?,
            PeriodFreq::Secondly => self.ordinal.checked_mul(Timedelta::NANOS_PER_SEC)?,
            PeriodFreq::Milliseconds => self.ordinal.checked_mul(Timedelta::NANOS_PER_MILLI)?,
            PeriodFreq::Microseconds => self.ordinal.checked_mul(Timedelta::NANOS_PER_MICRO)?,
            PeriodFreq::Nanoseconds => self.ordinal,
            PeriodFreq::Multiple(_) => return None,
        };
        (nanos != Timestamp::NAT).then_some(nanos)
    }

    /// Epoch nanoseconds of this period's inclusive end boundary (`pd.Period.end_time`).
    /// Returns `None` for `NaT` or out-of-range ordinals.
    #[must_use]
    pub fn end_nanos(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        if self.freq == PeriodFreq::Business {
            // A single business day ends at its own day's last nanosecond;
            // multiplied business spans (2B, 3B, ...) span up to next_start - 1ns.
            let start = self.start_nanos()?;
            let end = start.checked_add(Timedelta::NANOS_PER_DAY - 1)?;
            return (end != Timestamp::NAT).then_some(end);
        }
        let next = Self::new(self.ordinal.checked_add(self.freq.multiplier())?, self.freq);
        let end = next.start_nanos()?.checked_sub(1)?;
        (end != Timestamp::NAT).then_some(end)
    }

    /// Timestamp at the period's start boundary (`pd.Period.start_time`).
    /// Returns `Timestamp::nat()` for `NaT` or out-of-range ordinals.
    #[must_use]
    pub fn start_time(&self) -> Timestamp {
        self.start_nanos()
            .map_or_else(Timestamp::nat, Timestamp::from_nanos)
    }

    /// Timestamp at the period's inclusive end boundary (`pd.Period.end_time`).
    /// Returns `Timestamp::nat()` for `NaT` or out-of-range ordinals.
    #[must_use]
    pub fn end_time(&self) -> Timestamp {
        self.end_nanos()
            .map_or_else(Timestamp::nat, Timestamp::from_nanos)
    }

    /// Convert period to a `Timestamp` at the requested boundary (`"start"`/`"S"` or `"end"`/`"E"`),
    /// matching `pd.Period.to_timestamp(how=...)`.
    pub fn to_timestamp(&self, how: &str) -> Result<Timestamp, TypeError> {
        match how.trim().to_ascii_lowercase().as_str() {
            "" | "s" | "start" | "begin" | "b" => Ok(self.start_time()),
            "e" | "end" | "finish" => Ok(self.end_time()),
            _ => Err(TypeError::ValueNotParseable {
                value: how.to_owned(),
                target: "Period::to_timestamp how ('start' or 'end')".to_owned(),
            }),
        }
    }

    /// Convert period to a new frequency using pandas' default `"end"` boundary,
    /// matching `pd.Period.asfreq(freq)`.
    pub fn asfreq(&self, freq: &str) -> Result<Self, TypeError> {
        self.asfreq_with_how(freq, "end")
    }

    /// Convert period to a new frequency at the requested boundary (`"start"`/`"S"` or `"end"`/`"E"`),
    /// matching `pd.Period.asfreq(freq, how)`.
    pub fn asfreq_with_how(&self, freq: &str, how: &str) -> Result<Self, TypeError> {
        let target_freq = PeriodFreq::parse(freq).ok_or_else(|| TypeError::ValueNotParseable {
            value: freq.to_owned(),
            target: "PeriodFreq".to_owned(),
        })?;
        let is_start = match how.trim().to_ascii_lowercase().as_str() {
            "" | "e" | "end" | "finish" => false,
            "s" | "start" | "begin" | "b" => true,
            _ => {
                return Err(TypeError::ValueNotParseable {
                    value: how.to_owned(),
                    target: "Period::asfreq how ('start' or 'end')".to_owned(),
                });
            }
        };
        if self.is_nat() {
            return Ok(Self::new(i64::MIN, target_freq));
        }
        let boundary_nanos = if is_start {
            self.start_nanos()
        } else if self.freq.base() == PeriodFreq::Business && self.freq != PeriodFreq::Business {
            self.ordinal
                .checked_add(self.freq.multiplier() - 1)
                .and_then(|last| Self::new(last, PeriodFreq::Business).end_nanos())
        } else {
            self.end_nanos()
        }
        .ok_or_else(|| TypeError::ValueNotParseable {
            value: self.to_string(),
            target: "Period boundary Timestamp".to_owned(),
        })?;
        // pandas rolls a weekend day of a day-or-finer source to a business day
        // the opposite way from a week/month/quarter/year source: end rolls forward
        // to Monday, start rolls back to Friday; coarse sources roll end back to Friday.
        let flips = target_freq.base() == PeriodFreq::Business
            && Self::fixed_span_nanos(self.freq).is_some();
        let roll_business_forward = if flips { !is_start } else { is_start };
        Self::from_timestamp_nanos_with_business_roll(
            boundary_nanos,
            target_freq,
            roll_business_forward,
        )
        .ok_or_else(|| TypeError::ValueNotParseable {
            value: self.to_string(),
            target: format!("Period[{target_freq}]"),
        })
    }

    /// Instant used by pandas `get_date_info` for date/time component accessors:
    /// sub-daily and daily/business periods use their start instant; coarser
    /// calendar periods (weekly, monthly, quarterly, annual) use midnight of
    /// their end date.
    fn field_timestamp(&self) -> Timestamp {
        if self.is_nat() {
            return Timestamp::nat();
        }
        // Calendar fields describe the first base period, not the far end
        // of its multiplied span: a 2M period starting in January still has
        // month=1 and day=31, although its end_time falls in February.
        let base = Self::new(self.ordinal, self.freq.base());
        let nanos = match base.freq {
            PeriodFreq::Daily
            | PeriodFreq::Business
            | PeriodFreq::Hourly
            | PeriodFreq::Minutely
            | PeriodFreq::Secondly
            | PeriodFreq::Milliseconds
            | PeriodFreq::Microseconds
            | PeriodFreq::Nanoseconds => base.start_nanos(),
            PeriodFreq::Weekly(_)
            | PeriodFreq::Monthly
            | PeriodFreq::Quarterly(_)
            | PeriodFreq::Annual(_) => base
                .end_nanos()
                .map(|end| end - end.rem_euclid(Timedelta::NANOS_PER_DAY)),
            PeriodFreq::Multiple(_) => None,
        };
        nanos.map_or_else(Timestamp::nat, Timestamp::from_nanos)
    }

    /// Format period using strftime directives (`pd.Period.strftime`).
    /// Returns `"NaT"` for `NaT`.
    #[must_use]
    pub fn strftime(&self, fmt: &str) -> String {
        self.field_timestamp().strftime(fmt)
    }

    /// Calendar year of the period (`pd.Period.year`). Returns `None` for `NaT`.
    #[must_use]
    pub fn year(&self) -> Option<i64> {
        self.field_timestamp().year()
    }

    /// Calendar month (1-12) of the period (`pd.Period.month`). Returns `None` for `NaT`.
    #[must_use]
    pub fn month(&self) -> Option<i64> {
        self.field_timestamp().month()
    }

    /// Calendar day of month (1-31) of the period (`pd.Period.day`). Returns `None` for `NaT`.
    #[must_use]
    pub fn day(&self) -> Option<i64> {
        self.field_timestamp().day()
    }

    /// Hour component (0-23) of the period (`pd.Period.hour`). Returns `None` for `NaT`.
    #[must_use]
    pub fn hour(&self) -> Option<i64> {
        self.field_timestamp().hour()
    }

    /// Minute component (0-59) of the period (`pd.Period.minute`). Returns `None` for `NaT`.
    #[must_use]
    pub fn minute(&self) -> Option<i64> {
        self.field_timestamp().minute()
    }

    /// Second component (0-59) of the period (`pd.Period.second`). Returns `None` for `NaT`.
    #[must_use]
    pub fn second(&self) -> Option<i64> {
        self.field_timestamp().second()
    }

    /// Quarter (1-4) of the period (`pd.Period.quarter`): fiscal quarter for
    /// `Quarterly` frequencies, calendar quarter of the end date otherwise.
    #[must_use]
    pub fn quarter(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        match self.freq.base() {
            PeriodFreq::Quarterly(_) => Some(self.ordinal.rem_euclid(4) + 1),
            _ => self.field_timestamp().quarter(),
        }
    }

    /// Fiscal year of the period (`pd.Period.qyear`). Returns `None` for `NaT`.
    #[must_use]
    pub fn qyear(&self) -> Option<i64> {
        if self.is_nat() {
            return None;
        }
        match self.freq.base() {
            PeriodFreq::Quarterly(_) => 1970_i64.checked_add(self.ordinal.div_euclid(4)),
            _ => self.year(),
        }
    }

    /// Day of the week (Monday=0, Sunday=6), matching `pd.Period.dayofweek`.
    #[must_use]
    pub fn dayofweek(&self) -> Option<i64> {
        self.field_timestamp().dayofweek()
    }

    /// Alias for [`dayofweek`](Self::dayofweek), matching `pd.Period.day_of_week`.
    #[must_use]
    pub fn day_of_week(&self) -> Option<i64> {
        self.dayofweek()
    }

    /// Alias for [`dayofweek`](Self::dayofweek), matching `pd.Period.weekday`.
    #[must_use]
    pub fn weekday(&self) -> Option<i64> {
        self.dayofweek()
    }

    /// Day of the year (1-366), matching `pd.Period.dayofyear`.
    #[must_use]
    pub fn dayofyear(&self) -> Option<i64> {
        self.field_timestamp().dayofyear()
    }

    /// Alias for [`dayofyear`](Self::dayofyear), matching `pd.Period.day_of_year`.
    #[must_use]
    pub fn day_of_year(&self) -> Option<i64> {
        self.dayofyear()
    }

    /// Number of days in the period's month (28-31), matching `pd.Period.days_in_month`.
    #[must_use]
    pub fn days_in_month(&self) -> Option<i64> {
        self.field_timestamp().days_in_month()
    }

    /// Alias for [`days_in_month`](Self::days_in_month), matching `pd.Period.daysinmonth`.
    #[must_use]
    pub fn daysinmonth(&self) -> Option<i64> {
        self.days_in_month()
    }

    /// ISO-8601 week number (1-53), matching `pd.Period.week`.
    #[must_use]
    pub fn week(&self) -> Option<i64> {
        self.field_timestamp().week()
    }

    /// Alias for [`week`](Self::week), matching `pd.Period.weekofyear`.
    #[must_use]
    pub fn weekofyear(&self) -> Option<i64> {
        self.week()
    }

    /// Whether the period's year is a leap year (`pd.Period.is_leap_year`).
    #[must_use]
    pub fn is_leap_year(&self) -> Option<bool> {
        self.field_timestamp().is_leap_year()
    }

    /// Parse common pandas `Period(...)` strings and infer the frequency.
    ///
    /// Supported forms mirror pandas' unambiguous scalar constructor cases:
    /// annual (`"2024"`), quarterly (`"2024Q1"`), monthly (`"2024-01"`),
    /// and daily (`"2024-01-15"`). The ordinal axes match pandas:
    /// 1970, 1970Q1, 1970-01, and 1970-01-01 all have ordinal 0.
    pub fn parse(s: &str) -> Result<Self, TypeError> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("nat") {
            return Ok(Self::new(i64::MIN, PeriodFreq::Daily));
        }

        if let Some((year, quarter)) = parse_quarter_period(trimmed) {
            let ordinal = year
                .checked_sub(1970)
                .and_then(|offset| offset.checked_mul(4))
                .and_then(|base| base.checked_add(i64::from(quarter) - 1))
                .ok_or_else(|| TypeError::ValueNotParseable {
                    value: s.to_owned(),
                    target: "Period".to_owned(),
                })?;
            return Ok(Self::new(ordinal, PeriodFreq::QUARTERLY));
        }

        if let Some((year, month, day)) = parse_ymd_period(trimmed) {
            let ordinal = Timestamp::days_from_ymd(year, i64::from(month), i64::from(day));
            return Ok(Self::new(ordinal, PeriodFreq::Daily));
        }

        if let Some((year, month)) = parse_year_month_period(trimmed) {
            let ordinal = year
                .checked_sub(1970)
                .and_then(|offset| offset.checked_mul(12))
                .and_then(|base| base.checked_add(i64::from(month) - 1))
                .ok_or_else(|| TypeError::ValueNotParseable {
                    value: s.to_owned(),
                    target: "Period".to_owned(),
                })?;
            return Ok(Self::new(ordinal, PeriodFreq::Monthly));
        }

        if let Some(year) = parse_annual_period(trimmed) {
            let ordinal = year
                .checked_sub(1970)
                .ok_or_else(|| TypeError::ValueNotParseable {
                    value: s.to_owned(),
                    target: "Period".to_owned(),
                })?;
            return Ok(Self::new(ordinal, PeriodFreq::ANNUAL));
        }

        Err(TypeError::ValueNotParseable {
            value: s.to_owned(),
            target: "Period".to_owned(),
        })
    }

    /// Pandas calendar string for this period, matching `str(pd.Period)`.
    ///
    /// Inverts the frequency-specific ordinal axes anchored at 1970:
    /// `1970`/`1970Q1`/`1970-01`/`1970-01-01`/`1970-01-01 00:00` all have
    /// ordinal 0. Returns `"NaT"` for the missing sentinel (`i64::MIN`).
    ///
    /// EVERY frequency is exact, Weekly and Business included.
    ///
    /// ⚠️ THOSE TWO ARE NOT INDEXED IN DAYS, which is what made them wrong until
    /// 08363d42f: a weekly ordinal counts WEEKS from the Monday 1969-12-22 and
    /// renders as the RANGE it spans (`2024-03-11/2024-03-17`), and a business
    /// ordinal counts BUSINESS DAYS at five per week. Both used to be handed to
    /// `civil_from_days`, which reads its argument as days since the epoch, so
    /// ordinal 2829 rendered `1977-09-30` instead of the week of 2024-03-15.
    ///
    /// The note that used to sit here called them "best-effort" and said neither
    /// was "reachable through the current parse/cast paths". The first half was
    /// a real limitation; the second was too narrow a survey. [`Self::parse`]
    /// indeed cannot produce them and neither can `cast_scalar` — but
    /// `DatetimeIndex::to_period("W")` builds them directly, and fp-index then
    /// renders those values through `Display` in `PeriodIndex::format`,
    /// `to_index`, `to_flat_index`, the `.str` accessor and the `get_loc` error
    /// message. The frequencies were unreachable only from the two paths the
    /// note happened to check.
    #[must_use]
    pub fn calendar_string(&self) -> String {
        let mut rendered = String::new();
        // `fmt::Write for String` is infallible.
        let _ = self.write_calendar(&mut rendered);
        rendered
    }

    fn write_calendar(&self, rendered: &mut impl std::fmt::Write) -> std::fmt::Result {
        if self.ordinal == i64::MIN {
            return rendered.write_str("NaT");
        }
        let ord = self.ordinal;
        match self.freq.base() {
            // An anchored year or quarter is labelled by the fiscal year its
            // ordinal counts (Period('2024', 'Y-JUN') ends 2024-06-30), so
            // the label does not depend on the anchor.
            PeriodFreq::Annual(_) => {
                let year = 1970 + ord;
                write!(rendered, "{year}")
            }
            PeriodFreq::Quarterly(_) => {
                let year = 1970 + ord.div_euclid(4);
                let quarter = ord.rem_euclid(4) + 1;
                write!(rendered, "{year}Q{quarter}")
            }
            PeriodFreq::Monthly => {
                let year = 1970 + ord.div_euclid(12);
                let month = ord.rem_euclid(12) + 1;
                write!(rendered, "{year:04}-{month:02}")
            }
            PeriodFreq::Daily => {
                let (y, m, d) = civil_from_days(ord);
                write!(rendered, "{y:04}-{m:02}-{d:02}")
            }
            // ⚠️ NOT DAYS SINCE THE EPOCH. A business ordinal counts BUSINESS
            // DAYS — five per week — so handing it to `civil_from_days` (which
            // wants a day count) put the label decades out: ordinal 14141 is
            // 2024-03-15 and rendered as 2008-09-19.
            //
            // The forward map in fp-index is
            //     days.div_euclid(7) * 5 + {Thu:0, Fri:1, Mon:2, Tue:3, Wed:4}
            // measured against pandas at every sampled date, so this is its
            // inverse: five ordinals per seven days, with the remainder naming a
            // weekday offset from the Thursday the epoch falls on.
            PeriodFreq::Business => {
                const WEEKDAY_OFFSET: [i64; 5] = [0, 1, 4, 5, 6];
                // Euclidean, so a pre-epoch ordinal keeps a remainder in 0..5:
                // ordinal -1 is 1969-12-31, not a negative weekday index.
                let offset = WEEKDAY_OFFSET[ord.rem_euclid(5) as usize];
                let days = ord.div_euclid(5).saturating_mul(7).saturating_add(offset);
                let (y, m, d) = civil_from_days(days);
                write!(rendered, "{y:04}-{m:02}-{d:02}")
            }
            // ⚠️ TWO BUGS IN ONE ARM. A weekly ordinal counts WEEKS from the
            // Monday 1969-12-22 (ten days before the epoch), and pandas renders a
            // weekly period as the RANGE it spans, not as one date:
            //     Period('2024-03-15', 'W') -> '2024-03-11/2024-03-17'
            // ordinal 2829, which this arm rendered as '1977-09-30'.
            //
            // fp-frame's `format_period_label` already produced the range form
            // for the same freq, so the two renderers disagreed on every weekly
            // period; this makes them agree.
            PeriodFreq::Weekly(_) => {
                // Days-since-epoch of the anchor Monday 1969-12-22; a week
                // ending on another weekday starts that many days later
                // (W-MON weeks run Tuesday..Monday).
                const WEEK_ANCHOR_DAY: i64 = -10;
                let start = ord
                    .saturating_mul(7)
                    .saturating_add(WEEK_ANCHOR_DAY + self.freq.week_start_shift());
                let (sy, sm, sd) = civil_from_days(start);
                let (ey, em, ed) = civil_from_days(start.saturating_add(6));
                write!(rendered, "{sy:04}-{sm:02}-{sd:02}/{ey:04}-{em:02}-{ed:02}")
            }
            PeriodFreq::Hourly => {
                let (y, m, d) = civil_from_days(ord.div_euclid(24));
                let hour = ord.rem_euclid(24);
                write!(rendered, "{y:04}-{m:02}-{d:02} {hour:02}:00")
            }
            PeriodFreq::Minutely => {
                let day = ord.div_euclid(1440);
                let mins = ord.rem_euclid(1440);
                let (y, m, d) = civil_from_days(day);
                write!(
                    rendered,
                    "{y:04}-{m:02}-{d:02} {:02}:{:02}",
                    mins / 60,
                    mins % 60
                )
            }
            PeriodFreq::Secondly => {
                let day = ord.div_euclid(86_400);
                let secs = ord.rem_euclid(86_400);
                let (y, m, d) = civil_from_days(day);
                write!(
                    rendered,
                    "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
                    secs / 3600,
                    (secs % 3600) / 60,
                    secs % 60
                )
            }
            // The three sub-second frequencies differ only in the divisor and
            // the FIXED fraction width -- pandas pads to the full width and
            // never trims trailing zeros. MEASURED on 2024-03-15 10:30:45.123456789:
            //     ms -> "2024-03-15 10:30:45.123"
            //     us -> "2024-03-15 10:30:45.123456"
            //     ns -> "2024-03-15 10:30:45.123456789"
            PeriodFreq::Milliseconds | PeriodFreq::Microseconds | PeriodFreq::Nanoseconds => {
                let (per_sec, width) = match self.freq.base() {
                    PeriodFreq::Milliseconds => (1_000_i64, 3_usize),
                    PeriodFreq::Microseconds => (1_000_000_i64, 6_usize),
                    _ => (1_000_000_000_i64, 9_usize),
                };
                // 86_400 * 1e9 = 8.64e13 -- the widest of these is well inside i64.
                let per_day = 86_400 * per_sec;
                let day = ord.div_euclid(per_day);
                let rest = ord.rem_euclid(per_day);
                let secs = rest / per_sec;
                let frac = rest % per_sec;
                let (y, m, d) = civil_from_days(day);
                write!(
                    rendered,
                    "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{:0width$}",
                    secs / 3600,
                    (secs % 3600) / 60,
                    secs % 60,
                    frac,
                    width = width
                )
            }
            PeriodFreq::Multiple(_) => Self::new(ord, self.freq.base()).write_calendar(rendered),
        }
    }
}

/// Convert a day count (days since 1970-01-01) to a proleptic-Gregorian
/// `(year, month, day)`, using Howard Hinnant's civil-from-days algorithm
/// (same kernel as `Timestamp::isoformat`); the year astronomical (0 is 1
/// BC).
#[must_use]
pub fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let days = days_since_epoch + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

fn parse_annual_period(value: &str) -> Option<i64> {
    (value.len() == 4 && value.chars().all(|ch| ch.is_ascii_digit()))
        .then(|| value.parse::<i64>().ok())
        .flatten()
}

fn parse_year_month_period(value: &str) -> Option<(i64, u32)> {
    let (year, month) = value.split_once('-')?;
    if year.len() != 4 || month.len() != 2 {
        return None;
    }
    let year = year.parse::<i64>().ok()?;
    let month = month.parse::<u32>().ok()?;
    (1..=12).contains(&month).then_some((year, month))
}

fn parse_ymd_period(value: &str) -> Option<(i64, u32, u32)> {
    let mut parts = value.split('-');
    let year = parts.next()?;
    let month = parts.next()?;
    let day = parts.next()?;
    if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let year = year.parse::<i64>().ok()?;
    let month = month.parse::<u32>().ok()?;
    let day = day.parse::<u32>().ok()?;
    (1..=days_in_month(year, month)?)
        .contains(&day)
        .then_some((year, month, day))
}

fn parse_quarter_period(value: &str) -> Option<(i64, u32)> {
    let (year, quarter) = value.split_once('Q').or_else(|| value.split_once('q'))?;
    if year.len() != 4 || quarter.len() != 1 {
        return None;
    }
    let year = year.parse::<i64>().ok()?;
    let quarter = quarter.parse::<u32>().ok()?;
    (1..=4).contains(&quarter).then_some((year, quarter))
}

impl std::fmt::Display for Period {
    /// Pandas `str(Period)` form: the calendar string (`2024`, `2024Q1`,
    /// `2024-03`, `2024-01-15`, ...). NaT (ordinal `i64::MIN`) renders `NaT`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.write_calendar(f)
    }
}

/// Build `periods` consecutive Periods starting at `start`.
///
/// Matches `pd.period_range(start, periods=N, freq=start.freq)` for the
/// count-based form. The frequency is taken from `start` — pandas requires
/// `freq` to match when both are passed; mismatches are an error in
/// pandas, but here we sidestep ambiguity by deriving from `start.freq`.
///
/// Per br-frankenpandas-2jef (epoj Phase 2). Pure ordinal arithmetic — no
/// calendar conversion (Phase 3 wires chrono). `periods=0` returns empty.
///
/// ```
/// use fp_types::{period_range, Period, PeriodFreq};
/// let q1 = Period::new(216, PeriodFreq::QUARTERLY);
/// let year = period_range(q1, 4);
/// assert_eq!(year.len(), 4);
/// assert_eq!(year[0].ordinal, 216);
/// assert_eq!(year[3].ordinal, 219);
/// ```
#[must_use]
pub fn period_range(start: Period, periods: usize) -> Vec<Period> {
    (0..periods).map(|i| start.shift(i as i64)).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        DType, Interval, IntervalClosed, NullKind, Period, PeriodFreq, Scalar, SparseDType,
        cast_scalar, common_dtype, infer_dtype,
    };

    /// A host value for the tests: a named thing, equal by name, unhashable
    /// when the name is empty.
    struct Named(&'static str);

    impl super::HostObject for Named {
        fn host_eq(&self, other: &dyn super::HostObject) -> bool {
            other
                .as_any()
                .downcast_ref::<Named>()
                .is_some_and(|other| other.0 == self.0)
        }
        fn host_repr(&self) -> String {
            format!("Named({:?})", self.0)
        }
        fn host_str(&self) -> String {
            self.0.to_owned()
        }
        fn host_hash(&self) -> Option<u64> {
            (!self.0.is_empty()).then_some(self.0.len() as u64)
        }
        // Names starting with '!' cannot be ordered (as a date against a time).
        fn host_cmp(&self, other: &dyn super::HostObject) -> Option<std::cmp::Ordering> {
            let other = other.as_any().downcast_ref::<Named>()?;
            (!self.0.starts_with('!') && !other.0.starts_with('!')).then(|| self.0.cmp(other.0))
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn host_values_block_workers_only_under_a_declared_host_lock_4qg5w_13() {
        use std::sync::atomic::Ordering;

        use super::{HostValue, LIVE_HOST_VALUES, workers_blocked};
        // The rule: inline only when a host lock may be held AND a host value
        // is alive. NEGATIVE: without a declared lock (pure Rust callers, this
        // test process) nothing is blocked however many host values live.
        assert!(workers_blocked(true, 1));
        assert!(!workers_blocked(true, 0));
        assert!(!workers_blocked(false, 3));
        // The count: non-zero while a handle is held, clones included (other
        // tests may hold host values concurrently, so only "alive while held"
        // is asserted, never "dead after drop"; the lock is never declared
        // here, so no concurrent test loses its workers).
        let first = HostValue::new(Named("held"));
        assert!(LIVE_HOST_VALUES.load(Ordering::Relaxed) > 0);
        let clone = first.clone();
        drop(first);
        assert!(LIVE_HOST_VALUES.load(Ordering::Relaxed) > 0);
        assert_eq!(clone.object().host_str(), "held");
    }

    #[test]
    fn object_cells_order_like_python_then_totally_fvsao_66() {
        use std::cmp::Ordering;

        use super::{HostValue, ObjectValue};
        let host = |name: &'static str| ObjectValue::Host(HostValue::new(Named(name)));
        let list = |items: Vec<Scalar>| ObjectValue::list(items);
        // Host values order as the host orders them (a date before a later
        // date), not by their reprs.
        assert_eq!(host("a").python_cmp(&host("b")), Some(Ordering::Less));
        assert!(host("b") > host("a"));
        assert_eq!(host("a").cmp(&host("a")), Ordering::Equal);
        // Lists item by item, numbers by value (1 < 10, where the reprs sort
        // "10" first), a shorter prefix first.
        let one_ten = list(vec![Scalar::Int64(1), Scalar::Int64(10)]);
        let one_two = list(vec![Scalar::Int64(1), Scalar::Int64(2)]);
        assert_eq!(one_two.python_cmp(&one_ten), Some(Ordering::Less));
        assert!(list(vec![Scalar::Int64(1)]) < one_two);
        // Python's 1 == 1.0: an equal item pair is skipped, not the answer.
        let mixed = list(vec![Scalar::Float64(1.0), Scalar::Int64(3)]);
        assert_eq!(one_two.python_cmp(&mixed), Some(Ordering::Less));
        // Where Python raises there is no python_cmp, but the total order
        // still separates the cells: a list before a host value, then reprs.
        assert_eq!(one_two.python_cmp(&host("a")), None);
        assert!(one_two < host("a"));
        assert_eq!(host("!z").python_cmp(&host("!a")), None);
        assert!(host("!a") < host("!z"));
        let text = list(vec![Scalar::Utf8("a".to_owned())]);
        assert_eq!(one_two.python_cmp(&text), None);
        assert_ne!(one_two.cmp(&text), Ordering::Equal);
        // NEGATIVE: unequal cells that print alike are never Equal (NaN is not
        // equal to itself), so an ordered map cannot merge them.
        let nan = || list(vec![Scalar::Float64(f64::NAN)]);
        let (first, second) = (nan(), nan());
        assert_ne!(first, second);
        assert_ne!(first.cmp(&second), Ordering::Equal);
        assert_eq!(first.cmp(&second), second.cmp(&first).reverse());
    }

    #[test]
    fn bytes_cells_print_order_and_serialize_like_python_bytes_4qg5w_8() {
        use std::cmp::Ordering;

        use super::ObjectValue;
        let bytes = |data: &[u8]| Scalar::Object(ObjectValue::bytes(data.to_vec()));
        // Python's repr: single quotes unless the bytes hold a ' and no ",
        // \xNN for the unprintable, \\ \t \n \r escaped.
        assert_eq!(bytes(b"ab").python_repr(), "b'ab'");
        assert_eq!(bytes(b"a'b").python_repr(), "b\"a'b\"");
        assert_eq!(bytes(b"a'\"").python_repr(), "b'a\\'\"'");
        assert_eq!(bytes(b"\x00\t\\\xff").python_repr(), "b'\\x00\\t\\\\\\xff'");
        assert_eq!(bytes(b"ab").python_type_name(), "bytes");
        // Ordered byte by byte, a prefix first; never equal to a str.
        assert_eq!(bytes(b"ab").python_cmp(&bytes(b"b")), Some(Ordering::Less));
        assert_eq!(bytes(b"a").python_cmp(&bytes(b"ab")), Some(Ordering::Less));
        assert_eq!(bytes(b"a").python_cmp(&Scalar::Utf8("a".to_owned())), None);
        assert_ne!(bytes(b"a"), Scalar::Utf8("a".to_owned()));
        assert!(!bytes(b"").to_bool().unwrap());
        // The serde form the conformance fixtures carry, both ways.
        let json = serde_json::to_string(&bytes(b"hi")).unwrap();
        assert_eq!(json, r#"{"kind":"object","value":{"bytes":[104,105]}}"#);
        let back: Scalar = serde_json::from_str(&json).unwrap();
        assert_eq!(back, bytes(b"hi"));
        // NEGATIVE: a list cell still (de)serializes as its items.
        let list: Scalar =
            serde_json::from_str(r#"{"kind":"object","value":[{"kind":"int64","value":1}]}"#)
                .unwrap();
        assert_eq!(
            list,
            Scalar::Object(ObjectValue::list(vec![Scalar::Int64(1)]))
        );
    }

    #[test]
    fn values_order_and_name_their_types_as_python_does_fvsao_71() {
        use std::cmp::Ordering;

        use super::{HostValue, ObjectValue};
        let text = |value: &str| Scalar::Utf8(value.to_owned());
        let host =
            |name: &'static str| Scalar::Object(ObjectValue::Host(HostValue::new(Named(name))));
        let list = |items: Vec<Scalar>| Scalar::Object(ObjectValue::list(items));
        // Numbers across kinds by value, text by code point, instants,
        // intervals by (left, right), cells as the host orders them.
        assert_eq!(
            Scalar::Bool(true).python_cmp(&Scalar::Float64(1.5)),
            Some(Ordering::Less)
        );
        assert_eq!(
            Scalar::Int64(2).python_cmp(&Scalar::Float64(2.0)),
            Some(Ordering::Equal)
        );
        assert_eq!(text("b").python_cmp(&text("a")), Some(Ordering::Greater));
        assert_eq!(
            Scalar::Datetime64(5).python_cmp(&Scalar::Datetime64(9)),
            Some(Ordering::Less)
        );
        let interval = |left: f64, right: f64| {
            Scalar::Interval(Interval::new(left, right, IntervalClosed::Right))
        };
        assert_eq!(
            interval(0.0, 5.0).python_cmp(&interval(0.0, 2.0)),
            Some(Ordering::Greater)
        );
        assert_eq!(host("a").python_cmp(&host("b")), Some(Ordering::Less));
        // NEGATIVES: what Python cannot order - a str and an int, an instant
        // and a duration, a cell and a number, unorderable host values.
        assert_eq!(text("a").python_cmp(&Scalar::Int64(1)), None);
        assert_eq!(
            Scalar::Datetime64(1).python_cmp(&Scalar::Timedelta64(1)),
            None
        );
        assert_eq!(host("a").python_cmp(&Scalar::Int64(1)), None);
        assert_eq!(host("!a").python_cmp(&host("b")), None);
        // Their types as Python's TypeError names them; a host value by its
        // host (the default for a host that cannot say is 'object'), a list
        // pair by the first unequal items it holds.
        assert_eq!(text("a").python_type_name(), "str");
        assert_eq!(Scalar::Bool(true).python_type_name(), "bool");
        assert_eq!(Scalar::Datetime64(1).python_type_name(), "Timestamp");
        assert_eq!(list(vec![]).python_type_name(), "list");
        assert_eq!(host("a").python_type_name(), "object");
        let (left, right) = list(vec![Scalar::Int64(1), Scalar::Int64(2)])
            .python_cmp_type_names(&list(vec![Scalar::Int64(1), text("x")]));
        assert_eq!((left.as_str(), right.as_str()), ("int", "str"));
        let (left, right) = text("a").python_cmp_type_names(&list(vec![]));
        assert_eq!((left.as_str(), right.as_str()), ("str", "list"));
    }

    #[test]
    fn object_cells_print_compare_and_hash_like_python_fvsao_33() {
        use std::hash::{Hash, Hasher};

        use super::{HostValue, ObjectValue};
        let hash = |value: &ObjectValue| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        };
        let list = ObjectValue::list(vec![
            Scalar::Int64(1),
            Scalar::Utf8("a".to_owned()),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(2.0),
            Scalar::Object(ObjectValue::list(vec![Scalar::Utf8("b".to_owned())])),
        ]);
        // repr / str (astype(str), writers) quote strings; pandas' display
        // (pprint) does not.
        assert_eq!(list.repr(), "[1, 'a', None, 2.0, ['b']]");
        assert_eq!(list.to_string(), "[1, 'a', None, 2.0, ['b']]");
        assert_eq!(list.pprint(), "[1, a, None, 2.0, [b]]");
        // An object cell is object data (pandas' object dtype, Utf8 here).
        assert_eq!(Scalar::Object(list.clone()).dtype(), DType::Utf8);
        assert!(!Scalar::Object(list.clone()).is_missing());
        // Equal lists are equal and hash alike; a different item is not
        // equal; a list never equals a host value.
        let same = ObjectValue::list(list.as_list().unwrap().to_vec());
        assert_eq!(list, same);
        assert_eq!(hash(&list), hash(&same));
        let other = ObjectValue::list(vec![Scalar::Int64(1)]);
        assert_ne!(list, other);
        let host = ObjectValue::Host(HostValue::new(Named("x")));
        assert_ne!(list, host);
        // Host values compare and print through the host.
        assert_eq!(host, ObjectValue::Host(HostValue::new(Named("x"))));
        assert_ne!(host, ObjectValue::Host(HostValue::new(Named("y"))));
        assert_eq!(host.repr(), "Named(\"x\")");
        assert_eq!(host.to_string(), "x");
        // Python truth: an empty list is false, a host value true.
        assert!(
            !Scalar::Object(ObjectValue::list(Vec::new()))
                .to_bool()
                .unwrap()
        );
        assert!(Scalar::Object(host.clone()).to_bool().unwrap());
        // A list is not a number.
        assert!(Scalar::Object(list.clone()).to_f64().is_err());
        // A list cell serializes as its items and reads back; a host value
        // refuses to serialize.
        let json = serde_json::to_string(&Scalar::Object(other.clone())).unwrap();
        assert_eq!(
            serde_json::from_str::<Scalar>(&json).unwrap(),
            Scalar::Object(other)
        );
        assert!(serde_json::to_string(&Scalar::Object(host)).is_err());
    }

    #[test]
    fn a_host_cell_displays_by_its_pprint_and_stringifies_by_its_str() {
        use super::{HostValue, ObjectValue};

        /// A host tuple: Python's str quotes its items, pandas' display not.
        struct Pair;
        impl super::HostObject for Pair {
            fn host_eq(&self, _other: &dyn super::HostObject) -> bool {
                false
            }
            fn host_repr(&self) -> String {
                "('a', 1)".to_owned()
            }
            fn host_str(&self) -> String {
                "('a', 1)".to_owned()
            }
            fn host_pprint(&self) -> String {
                "(a, 1)".to_owned()
            }
            fn host_hash(&self) -> Option<u64> {
                None
            }
            fn host_cmp(&self, _other: &dyn super::HostObject) -> Option<std::cmp::Ordering> {
                None
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        let pair = ObjectValue::Host(HostValue::new(Pair));
        assert_eq!(pair.pprint(), "(a, 1)");
        // Inside a list cell too.
        let list = ObjectValue::list(vec![Scalar::Object(pair.clone())]);
        assert_eq!(list.pprint(), "[(a, 1)]");
        // NEGATIVE: str (astype(str), writers) stays the host's str.
        assert_eq!(pair.to_string(), "('a', 1)");
        // NEGATIVE: a host without its own pprint displays by its str.
        let named = ObjectValue::Host(HostValue::new(Named("x")));
        assert_eq!(named.pprint(), "x");
    }

    #[test]
    fn float64_json_spells_infinity_and_round_trips() {
        // br-frankenpandas-rc0923-epic-rust-parity-bugs-4qg5w.3: serde_json
        // wrote +-inf as `null` and could not read it back, so pandas'
        // division-by-zero answers could not reach a fixture.
        let json = |s: &Scalar| serde_json::to_string(s).expect("serialize");
        let back = |text: &str| serde_json::from_str::<Scalar>(text);
        assert_eq!(
            json(&Scalar::Float64(f64::INFINITY)),
            r#"{"kind":"float64","value":"inf"}"#
        );
        assert_eq!(
            json(&Scalar::Float64(f64::NEG_INFINITY)),
            r#"{"kind":"float64","value":"-inf"}"#
        );
        // Unchanged spellings: finite numbers, -0.0, and NaN as null.
        assert_eq!(
            json(&Scalar::Float64(1.5)),
            r#"{"kind":"float64","value":1.5}"#
        );
        assert_eq!(
            json(&Scalar::Float64(-0.0)),
            r#"{"kind":"float64","value":-0.0}"#
        );
        assert_eq!(
            json(&Scalar::Float64(f64::NAN)),
            r#"{"kind":"float64","value":null}"#
        );
        for value in [f64::INFINITY, f64::NEG_INFINITY, 1.5, -2.25e300] {
            let scalar = Scalar::Float64(value);
            assert_eq!(back(&json(&scalar)).expect("round trip"), scalar);
        }
        let negative_zero = back(r#"{"kind":"float64","value":-0.0}"#).expect("-0.0");
        assert!(matches!(negative_zero, Scalar::Float64(v) if v == 0.0 && v.is_sign_negative()));
        assert!(matches!(
            back(r#"{"kind":"float64","value":null}"#).expect("null"),
            Scalar::Float64(v) if v.is_nan()
        ));
        // Anything else is an error, not a silent NaN.
        assert!(back(r#"{"kind":"float64","value":"Infinity"}"#).is_err());
        assert!(back(r#"{"kind":"float64","value":"1.5"}"#).is_err());
    }

    /// br-frankenpandas-ay8o9: Scalar::semantic_cmp underpins ALL ordering in
    /// the library (sort, min/max, is_monotonic, searchsorted, groupby key
    /// order) and is the reference the differential harnesses rely on. Property
    /// test of its total-order axioms over finite/non-NaT same-dtype scalars,
    /// plus the intentional NaN degeneracy. Deterministic seeded LCG — no rand
    /// crate, no mocks.
    /// br-frankenpandas-767ak: extends ay8o9's NaN pinning to the temporal NAT
    /// sentinels (i64::MIN). semantic_cmp treats NAT as degenerate (Equal to all
    /// same-dtype), which is why temporal ordering ops must treat NAT as missing.
    #[test]
    fn semantic_cmp_cross_numeric_int_float_cdpai() {
        // Property (br-frankenpandas-cdpai): semantic_cmp compares Int64 vs Float64
        // as f64, antisymmetric across the operand order. Seeded LCG, no mocks.
        use std::cmp::Ordering;
        let mut st: u64 = 0xc205_a1b2_c3d4_e5f6;
        let mut next = || {
            st = st
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (st >> 33) as u32
        };
        for _ in 0..3000u32 {
            let i = (next() % 21) as i64 - 10;
            let f = (next() % 400) as f64 / 20.0 - 10.0; // finite
            let exp = (i as f64).partial_cmp(&f).unwrap();
            assert_eq!(Scalar::Int64(i).semantic_cmp(&Scalar::Float64(f)), exp);
            assert_eq!(
                Scalar::Float64(f).semantic_cmp(&Scalar::Int64(i)),
                exp.reverse()
            );
        }
        // Exact int/float equality compares Equal in both directions.
        assert_eq!(
            Scalar::Int64(5).semantic_cmp(&Scalar::Float64(5.0)),
            Ordering::Equal
        );
        assert_eq!(
            Scalar::Float64(5.0).semantic_cmp(&Scalar::Int64(5)),
            Ordering::Equal
        );
        assert_eq!(
            Scalar::Int64(3).semantic_cmp(&Scalar::Float64(3.5)),
            Ordering::Less
        );
        assert_eq!(
            Scalar::Int64(4).semantic_cmp(&Scalar::Float64(3.5)),
            Ordering::Greater
        );
    }

    #[test]
    fn semantic_cmp_nat_degeneracy_temporal_767ak() {
        use std::cmp::Ordering;
        const NAT: i64 = i64::MIN;

        // Timedelta64 NAT is degenerate (Equal to finite and to itself).
        let td_nat = Scalar::Timedelta64(NAT);
        for v in [-3i64, 0, 5, 99] {
            let td = Scalar::Timedelta64(v);
            assert_eq!(td_nat.semantic_cmp(&td), Ordering::Equal, "td NAT vs {v}");
            assert_eq!(td.semantic_cmp(&td_nat), Ordering::Equal, "td {v} vs NAT");
        }
        assert_eq!(td_nat.semantic_cmp(&td_nat), Ordering::Equal);

        // Datetime64 NAT likewise.
        let dt_nat = Scalar::Datetime64(NAT);
        for v in [-3i64, 0, 5, 99] {
            let dt = Scalar::Datetime64(v);
            assert_eq!(dt_nat.semantic_cmp(&dt), Ordering::Equal, "dt NAT vs {v}");
            assert_eq!(dt.semantic_cmp(&dt_nat), Ordering::Equal, "dt {v} vs NAT");
        }
        assert_eq!(dt_nat.semantic_cmp(&dt_nat), Ordering::Equal);

        // Non-NAT temporal values order normally (reflexive, antisymmetric, lt).
        for (a, b) in [(1i64, 2i64), (5, 5), (9, -1)] {
            let (ta, tb) = (Scalar::Timedelta64(a), Scalar::Timedelta64(b));
            assert_eq!(ta.semantic_cmp(&ta), Ordering::Equal);
            assert_eq!(ta.semantic_cmp(&tb), b.cmp(&a).reverse()); // a.cmp(b)
            assert_eq!(ta.semantic_cmp(&tb), a.cmp(&b));
            let (da, db) = (Scalar::Datetime64(a), Scalar::Datetime64(b));
            assert_eq!(da.semantic_cmp(&db), a.cmp(&b));
        }
    }

    fn semantic_cmp_cross_variant_values_d5ikg() -> [Scalar; 9] {
        [
            Scalar::Null(NullKind::Null),
            Scalar::Bool(true),
            Scalar::Int64(-7),
            Scalar::Float64(3.5),
            Scalar::Utf8("mixed".to_owned()),
            Scalar::Timedelta64(11),
            Scalar::Datetime64(1_735_732_800_123_456_789),
            Scalar::Period(Period::new(649, PeriodFreq::Monthly)),
            Scalar::Interval(Interval::new(-1.5, 2.5, IntervalClosed::Right)),
        ]
    }

    fn semantic_cmp_uses_debug_fallback_d5ikg(left: &Scalar, right: &Scalar) -> bool {
        !matches!(
            (left, right),
            (Scalar::Int64(_), Scalar::Float64(_)) | (Scalar::Float64(_), Scalar::Int64(_))
        )
    }

    #[test]
    fn semantic_cmp_cross_variant_matches_debug_order_d5ikg() {
        let values = semantic_cmp_cross_variant_values_d5ikg();
        for (left_index, left) in values.iter().enumerate() {
            for (right_index, right) in values.iter().enumerate() {
                if left_index != right_index && semantic_cmp_uses_debug_fallback_d5ikg(left, right)
                {
                    assert_eq!(
                        left.semantic_cmp(right),
                        format!("{left:?}").cmp(&format!("{right:?}")),
                        "cross-variant order mismatch: {left:?} vs {right:?}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "foreground release attribution harness"]
    fn semantic_cmp_cross_variant_debug_alloc_ab_d5ikg() {
        use std::cmp::Ordering;

        const BATCH: usize = 4_096;
        const BLOCKS: usize = 9;

        fn former(left: &Scalar, right: &Scalar) -> Ordering {
            format!("{left:?}").cmp(&format!("{right:?}"))
        }

        fn candidate(left: &Scalar, right: &Scalar) -> Ordering {
            left.semantic_cmp(right)
        }

        fn elapsed(values: &[Scalar], compare: fn(&Scalar, &Scalar) -> Ordering) -> u128 {
            let mut less = 0usize;
            let started = std::time::Instant::now();
            for _ in 0..BATCH {
                for (left_index, left) in values.iter().enumerate() {
                    for (right_index, right) in values.iter().enumerate() {
                        if left_index != right_index
                            && semantic_cmp_uses_debug_fallback_d5ikg(left, right)
                            && compare(std::hint::black_box(left), std::hint::black_box(right))
                                == Ordering::Less
                        {
                            less += 1;
                        }
                    }
                }
            }
            std::hint::black_box(less);
            started.elapsed().as_nanos()
        }

        fn median(samples: &mut [u128]) -> u128 {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        let values = semantic_cmp_cross_variant_values_d5ikg();

        for (left_index, left) in values.iter().enumerate() {
            for (right_index, right) in values.iter().enumerate() {
                if left_index != right_index && semantic_cmp_uses_debug_fallback_d5ikg(left, right)
                {
                    assert_eq!(
                        former(left, right),
                        candidate(left, right),
                        "cross-variant order mismatch: {left:?} vs {right:?}"
                    );
                }
            }
        }

        std::hint::black_box(elapsed(&values, former));
        std::hint::black_box(elapsed(&values, candidate));

        let mut former_samples = Vec::with_capacity(BLOCKS * 2);
        let mut candidate_samples = Vec::with_capacity(BLOCKS * 2);
        for block in 0..BLOCKS {
            if block.is_multiple_of(2) {
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, candidate));
                candidate_samples.push(elapsed(&values, candidate));
                former_samples.push(elapsed(&values, former));
            } else {
                candidate_samples.push(elapsed(&values, candidate));
                former_samples.push(elapsed(&values, former));
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, candidate));
            }
        }

        let former_p50 = median(&mut former_samples);
        let candidate_p50 = median(&mut candidate_samples);
        eprintln!(
            "semantic_cmp_cross_variant_debug_alloc former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} speedup={:.6}",
            former_p50 as f64 / candidate_p50 as f64
        );
    }

    #[test]
    fn semantic_cmp_total_order_axioms_ay8o9() {
        use std::cmp::Ordering;

        let mut state: u64 = 0xc0ff_eeba_df00_d123;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        for iter in 0..6000u32 {
            let dt = next() % 4;
            // Build a same-dtype, finite, non-NaT scalar from a random u32.
            let mk = |r: u32| match dt {
                0 => Scalar::Int64((r % 11) as i64 - 5),
                // finite, in -5.0..=5.0 by 0.5 — no NaN/inf.
                1 => Scalar::Float64(f64::from((r % 21) as i32 - 10) / 2.0),
                2 => Scalar::Utf8(format!("s{}", r % 5)),
                _ => Scalar::Bool(r.is_multiple_of(2)),
            };
            let a = mk(next());
            let b = mk(next());
            let c = mk(next());
            let ctx = format!("iter={iter} a={a:?} b={b:?} c={c:?}");

            // Reflexivity.
            assert_eq!(a.semantic_cmp(&a), Ordering::Equal, "reflexive {ctx}");
            // Antisymmetry.
            assert_eq!(
                a.semantic_cmp(&b),
                b.semantic_cmp(&a).reverse(),
                "antisymmetric {ctx}"
            );
            // le / ge / eq consistency with the ordering.
            let ab = a.semantic_cmp(&b);
            assert_eq!(
                a.semantic_le(&b),
                ab != Ordering::Greater,
                "le-consistent {ctx}"
            );
            assert_eq!(
                a.semantic_ge(&b),
                ab != Ordering::Less,
                "ge-consistent {ctx}"
            );
            assert_eq!(
                a.semantic_le(&b) && a.semantic_ge(&b),
                ab == Ordering::Equal,
                "le&ge<=>eq {ctx}"
            );
            // Transitivity: a<=b && b<=c  =>  a<=c.
            if a.semantic_cmp(&b) != Ordering::Greater && b.semantic_cmp(&c) != Ordering::Greater {
                assert_ne!(a.semantic_cmp(&c), Ordering::Greater, "transitivity {ctx}");
            }
        }

        // Pin the intentional NaN degeneracy: a Float64 NaN compares Equal to
        // every finite Float64 (and to itself) — this is why ordering ops must
        // treat NaN as missing rather than relying on semantic_cmp to order it.
        let nan = Scalar::Float64(f64::NAN);
        for v in [
            Scalar::Float64(-3.5),
            Scalar::Float64(0.0),
            Scalar::Float64(7.25),
        ] {
            assert_eq!(nan.semantic_cmp(&v), Ordering::Equal, "NaN cmp finite");
            assert_eq!(v.semantic_cmp(&nan), Ordering::Equal, "finite cmp NaN");
        }
        assert_eq!(nan.semantic_cmp(&nan), Ordering::Equal, "NaN cmp NaN");
    }

    /// br-frankenpandas-be314: common_dtype is the dtype-promotion lattice
    /// underpinning every binary op, alignment, and concat (dtype coercion is a
    /// crown-jewel correctness area). Exhaustively (all 14x14 DType pairs) assert
    /// its lattice axioms — an asymmetric arm would make df1+df2 and df2+df1
    /// disagree on dtype.
    #[test]
    fn common_dtype_lattice_axioms_be314() {
        let all: [DType; 14] = [
            DType::Null,
            DType::Bool,
            DType::BoolNullable,
            DType::Int64,
            DType::Int64Nullable,
            DType::Float64,
            // br-frankenpandas-qkqfb: a new variant is only safe once the
            // commutativity and associativity sweeps below cover it.
            DType::Float64Nullable,
            DType::Utf8,
            DType::Categorical,
            DType::Timedelta64,
            DType::datetime64_naive(),
            DType::Period,
            DType::Interval,
            DType::Sparse,
        ];

        for a in &all {
            // Idempotence: a promoted with itself is itself.
            assert_eq!(
                common_dtype(a.clone(), a.clone()),
                Ok(a.clone()),
                "idempotent {a:?}"
            );
            // Null is the identity element of the promotion lattice.
            assert_eq!(
                common_dtype(DType::Null, a.clone()),
                Ok(a.clone()),
                "null-left identity {a:?}"
            );
            assert_eq!(
                common_dtype(a.clone(), DType::Null),
                Ok(a.clone()),
                "null-right identity {a:?}"
            );

            for b in &all {
                // Commutativity: same Ok value AND same ok-ness. An asymmetric
                // match arm would make binary-op output dtype order-dependent.
                assert_eq!(
                    common_dtype(a.clone(), b.clone()).ok(),
                    common_dtype(b.clone(), a.clone()).ok(),
                    "commutative value {a:?},{b:?}"
                );
                assert_eq!(
                    common_dtype(a.clone(), b.clone()).is_ok(),
                    common_dtype(b.clone(), a.clone()).is_ok(),
                    "commutative ok-ness {a:?},{b:?}"
                );
            }
        }

        // Associativity over the Ok-closed subset: when both nestings succeed,
        // promotion order must not change the result.
        for a in &all {
            for b in &all {
                for c in &all {
                    if let (Ok(ab), Ok(bc)) = (
                        common_dtype(a.clone(), b.clone()),
                        common_dtype(b.clone(), c.clone()),
                    ) && let (Ok(left), Ok(right)) =
                        (common_dtype(ab, c.clone()), common_dtype(a.clone(), bc))
                    {
                        assert_eq!(left, right, "associative {a:?},{b:?},{c:?}");
                    }
                }
            }
        }
    }

    /// br-frankenpandas-e3sfq: infer_dtype drives Column/Series construction
    /// dtype inference. Assert its homogeneous + mixed-coercion rules.
    #[test]
    fn infer_dtype_coercion_rules_e3sfq() {
        use DType::{Bool, Float64, Int64, Null, Utf8};

        // Empty and all-null infer to Null.
        assert_eq!(infer_dtype(&[]), Ok(Null));
        assert_eq!(
            infer_dtype(&[Scalar::Null(NullKind::Null), Scalar::Null(NullKind::NaN)]),
            Ok(Null)
        );

        // Homogeneous slices infer to their own dtype (random, seeded LCG).
        let mut s: u64 = 0x132d_a7e0_0e3f_c0de;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        for _ in 0..600u32 {
            let n = (next() % 6) as usize + 1;
            let ints: Vec<Scalar> = (0..n)
                .map(|_| Scalar::Int64((next() % 9) as i64 - 4))
                .collect();
            assert_eq!(infer_dtype(&ints), Ok(Int64));
            let floats: Vec<Scalar> = (0..n)
                .map(|_| Scalar::Float64(f64::from((next() % 7) as i32)))
                .collect();
            assert_eq!(infer_dtype(&floats), Ok(Float64));
            let bools: Vec<Scalar> = (0..n).map(|_| Scalar::Bool(next() % 2 == 0)).collect();
            assert_eq!(infer_dtype(&bools), Ok(Bool));
            let strs: Vec<Scalar> = (0..n)
                .map(|_| Scalar::Utf8(format!("s{}", next() % 4)))
                .collect();
            assert_eq!(infer_dtype(&strs), Ok(Utf8));
        }

        // Mixed-coercion rules.
        assert_eq!(
            infer_dtype(&[
                Scalar::Int64(1),
                Scalar::Null(NullKind::Null),
                Scalar::Int64(2)
            ]),
            Ok(Int64),
            "Int64 + nulls -> Int64"
        );
        assert_eq!(
            infer_dtype(&[Scalar::Int64(1), Scalar::Float64(2.5)]),
            Ok(Float64),
            "Int64 + Float64 -> Float64"
        );
        // br-frankenpandas-rh1od: MEASURED live pandas 2.2.3 — a bool mixed
        // with numerics constructs OBJECT; the old Int64 coercion here was
        // numpy common-type behavior no pandas constructor path produces.
        assert_eq!(
            infer_dtype(&[Scalar::Bool(true), Scalar::Int64(3)]),
            Ok(Utf8),
            "Bool + Int64 -> object bucket (pandas constructs object)"
        );
        assert_eq!(
            infer_dtype(&[Scalar::Utf8("a".into()), Scalar::Int64(3)]),
            Ok(Utf8),
            "Utf8 + Int64 -> Utf8 (object fallback)"
        );
    }

    /// br-frankenpandas-1ews0: missing_for_dtype is the canonical per-dtype
    /// missing sentinel (used by null-fill / with_validity / cast). Exhaustively
    /// assert it is always missing, and that casting any missing to any dtype
    /// stays missing.
    #[test]
    fn missing_for_dtype_always_missing_1ews0() {
        let all: [DType; 14] = [
            DType::Null,
            DType::Bool,
            DType::BoolNullable,
            DType::Int64,
            DType::Int64Nullable,
            DType::Float64,
            DType::Float64Nullable,
            DType::Utf8,
            DType::Categorical,
            DType::Timedelta64,
            DType::datetime64_naive(),
            DType::Period,
            DType::Interval,
            DType::Sparse,
        ];
        for dt in &all {
            let m = Scalar::missing_for_dtype(dt.clone());
            assert!(m.is_missing(), "missing_for_dtype({dt:?}) must be missing");
            for target in &all {
                let cast = cast_scalar(&m, target.clone()).expect("cast of missing");
                if target == &DType::Utf8 {
                    // Casting a missing value to string follows pandas astype(str):
                    // it yields a string ("None"/"NaN"/"NaT"), NOT a missing value.
                    assert!(
                        matches!(cast, Scalar::Utf8(_)),
                        "cast(missing {dt:?} -> Utf8) yields a string, got {cast:?}"
                    );
                } else if matches!(dt, DType::Timedelta64 | DType::Datetime64 { .. })
                    && matches!(target, DType::Bool | DType::Int64)
                {
                    // ⚠️ TWO MORE PLACES pandas BREAKS this invariant, and both
                    // are the same underlying fact: NaT is not a separate
                    // representation, it IS i64::MIN, and the numpy casts read
                    // the bits. MEASURED, live pandas 2.2.3:
                    //
                    //   pd.Series([pd.NaT], dtype='datetime64[ns]').astype('int64')
                    //     -> -9223372036854775808      the SENTINEL, not a missing
                    //   pd.Series([pd.NaT], dtype='timedelta64[ns]').astype('bool')
                    //     -> True                      nonzero, so truthy
                    //
                    // Same shape as the Utf8 carve-out above: the invariant is
                    // FrankenPandas' own, and pandas does not honour it wherever
                    // a cast is defined to reinterpret rather than to convert.
                    // Narrowly scoped on purpose — every other missing, and these
                    // two toward every other target, still stay missing.
                    match target {
                        DType::Bool => assert_eq!(
                            cast,
                            Scalar::Bool(true),
                            "cast(missing {dt:?} -> Bool) is pandas' nonzero-truthy \
                             read of the NaT bits"
                        ),
                        _ => assert_eq!(
                            cast,
                            Scalar::Int64(i64::MIN),
                            "cast(missing {dt:?} -> Int64) is the NaT sentinel itself"
                        ),
                    }
                } else {
                    // Every other target preserves missingness via cast_scalar's
                    // value.is_missing() -> missing_for_dtype(target) branch.
                    assert!(
                        cast.is_missing(),
                        "cast(missing {dt:?} -> {target:?}) must stay missing, got {cast:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn cast_scalar_bool_int_roundtrip_6w07b() {
        use super::cast_scalar;
        // Property (br-frankenpandas-6w07b): Bool<->Int64 cast. Seeded LCG, no mocks.
        assert_eq!(
            cast_scalar(&Scalar::Bool(true), DType::Int64).unwrap(),
            Scalar::Int64(1)
        );
        assert_eq!(
            cast_scalar(&Scalar::Bool(false), DType::Int64).unwrap(),
            Scalar::Int64(0)
        );
        assert_eq!(
            cast_scalar(&Scalar::Int64(0), DType::Bool).unwrap(),
            Scalar::Bool(false)
        );
        let mut st: u64 = 0x4b07_0b1c_2d3e_4f50;
        let mut next = || {
            st = st
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (st >> 33) as u32
        };
        for _ in 0..2000u32 {
            let v = (next() % 21) as i64 - 10;
            assert_eq!(
                cast_scalar(&Scalar::Int64(v), DType::Bool).unwrap(),
                Scalar::Bool(v != 0),
                "int->bool v={v}"
            );
        }
    }

    /// br-frankenpandas-6a83t: cast_scalar is the scalar dtype-coercion path
    #[test]
    fn cast_scalar_float_to_int_truncates_toward_zero_u9lec() {
        use super::cast_scalar;
        // Property (br-frankenpandas-u9lec): Float64->Int64 truncates toward zero, not
        // floor (-3.7 -> -3). Seeded LCG, no mocks.
        let mut st: u64 = 0x4ca5_0b1c_2d3e_4f50;
        let mut next = || {
            st = st
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (st >> 33) as u32
        };
        // Explicit negative-direction checks (the gotcha).
        for (f, exp) in [
            (-3.7, -3i64),
            (3.7, 3),
            (-3.2, -3),
            (3.2, 3),
            (-0.9, 0),
            (0.9, 0),
            (-5.0, -5),
            (5.0, 5),
        ] {
            assert_eq!(
                cast_scalar(&Scalar::Float64(f), DType::Int64).unwrap(),
                Scalar::Int64(exp),
                "cast {f}"
            );
        }
        // Property over random signed fractional values.
        for _ in 0..3000u32 {
            let v = (next() % 2_000_001) as f64 / 1000.0 - 1000.0; // [-1000, 1000]
            let got = cast_scalar(&Scalar::Float64(v), DType::Int64).unwrap();
            assert_eq!(
                got,
                Scalar::Int64(v.trunc() as i64),
                "trunc-toward-zero v={v}"
            );
        }
    }

    /// Float -> `datetime64[ns]` / `timedelta64[ns]` reinterprets the float as
    /// integer NANOSECONDS. Every value here is transcribed from live pandas
    /// 2.2.3, measured on both the constructor and `astype` paths.
    ///
    /// ⚠️ THE CONTRAST WITH `int64` IS THE POINT: the explicit constructor
    /// REFUSES a lossy float -> int64, and silently truncates the same float
    /// into a temporal dtype. Assuming one rule covers both is how this gets
    /// re-broken, so both are asserted here on the same input.
    #[test]
    fn cast_scalar_float_to_temporal_truncates_to_nanoseconds() {
        use super::{Timedelta, Timestamp, cast_scalar};

        // TRUNCATION TOWARD ZERO, on both signs, where a floor would disagree.
        // pandas: 0.9 -> 0, -0.9 -> 0, 1.5 -> 1, -1.5 -> -1, -2.5 -> -2.
        for (input, want) in [
            (1.5_f64, 1_i64),
            (-1.5, -1),
            (0.9, 0),
            (-0.9, 0),
            (2.5, 2),
            (-2.5, -2),
            (1.999_999, 1),
            (-1.999_999, -1),
            (2.0, 2),
            (1e18, 1_000_000_000_000_000_000),
        ] {
            assert_eq!(
                cast_scalar(&Scalar::Float64(input), DType::datetime64_naive()).unwrap(),
                Scalar::Datetime64(want),
                "datetime64 cast of {input}"
            );
            assert_eq!(
                cast_scalar(&Scalar::Float64(input), DType::Timedelta64).unwrap(),
                Scalar::Timedelta64(want),
                "timedelta64 cast of {input}"
            );
        }

        // ANYTHING NOT REPRESENTABLE AS i64 IS NaT — not a saturated i64::MAX,
        // and not the epoch. A bare `as i64` would produce both of those wrong
        // answers (saturation for the large values, 0 for NaN).
        for input in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e30,
            -1e30,
            9.3e18,
            -9.3e18,
            9_223_372_036_854_775_808.0,  // exactly 2^63
            -9_223_372_036_854_775_808.0, // exactly -2^63, which IS the NaT sentinel
        ] {
            assert_eq!(
                cast_scalar(&Scalar::Float64(input), DType::datetime64_naive()).unwrap(),
                Scalar::Datetime64(Timestamp::NAT),
                "datetime64 cast of {input} must be NaT"
            );
            assert_eq!(
                cast_scalar(&Scalar::Float64(input), DType::Timedelta64).unwrap(),
                Scalar::Timedelta64(Timedelta::NAT),
                "timedelta64 cast of {input} must be NaT"
            );
        }

        // ...but the largest float BELOW 2^63 is representable and converts.
        // pandas renders it 2262-04-11 23:47:16.854774784.
        let just_inside = 9_223_372_036_854_774_784.0_f64; // 2^63 - 1024
        assert_eq!(
            cast_scalar(&Scalar::Float64(just_inside), DType::datetime64_naive()).unwrap(),
            Scalar::Datetime64(9_223_372_036_854_774_784),
            "the largest representable float must NOT be treated as NaT"
        );

        // THE CONTRAST. Same input, three dtypes, two different rules — the
        // temporal ones truncate where int64 refuses outright.
        assert_eq!(
            cast_scalar(&Scalar::Float64(1.5), DType::datetime64_naive()).unwrap(),
            Scalar::Datetime64(1)
        );
        assert_eq!(
            cast_scalar(&Scalar::Float64(1.5), DType::Int64).unwrap(),
            Scalar::Int64(1),
            "the SHARED cast truncates here too; it is the explicit constructor \
             that refuses, via Column::new's LossyFloatToInt pre-check"
        );
    }

    /// The MIRROR direction: `datetime64[ns]` / `timedelta64[ns]` -> numpy
    /// `int64` is the raw nanosecond count, and a bool is 0 or 1 nanoseconds
    /// going the other way. Every value transcribed from live pandas 2.2.3
    /// `astype`.
    #[test]
    fn cast_scalar_temporal_to_int64_is_raw_nanoseconds() {
        use super::{Timedelta, Timestamp, cast_scalar};

        // Timestamp('2024-03-15 10:30:45.123456789') and
        // Timedelta('1 days 02:03:04.005006007').
        for nanos in [1_710_498_645_123_456_789_i64, 93_784_005_006_007, 0, -1] {
            assert_eq!(
                cast_scalar(&Scalar::Datetime64(nanos), DType::Int64).unwrap(),
                Scalar::Int64(nanos),
                "datetime64 -> int64 must be the raw nanos ({nanos})"
            );
            assert_eq!(
                cast_scalar(&Scalar::Timedelta64(nanos), DType::Int64).unwrap(),
                Scalar::Int64(nanos)
            );
        }

        // ⚠️ NaT BECOMES THE SENTINEL, NOT A MISSING VALUE. pandas:
        //     pd.Series([pd.NaT], dtype='datetime64[ns]').astype('int64')
        //       -> -9223372036854775808
        // This is the assertion that pins the cast ABOVE the is_missing()
        // branch; move it below and both of these become Null.
        assert_eq!(
            cast_scalar(&Scalar::Datetime64(Timestamp::NAT), DType::Int64).unwrap(),
            Scalar::Int64(i64::MIN),
            "NaT -> int64 is the sentinel i64::MIN, not a missing value"
        );
        assert_eq!(
            cast_scalar(&Scalar::Timedelta64(Timedelta::NAT), DType::Int64).unwrap(),
            Scalar::Int64(i64::MIN)
        );

        // ⚠️ THE NULLABLE Int64 REFUSES WHAT numpy int64 ACCEPTS:
        //     .astype('Int64')   -> TypeError: datetime64[ns] cannot be
        //                          converted to IntegerDtype
        //     .astype('float64') -> TypeError: Cannot cast DatetimeArray
        // Both must stay refused, which is what makes the guard on the exact
        // target load-bearing rather than cosmetic.
        // `DType` stopped being `Copy` when `Datetime64 { tz }` landed
        // (2f159e68f), so the loop variable is cloned into each call.
        for target in [DType::Int64Nullable, DType::Float64, DType::Float64Nullable] {
            assert!(
                cast_scalar(
                    &Scalar::Datetime64(1_710_498_645_123_456_789),
                    target.clone()
                )
                .is_err(),
                "datetime64 -> {target:?} must stay refused"
            );
            assert!(
                cast_scalar(&Scalar::Timedelta64(93_784_005_006_007), target.clone()).is_err(),
                "timedelta64 -> {target:?} must stay refused"
            );
        }

        // A bool is 0 or 1 NANOSECONDS on the astype path.
        for (flag, want) in [(true, 1_i64), (false, 0)] {
            assert_eq!(
                cast_scalar(&Scalar::Bool(flag), DType::datetime64_naive()).unwrap(),
                Scalar::Datetime64(want)
            );
            assert_eq!(
                cast_scalar(&Scalar::Bool(flag), DType::Timedelta64).unwrap(),
                Scalar::Timedelta64(want)
            );
        }
    }

    /// The two halves of the column-width datetime formatter, checked apart:
    /// which rung a value NEEDS, and how a value RENDERS at a given rung.
    /// Transcribed from live pandas 2.2.3 `.astype(str)`, one column per rung.
    #[test]
    fn timestamp_string_resolution_and_formatting_match_pandas() {
        use super::{DatetimeStringResolution as Res, Timestamp};

        const MIDNIGHT: i64 = 1_710_460_800_000_000_000; // 2024-03-15 00:00:00

        // Which rung each value needs, on its own.
        assert_eq!(Timestamp::string_resolution(MIDNIGHT), Res::Date);
        assert_eq!(
            Timestamp::string_resolution(MIDNIGHT + 37_845_000_000_000),
            Res::Second
        );
        assert_eq!(
            Timestamp::string_resolution(MIDNIGHT + 37_845_123_000_000),
            Res::Milli
        );
        assert_eq!(
            Timestamp::string_resolution(MIDNIGHT + 37_845_123_456_000),
            Res::Micro
        );
        assert_eq!(
            Timestamp::string_resolution(MIDNIGHT + 37_845_123_456_789),
            Res::Nano
        );
        // A whole MINUTE is not its own rung — it still needs Second.
        assert_eq!(
            Timestamp::string_resolution(MIDNIGHT + 300_000_000_000),
            Res::Second
        );
        // NaT reports the coarsest rung, the identity of the `max` fold, which
        // is what keeps it from dragging a column to nanoseconds.
        assert_eq!(Timestamp::string_resolution(Timestamp::NAT), Res::Date);

        // Coarsest-first ordering is what makes `max` mean "finest needed".
        assert!(Res::Date < Res::Second);
        assert!(Res::Second < Res::Milli);
        assert!(Res::Milli < Res::Micro);
        assert!(Res::Micro < Res::Nano);

        // ...and how ONE value renders at each rung it might be forced into.
        let value = MIDNIGHT + 37_845_123_456_789;
        assert_eq!(
            Timestamp::format_at_resolution(value, Res::Date),
            "2024-03-15"
        );
        assert_eq!(
            Timestamp::format_at_resolution(value, Res::Second),
            "2024-03-15 10:30:45"
        );
        assert_eq!(
            Timestamp::format_at_resolution(value, Res::Milli),
            "2024-03-15 10:30:45.123"
        );
        assert_eq!(
            Timestamp::format_at_resolution(value, Res::Micro),
            "2024-03-15 10:30:45.123456"
        );
        assert_eq!(
            Timestamp::format_at_resolution(value, Res::Nano),
            "2024-03-15 10:30:45.123456789"
        );

        // A midnight forced to the nanosecond rung keeps its zero fraction --
        // pandas pads, it does not trim.
        assert_eq!(
            Timestamp::format_at_resolution(MIDNIGHT, Res::Nano),
            "2024-03-15 00:00:00.000000000"
        );

        // ⚠️ NOT isoformat: a SPACE separator, not a `T`.
        assert_eq!(
            Timestamp::format_at_resolution(MIDNIGHT, Res::Second),
            "2024-03-15 00:00:00"
        );

        // NaT is the STRING "NaT" at every rung.
        for resolution in [Res::Date, Res::Second, Res::Milli, Res::Micro, Res::Nano] {
            assert_eq!(
                Timestamp::format_at_resolution(Timestamp::NAT, resolution),
                "NaT"
            );
        }

        // Pre-epoch: rem_euclid must keep the fraction on the right side of
        // midnight, or -1ns renders as 1970-01-01 with a negative fraction.
        assert_eq!(
            Timestamp::format_at_resolution(-1, Res::Nano),
            "1969-12-31 23:59:59.999999999"
        );

        // Both ends of pandas' datetime64[ns] range.
        assert_eq!(
            Timestamp::format_at_resolution(-9_223_372_036_854_775_806, Res::Nano),
            "1677-09-21 00:12:43.145224194"
        );
        assert_eq!(
            Timestamp::format_at_resolution(9_223_372_036_854_775_807, Res::Nano),
            "2262-04-11 23:47:16.854775807"
        );
    }

    /// Temporal -> numpy `bool` is nonzero-truthy on the RAW NANOSECONDS, which
    /// makes NaT `true`. Transcribed from live pandas 2.2.3 `.astype('bool')`,
    /// measured beside `.astype('int64')` so the one rule is visible as one rule.
    #[test]
    fn cast_scalar_temporal_to_bool_is_nonzero_on_the_nanos() {
        use super::{Timedelta, Timestamp, cast_scalar};

        // Only the epoch and a zero duration are false.
        for (nanos, want) in [
            (0_i64, false),
            (1_710_498_645_123_456_789, true),
            (-1, true),
            (86_400_000_000_000, true),
            (1, true),
        ] {
            assert_eq!(
                cast_scalar(&Scalar::Datetime64(nanos), DType::Bool).unwrap(),
                Scalar::Bool(want),
                "datetime64 {nanos} -> bool"
            );
            assert_eq!(
                cast_scalar(&Scalar::Timedelta64(nanos), DType::Bool).unwrap(),
                Scalar::Bool(want),
                "timedelta64 {nanos} -> bool"
            );
        }

        // ⚠️ NaT IS TRUE, not missing. It needs no case of its own — NaT IS
        // i64::MIN, which is nonzero — but it only reaches the rule because the
        // cast sits ABOVE is_missing(); below it, both of these become Null.
        assert_eq!(
            cast_scalar(&Scalar::Datetime64(Timestamp::NAT), DType::Bool).unwrap(),
            Scalar::Bool(true),
            "NaT -> bool is true in pandas, not a missing value"
        );
        assert_eq!(
            cast_scalar(&Scalar::Timedelta64(Timedelta::NAT), DType::Bool).unwrap(),
            Scalar::Bool(true)
        );

        // ⚠️ THE NULLABLE `boolean` REFUSES THE WHOLE DTYPE, not just the odd
        // value: pandas raises "Need to pass bool-like values" for every row
        // above, INCLUDING the ones whose nanos are 0 or 1. That exclusion is
        // what the `DType::Bool` guard buys, so it is asserted rather than
        // assumed.
        //
        // NaT is deliberately NOT in this loop, and the reason is a KNOWN
        // DIVERGENCE rather than an oversight: `is_missing()` catches NaT before
        // any BoolNullable arm can refuse it, so FP answers `Null` where pandas
        // raises. Asserting `is_err()` for it here would fail. Left visible.
        for nanos in [0_i64, 1, -1, 1_710_498_645_123_456_789] {
            assert!(
                cast_scalar(&Scalar::Datetime64(nanos), DType::BoolNullable).is_err(),
                "datetime64 {nanos} -> nullable boolean must stay refused"
            );
            assert!(
                cast_scalar(&Scalar::Timedelta64(nanos), DType::BoolNullable).is_err(),
                "timedelta64 {nanos} -> nullable boolean must stay refused"
            );
        }
    }

    #[test]
    fn nancount_nunique_prod_any_all_mx60x() {
        use super::{nanall, nanany, nancount, nannunique, nanprod};
        // br-frankenpandas-mx60x: nancount/nannunique/nanprod/nanany/nanall skip NaN
        // and match finite-only oracles. Seeded LCG, no mocks.
        let mut s: u64 = 0x4e2a_0b1c_2d3e_4f50;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        let asf = |sc: Scalar| -> f64 { sc.to_f64().unwrap_or(f64::NAN) };
        let asb = |sc: Scalar| -> bool { matches!(sc, Scalar::Bool(true)) };
        for iter in 0..1000u32 {
            let n = (next() % 10) as usize + 1;
            let raw: Vec<f64> = (0..n)
                .map(|_| {
                    if next() % 4 == 0 {
                        f64::NAN
                    } else {
                        (next() % 5) as f64
                    }
                })
                .collect();
            let finite: Vec<f64> = raw.iter().copied().filter(|x| !x.is_nan()).collect();
            if finite.is_empty() {
                continue;
            }
            let scalars: Vec<Scalar> = raw.iter().map(|&x| Scalar::Float64(x)).collect();
            let distinct: std::collections::HashSet<u64> =
                finite.iter().map(|x| x.to_bits()).collect();
            let prod: f64 = finite.iter().product();
            assert!(
                (asf(nancount(&scalars)) - finite.len() as f64).abs() < 1e-9,
                "nancount iter={iter}"
            );
            assert!(
                (asf(nannunique(&scalars)) - distinct.len() as f64).abs() < 1e-9,
                "nannunique iter={iter}"
            );
            assert!(
                (asf(nanprod(&scalars)) - prod).abs() < 1e-7,
                "nanprod iter={iter}"
            );
            assert_eq!(
                asb(nanany(&scalars)),
                finite.iter().any(|&x| x != 0.0),
                "nanany iter={iter}"
            );
            assert_eq!(
                asb(nanall(&scalars)),
                finite.iter().all(|&x| x != 0.0),
                "nanall iter={iter}"
            );
        }
    }

    #[test]
    fn nan_reduction_kernels_skip_correctness_1uagc() {
        use super::{nanmax, nanmedian, nanmin, nansum};
        // br-frankenpandas-1uagc: nansum/nanmin/nanmax/nanmedian skip NaN and match
        // finite-only oracles. Seeded LCG, no mocks.
        let mut s: u64 = 0x4e1a_0b2c_2d3e_4f50;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        let val = |sc: Scalar| -> f64 { sc.to_f64().unwrap_or(f64::NAN) };
        for iter in 0..1000u32 {
            let n = (next() % 12) as usize + 1;
            let raw: Vec<f64> = (0..n)
                .map(|_| {
                    if next() % 4 == 0 {
                        f64::NAN
                    } else {
                        (next() % 200) as f64 - 100.0
                    }
                })
                .collect();
            let mut finite: Vec<f64> = raw.iter().copied().filter(|x| !x.is_nan()).collect();
            if finite.is_empty() {
                continue;
            }
            let scalars: Vec<Scalar> = raw.iter().map(|&x| Scalar::Float64(x)).collect();
            let sum: f64 = finite.iter().sum();
            let mn = finite.iter().copied().fold(f64::INFINITY, f64::min);
            let mx = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            finite.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let m = finite.len();
            let med = if m % 2 == 1 {
                finite[m / 2]
            } else {
                (finite[m / 2 - 1] + finite[m / 2]) / 2.0
            };
            assert!(
                (val(nansum(&scalars)) - sum).abs() < 1e-7,
                "nansum iter={iter}"
            );
            assert!(
                (val(nanmin(&scalars)) - mn).abs() < 1e-9,
                "nanmin iter={iter}"
            );
            assert!(
                (val(nanmax(&scalars)) - mx).abs() < 1e-9,
                "nanmax iter={iter}"
            );
            assert!(
                (val(nanmedian(&scalars)) - med).abs() < 1e-9,
                "nanmedian iter={iter}"
            );
        }
    }

    #[test]
    fn nanvar_ddof_nanstd_nan_skip_p00ag() {
        use super::{nanmean, nanstd, nanvar};
        // br-frankenpandas-p00ag: nanmean/nanvar/nanstd skip NaN; ddof picks the
        // denominator; nanstd==sqrt(nanvar). Seeded LCG, no mocks.
        let mut s: u64 = 0x4e0a_0b1c_2d3e_4f50;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        let val = |sc: Scalar| -> f64 { sc.to_f64().unwrap_or(f64::NAN) };
        for iter in 0..1000u32 {
            let n = (next() % 10) as usize + 2;
            let raw: Vec<f64> = (0..n)
                .map(|_| {
                    if next() % 4 == 0 {
                        f64::NAN
                    } else {
                        (next() % 200) as f64 / 7.0
                    }
                })
                .collect();
            let finite: Vec<f64> = raw.iter().copied().filter(|x| !x.is_nan()).collect();
            if finite.len() < 2 {
                continue;
            }
            let scalars: Vec<Scalar> = raw.iter().map(|&x| Scalar::Float64(x)).collect();
            let nf = finite.len() as f64;
            let mean = finite.iter().sum::<f64>() / nf;
            let ss = finite.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
            assert!(
                (val(nanmean(&scalars)) - mean).abs() < 1e-7,
                "nanmean iter={iter}"
            );
            assert!(
                (val(nanvar(&scalars, 0)) - ss / nf).abs() < 1e-7,
                "nanvar ddof0 iter={iter}"
            );
            assert!(
                (val(nanvar(&scalars, 1)) - ss / (nf - 1.0)).abs() < 1e-7,
                "nanvar ddof1 iter={iter}"
            );
            assert!(
                (val(nanstd(&scalars, 1)) - (ss / (nf - 1.0)).sqrt()).abs() < 1e-7,
                "nanstd ddof1 iter={iter}"
            );
        }
    }

    #[test]
    fn nanskew_nankurt_min_sample_and_known_xybnq() {
        // br-frankenpandas-xybnq: guard nanskew/nankurt min-sample-size (NaN below
        // threshold) + known pandas G1/G2 values (the f4dc5540 inline-copy bug area).
        use super::{nankurt, nanskew};
        let f = |xs: &[f64]| -> Vec<Scalar> { xs.iter().map(|&x| Scalar::Float64(x)).collect() };
        let val = |s: Scalar| -> Option<f64> {
            if s.is_missing() {
                None
            } else {
                s.to_f64().ok()
            }
        };

        // skew needs >= 3 observations.
        assert_eq!(val(nanskew(&f(&[1.0, 2.0]))), None, "skew n=2 -> NaN");
        let sym = val(nanskew(&f(&[1.0, 2.0, 3.0]))).expect("skew n=3");
        assert!(sym.abs() < 1e-9, "symmetric skew ~0, got {sym}");
        let right = val(nanskew(&f(&[1.0, 1.0, 1.0, 5.0]))).expect("skew n=4");
        assert!(right > 0.0, "right-skewed -> positive skew, got {right}");

        // kurt needs >= 4 observations.
        assert_eq!(val(nankurt(&f(&[1.0, 2.0, 3.0]))), None, "kurt n=3 -> NaN");
        let k = val(nankurt(&f(&[1.0, 2.0, 3.0, 4.0, 5.0]))).expect("kurt n=5");
        assert!(
            (k - (-1.2)).abs() < 1e-6,
            "pandas kurt([1..5]) == -1.2, got {k}"
        );
    }

    #[test]
    #[ignore = "foreground release attribution harness"]
    fn nanskew_fused_moment_scan_ab_mavln() {
        const ROWS: usize = 100_000;
        const BATCH: usize = 8;

        fn former(values: &[Scalar]) -> Scalar {
            let nums = super::collect_finite(values);
            let n = nums.len() as f64;
            if n < 3.0 {
                return Scalar::Null(NullKind::NaN);
            }
            let mean = nums.iter().sum::<f64>() / n;
            let m2: f64 = nums.iter().map(|x| (x - mean).powi(2)).sum();
            let m3: f64 = nums.iter().map(|x| (x - mean).powi(3)).sum();
            let s2 = m2 / (n - 1.0);
            if s2 == 0.0 {
                return Scalar::Float64(0.0);
            }
            let s3 = s2.powf(1.5);
            Scalar::Float64((n / ((n - 1.0) * (n - 2.0))) * (m3 / s3))
        }

        fn assert_bits_eq(former: Scalar, candidate: Scalar) {
            match (former, candidate) {
                (Scalar::Float64(a), Scalar::Float64(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                (a, b) => assert_eq!(a, b),
            }
        }

        fn elapsed(values: &[Scalar], skew: fn(&[Scalar]) -> Scalar) -> u128 {
            std::hint::black_box(skew(std::hint::black_box(values)));
            let started = std::time::Instant::now();
            for _ in 0..BATCH {
                std::hint::black_box(skew(std::hint::black_box(values)));
            }
            started.elapsed().as_nanos()
        }

        fn median(samples: &mut [u128]) -> u128 {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        for values in [
            vec![],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
            vec![Scalar::Int64(7); 16],
            vec![
                Scalar::Int64(-3),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(2.5),
                Scalar::Utf8("skip".to_owned()),
                Scalar::Int64(11),
            ],
        ] {
            assert_bits_eq(former(&values), super::nanskew(&values));
        }

        let values = (0..ROWS)
            .map(|i| {
                if i % 257 == 0 {
                    Scalar::Null(NullKind::NaN)
                } else {
                    Scalar::Int64(((i * 37 + i / 11) % 10_003) as i64 - 5_001)
                }
            })
            .collect::<Vec<_>>();
        assert_bits_eq(former(&values), super::nanskew(&values));

        for _ in 0..2 {
            std::hint::black_box(elapsed(&values, former));
            std::hint::black_box(elapsed(&values, super::nanskew));
        }

        let mut former_samples = Vec::with_capacity(18);
        let mut candidate_samples = Vec::with_capacity(18);
        for block in 0_usize..9 {
            if block.is_multiple_of(2) {
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, super::nanskew));
                candidate_samples.push(elapsed(&values, super::nanskew));
                former_samples.push(elapsed(&values, former));
            } else {
                candidate_samples.push(elapsed(&values, super::nanskew));
                former_samples.push(elapsed(&values, former));
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, super::nanskew));
            }
        }

        let former_p50 = median(&mut former_samples);
        let candidate_p50 = median(&mut candidate_samples);
        eprintln!(
            "NANSKEW_FUSED_AB rows={ROWS} batch={BATCH} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} ratio={:.6}",
            former_p50 as f64 / candidate_p50 as f64,
        );
        eprintln!("NANSKEW_FUSED_AB former_samples_ns={former_samples:?}");
        eprintln!("NANSKEW_FUSED_AB candidate_samples_ns={candidate_samples:?}");
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn nankurt_fused_moment_scan_ab_idka7() {
        const ROWS: usize = 65_536;
        const BATCH: usize = 4;

        fn former(values: &[Scalar]) -> Scalar {
            let nums = super::collect_finite(values);
            let n = nums.len() as f64;
            if n < 4.0 {
                return Scalar::Null(NullKind::NaN);
            }
            let mean = nums.iter().sum::<f64>() / n;
            let m2: f64 = nums.iter().map(|x| (x - mean).powi(2)).sum();
            let m4: f64 = nums.iter().map(|x| (x - mean).powi(4)).sum();
            let s2 = m2 / (n - 1.0);
            if s2 == 0.0 {
                return Scalar::Float64(0.0);
            }
            let adj = (n * (n + 1.0)) / ((n - 1.0) * (n - 2.0) * (n - 3.0));
            let sub = (3.0 * (n - 1.0).powi(2)) / ((n - 2.0) * (n - 3.0));
            Scalar::Float64(adj * (m4 / (s2 * s2)) - sub)
        }

        fn assert_bits_eq(former: Scalar, candidate: Scalar) {
            match (former, candidate) {
                (Scalar::Float64(a), Scalar::Float64(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                (a, b) => assert_eq!(a, b),
            }
        }

        fn elapsed(values: &[Scalar], kurt: fn(&[Scalar]) -> Scalar) -> u128 {
            let started = std::time::Instant::now();
            for _ in 0..BATCH {
                std::hint::black_box(kurt(std::hint::black_box(values)));
            }
            started.elapsed().as_nanos()
        }

        fn median(samples: &mut [u128]) -> u128 {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        for values in [
            vec![],
            vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
            vec![Scalar::Int64(7); 16],
            vec![
                Scalar::Int64(-3),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(2.5),
                Scalar::Utf8("skip".to_owned()),
                Scalar::Int64(11),
                Scalar::Float64(-7.25),
            ],
        ] {
            assert_bits_eq(former(&values), super::nankurt(&values));
        }

        let values = (0..ROWS)
            .map(|i| {
                if i % 257 == 0 {
                    Scalar::Null(NullKind::NaN)
                } else {
                    Scalar::Int64(((i * 37 + i / 11) % 10_003) as i64 - 5_001)
                }
            })
            .collect::<Vec<_>>();
        assert_bits_eq(former(&values), super::nankurt(&values));

        for _ in 0..2 {
            std::hint::black_box(elapsed(&values, former));
            std::hint::black_box(elapsed(&values, super::nankurt));
        }

        let mut former_samples = Vec::with_capacity(10);
        let mut candidate_samples = Vec::with_capacity(10);
        for block in 0_usize..5 {
            if block.is_multiple_of(2) {
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, super::nankurt));
                candidate_samples.push(elapsed(&values, super::nankurt));
                former_samples.push(elapsed(&values, former));
            } else {
                candidate_samples.push(elapsed(&values, super::nankurt));
                former_samples.push(elapsed(&values, former));
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, super::nankurt));
            }
        }

        let former_p50 = median(&mut former_samples);
        let candidate_p50 = median(&mut candidate_samples);
        eprintln!(
            "NANKURT_FUSED_AB rows={ROWS} batch={BATCH} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} ratio={:.6}",
            former_p50 as f64 / candidate_p50 as f64,
        );
        eprintln!("NANKURT_FUSED_AB former_samples_ns={former_samples:?}");
        eprintln!("NANKURT_FUSED_AB candidate_samples_ns={candidate_samples:?}");
    }

    /// behind astype/promotion. Property test of its confirmed identity +
    /// numeric/bool coercion rules over random scalars. Deterministic seeded LCG.
    #[test]
    fn cast_scalar_to_utf8_formatting_yes7i() {
        // Property (br-frankenpandas-yes7i): cast to Utf8 formats per pandas
        // astype(str): Int64 -> decimal, Bool -> True/False. Seeded LCG, no mocks.
        let mut st: u64 = 0x4e57_0b1c_2d3e_4f50;
        let mut next = || {
            st = st
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (st >> 33) as u32
        };
        for _ in 0..3000u32 {
            let n = (next() % 4_000_001) as i64 - 2_000_000;
            assert_eq!(
                cast_scalar(&Scalar::Int64(n), DType::Utf8).unwrap(),
                Scalar::Utf8(n.to_string())
            );
        }
        assert_eq!(
            cast_scalar(&Scalar::Bool(true), DType::Utf8).unwrap(),
            Scalar::Utf8("True".to_string())
        );
        assert_eq!(
            cast_scalar(&Scalar::Bool(false), DType::Utf8).unwrap(),
            Scalar::Utf8("False".to_string())
        );
    }

    #[test]
    fn cast_scalar_coercion_rules_6a83t() {
        let mut state: u64 = 0x5a17_c0de_1234_abcd;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        for _ in 0..4000u32 {
            let n = (next() % 21) as i64 - 10; // -10..=10, incl 0
            let b = next() % 2 == 0;
            let f = f64::from((next() % 41) as i32 - 20) / 4.0; // finite, incl 0.0

            let i = Scalar::Int64(n);
            let bo = Scalar::Bool(b);
            let fl = Scalar::Float64(f);

            // Identity casts.
            assert_eq!(cast_scalar(&i, DType::Int64), Ok(i.clone()));
            assert_eq!(cast_scalar(&bo, DType::Bool), Ok(bo.clone()));
            assert_eq!(cast_scalar(&fl, DType::Float64), Ok(fl.clone()));

            // Representation-preserving nullable identities.
            assert_eq!(cast_scalar(&i, DType::Int64Nullable), Ok(i.clone()));
            assert_eq!(cast_scalar(&bo, DType::BoolNullable), Ok(bo.clone()));

            // Int64 coercions.
            assert_eq!(cast_scalar(&i, DType::Bool), Ok(Scalar::Bool(n != 0)));
            assert_eq!(
                cast_scalar(&i, DType::Float64),
                Ok(Scalar::Float64(n as f64))
            );

            // Bool coercions.
            assert_eq!(
                cast_scalar(&bo, DType::Int64),
                Ok(Scalar::Int64(i64::from(b)))
            );
            assert_eq!(
                cast_scalar(&bo, DType::Float64),
                Ok(Scalar::Float64(if b { 1.0 } else { 0.0 }))
            );

            // Finite Float64 -> Int64 truncates toward zero (x as i64).
            assert_eq!(cast_scalar(&fl, DType::Int64), Ok(Scalar::Int64(f as i64)));
        }
    }

    /// br-frankenpandas-esjjy / fd90.182: ergonomic From impls for Scalar.
    #[test]
    fn scalar_from_primitive_types() {
        // Each primitive maps to its canonical Scalar variant.
        assert_eq!(Scalar::from(true), Scalar::Bool(true));
        assert_eq!(Scalar::from(42i64), Scalar::Int64(42));
        assert_eq!(Scalar::from(1.5f64), Scalar::Float64(1.5));
        assert_eq!(Scalar::from("hi"), Scalar::Utf8("hi".to_owned()));
        assert_eq!(
            Scalar::from(String::from("world")),
            Scalar::Utf8("world".to_owned())
        );

        // .into() works in mixed-type Vec<Scalar> contexts (the README's
        // case_when example pattern, and what fd90.181 needed for apply_row
        // closures).
        let mixed: Vec<Scalar> = vec![1i64.into(), 2.0f64.into(), "three".into()];
        assert_eq!(mixed[0], Scalar::Int64(1));
        assert_eq!(mixed[1], Scalar::Float64(2.0));
        assert_eq!(mixed[2], Scalar::Utf8("three".to_owned()));
    }

    #[test]
    fn dtype_inference_routes_bool_numeric_mix_to_object_bucket_rh1od() {
        // Was `dtype_inference_coerces_numeric_values` (Bool+Int64+Float64 ->
        // Float64). br-frankenpandas-rh1od, MEASURED live pandas 2.2.3:
        // pd.Series([True, 7, 3.5]) constructs OBJECT — no pandas constructor
        // path produces the numpy common-type Float64 here.
        let values = vec![Scalar::Bool(true), Scalar::Int64(7), Scalar::Float64(3.5)];
        assert_eq!(
            infer_dtype(&values).expect("dtype should infer"),
            DType::Utf8
        );
    }

    #[test]
    fn interval_scalar_has_dtype_storage_and_unique_semantics_5g5uj() {
        let left = Scalar::Interval(Interval::new(0.0, 1.0, IntervalClosed::Right));
        let right = Scalar::Interval(Interval::new(1.0, 2.0, IntervalClosed::Right));
        assert_eq!(left.dtype(), DType::Interval);
        assert!(!left.is_missing());
        assert_eq!(
            infer_dtype(&[left.clone(), right.clone()]).expect("interval dtype"),
            DType::Interval
        );
        assert_eq!(
            common_dtype(DType::Interval, DType::Interval).expect("same interval dtype"),
            DType::Interval
        );
        assert_eq!(
            cast_scalar(&Scalar::Null(NullKind::Null), DType::Interval).expect("missing casts"),
            Scalar::Null(NullKind::Null)
        );
        assert_eq!(
            cast_scalar(&left, DType::Utf8).expect("interval string cast"),
            Scalar::Utf8("(0.0, 1.0]".to_owned())
        );
        assert_eq!(
            super::nannunique(&[left.clone(), right, left, Scalar::Null(NullKind::Null)]),
            Scalar::Int64(2)
        );
    }

    #[test]
    fn cast_scalar_parses_temporal_extension_strings_avm08() {
        let expected_nanos = super::Timestamp::parse("2024-01-15T10:30:45")
            .expect("timestamp parse")
            .nanos;
        assert_eq!(
            cast_scalar(
                &Scalar::Utf8("2024-01-15T10:30:45".to_owned()),
                DType::datetime64_naive()
            )
            .expect("datetime cast"),
            Scalar::Datetime64(expected_nanos)
        );
        assert_eq!(
            cast_scalar(&Scalar::Utf8("2024Q1".to_owned()), DType::Period).expect("period cast"),
            Scalar::Period(Period::new(216, PeriodFreq::QUARTERLY))
        );
        assert_eq!(
            cast_scalar(&Scalar::Utf8("(0, 1]".to_owned()), DType::Interval)
                .expect("interval cast"),
            Scalar::Interval(Interval::new(0.0, 1.0, IntervalClosed::Right))
        );
    }

    #[test]
    fn missing_values_get_target_missing_marker() {
        let missing = Scalar::Null(NullKind::Null);
        let cast = cast_scalar(&missing, DType::Float64).expect("missing casts");
        assert_eq!(cast, Scalar::Null(NullKind::NaN));
    }

    #[test]
    fn cast_scalar_to_utf8_uses_pandas_string_spellings() {
        let cases = [
            (Scalar::Bool(true), "True"),
            (Scalar::Bool(false), "False"),
            (Scalar::Int64(-7), "-7"),
            (Scalar::Float64(1.0), "1.0"),
            (Scalar::Float64(1.5), "1.5"),
            (Scalar::Float64(f64::NAN), "nan"),
            (Scalar::Null(NullKind::Null), "None"),
            (Scalar::Null(NullKind::NaN), "nan"),
            (Scalar::Null(NullKind::NaT), "NaT"),
        ];

        for (value, expected) in cases {
            assert_eq!(
                cast_scalar(&value, DType::Utf8).expect("cast"),
                Scalar::Utf8(expected.to_owned())
            );
        }
    }

    #[test]
    fn semantic_eq_treats_nan_as_equal() {
        let left = Scalar::Float64(f64::NAN);
        let right = Scalar::Null(NullKind::NaN);
        assert!(left.semantic_eq(&right));
    }

    #[test]
    fn semantic_eq_treats_nan_as_missing_null() {
        let left = Scalar::Float64(f64::NAN);
        let right = Scalar::Null(NullKind::Null);
        assert!(left.semantic_eq(&right));
    }

    /// A DTYPE-SENTINEL missing equals a `Null` marker, for every dtype that
    /// has one.
    ///
    /// `missing_for_dtype` DEFINES the canonical missing for Timedelta64 as
    /// `Timedelta64(NAT)`, for Datetime64 as `Datetime64(NAT)` and for Period as
    /// ordinal `i64::MIN`, and `is_missing()` agrees — but `semantic_eq` used to
    /// unify only the `Null`/NaN flavours, so an oracle's `null` for pandas' NaT
    /// could never match FP's sentinel. Observed on
    /// `fp_p2d_021_series_to_timedelta_negative_null_hardened`, where the
    /// fixture pinned the raw `-9223372036854775808` as though it were data.
    ///
    /// THE NEGATIVE CASES ARE THE POINT — "both missing" must not become "any
    /// sentinel matches anything":
    /// - a NaT sentinel must NOT equal a PRESENT timedelta;
    /// - two DIFFERENT present timedeltas must stay unequal;
    /// - Period and Datetime64 must unify too, or the fix is Timedelta-only.
    ///
    /// (br-frankenpandas-xwxci)
    #[test]
    fn semantic_eq_unifies_dtype_sentinel_missing_with_null_xwxci() {
        for sentinel in [
            Scalar::Timedelta64(Timedelta::NAT),
            Scalar::Datetime64(Timestamp::NAT),
            Scalar::Period(Period::new(i64::MIN, PeriodFreq::Daily)),
        ] {
            assert!(sentinel.is_missing(), "{sentinel:?} must report missing");
            for marker in [
                Scalar::Null(NullKind::Null),
                Scalar::Null(NullKind::NaN),
                Scalar::Null(NullKind::NaT),
            ] {
                assert!(
                    sentinel.semantic_eq(&marker),
                    "{sentinel:?} vs {marker:?} are both missing"
                );
                assert!(marker.semantic_eq(&sentinel), "and symmetrically");
            }
        }

        // NOT a blanket match: a sentinel differs from a PRESENT value.
        let present = Scalar::Timedelta64(-60);
        assert!(!Scalar::Timedelta64(Timedelta::NAT).semantic_eq(&present));
        assert!(!present.semantic_eq(&Scalar::Null(NullKind::Null)));
        // And two distinct present values stay distinct.
        assert!(!present.semantic_eq(&Scalar::Timedelta64(-61)));
    }

    #[test]
    fn common_dtype_rejects_string_numeric_mix() {
        let err = common_dtype(DType::Utf8, DType::Int64).expect_err("must fail");
        assert_eq!(
            err.to_string(),
            "dtype coercion from Utf8 to Int64 has no compatible common type"
        );
        let err = common_dtype(DType::Float64, DType::Utf8).expect_err("must fail");
        assert_eq!(
            err.to_string(),
            "dtype coercion from Float64 to Utf8 has no compatible common type"
        );
    }

    #[test]
    fn sparse_dtype_normalizes_fill_value_to_value_dtype() {
        let dtype = SparseDType::new(DType::Float64, Scalar::Int64(0)).expect("fill should cast");

        assert_eq!(dtype.value_dtype, DType::Float64);
        assert_eq!(dtype.fill_value, Scalar::Float64(0.0));
    }

    #[test]
    fn sparse_dtype_rejects_sparse_value_dtype() {
        let err = SparseDType::new(DType::Sparse, Scalar::Int64(0)).expect_err("must reject");

        assert_eq!(err.to_string(), "sparse value dtype cannot be Sparse");
    }

    #[test]
    fn common_dtype_rejects_sparse_dense_mix() {
        let err = common_dtype(DType::Sparse, DType::Int64).expect_err("must fail");

        assert_eq!(
            err.to_string(),
            "dtype coercion from Sparse to Int64 has no compatible common type"
        );
    }

    // ── Nullable Int64/Bool dtype tests (br-frankenpandas-rg8ys.6.4) ────

    #[test]
    fn nullable_int64_promotion_matrix() {
        // Int64 + Int64Nullable -> Int64Nullable (nullable absorbs)
        assert_eq!(
            common_dtype(DType::Int64, DType::Int64Nullable).unwrap(),
            DType::Int64Nullable
        );
        assert_eq!(
            common_dtype(DType::Int64Nullable, DType::Int64).unwrap(),
            DType::Int64Nullable
        );

        // Int64Nullable + Float64 -> Float64Nullable. The old comment here said
        // "float always wins"; that is half right. The float wins, but the
        // NULLABLE flavour of it does — MEASURED, live pandas 2.2.3:
        //   pd.Series([1,None],dtype="Int64") + pd.Series([1.5,2.5]) -> Float64
        // where that Float64 is the extension dtype (missing = pd.NA), not
        // numpy float64 (missing = NaN). (br-frankenpandas-qkqfb)
        assert_eq!(
            common_dtype(DType::Int64Nullable, DType::Float64).unwrap(),
            DType::Float64Nullable
        );
        assert_eq!(
            common_dtype(DType::Float64, DType::Int64Nullable).unwrap(),
            DType::Float64Nullable
        );

        // Int64Nullable + Int64Nullable -> Int64Nullable
        assert_eq!(
            common_dtype(DType::Int64Nullable, DType::Int64Nullable).unwrap(),
            DType::Int64Nullable
        );

        // Bool + Int64Nullable -> Int64Nullable
        assert_eq!(
            common_dtype(DType::Bool, DType::Int64Nullable).unwrap(),
            DType::Int64Nullable
        );

        // BoolNullable + Int64 -> Int64Nullable
        assert_eq!(
            common_dtype(DType::BoolNullable, DType::Int64).unwrap(),
            DType::Int64Nullable
        );
    }

    #[test]
    fn nullable_bool_promotion_matrix() {
        // Bool + BoolNullable -> BoolNullable
        assert_eq!(
            common_dtype(DType::Bool, DType::BoolNullable).unwrap(),
            DType::BoolNullable
        );
        assert_eq!(
            common_dtype(DType::BoolNullable, DType::Bool).unwrap(),
            DType::BoolNullable
        );

        // BoolNullable + Float64 -> Float64Nullable. MEASURED, live pandas 2.2.3:
        //   pd.Series([True,None],dtype="boolean") + pd.Series([1.5,2.5,3.5])
        //     -> Float64   (extension)
        // This arm moves together with the Int64Nullable one in
        // nullable_int64_promotion_matrix; flipping either alone breaks lattice
        // associativity. (br-frankenpandas-qkqfb)
        assert_eq!(
            common_dtype(DType::BoolNullable, DType::Float64).unwrap(),
            DType::Float64Nullable
        );

        // CONTROL: the all-numpy pair is untouched and stays on the numpy side.
        //   pd.Series([True,False],dtype="bool") + pd.Series([1.5,2.5]) -> float64
        assert_eq!(
            common_dtype(DType::Bool, DType::Float64).unwrap(),
            DType::Float64
        );
    }

    #[test]
    fn dtype_is_nullable_helper() {
        assert!(DType::Int64Nullable.is_nullable());
        assert!(DType::BoolNullable.is_nullable());
        assert!(!DType::Int64.is_nullable());
        assert!(!DType::Bool.is_nullable());
        assert!(!DType::Float64.is_nullable());
        assert!(!DType::Utf8.is_nullable());
    }

    #[test]
    fn dtype_to_nullable_conversions() {
        assert_eq!(DType::Int64.to_nullable(), DType::Int64Nullable);
        assert_eq!(DType::Bool.to_nullable(), DType::BoolNullable);
        // ⚠ THIS LINE WAS RED ON main SINCE fa6caee91 AND NOBODY SAW IT.
        // It used to read `Float64.to_nullable() == Float64  // unchanged`,
        // which was true only while FP had no nullable float at all. fa6caee91
        // (br-frankenpandas-qkqfb slice 1) added DType::Float64Nullable and
        // pointed to_nullable at it, but that commit was gated with
        // `cargo check --all-targets` plus a NAME-FILTERED test run, so this
        // pre-existing test was never executed and the break went unnoticed.
        // Float64's nullable flavour IS Float64Nullable — that is the dtype's
        // entire reason to exist — so the assertion is what was stale.
        assert_eq!(DType::Float64.to_nullable(), DType::Float64Nullable);
        assert_eq!(
            DType::Float64Nullable.to_nullable(),
            DType::Float64Nullable,
            "idempotent: already nullable"
        );
        assert_eq!(DType::Int64Nullable.to_nullable(), DType::Int64Nullable);
    }

    #[test]
    fn dtype_to_non_nullable_conversions() {
        assert_eq!(DType::Int64Nullable.to_non_nullable(), DType::Int64);
        assert_eq!(DType::BoolNullable.to_non_nullable(), DType::Bool);
        assert_eq!(DType::Int64.to_non_nullable(), DType::Int64); // unchanged
        assert_eq!(DType::Float64.to_non_nullable(), DType::Float64);
    }

    #[test]
    fn nullable_dtype_name_reports_pandas_style() {
        assert_eq!(DType::Int64.name(), "int64");
        assert_eq!(DType::Int64Nullable.name(), "Int64"); // capital I
        assert_eq!(DType::Bool.name(), "bool");
        assert_eq!(DType::BoolNullable.name(), "boolean");
    }

    #[test]
    fn cast_scalar_int64_nullable_identity() {
        let val = Scalar::Int64(42);
        // Int64 -> Int64Nullable is identity (no actual conversion)
        let result = cast_scalar(&val, DType::Int64Nullable).unwrap();
        assert_eq!(result, Scalar::Int64(42));

        // Int64Nullable -> Int64 is also identity
        let result2 = cast_scalar(&val, DType::Int64).unwrap();
        assert_eq!(result2, Scalar::Int64(42));
    }

    #[test]
    fn cast_float_to_utf8_uses_pandas_str_float_with_scientific() {
        // pandas astype(str) of floats == Python str(float): whole -> ".0",
        // shortest round-trip decimals, scientific (e+NN/e-NN) for large/small,
        // inf -> "inf", NaN -> "nan". Verified vs live pandas 2.2.3. (Previously
        // large/small lost scientific notation, e.g. 1e16 -> "10000000000000000.0".)
        let cases: &[(f64, &str)] = &[
            (1.0, "1.0"),
            (2.5, "2.5"),
            (100.0, "100.0"),
            (0.1, "0.1"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (1e20, "1e+20"),
            (1e-5, "1e-05"),
            (1e-7, "1e-07"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ];
        for (v, expected) in cases {
            assert_eq!(
                cast_scalar(&Scalar::Float64(*v), DType::Utf8).unwrap(),
                Scalar::Utf8((*expected).to_owned()),
                "float {v} -> str"
            );
        }
    }

    fn float_to_string_for_astype_former(value: f64) -> String {
        if value.is_nan() {
            return "nan".to_owned();
        }
        if value.is_infinite() {
            return value.to_string();
        }
        let rendered = format!("{value:?}");
        match rendered.split_once('e') {
            None => rendered,
            Some((mantissa, exponent)) => {
                let (sign, digits) = match exponent.strip_prefix('-') {
                    Some(digits) => ('-', digits),
                    None => ('+', exponent.strip_prefix('+').unwrap_or(exponent)),
                };
                format!("{mantissa}e{sign}{digits:0>2}")
            }
        }
    }

    fn scientific_astype_values(len: usize) -> Vec<f64> {
        const EXPONENTS: [i32; 16] = [
            -300, -200, -100, -50, -10, -7, -6, -5, 16, 17, 20, 50, 100, 200, 300, 307,
        ];
        (0..len)
            .map(|position| {
                let mantissa = 1.0 + (position % 997) as f64 / 997.0;
                let magnitude = mantissa * 10.0_f64.powi(EXPONENTS[position % EXPONENTS.len()]);
                if position.is_multiple_of(2) {
                    magnitude
                } else {
                    -magnitude
                }
            })
            .collect()
    }

    #[test]
    fn float_to_string_for_astype_in_place_matches_former() {
        let fixed = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            -0.0,
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::MIN,
            1e16,
            -1e16,
            1e-5,
            -1e-5,
            1.234_567_890_123_456_8e20,
            -9.876_543_210_987_654e-123,
        ];
        for value in fixed.into_iter().chain(scientific_astype_values(16_384)) {
            assert_eq!(
                super::float_to_string_for_astype(value),
                float_to_string_for_astype_former(value),
                "value={value:?}"
            );
        }
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn float_to_string_for_astype_in_place_ab() {
        use std::time::Instant;

        const VALUES: usize = 16_384;
        const SAMPLES: usize = 10;
        let values = scientific_astype_values(VALUES);
        for &value in &values {
            let former = float_to_string_for_astype_former(value);
            assert!(former.contains('e'), "benchmark value must be scientific");
            assert_eq!(super::float_to_string_for_astype(value), former);
        }

        for _ in 0..2 {
            for &value in &values {
                std::hint::black_box(float_to_string_for_astype_former(value));
                std::hint::black_box(super::float_to_string_for_astype(value));
            }
        }

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut public_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            let run = |formatter: fn(f64) -> String| {
                let started = Instant::now();
                for &value in std::hint::black_box(&values) {
                    std::hint::black_box(formatter(std::hint::black_box(value)));
                }
                started.elapsed().as_nanos()
            };
            if sample.is_multiple_of(2) {
                former_ns.push(run(float_to_string_for_astype_former));
                public_ns.push(run(super::float_to_string_for_astype));
            } else {
                public_ns.push(run(super::float_to_string_for_astype));
                former_ns.push(run(float_to_string_for_astype_former));
            }
        }

        former_ns.sort_unstable();
        public_ns.sort_unstable();
        let former_p50 = former_ns[SAMPLES / 2];
        let public_p50 = public_ns[SAMPLES / 2];
        println!(
            "float_to_string_for_astype_in_place_ab values={VALUES} former_p50_ns={former_p50} public_p50_ns={public_p50} speedup={:.6} former_samples={former_ns:?} public_samples={public_ns:?}",
            former_p50 as f64 / public_p50 as f64
        );
    }

    #[test]
    fn cast_float_to_utf8_threshold_boundaries_match_python() {
        // Python str(float) switches to scientific notation only at |x| >= 1e16
        // or |x| < 1e-4. Values JUST INSIDE those bounds must stay decimal — a
        // formatter that switches to sci early (or late) diverges. All expected
        // values verified against Python 3 str()/repr (== pandas astype(str)).
        let cases: &[(f64, &str)] = &[
            (1e15, "1000000000000000.0"),
            (9_999_999_999_999_998.0, "9999999999999998.0"),
            (1_234_567_890_123_456.0, "1234567890123456.0"),
            (123_456_789_012_345.0, "123456789012345.0"),
            (12_345_678_901_234_567.0, "1.2345678901234568e+16"),
            (1e16, "1e+16"),
            (1.5e16, "1.5e+16"),
            (1e17, "1e+17"),
            (1e-4, "0.0001"),
            (5e-5, "5e-05"),
            (-1e15, "-1000000000000000.0"),
            (-1e16, "-1e+16"),
            (-1e-5, "-1e-05"),
        ];
        for (v, expected) in cases {
            assert_eq!(
                cast_scalar(&Scalar::Float64(*v), DType::Utf8).unwrap(),
                Scalar::Utf8((*expected).to_owned()),
                "float {v} -> str"
            );
        }
    }

    #[test]
    fn cast_to_bool_uses_pandas_nonzero_truthiness() {
        // pandas astype(bool): zero -> False, any nonzero -> True (not just 0/1),
        // -0.0 -> False, and NaN -> True (numpy bool(nan), br-cyi4h). Verified vs
        // live pandas 2.2.3.
        let cases_int: &[(i64, bool)] = &[(0, false), (1, true), (-3, true), (2, true)];
        for (v, expected) in cases_int {
            assert_eq!(
                cast_scalar(&Scalar::Int64(*v), DType::Bool).unwrap(),
                Scalar::Bool(*expected),
                "int {v} -> bool"
            );
        }
        let cases_float: &[(f64, bool)] = &[
            (0.0, false),
            (-0.0, false),
            (0.1, true),
            (2.5, true),
            (1.0, true),
            // pandas astype(bool): NaN is truthy -> True (numpy bool). br-cyi4h.
            (f64::NAN, true),
        ];
        for (v, expected) in cases_float {
            assert_eq!(
                cast_scalar(&Scalar::Float64(*v), DType::Bool).unwrap(),
                Scalar::Bool(*expected),
                "float {v} -> bool"
            );
        }
    }

    #[test]
    fn nullable_dtype_is_extension() {
        assert!(DType::Int64Nullable.is_extension());
        assert!(DType::BoolNullable.is_extension());
        assert!(!DType::Int64.is_extension());
        assert!(!DType::Bool.is_extension());
    }

    #[test]
    fn infer_dtype_preserves_string_numeric_mix_as_utf8_bucket() {
        let values = vec![Scalar::Utf8("x".into()), Scalar::Int64(7)];
        assert_eq!(
            infer_dtype(&values).expect("dtype should infer"),
            DType::Utf8
        );
    }

    #[test]
    fn infer_dtype_routes_bool_numeric_mix_to_utf8_object_bucket_rh1od() {
        // br-frankenpandas-rh1od, MEASURED live pandas 2.2.3: a bool mixed
        // with any numeric scalar constructs OBJECT ([True, 2] -> object,
        // payloads preserved); numpy's bool<int common-type never fires at
        // the constructor. Discriminating: before the change this inferred
        // Int64 and coerced True -> 1.
        let values = vec![Scalar::Bool(true), Scalar::Int64(7), Scalar::Bool(false)];
        assert_eq!(
            infer_dtype(&values).expect("dtype should infer"),
            DType::Utf8
        );
        let with_float = vec![Scalar::Int64(1), Scalar::Float64(2.5), Scalar::Bool(true)];
        assert_eq!(
            infer_dtype(&with_float).expect("dtype should infer"),
            DType::Utf8
        );
        let with_null = vec![
            Scalar::Bool(true),
            Scalar::Null(NullKind::Null),
            Scalar::Int64(2),
        ];
        assert_eq!(
            infer_dtype(&with_null).expect("dtype should infer"),
            DType::Utf8
        );
    }

    #[test]
    fn infer_dtype_keeps_nonmixed_bool_and_numeric_paths_rh1od() {
        // Pure bool stays bool; numeric-only mixes keep the common_dtype
        // lattice (int+float -> float64) — the object bucket is ONLY for the
        // cross-family mix.
        assert_eq!(
            infer_dtype(&[Scalar::Bool(true), Scalar::Bool(false)]).expect("dtype should infer"),
            DType::Bool
        );
        assert_eq!(
            infer_dtype(&[Scalar::Int64(1), Scalar::Float64(2.5)]).expect("dtype should infer"),
            DType::Float64
        );
    }

    // ── Scalar missingness methods ─────────────────────────────────────

    #[test]
    fn is_null_detects_explicit_nulls() {
        assert!(Scalar::Null(NullKind::Null).is_null());
        assert!(Scalar::Null(NullKind::NaN).is_null());
        assert!(!Scalar::Int64(42).is_null());
        assert!(!Scalar::Float64(f64::NAN).is_null());
    }

    #[test]
    fn is_na_matches_is_missing() {
        let vals = vec![
            Scalar::Null(NullKind::Null),
            Scalar::Float64(f64::NAN),
            Scalar::Int64(0),
            Scalar::Bool(false),
        ];
        for v in &vals {
            assert_eq!(v.is_na(), v.is_missing());
        }
    }

    #[test]
    fn coalesce_picks_first_non_missing() {
        let null = Scalar::Null(NullKind::Null);
        let fill = Scalar::Int64(99);
        assert_eq!(null.coalesce(&fill), fill);
        assert_eq!(fill.coalesce(&null), fill);
    }

    // ── Missingness utilities ──────────────────────────────────────────

    #[test]
    fn isna_notna_complement() {
        let vals = vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(f64::NAN),
            Scalar::Float64(3.0),
        ];
        let na = super::isna(&vals);
        let not = super::notna(&vals);
        assert_eq!(na, vec![false, true, true, false]);
        for (a, b) in na.iter().zip(not.iter()) {
            assert_ne!(a, b);
        }
    }

    #[test]
    fn count_na_counts_missing() {
        let vals = vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(f64::NAN),
        ];
        assert_eq!(super::count_na(&vals), 2);
    }

    #[test]
    fn fill_na_replaces_missing() {
        let vals = vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(f64::NAN),
            Scalar::Int64(4),
        ];
        let filled = super::fill_na(&vals, &Scalar::Int64(0));
        assert_eq!(filled[0], Scalar::Int64(1));
        assert_eq!(filled[1], Scalar::Int64(0));
        assert_eq!(filled[2], Scalar::Int64(0));
        assert_eq!(filled[3], Scalar::Int64(4));
    }

    #[test]
    fn dropna_removes_missing() {
        let vals = vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Int64(3),
            Scalar::Float64(f64::NAN),
        ];
        let kept = super::dropna(&vals);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], Scalar::Int64(1));
        assert_eq!(kept[1], Scalar::Int64(3));
    }

    #[test]
    fn null_helpers_match_scalar_oracle_imt0c() {
        // Differential vs independent scalar null-helper oracle
        // (br-frankenpandas-imt0c). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3202034522624059733)
                .wrapping_add(4354685564936845319);
            *seed
        }

        fn assert_null_helpers(case: usize, values: &[Scalar], fill: &Scalar) {
            let expected_missing = values.iter().filter(|value| value.is_missing()).count();
            let expected_dropped = values
                .iter()
                .filter(|value| !value.is_missing())
                .cloned()
                .collect::<Vec<_>>();
            let expected_filled = values
                .iter()
                .map(|value| {
                    if value.is_missing() {
                        fill.clone()
                    } else {
                        value.clone()
                    }
                })
                .collect::<Vec<_>>();

            assert_eq!(
                super::count_na(values),
                expected_missing,
                "case={case}: count_na mismatch for {values:?}"
            );

            let dropped = super::dropna(values);
            assert_eq!(
                dropped.len(),
                expected_dropped.len(),
                "case={case}: dropna length mismatch for {values:?}"
            );
            for (pos, (actual, expected)) in dropped.iter().zip(expected_dropped.iter()).enumerate()
            {
                assert!(
                    actual.semantic_eq(expected),
                    "case={case} pos={pos}: dropna expected {expected:?}, got {actual:?}"
                );
            }

            let filled = super::fill_na(values, fill);
            assert_eq!(
                filled.len(),
                expected_filled.len(),
                "case={case}: fill_na length mismatch for {values:?}"
            );
            for (pos, (actual, expected)) in filled.iter().zip(expected_filled.iter()).enumerate() {
                assert!(
                    actual.semantic_eq(expected),
                    "case={case} pos={pos}: fill_na expected {expected:?}, got {actual:?}"
                );
            }
        }

        let all_missing = [
            Scalar::Null(NullKind::Null),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(f64::NAN),
            Scalar::Timedelta64(i64::MIN),
        ];
        assert_null_helpers(usize::MAX, &all_missing, &Scalar::Utf8("filled".into()));

        let mut seed = 0xc011_a7ed_0b5e_1a55_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 83 + 1) as usize;
            let mut values = Vec::with_capacity(len);
            for pos in 0..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                values.push(match next(&mut seed) % 11 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Timedelta64(i64::MIN),
                    4 => Scalar::Bool(raw & 1 == 0),
                    5 => Scalar::Int64(raw),
                    6 => Scalar::Float64(raw as f64 / 37.0),
                    7 => Scalar::Float64(if raw & 1 == 0 { 0.0 } else { -0.0 }),
                    8 => Scalar::Utf8(format!("null_helper_{case}_{pos}")),
                    9 => Scalar::Utf8(String::new()),
                    _ => Scalar::Timedelta64(raw),
                });
            }

            let fill = match case % 5 {
                0 => Scalar::Bool(true),
                1 => Scalar::Int64(-777),
                2 => Scalar::Float64(12.5),
                3 => Scalar::Utf8("filled".into()),
                _ => Scalar::Timedelta64(123_456),
            };
            assert_null_helpers(case, &values, &fill);
        }
    }

    // ── Nanops ─────────────────────────────────────────────────────────

    #[test]
    fn nansum_skips_nulls() {
        let vals = vec![
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(2.0),
            Scalar::Float64(f64::NAN),
            Scalar::Int64(7),
        ];
        assert_eq!(super::nansum(&vals), Scalar::Float64(10.0));
    }

    #[test]
    fn nansum_empty_returns_zero() {
        assert_eq!(super::nansum(&[]), Scalar::Float64(0.0));
    }

    #[test]
    fn nansum_nanmean_match_numeric_and_timedelta_oracle_1xmi7() {
        // Differential vs independent sum/mean oracles
        // (br-frankenpandas-1xmi7). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn expected_numeric(values: &[Scalar]) -> (Scalar, Scalar) {
            let mut sum = 0.0;
            let mut count = 0usize;
            for value in values {
                if value.is_missing() {
                    continue;
                }
                if let Ok(value) = value.to_f64() {
                    sum += value;
                    count += 1;
                }
            }
            let mean = if count == 0 {
                Scalar::Null(NullKind::NaN)
            } else {
                Scalar::Float64(sum / count as f64)
            };
            (Scalar::Float64(sum), mean)
        }

        fn expected_timedelta(values: &[Scalar]) -> (Scalar, Scalar) {
            let mut sum = 0_i128;
            let mut count = 0_i128;
            for value in values {
                if let Scalar::Timedelta64(ns) = value
                    && !value.is_missing()
                {
                    sum += i128::from(*ns);
                    count += 1;
                }
            }
            if count == 0 {
                return (Scalar::Timedelta64(0), Scalar::Timedelta64(Timedelta::NAT));
            }
            // br-frankenpandas-opz27: this reference oracle used to clamp, which
            // is the exact behaviour the production path was just fixed away
            // from. Keeping the clamp here would leave the oracle blessing a
            // contradicted rule (it only ever agreed because these inputs do
            // not overflow). Mirror the representable-range contract instead.
            (
                super::timedelta_ns_to_scalar(sum),
                super::timedelta_ns_to_scalar(sum / count),
            )
        }

        fn assert_sum_mean(
            case: usize,
            family: &str,
            values: &[Scalar],
            expected_sum: Scalar,
            expected_mean: Scalar,
        ) {
            let actual_sum = super::nansum(values);
            let actual_mean = super::nanmean(values);
            assert!(
                actual_sum.semantic_eq(&expected_sum),
                "case={case} family={family}: expected sum {expected_sum:?}, got {actual_sum:?} for {values:?}"
            );
            assert!(
                actual_mean.semantic_eq(&expected_mean),
                "case={case} family={family}: expected mean {expected_mean:?}, got {actual_mean:?} for {values:?}"
            );
        }

        let all_missing = [Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        let (sum, mean) = expected_numeric(&all_missing);
        assert_sum_mean(usize::MAX, "numeric_all_missing", &all_missing, sum, mean);

        let td_all_missing = [Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)];
        let (sum, mean) = expected_timedelta(&td_all_missing);
        assert_sum_mean(
            usize::MAX - 1,
            "timedelta_all_missing",
            &td_all_missing,
            sum,
            mean,
        );

        let mut seed = 0x511d_ed5a_7a11_1a55_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 89 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 8 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 257),
                    5 => Scalar::Float64(raw as f64 / 67.0),
                    6 => Scalar::Float64(0.0),
                    _ => Scalar::Float64(-0.0),
                });
            }
            let (sum, mean) = expected_numeric(&numeric);
            assert_sum_mean(case, "numeric", &numeric, sum, mean);

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            let (sum, mean) = expected_timedelta(&timedeltas);
            assert_sum_mean(case, "timedelta", &timedeltas, sum, mean);
        }
    }

    #[test]
    fn nannunique_merges_negative_zero_and_zero() {
        let vals = vec![
            Scalar::Float64(-0.0),
            Scalar::Float64(0.0),
            Scalar::Float64(1.0),
        ];
        assert_eq!(super::nannunique(&vals), Scalar::Int64(2));
    }

    #[test]
    fn nannunique_object_numbers_compare_exactly_7v4wf() {
        // pandas 2.2.3: Series(values, dtype=object).nunique() == 8.
        // The values just beyond exact f64 integer precision must not fold
        // together, and the string "1" remains a separate value.
        let values = [
            Scalar::Bool(true),
            Scalar::Float64(1.0),
            Scalar::Int64(1),
            Scalar::Bool(false),
            Scalar::Float64(-0.0),
            Scalar::Int64(0),
            Scalar::Utf8("1".to_owned()),
            Scalar::Float64(1.5),
            Scalar::Int64(9_007_199_254_740_992),
            Scalar::Float64(9_007_199_254_740_992.0),
            Scalar::Int64(9_007_199_254_740_993),
            Scalar::Int64(i64::MAX),
            Scalar::Float64(9_223_372_036_854_775_808.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(f64::NAN),
        ];
        assert_eq!(super::nannunique(&values), Scalar::Int64(8));
        assert_eq!(
            super::nannunique(&[
                Scalar::Int64(i64::MIN),
                Scalar::Float64(-9_223_372_036_854_775_808.0),
                Scalar::Float64(f64::NEG_INFINITY),
                Scalar::Float64(f64::INFINITY),
            ]),
            Scalar::Int64(3)
        );
    }

    #[test]
    fn nannunique_uses_host_equality_not_repr_7v4wf() {
        struct SameRepr(u8);

        impl super::HostObject for SameRepr {
            fn host_eq(&self, other: &dyn super::HostObject) -> bool {
                other
                    .as_any()
                    .downcast_ref::<Self>()
                    .is_some_and(|other| self.0 == other.0)
            }
            fn host_repr(&self) -> String {
                "same display".to_owned()
            }
            fn host_str(&self) -> String {
                self.host_repr()
            }
            fn host_hash(&self) -> Option<u64> {
                Some(0)
            }
            fn host_cmp(&self, _: &dyn super::HostObject) -> Option<std::cmp::Ordering> {
                None
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let cell = |id| {
            Scalar::Object(super::ObjectValue::Host(super::HostValue::new(SameRepr(
                id,
            ))))
        };
        assert_eq!(
            super::nannunique(&[cell(1), cell(2), cell(1), Scalar::Null(NullKind::Null)]),
            Scalar::Int64(2)
        );
    }

    #[test]
    fn nannunique_matches_scalar_bucket_oracle_elvbg() {
        // Differential vs independent scalar unique-bucket oracle
        // (br-frankenpandas-elvbg). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn same_bucket(left: &Scalar, right: &Scalar) -> bool {
            if let (Scalar::Float64(left), Scalar::Float64(right)) = (left, right) {
                return left == right;
            }
            // Compare mixed numbers exactly through i128, independently of
            // the production key's i64 range check and hash normalization.
            let integer = |value: &Scalar| match value {
                Scalar::Bool(value) => Some(i128::from(*value)),
                Scalar::Int64(value) => Some(i128::from(*value)),
                Scalar::Float64(value) if value.is_finite() && value.fract() == 0.0 => {
                    Some(*value as i128)
                }
                _ => None,
            };
            if let (Some(left), Some(right)) = (integer(left), integer(right)) {
                return left == right;
            }
            left == right
        }

        fn expected_nunique(values: &[Scalar]) -> i64 {
            let mut seen = Vec::<Scalar>::new();
            for value in values {
                if value.is_missing() {
                    continue;
                }
                if !seen.iter().any(|existing| same_bucket(existing, value)) {
                    seen.push(value.clone());
                }
            }
            seen.len() as i64
        }

        fn assert_nannunique(case: usize, values: &[Scalar]) {
            assert_eq!(
                super::nannunique(values),
                Scalar::Int64(expected_nunique(values)),
                "case={case}: nannunique mismatch for {values:?}"
            );
        }

        assert_nannunique(
            usize::MAX,
            &[
                Scalar::Float64(-0.0),
                Scalar::Float64(0.0),
                Scalar::Float64(f64::NAN),
                Scalar::Null(NullKind::Null),
                Scalar::Timedelta64(i64::MIN),
            ],
        );

        let mut seed = 0x0e1b_60d0_b5e7_u64;
        for case in 0..320 {
            let len = (next(&mut seed) % 97 + 1) as usize;
            let mut values = Vec::with_capacity(len);
            for pos in 0..len {
                let raw = (next(&mut seed) % 1_001) as i64 - 500;
                values.push(match next(&mut seed) % 11 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 37),
                    5 => Scalar::Float64(raw as f64 / 19.0),
                    6 => Scalar::Float64(0.0),
                    7 => Scalar::Float64(-0.0),
                    8 => Scalar::Utf8(format!("uniq_{}", pos % 13)),
                    9 => Scalar::Utf8(String::new()),
                    _ => Scalar::Timedelta64(raw % 41),
                });
            }
            assert_nannunique(case, &values);
        }
    }

    #[test]
    fn nanmean_basic() {
        let vals = vec![
            Scalar::Float64(2.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(4.0),
        ];
        assert_eq!(super::nanmean(&vals), Scalar::Float64(3.0));
    }

    #[test]
    fn nanmean_all_null_returns_nan() {
        let vals = vec![Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert!(super::nanmean(&vals).is_missing());
    }

    #[test]
    fn nansum_nanmean_timedelta64_preserves_dtype_620mj() {
        // Per br-frankenpandas-620mj: pandas td_series.sum()/mean() return
        // Timedelta64, not Float64(0.0). Was silently zero before because
        // collect_finite drops Timedelta64 (to_f64 errors).
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        assert_eq!(super::nansum(&vals), Scalar::Timedelta64(6 * one_hour));
        assert_eq!(super::nanmean(&vals), Scalar::Timedelta64(2 * one_hour));
    }

    #[test]
    fn nansum_nanmean_timedelta64_skips_nat_620mj() {
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(Timedelta::NAT),
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(3 * one_hour),
            Scalar::Timedelta64(Timedelta::NAT),
        ];
        // NAT is missing → skipped. Sum: 1h+3h=4h; mean: 2h.
        assert_eq!(super::nansum(&vals), Scalar::Timedelta64(4 * one_hour));
        assert_eq!(super::nanmean(&vals), Scalar::Timedelta64(2 * one_hour));
    }

    /// br-frankenpandas-opz27: the Timedelta reduction surface used to narrow
    /// its exact i128 accumulator with `clamp(i64::MIN, i64::MAX)`, which
    /// fabricated a finite Timedelta.max on positive overflow. Live pandas
    /// 2.2.3 raises `ValueError: overflow in timedelta operation` here; FP
    /// surfaces NaT per the lgyy8 convention. A clamping implementation
    /// returns `Timedelta64(i64::MAX)` and fails this.
    #[test]
    fn nansum_timedelta_overflow_is_nat_not_fabricated_max_opz27() {
        let vals = vec![Scalar::Timedelta64(i64::MAX), Scalar::Timedelta64(i64::MAX)];
        let got = super::nansum(&vals);
        assert!(
            got.is_missing(),
            "overflowing sum must be missing, got {got:?}"
        );
        assert_eq!(got, Scalar::Timedelta64(Timedelta::NAT));
        assert_ne!(got, Scalar::Timedelta64(i64::MAX));
    }

    /// The negative direction used to reach NaT only *by accident*, because
    /// `Timedelta::NAT == i64::MIN` is exactly the clamp's lower bound — and
    /// that bound is off by one against the true minimum (`i64::MIN + 1`).
    /// Pin both the sentinel and the boundary so the accident becomes a rule.
    #[test]
    fn nansum_timedelta_negative_overflow_is_nat_opz27() {
        let min_repr = i64::MIN + 1; // Timedelta.min; i64::MIN is the NaT sentinel
        let vals = vec![Scalar::Timedelta64(min_repr), Scalar::Timedelta64(min_repr)];
        assert_eq!(super::nansum(&vals), Scalar::Timedelta64(Timedelta::NAT));

        // Exactly the most-negative representable total stays a real value and
        // must NOT collapse into the sentinel one nanosecond above it.
        let exact = vec![Scalar::Timedelta64(min_repr + 1), Scalar::Timedelta64(-1)];
        let got = super::nansum(&exact);
        assert_eq!(got, Scalar::Timedelta64(min_repr));
        assert!(!got.is_missing(), "Timedelta.min is representable, not NaT");
    }

    /// pandas 2.2.3: `Series([Timedelta.min, Timedelta.max]).max() - .min()`
    /// raises OverflowError. FP used `saturating_sub`, fabricating
    /// Timedelta.max as a plausible range.
    #[test]
    fn nanptp_timedelta_overflow_is_nat_opz27() {
        let vals = vec![
            Scalar::Timedelta64(i64::MIN + 1),
            Scalar::Timedelta64(i64::MAX),
        ];
        let got = super::nanptp(&vals);
        assert!(
            got.is_missing(),
            "unrepresentable range must be NaT, got {got:?}"
        );
        assert_ne!(got, Scalar::Timedelta64(i64::MAX));

        // A representable range is still exact to the nanosecond (the reason
        // this path avoids f64 at all).
        let hour = 3_600 * 1_000_000_000_i64;
        let ok = vec![Scalar::Timedelta64(hour), Scalar::Timedelta64(4 * hour)];
        assert_eq!(super::nanptp(&ok), Scalar::Timedelta64(3 * hour));
    }

    /// The load-bearing cumsum case: accumulation stays exact in i128, so only
    /// the *unrepresentable* index goes NaT and a later index that returns to
    /// range emits its true value. A clamping implementation pins `running` at
    /// i64::MAX and can never produce the final value, so it fails this test.
    #[test]
    fn nancumsum_timedelta_overflow_recovers_exact_value_opz27() {
        let vals = vec![
            Scalar::Timedelta64(i64::MAX),
            Scalar::Timedelta64(i64::MAX), // true total 2*i64::MAX: unrepresentable
            Scalar::Timedelta64(i64::MIN + 1), // back in range: total == i64::MAX
        ];
        let out = super::nancumsum(&vals);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], Scalar::Timedelta64(i64::MAX));
        assert!(
            out[1].is_missing(),
            "overflowed index must be NaT, got {:?}",
            out[1]
        );
        assert_eq!(
            out[2],
            Scalar::Timedelta64(i64::MAX),
            "exact i128 accumulation must recover; a clamped running sum cannot"
        );
    }

    /// Non-overflowing cumsum is unchanged bit-for-bit, and input NaT still
    /// passes through without advancing the running total.
    #[test]
    fn nancumsum_timedelta_exact_path_unchanged_opz27() {
        let sec = 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(sec),
            Scalar::Timedelta64(Timedelta::NAT),
            Scalar::Timedelta64(2 * sec),
        ];
        let out = super::nancumsum(&vals);
        assert_eq!(out[0], Scalar::Timedelta64(sec));
        assert!(out[1].is_missing());
        assert_eq!(out[2], Scalar::Timedelta64(3 * sec));
    }

    const DAY_NS: i64 = 86_400 * 1_000_000_000;
    /// 2020-01-01T00:00:00Z in epoch nanoseconds.
    const DT_2020: i64 = 1_577_836_800_000_000_000;

    /// br-frankenpandas-axhhk: every one of these returned `Null(NaN)` (or
    /// `None`) before the Datetime64 arms existed, because `Datetime64::to_f64()`
    /// errors and each reduction fell through to the f64 catch-all. Expectations
    /// are the live pandas 2.2.3 answers for
    /// `Series([2020-01-01, +60d, +31d])`:
    ///   min 2020-01-01 · max 2020-03-01 · ptp Timedelta 60 days
    ///   argmin 0 · argmax 1 · cummax/cummin Timestamps
    #[test]
    fn datetime64_ordering_reductions_match_pandas_axhhk() {
        let d = Scalar::Datetime64;
        let vals = vec![
            d(DT_2020),
            d(DT_2020 + 60 * DAY_NS),
            d(DT_2020 + 31 * DAY_NS),
        ];

        assert_eq!(super::nanmin(&vals), d(DT_2020));
        assert_eq!(super::nanmax(&vals), d(DT_2020 + 60 * DAY_NS));
        assert_eq!(super::nanargmin(&vals), Some(0));
        assert_eq!(super::nanargmax(&vals), Some(1));

        // ptp of two INSTANTS is a DURATION: Timedelta64, not Datetime64.
        let span = super::nanptp(&vals);
        assert_eq!(span, Scalar::Timedelta64(60 * DAY_NS));
        assert_eq!(span.dtype(), DType::Timedelta64);

        assert_eq!(
            super::nancummax(&vals),
            vec![
                d(DT_2020),
                d(DT_2020 + 60 * DAY_NS),
                d(DT_2020 + 60 * DAY_NS)
            ]
        );
        assert_eq!(
            super::nancummin(&vals),
            vec![d(DT_2020), d(DT_2020), d(DT_2020)]
        );
    }

    /// The size-dependence is the part that made this bug quiet, so pin it
    /// explicitly rather than only asserting the headline. A ONE-element
    /// datetime slice was always correct (the `(None, _)` arm seeds `min`
    /// before any comparison runs); TWO elements hit the catch-all and
    /// returned NaN. A regression that drops the Datetime64 arm would still
    /// pass a single-element test.
    #[test]
    fn datetime64_min_max_size_dependence_pinned_axhhk() {
        let d = Scalar::Datetime64;
        let one = vec![d(DT_2020)];
        assert_eq!(super::nanmin(&one), d(DT_2020));
        assert_eq!(super::nanmax(&one), d(DT_2020));

        let two = vec![d(DT_2020 + DAY_NS), d(DT_2020)];
        let got_min = super::nanmin(&two);
        assert!(
            !got_min.is_missing(),
            "2-element datetime min must not be missing, got {got_min:?}"
        );
        assert_eq!(got_min, d(DT_2020));
        assert_eq!(super::nanmax(&two), d(DT_2020 + DAY_NS));
    }

    /// NaT still skips, and a datetime span too large for i64 surfaces NaT via
    /// the shared opz27 narrowing rather than a fabricated extreme.
    #[test]
    fn datetime64_reductions_skip_nat_and_guard_span_overflow_axhhk() {
        let d = Scalar::Datetime64;
        let with_nat = vec![
            d(Timestamp::NAT),
            d(DT_2020 + 31 * DAY_NS),
            d(DT_2020),
            d(Timestamp::NAT),
        ];
        assert_eq!(super::nanmin(&with_nat), d(DT_2020));
        assert_eq!(super::nanmax(&with_nat), d(DT_2020 + 31 * DAY_NS));
        assert_eq!(super::nanptp(&with_nat), Scalar::Timedelta64(31 * DAY_NS));
        // argmin/argmax report positions in the ORIGINAL slice, NaT skipped.
        assert_eq!(super::nanargmin(&with_nat), Some(2));
        assert_eq!(super::nanargmax(&with_nat), Some(1));

        // Span exceeding i64 ns: NaT, never a fabricated Timedelta.max.
        let huge = vec![d(i64::MIN + 1), d(i64::MAX)];
        let span = super::nanptp(&huge);
        assert!(span.is_missing(), "unrepresentable span must be NaT");
        assert_ne!(span, Scalar::Timedelta64(i64::MAX));
    }

    /// br-frankenpandas-adv58: mean/median/quantile returned `Null(NaN)` for
    /// datetime input. Expectations are the live pandas 2.2.3 answers for
    /// `Series([2020-01-01, +60d, +31d])`, which at day granularity pandas
    /// computes exactly:
    ///   mean 2020-01-31T08:00 · median 2020-02-01 · q0.5 2020-02-01
    ///   q0.25 2020-01-16T12:00
    #[test]
    fn datetime64_averaging_reductions_match_pandas_adv58() {
        let d = Scalar::Datetime64;
        let vals = vec![
            d(DT_2020),
            d(DT_2020 + 60 * DAY_NS),
            d(DT_2020 + 31 * DAY_NS),
        ];
        // 1580457600e9 / 1580515200e9 / 1579176000e9, straight from the probe.
        assert_eq!(super::nanmean(&vals), d(1_580_457_600_000_000_000));
        assert_eq!(super::nanmedian(&vals), d(1_580_515_200_000_000_000));
        assert_eq!(super::nanquantile(&vals, 0.5), d(1_580_515_200_000_000_000));
        assert_eq!(
            super::nanquantile(&vals, 0.25),
            d(1_579_176_000_000_000_000)
        );
    }

    /// The even-count rounding rule, probed at 1 ns granularity where pandas is
    /// exact. It is TRUNCATION TOWARD ZERO — plain Rust integer division.
    /// `floor` would give -1 for [-1,0]; ties-to-even would give 2 for [1,2].
    /// Both are refuted by these cases, so this test discriminates against the
    /// two rounding rules a reimplementation is most likely to pick.
    #[test]
    fn datetime64_mean_median_round_toward_zero_adv58() {
        let d = Scalar::Datetime64;
        for (a, b, want) in [
            (0_i64, 1_i64, 0_i64),
            (0, 3, 1),
            (1, 2, 1),
            (-1, 0, 0),
            (-3, 0, -1),
            (-2, -1, -1),
            (0, 2, 1),
            (-2, 0, -1),
        ] {
            let vals = vec![d(a), d(b)];
            assert_eq!(
                super::nanmean(&vals),
                d(want),
                "mean of [{a}, {b}] should be {want}"
            );
            assert_eq!(
                super::nanmedian(&vals),
                d(want),
                "median of [{a}, {b}] should be {want}"
            );
        }
    }

    /// NaT is skipped, and an all-NaT datetime input stays in the Datetime
    /// family rather than degrading to a numeric NaN.
    #[test]
    fn datetime64_averaging_skips_nat_adv58() {
        let d = Scalar::Datetime64;
        let vals = vec![d(DT_2020), d(Timestamp::NAT), d(DT_2020 + 2 * DAY_NS)];
        // pandas: mean == median == 2020-01-02, count 2.
        assert_eq!(super::nanmean(&vals), d(DT_2020 + DAY_NS));
        assert_eq!(super::nanmedian(&vals), d(DT_2020 + DAY_NS));

        let all_nat = vec![d(Timestamp::NAT), d(Timestamp::NAT)];
        let got = super::nanmean(&all_nat);
        assert!(
            got.is_missing(),
            "all-NaT mean must be missing, got {got:?}"
        );
        assert_eq!(
            got.dtype(),
            DType::datetime64_naive(),
            "must stay Datetime64"
        );
    }

    /// FP is EXACT here and pandas is not: pandas routes datetime
    /// mean/median/quantile through f64, so at 2020-era magnitudes (~1.58e18,
    /// f64 ULP 256 ns) it snaps to a 256 ns grid — it returns B+0 for the mean
    /// of the CONSTANT series [B+1, B+1], and for an odd-count median it can
    /// return a Timestamp that is not even one of the inputs. FP keeps the
    /// exact i128 treatment its Timedelta sibling already had. DISC-019.
    #[test]
    fn datetime64_averaging_is_exact_where_pandas_snaps_adv58() {
        let d = Scalar::Datetime64;

        // Constant series: the answer is unambiguous; pandas still loses it.
        let constant = vec![d(DT_2020 + 1), d(DT_2020 + 1)];
        assert_eq!(super::nanmean(&constant), d(DT_2020 + 1));
        assert_eq!(super::nanmedian(&constant), d(DT_2020 + 1));

        // Odd-count median is a SELECTION: the result must be an input value.
        let odd = vec![d(DT_2020), d(DT_2020 + 129), d(DT_2020 + 258)];
        let med = super::nanmedian(&odd);
        assert_eq!(med, d(DT_2020 + 129));
        assert!(
            odd.contains(&med),
            "odd-count median must be one of the inputs; pandas returns B+256, which is not"
        );
    }

    /// br-frankenpandas-40ujm: datetime std returned `Null(NaN)`; pandas 2.2.3
    /// returns a Timedelta. Every value below is the probed oracle answer for
    /// `Series([2020-01-01, +60d, +31d])`, in raw ns:
    ///   ddof=1 (default) 2592479955563784   ddof=0 2116751019841492
    ///   ddof=2           3666320313338702   ddof=3 NaT (n - ddof <= 0)
    /// pandas truncates the sqrt toward zero (ddof=0 is 2116751019841492.8).
    #[test]
    fn datetime64_std_matches_pandas_ddof_variants_40ujm() {
        let d = Scalar::Datetime64;
        let vals = vec![
            d(DT_2020),
            d(DT_2020 + 60 * DAY_NS),
            d(DT_2020 + 31 * DAY_NS),
        ];
        // Dispersion of instants is a DURATION: Timedelta64, not Datetime64.
        let s1 = super::nanstd(&vals, 1);
        assert_eq!(s1, Scalar::Timedelta64(2_592_479_955_563_784));
        assert_eq!(s1.dtype(), DType::Timedelta64);
        assert_eq!(
            super::nanstd(&vals, 0),
            Scalar::Timedelta64(2_116_751_019_841_492)
        );
        assert_eq!(
            super::nanstd(&vals, 2),
            Scalar::Timedelta64(3_666_320_313_338_702)
        );
        // n - ddof <= 0 => NaT, matching pandas.
        assert!(super::nanstd(&vals, 3).is_missing());
    }

    /// pandas returns the SAME std for a Datetime64 series and a Timedelta64
    /// series built from identical ns. That equivalence is the whole basis for
    /// routing both families through one computation, so pin it directly.
    #[test]
    fn datetime64_std_equals_timedelta64_std_on_same_ns_40ujm() {
        let offsets = [0_i64, 60 * DAY_NS, 31 * DAY_NS];
        let dt: Vec<Scalar> = offsets.iter().map(|o| Scalar::Datetime64(*o)).collect();
        let td: Vec<Scalar> = offsets.iter().map(|o| Scalar::Timedelta64(*o)).collect();
        assert_eq!(super::nanstd(&dt, 1), super::nanstd(&td, 1));
        assert_eq!(
            super::nanstd(&dt, 1),
            Scalar::Timedelta64(2_592_479_955_563_784)
        );
    }

    /// NaT skips (a 3-element series with one NaT must equal the 2-element
    /// series without it), a single element gives NaT at the default ddof, and
    /// var/sem stay REFUSED for datetimes because pandas raises on them.
    #[test]
    fn datetime64_std_skips_nat_and_var_sem_stay_unsupported_40ujm() {
        let d = Scalar::Datetime64;
        let with_nat = vec![d(DT_2020), d(Timestamp::NAT), d(DT_2020 + 2 * DAY_NS)];
        let without = vec![d(DT_2020), d(DT_2020 + 2 * DAY_NS)];
        // pandas: both are Timedelta 1 days 09:56:28.051789035.
        assert_eq!(super::nanstd(&with_nat, 1), super::nanstd(&without, 1));
        assert_eq!(
            super::nanstd(&with_nat, 1),
            Scalar::Timedelta64(122_188_051_789_035)
        );

        // n=1 with ddof=1 -> NaT, as pandas returns.
        assert!(super::nanstd(&[d(DT_2020)], 1).is_missing());
        assert!(super::nanstd(&[d(Timestamp::NAT)], 1).is_missing());

        // pandas RAISES TypeError for datetime64 var and sem. FP must not
        // invent a value: these stay on the Timedelta-only gate and report
        // missing. A regression that widened them would return a number here.
        let vals = vec![d(DT_2020), d(DT_2020 + 60 * DAY_NS)];
        assert!(super::nanvar(&vals, 1).is_missing());
        assert!(super::nansem(&vals, 1).is_missing());
    }

    /// br-frankenpandas-qoabs: Period is the THIRD dtype whose `to_f64()`
    /// errors, so min/max fell into the f64 catch-all and returned
    /// `Null(NaN)`. pandas 2.2.3 on `Series([2020-01, 2020-03, 2020-02], M)`
    /// gives min 2020-01 and max 2020-03; ordinals are 600/601/602.
    #[test]
    fn period_min_max_match_pandas_qoabs() {
        let p = |ordinal: i64| Scalar::Period(Period::new(ordinal, PeriodFreq::Monthly));
        let vals = vec![p(600), p(602), p(601)];
        assert_eq!(super::nanmin(&vals), p(600));
        assert_eq!(super::nanmax(&vals), p(602));

        // Size-dependence, exactly as in axhhk: ONE element always worked via
        // the `(None, _)` seed, so a test with a single value would pass even
        // with no Period arm at all. Assert both sizes.
        assert_eq!(super::nanmin(&[p(600)]), p(600));
        let two = vec![p(602), p(600)];
        assert!(!super::nanmin(&two).is_missing());
        assert_eq!(super::nanmin(&two), p(600));
        assert_eq!(super::nanmax(&two), p(602));
    }

    /// A Period whose ordinal is the NaT sentinel is missing and skipped, and
    /// an all-missing Period input reports missing rather than a value.
    #[test]
    fn period_min_max_skip_nat_qoabs() {
        let p = |ordinal: i64| Scalar::Period(Period::new(ordinal, PeriodFreq::Monthly));
        let nat = Scalar::Period(Period::new(i64::MIN, PeriodFreq::Monthly));
        let vals = vec![nat.clone(), p(602), p(600), nat.clone()];
        assert_eq!(super::nanmin(&vals), p(600));
        assert_eq!(super::nanmax(&vals), p(602));
        assert!(super::nanmin(&[nat.clone(), nat]).is_missing());
    }

    /// MIXED FREQ must not be ordered. pandas refuses it outright
    /// (`IncompatibleFrequency: Input has different freq=D from Period(freq=M)`),
    /// so FP reports missing rather than inventing an order. This is the test
    /// that discriminates: an implementation comparing raw ordinals would
    /// happily return a value here, because monthly 2020-01 is ordinal 600
    /// while daily 2020-01-05 is 18267 — it would call the daily period later.
    #[test]
    fn period_mixed_freq_is_not_ordered_qoabs() {
        let month = Scalar::Period(Period::new(600, PeriodFreq::Monthly));
        let day = Scalar::Period(Period::new(18_267, PeriodFreq::Daily));
        let vals = vec![month.clone(), day.clone()];
        let got_min = super::nanmin(&vals);
        assert!(
            got_min.is_missing(),
            "mixed-freq Period min must not be ordered, got {got_min:?}"
        );
        assert_ne!(
            got_min, day,
            "must not rank the daily period by raw ordinal"
        );
        assert!(super::nanmax(&vals).is_missing());
    }

    /// br-frankenpandas-d7zjp: the rest of the Period reduction family, which
    /// qoabs deferred because a `fn(i64) -> Scalar` constructor cannot carry a
    /// freq. Expectations are the probed pandas 2.2.3 answers for
    /// `Series([2020-01, 2020-03, 2020-02], freq=M)` (ordinals 600/601/602):
    ///   median 2020-02 · quantile(0.5) 2020-02 · idxmin 0 · idxmax 1
    ///   cummax ends 2020-03 · cummin ends 2020-01
    #[test]
    fn period_full_reduction_family_matches_pandas_d7zjp() {
        let p = |ordinal: i64| Scalar::Period(Period::new(ordinal, PeriodFreq::Monthly));
        let vals = vec![p(600), p(602), p(601)];

        assert_eq!(super::nanmedian(&vals), p(601));
        assert_eq!(super::nanquantile(&vals, 0.5), p(601));
        assert_eq!(super::nanargmin(&vals), Some(0));
        assert_eq!(super::nanargmax(&vals), Some(1));
        assert_eq!(super::nancummax(&vals), vec![p(600), p(602), p(602)]);
        assert_eq!(super::nancummin(&vals), vec![p(600), p(600), p(600)]);
    }

    /// Even-count Period median picks by TRUNCATION TOWARD ZERO on the ordinal,
    /// the same rule the datetime family uses. Probed: pandas gives 2020-02 for
    /// [2020-01, 2020-04] (ordinals 600/603, midpoint 601.5) and 2020-01 for
    /// [2020-01, 2020-02] (600/601, midpoint 600.5).
    #[test]
    fn period_even_count_median_truncates_toward_zero_d7zjp() {
        let p = |ordinal: i64| Scalar::Period(Period::new(ordinal, PeriodFreq::Monthly));
        assert_eq!(super::nanmedian(&[p(600), p(603)]), p(601));
        assert_eq!(super::nanmedian(&[p(600), p(601)]), p(600));
    }

    /// MIXED FREQ must not be ordered by ANY of these, for the same reason as
    /// in qoabs: pandas raises IncompatibleFrequency, and raw ordinals are not
    /// comparable across freqs (monthly 2020-01 is 600, daily 2020-01-05 is
    /// 18267). The family enum encodes the freq, so a mixed input is simply not
    /// one family and never reaches a typed arm.
    #[test]
    fn period_mixed_freq_not_ordered_by_any_reduction_d7zjp() {
        let month = Scalar::Period(Period::new(600, PeriodFreq::Monthly));
        let day = Scalar::Period(Period::new(18_267, PeriodFreq::Daily));
        let vals = vec![month, day];

        assert!(super::nanmedian(&vals).is_missing());
        assert!(super::nanquantile(&vals, 0.5).is_missing());
        assert_eq!(super::nanargmin(&vals), None);
        assert_eq!(super::nanargmax(&vals), None);
        // The cumulative ops must not emit an ordered Period column either.
        assert!(super::nancummax(&vals).iter().all(Scalar::is_missing));
        assert!(super::nancummin(&vals).iter().all(Scalar::is_missing));
    }

    /// pandas RAISES for Period mean/sum/std/var ("does not support reduction",
    /// and for mean explicitly "the meaning is ambiguous"). FP must not invent
    /// values. `std` is the trap here: the family enum puts Period one line
    /// away from the Datetime64 arm that 40ujm deliberately widened, so this
    /// asserts the guard holds.
    #[test]
    fn period_unsupported_reductions_stay_missing_d7zjp() {
        let p = |ordinal: i64| Scalar::Period(Period::new(ordinal, PeriodFreq::Monthly));
        let vals = vec![p(600), p(602), p(601)];
        assert!(super::nanstd(&vals, 1).is_missing(), "pandas raises std");
        assert!(super::nanvar(&vals, 1).is_missing(), "pandas raises var");
        assert!(super::nansem(&vals, 1).is_missing(), "pandas raises sem");
        assert!(super::nanmean(&vals).is_missing(), "pandas raises mean");
    }

    /// br-frankenpandas-srqdo: Interval is the FOURTH dtype whose `to_f64()`
    /// errors, so min/max fell into the f64 catch-all and returned
    /// `Null(NaN)`. pandas 2.2.3 on `IntervalArray.from_tuples([(0,1),(4,5),(2,3)])`
    /// gives min `(0, 1]` and max `(4, 5]`.
    #[test]
    fn interval_min_max_match_pandas_srqdo() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let vals = vec![iv(0.0, 1.0), iv(4.0, 5.0), iv(2.0, 3.0)];
        assert_eq!(super::nanmin(&vals), iv(0.0, 1.0));
        assert_eq!(super::nanmax(&vals), iv(4.0, 5.0));

        // Size-dependence, per the axhhk lesson: ONE element always worked via
        // the `(None, _)` seed, so a single-value test passes even with no arm.
        assert_eq!(super::nanmin(&[iv(2.0, 3.0)]), iv(2.0, 3.0));
        let two = vec![iv(4.0, 5.0), iv(0.0, 1.0)];
        assert!(!super::nanmin(&two).is_missing());
        assert_eq!(super::nanmin(&two), iv(0.0, 1.0));
        assert_eq!(super::nanmax(&two), iv(4.0, 5.0));
    }

    /// The tie-on-left case, which is what discriminates a correct (left, right)
    /// comparison from one that only looks at `left`. pandas: Interval(0,2) <
    /// Interval(0,5) is True. An implementation comparing left alone keeps
    /// whichever came first and returns the wrong element here.
    #[test]
    fn interval_ties_on_left_order_by_right_srqdo() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let vals = vec![iv(0.0, 5.0), iv(0.0, 2.0), iv(0.0, 9.0)];
        assert_eq!(super::nanmin(&vals), iv(0.0, 2.0));
        assert_eq!(super::nanmax(&vals), iv(0.0, 9.0));
    }

    /// A NaN bound has no pandas counterpart — `IntervalArray` refuses to build
    /// one ("missing values must be missing in the same location both left and
    /// right") — so it must report missing rather than impose an arbitrary
    /// order. Critically this must NOT panic: the obvious
    /// `partial_cmp().unwrap()` implementation would.
    #[test]
    fn interval_nan_bound_is_not_ordered_srqdo() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let vals = vec![iv(0.0, 1.0), iv(f64::NAN, 5.0)];
        assert!(super::nanmin(&vals).is_missing());
        assert!(super::nanmax(&vals).is_missing());
    }

    /// pandas RAISES or NotImplementedErrors every other reduction for
    /// Interval (median/mean/sum/std/quantile/cummax). FP must not invent
    /// values, so they stay missing.
    #[test]
    fn interval_unsupported_reductions_stay_missing_srqdo() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let vals = vec![iv(0.0, 1.0), iv(4.0, 5.0), iv(2.0, 3.0)];
        assert!(super::nanmedian(&vals).is_missing(), "pandas raises median");
        assert!(super::nanmean(&vals).is_missing(), "pandas raises mean");
        assert!(super::nanstd(&vals, 1).is_missing(), "pandas raises std");
        assert!(
            super::nanquantile(&vals, 0.5).is_missing(),
            "pandas raises quantile"
        );
        assert!(
            super::nancummax(&vals).iter().all(Scalar::is_missing),
            "pandas NotImplementedErrors cummax"
        );
    }

    /// br-frankenpandas-2h9dm: Interval argmin/argmax returned None, because
    /// `Interval::to_f64()` errors and the f64 fallback skipped every element.
    /// All four expectations are probed pandas 2.2.3 `idxmin`/`idxmax`.
    #[test]
    fn interval_argmin_argmax_match_pandas_2h9dm() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        // pandas: idxmin 1, idxmax 0
        let vals = vec![iv(4.0, 5.0), iv(0.0, 1.0), iv(2.0, 3.0)];
        assert_eq!(super::nanargmin(&vals), Some(1));
        assert_eq!(super::nanargmax(&vals), Some(0));

        // Left-tie resolves by RIGHT. pandas: idxmin 1, idxmax 2. An
        // implementation comparing only `left` keeps index 0 for both.
        let tie = vec![iv(0.0, 5.0), iv(0.0, 2.0), iv(0.0, 9.0)];
        assert_eq!(super::nanargmin(&tie), Some(1));
        assert_eq!(super::nanargmax(&tie), Some(2));
    }

    /// Duplicated extreme returns the FIRST occurrence (pandas idxmin 0 on
    /// [(0,1),(0,1),(9,9)]), and missing entries are skipped while the returned
    /// index stays a position in the ORIGINAL slice (pandas idxmin 2 / idxmax 0
    /// on [(4,5), None, (0,1)]).
    #[test]
    fn interval_arg_first_occurrence_and_missing_2h9dm() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let dup = vec![iv(0.0, 1.0), iv(0.0, 1.0), iv(9.0, 9.0)];
        assert_eq!(
            super::nanargmin(&dup),
            Some(0),
            "first occurrence, not last"
        );
        assert_eq!(super::nanargmax(&dup), Some(2));

        let with_missing = vec![iv(4.0, 5.0), Scalar::Null(NullKind::NaN), iv(0.0, 1.0)];
        assert_eq!(super::nanargmin(&with_missing), Some(2));
        assert_eq!(super::nanargmax(&with_missing), Some(0));
    }

    /// A NaN bound is not orderable, so decline rather than return an arbitrary
    /// index — and critically, do not panic the way `partial_cmp().unwrap()`
    /// would.
    #[test]
    fn interval_arg_nan_bound_declines_2h9dm() {
        let iv = |l: f64, r: f64| Scalar::Interval(Interval::new(l, r, IntervalClosed::Right));
        let vals = vec![iv(0.0, 1.0), iv(f64::NAN, 5.0)];
        assert_eq!(super::nanargmin(&vals), None);
        assert_eq!(super::nanargmax(&vals), None);
    }

    /// br-frankenpandas-fyr1z-policy-carrier-f29nz: the load-bearing guarantee
    /// of this bead is NO DEFAULT BEHAVIOR CHANGE. Prove it rather than assert
    /// it: over a seeded corpus that deliberately straddles the i64 boundary
    /// and the NaT sentinel, every infallible helper must equal its fallible
    /// sibling resolved under the default `SurfaceNat` policy — which is also
    /// exactly what the pre-f29nz bodies computed.
    #[test]
    fn overflow_policy_carrier_preserves_default_behavior_f29nz() {
        // Seeded LCG, no rand dependency (see [[differential-test-coverage]]).
        let mut state: u64 = 0x5DEE_CE66_D125_1F00;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state
        };
        // Edge values first, then random ones. i64::MIN is the NaT sentinel.
        let mut corpus: Vec<i64> = vec![
            0,
            1,
            -1,
            2,
            -2,
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            i64::MAX - 1,
            i64::MAX / 2,
            -(i64::MAX / 2),
        ];
        for _ in 0..400 {
            let raw = next() as i64;
            corpus.push(raw);
            corpus.push(raw / 3);
        }

        let policy = super::OverflowPolicy::default();
        assert_eq!(
            policy,
            super::OverflowPolicy::SurfaceNat,
            "default must not move"
        );

        for &a in &corpus {
            for &b in &corpus {
                // Timedelta::add / sub / mul_scalar
                assert_eq!(
                    Timedelta::add(a, b),
                    policy
                        .resolve(Timedelta::try_add(a, b), Timedelta::NAT)
                        .expect("SurfaceNat never errors"),
                    "add({a}, {b}) diverged"
                );
                assert_eq!(
                    Timedelta::sub(a, b),
                    policy
                        .resolve(Timedelta::try_sub(a, b), Timedelta::NAT)
                        .expect("SurfaceNat never errors"),
                    "sub({a}, {b}) diverged"
                );
                assert_eq!(
                    Timedelta::mul_scalar(a, b),
                    policy
                        .resolve(Timedelta::try_mul_scalar(a, b), Timedelta::NAT)
                        .expect("SurfaceNat never errors"),
                    "mul_scalar({a}, {b}) diverged"
                );

                // Timestamp::{add,sub}_timedelta / sub_timestamp — including tz,
                // since overflow deliberately drops it.
                let ts = Timestamp::from_nanos(a);
                assert_eq!(
                    ts.add_timedelta(b),
                    ts.try_add_timedelta(b).unwrap_or_else(|_| Timestamp::nat()),
                    "add_timedelta({a}, {b}) diverged"
                );
                assert_eq!(
                    ts.sub_timedelta(b),
                    ts.try_sub_timedelta(b).unwrap_or_else(|_| Timestamp::nat()),
                    "sub_timedelta({a}, {b}) diverged"
                );
                let other = Timestamp::from_nanos(b);
                assert_eq!(
                    ts.sub_timestamp(&other),
                    ts.try_sub_timestamp(&other).unwrap_or(Timedelta::NAT),
                    "sub_timestamp({a}, {b}) diverged"
                );
            }
        }
    }

    /// The carrier must actually CARRY something: `Strict` propagates the
    /// overflow with the right op name and the pandas error class probed from
    /// live 2.2.3. Without this, `resolve` could ignore its policy and the
    /// equivalence test above would still pass.
    #[test]
    fn overflow_policy_strict_reports_op_and_pandas_class_f29nz() {
        use super::{OverflowPolicy, PandasTemporalError};

        let strict = OverflowPolicy::Strict;

        // pd.Timedelta.max + pd.Timedelta('1ns') -> OverflowError
        let err = strict
            .resolve(Timedelta::try_add(i64::MAX, 1), Timedelta::NAT)
            .expect_err("must surface under Strict");
        assert_eq!(err.op, "Timedelta::add");
        assert_eq!(err.pandas_error, PandasTemporalError::Overflow);

        // pd.Timestamp.max + pd.Timedelta('1ns') -> OutOfBoundsDatetime
        let ts = Timestamp::from_nanos(i64::MAX);
        let err = strict
            .resolve(ts.try_add_timedelta(1), Timestamp::nat())
            .expect_err("must surface under Strict");
        assert_eq!(err.op, "Timestamp::add_timedelta");
        assert_eq!(err.pandas_error, PandasTemporalError::OutOfBoundsDatetime);

        // pd.Timestamp.min - pd.Timestamp.max -> OutOfBoundsDatetime
        let err = strict
            .resolve(
                Timestamp::from_nanos(i64::MIN + 1)
                    .try_sub_timestamp(&Timestamp::from_nanos(i64::MAX)),
                Timedelta::NAT,
            )
            .expect_err("must surface under Strict");
        assert_eq!(err.op, "Timestamp::sub_timestamp");
        assert_eq!(err.pandas_error, PandasTemporalError::OutOfBoundsDatetime);

        // A NaT operand is PROPAGATION, not overflow: Strict must still be Ok.
        assert_eq!(
            strict
                .resolve(Timedelta::try_add(Timedelta::NAT, 1), Timedelta::NAT)
                .expect("NaT propagation is not an overflow"),
            Timedelta::NAT
        );
        // And a representable result is untouched under either policy.
        assert_eq!(
            strict
                .resolve(Timedelta::try_add(2, 3), Timedelta::NAT)
                .expect("no overflow"),
            5
        );
    }

    /// br-frankenpandas-fyr1z-strict-raise-arms-t7ht2: the scalar divide-by-zero
    /// row, and the boundary a STRICT arm must not cross. All four expectations
    /// probed on live pandas 2.2.3:
    ///   SCALAR  Timedelta('1s') // 0   -> ZeroDivisionError
    ///   SCALAR  Timedelta('1s') / 0    -> ZeroDivisionError
    ///   VECTOR  Series([Td]) // 0      -> NaT   (must NOT raise)
    ///   VECTOR  Series([Td]) / 0       -> NaT   (must NOT raise)
    #[test]
    fn timedelta_scalar_zero_division_taxonomy_t7ht2() {
        use super::{OverflowPolicy, PandasTemporalError};

        // The fallible scalar sibling reports ZeroDivision with its op name.
        let err = Timedelta::try_div_scalar(1_000_000_000, 0)
            .expect_err("scalar divide-by-zero must be reportable");
        assert_eq!(err.op, "Timedelta::div_scalar");
        assert_eq!(err.pandas_error, PandasTemporalError::ZeroDivision);

        // THE BOUNDARY: the infallible helper the vectorized callers use keeps
        // returning NaT. If this ever starts raising, FrankenPandas diverges
        // from pandas on a row where it is currently bit-for-bit correct.
        assert_eq!(Timedelta::div_scalar(1_000_000_000, 0), Timedelta::NAT);
        assert_eq!(Timedelta::div_scalar(Timedelta::NAT, 0), Timedelta::NAT);

        // Under the default policy the failure resolves back to NaT, so
        // nothing changes for existing callers.
        assert_eq!(
            OverflowPolicy::default()
                .resolve(Timedelta::try_div_scalar(1_000_000_000, 0), Timedelta::NAT)
                .expect("SurfaceNat never errors"),
            Timedelta::NAT
        );

        // Non-zero divisors are untouched, including the floor-division
        // adjustment for mixed signs (-7 // 2 == -4, not -3).
        assert_eq!(Timedelta::try_div_scalar(-7, 2), Ok(-4));
        assert_eq!(Timedelta::div_scalar(-7, 2), -4);
        assert_eq!(Timedelta::try_div_scalar(7, 2), Ok(3));
        // NaT propagates as Ok, not as a failure.
        assert_eq!(
            Timedelta::try_div_scalar(Timedelta::NAT, 2),
            Ok(Timedelta::NAT)
        );
    }

    /// The constructor row of the taxonomy. Probed:
    /// `pd.Timedelta(float('inf'), 's')` raises OutOfBoundsTimedelta —
    /// specifically NOT a bare OverflowError, which is why the mapping is
    /// explicit rather than assumed.
    #[test]
    fn timedelta_constructor_error_maps_to_out_of_bounds_t7ht2() {
        use super::{PandasTemporalError, TimedeltaError};

        assert_eq!(
            TimedeltaError::Overflow.pandas_error(),
            Some(PandasTemporalError::OutOfBoundsTimedelta)
        );
        // A parse failure is not part of the arithmetic taxonomy.
        assert_eq!(
            TimedeltaError::InvalidFormat("nonsense".into()).pandas_error(),
            None
        );
        // And the live path still errors on a non-finite input (8v92m).
        assert!(Timedelta::from_unit(f64::INFINITY, "s").is_err());
        assert_eq!(
            Timedelta::from_unit(f64::INFINITY, "s")
                .unwrap_err()
                .pandas_error(),
            Some(PandasTemporalError::OutOfBoundsTimedelta)
        );
    }

    /// br-frankenpandas-fyr1z-hardened-audit-vllv6: HARDENED mode adds
    /// observability, NEVER semantics. Every value it returns must be
    /// bit-for-bit what SurfaceNat returns — proven over the same seeded corpus
    /// the f29nz equivalence test uses, with the audit log ENABLED throughout so
    /// recording cannot perturb results.
    #[test]
    fn hardened_audit_values_are_bit_identical_to_surface_nat_vllv6() {
        use super::{OverflowPolicy, overflow_audit};

        overflow_audit::enable();
        let mut state: u64 = 0x1234_5678_9ABC_DEF0;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state
        };
        let mut corpus: Vec<i64> = vec![
            0,
            1,
            -1,
            2,
            -2,
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            i64::MAX - 1,
        ];
        for _ in 0..120 {
            corpus.push(next() as i64);
        }

        for &a in &corpus {
            for &b in &corpus {
                for op in [
                    Timedelta::try_add as fn(i64, i64) -> Result<i64, super::TemporalFailure>,
                    Timedelta::try_sub,
                    Timedelta::try_mul_scalar,
                    Timedelta::try_div_scalar,
                ] {
                    let soft = OverflowPolicy::SurfaceNat
                        .resolve(op(a, b), Timedelta::NAT)
                        .expect("SurfaceNat never errors");
                    let hard = OverflowPolicy::HardenedNat
                        .resolve(op(a, b), Timedelta::NAT)
                        .expect("HardenedNat never errors");
                    assert_eq!(hard, soft, "HARDENED changed a value for ({a}, {b})");
                }
            }
        }
        overflow_audit::disable();
    }

    /// The audit trail itself: HARDENED records the op, the pandas class it
    /// would have raised, the OPERANDS whose exact result left the
    /// representable range, and the value actually returned — deterministically
    /// and in order. SurfaceNat and Strict record nothing.
    #[test]
    fn hardened_audit_records_deterministic_recovery_entries_vllv6() {
        use super::{OverflowPolicy, PandasTemporalError, overflow_audit};

        overflow_audit::enable();
        assert!(overflow_audit::is_enabled());
        assert!(overflow_audit::drain().is_empty(), "starts empty");

        // Two overflows and one representable result, in a fixed order.
        let _ =
            OverflowPolicy::HardenedNat.resolve(Timedelta::try_add(i64::MAX, 1), Timedelta::NAT);
        let _ = OverflowPolicy::HardenedNat.resolve(Timedelta::try_add(2, 3), Timedelta::NAT);
        let _ =
            OverflowPolicy::HardenedNat.resolve(Timedelta::try_div_scalar(5, 0), Timedelta::NAT);

        let entries = overflow_audit::drain();
        assert_eq!(entries.len(), 2, "only the two failures are recorded");

        assert_eq!(entries[0].op, "Timedelta::add");
        assert_eq!(entries[0].pandas_error, PandasTemporalError::Overflow);
        assert_eq!(entries[0].operands, Some((i64::MAX, 1)));
        assert_eq!(entries[0].recovered_as, i64::MIN);

        assert_eq!(entries[1].op, "Timedelta::div_scalar");
        assert_eq!(entries[1].pandas_error, PandasTemporalError::ZeroDivision);
        assert_eq!(entries[1].operands, Some((5, 0)));

        // Draining leaves recording enabled and empty.
        assert!(overflow_audit::drain().is_empty());

        // The OTHER policies must stay silent — the audit is HARDENED-only.
        let _ = OverflowPolicy::SurfaceNat.resolve(Timedelta::try_add(i64::MAX, 1), Timedelta::NAT);
        let _ = OverflowPolicy::Strict.resolve(Timedelta::try_add(i64::MAX, 1), Timedelta::NAT);
        assert!(
            overflow_audit::drain().is_empty(),
            "SurfaceNat/Strict must not write to the audit trail"
        );

        overflow_audit::disable();
        assert!(!overflow_audit::is_enabled());
        // Disabled: recording is a no-op and drain yields nothing.
        let _ =
            OverflowPolicy::HardenedNat.resolve(Timedelta::try_add(i64::MAX, 1), Timedelta::NAT);
        assert!(
            overflow_audit::drain().is_empty(),
            "disabled must not record"
        );
    }

    /// br-frankenpandas-fyr1z-wrap-signoff-s4lkx.
    ///
    /// THIS TEST PINS A PANDAS QUIRK THAT WE REPRODUCE ON PURPOSE. The values
    /// below are NOT what a careful implementation would choose: multiplying a
    /// positive duration by 2 yields a NEGATIVE one. They are what live pandas
    /// 2.2.3 returns, because numpy int64 wraps silently, and the maintainer
    /// decided that STRICT means bit-for-bit observable parity with the
    /// incumbent INCLUDING its quirks — this being a port.
    ///
    /// So: if this test fails, do NOT "fix" the wrap. Either pandas changed, or
    /// someone routed a non-STRICT caller into the STRICT path. Both need
    /// investigating rather than correcting the arithmetic.
    ///
    /// Oracle values, probed directly:
    ///   Series([Timedelta.max]) * 2            -> -2 ns
    ///   Series([max, max]).cumsum()            -> [max, -2]
    ///   Series([max, max, max]).cumsum()       -> [max, -2, max - 2]
    #[test]
    fn strict_reproduces_pandas_silent_timedelta_wrap_s4lkx() {
        use super::{OverflowPolicy, nancumsum_with_policy};

        // Series * int -- pandas returns -2, i.e. i64::MAX.wrapping_mul(2).
        assert_eq!(
            Timedelta::mul_scalar_with_policy(i64::MAX, 2, OverflowPolicy::Strict),
            -2,
            "STRICT must reproduce pandas' wrap, not repair it"
        );

        // cumsum -- and the THIRD element is the important one: it proves the
        // accumulator keeps wrapping rather than sticking at a bound.
        let max = Scalar::Timedelta64(i64::MAX);
        let out = nancumsum_with_policy(
            &[max.clone(), max.clone(), max.clone()],
            OverflowPolicy::Strict,
        );
        assert_eq!(
            out,
            vec![
                Scalar::Timedelta64(i64::MAX),
                Scalar::Timedelta64(-2),
                Scalar::Timedelta64(i64::MAX - 2),
            ],
            "STRICT cumsum must reproduce pandas' int64 wraparound exactly"
        );

        // NaT still propagates; the wrap is about overflow, not missingness.
        assert_eq!(
            Timedelta::mul_scalar_with_policy(Timedelta::NAT, 2, OverflowPolicy::Strict),
            Timedelta::NAT
        );
    }

    /// The other half of the s4lkx decision, and the reason reproducing a
    /// fail-open quirk is acceptable at all: it is reachable ONLY when a caller
    /// explicitly asks for STRICT incumbent parity. Every other policy — and
    /// crucially the DEFAULT — still refuses to fabricate a plausible value,
    /// keeping the br-frankenpandas-lgyy8 guarantee intact.
    #[test]
    fn non_strict_policies_still_refuse_to_wrap_s4lkx() {
        use super::{OverflowPolicy, nancumsum_with_policy, overflow_audit};

        for policy in [OverflowPolicy::SurfaceNat, OverflowPolicy::HardenedNat] {
            assert_eq!(
                Timedelta::mul_scalar_with_policy(i64::MAX, 2, policy),
                Timedelta::NAT,
                "{policy:?} must NOT wrap"
            );
            assert_ne!(
                Timedelta::mul_scalar_with_policy(i64::MAX, 2, policy),
                -2,
                "{policy:?} must not reproduce the pandas quirk"
            );
        }
        // The bare default is SurfaceNat, so an unconfigured caller is safe.
        assert_eq!(
            Timedelta::mul_scalar_with_policy(i64::MAX, 2, OverflowPolicy::default()),
            Timedelta::NAT
        );

        // cumsum likewise keeps the exact-i128 / NaT behaviour off STRICT.
        let max = Scalar::Timedelta64(i64::MAX);
        let soft = nancumsum_with_policy(&[max.clone(), max.clone()], OverflowPolicy::SurfaceNat);
        assert!(soft[1].is_missing(), "non-STRICT cumsum must NaT, not wrap");
        assert_eq!(soft, super::nancumsum(&[max.clone(), max]));

        // HARDENED wrapping would be doubly wrong: it would fabricate a value
        // AND leave nothing in the audit trail to explain it.
        overflow_audit::enable();
        let _ = Timedelta::mul_scalar_with_policy(i64::MAX, 2, OverflowPolicy::HardenedNat);
        assert_eq!(
            overflow_audit::drain().len(),
            1,
            "HARDENED must record the recovery it performed"
        );
        overflow_audit::disable();
    }

    /// Mixed Datetime64 + another dtype must NOT take the typed arm — it falls
    /// back exactly as before, so this fix cannot change cross-type behavior.
    #[test]
    fn datetime64_mixed_input_still_falls_back_axhhk() {
        let vals = vec![Scalar::Datetime64(DT_2020), Scalar::Int64(5)];
        // `is_datetime_input` is false here, so both keep their PRE-EXISTING
        // cross-type behavior, which differs between the two by construction:
        //   nanmin  — the catch-all compares via to_f64(); the Datetime64 side
        //             errors, so it bails to Null(NaN).
        //   nanptp  — its f64 loop SKIPS values whose to_f64() errors, so the
        //             datetime is dropped and the range is taken over the lone
        //             Int64 => Float64(0.0). Same shape as the documented
        //             mixed-timedelta fallback in ..._620mj (which yields 5.0).
        // Neither is changed by this bead; pinning both stops the new typed arm
        // from silently widening to mixed input later.
        assert!(super::nanmin(&vals).is_missing());
        assert_eq!(super::nanptp(&vals), Scalar::Float64(0.0));
    }

    #[test]
    fn nansum_nanmean_mixed_timedelta_other_falls_back_620mj() {
        // Mixed Timedelta64 + other type bails out of the Timedelta path
        // and uses Float64 collect_finite (which drops Timedelta).
        // Preserves existing cross-type behavior (effectively ignores TD).
        let vals = vec![Scalar::Timedelta64(3600 * 1_000_000_000), Scalar::Int64(5)];
        // Int64(5) makes it through to_f64 → 5.0; Timedelta is dropped.
        assert_eq!(super::nansum(&vals), Scalar::Float64(5.0));
    }

    #[test]
    fn nancount_counts_non_missing() {
        let vals = vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(3.0),
        ];
        assert_eq!(super::nancount(&vals), Scalar::Int64(2));
    }

    #[test]
    fn nanany_nanall_nancount_match_scalar_oracle_zr2qg() {
        // Differential vs scalar truthiness/count oracle
        // (br-frankenpandas-zr2qg). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn truthy(value: &Scalar) -> Option<bool> {
            if value.is_missing() {
                return None;
            }
            match value {
                Scalar::Bool(value) => Some(*value),
                Scalar::Int64(value) => Some(*value != 0),
                Scalar::Float64(value) => Some(*value != 0.0),
                Scalar::Utf8(value) => Some(!value.is_empty()),
                Scalar::Timedelta64(value) => Some(*value != 0),
                _ => None,
            }
        }

        fn assert_nanops(case: usize, values: &[Scalar]) {
            let truth_values = values.iter().filter_map(truthy).collect::<Vec<_>>();
            let expected_any = truth_values.iter().any(|value| *value);
            let expected_all = !truth_values.iter().any(|value| !*value);
            let expected_count = values.iter().filter(|value| !value.is_missing()).count() as i64;

            assert_eq!(
                super::nanany(values),
                Scalar::Bool(expected_any),
                "case={case}: nanany mismatch for {values:?}"
            );
            assert_eq!(
                super::nanall(values),
                Scalar::Bool(expected_all),
                "case={case}: nanall mismatch for {values:?}"
            );
            assert_eq!(
                super::nancount(values),
                Scalar::Int64(expected_count),
                "case={case}: nancount mismatch for {values:?}"
            );
        }

        assert_nanops(
            usize::MAX,
            &[
                Scalar::Null(NullKind::Null),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(f64::NAN),
                Scalar::Timedelta64(i64::MIN),
            ],
        );

        let mut seed = 0x7a20_2f7e_5ca1_ab1e_u64;
        for case in 0..320 {
            let len = (next(&mut seed) % 89 + 1) as usize;
            let mut values = Vec::with_capacity(len);
            for pos in 0..len {
                let raw = (next(&mut seed) % 10_001) as i64 - 5_000;
                let value = match next(&mut seed) % 12 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Bool(false),
                    5 => Scalar::Int64(raw % 17),
                    6 => Scalar::Int64(0),
                    7 => Scalar::Float64(raw as f64 / 23.0),
                    8 => Scalar::Float64(0.0),
                    9 => Scalar::Utf8(if raw & 1 == 0 {
                        String::new()
                    } else {
                        format!("nanops_{case}_{pos}")
                    }),
                    10 => Scalar::Timedelta64(raw),
                    _ => Scalar::Timedelta64(0),
                };
                values.push(value);
            }
            assert_nanops(case, &values);
        }
    }

    #[test]
    fn nanmin_basic() {
        let vals = vec![
            Scalar::Float64(5.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(2.0),
            Scalar::Float64(8.0),
        ];
        assert_eq!(super::nanmin(&vals), Scalar::Float64(2.0));
    }

    #[test]
    fn nanmax_basic() {
        let vals = vec![
            Scalar::Float64(5.0),
            Scalar::Float64(f64::NAN),
            Scalar::Float64(8.0),
        ];
        assert_eq!(super::nanmax(&vals), Scalar::Float64(8.0));
    }

    #[test]
    fn nanmin_nanmax_empty_returns_nan() {
        assert!(super::nanmin(&[]).is_missing());
        assert!(super::nanmax(&[]).is_missing());
    }

    #[test]
    fn nanmin_nanmax_match_same_family_oracle_vj7ds() {
        // Differential vs independent same-family comparator oracle
        // (br-frankenpandas-vj7ds). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn family_cmp(left: &Scalar, right: &Scalar) -> std::cmp::Ordering {
            match (left, right) {
                (Scalar::Bool(left), Scalar::Bool(right)) => left.cmp(right),
                (Scalar::Int64(left), Scalar::Int64(right)) => left.cmp(right),
                (Scalar::Float64(left), Scalar::Float64(right)) => {
                    left.partial_cmp(right).expect("finite floats")
                }
                (Scalar::Utf8(left), Scalar::Utf8(right)) => left.cmp(right),
                (Scalar::Timedelta64(left), Scalar::Timedelta64(right)) => left.cmp(right),
                // `assert_minmax` verifies that every present value belongs
                // to one generated family before it invokes this comparator.
                _ => std::cmp::Ordering::Equal,
            }
        }

        fn assert_minmax(case: usize, family: &str, values: &[Scalar]) {
            let present = values
                .iter()
                .filter(|value| !value.is_missing())
                .cloned()
                .collect::<Vec<_>>();
            let actual_min = super::nanmin(values);
            let actual_max = super::nanmax(values);
            if present.is_empty() {
                assert!(
                    actual_min.is_missing(),
                    "case={case} family={family}: expected missing min for {values:?}, got {actual_min:?}"
                );
                assert!(
                    actual_max.is_missing(),
                    "case={case} family={family}: expected missing max for {values:?}, got {actual_max:?}"
                );
                return;
            }

            let is_expected_family = |value: &Scalar| match family {
                "int" => matches!(value, Scalar::Int64(_)),
                "float" => matches!(value, Scalar::Float64(_)),
                "bool" => matches!(value, Scalar::Bool(_)),
                "utf8" => matches!(value, Scalar::Utf8(_)),
                "timedelta" => matches!(value, Scalar::Timedelta64(_)),
                _ => false,
            };
            assert!(
                present.iter().all(is_expected_family),
                "case={case} family={family}: mixed family escaped generator: {values:?}"
            );

            let expected_min = present.iter().min_by(|left, right| family_cmp(left, right));
            let expected_max = present.iter().max_by(|left, right| family_cmp(left, right));
            assert!(
                actual_min.semantic_eq(expected_min.expect("min")),
                "case={case} family={family}: expected min {:?}, got {actual_min:?} for {values:?}",
                expected_min.expect("min")
            );
            assert!(
                actual_max.semantic_eq(expected_max.expect("max")),
                "case={case} family={family}: expected max {:?}, got {actual_max:?} for {values:?}",
                expected_max.expect("max")
            );
        }

        let all_missing = [
            Scalar::Null(NullKind::Null),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(f64::NAN),
            Scalar::Timedelta64(i64::MIN),
        ];
        assert_minmax(usize::MAX, "all_missing", &all_missing);

        let mut seed = 0xa11c_0aba_2e7d_f00d_u64;
        for case in 0..240 {
            let len = (next(&mut seed) % 73 + 1) as usize;

            let mut ints = Vec::with_capacity(len);
            ints.push(Scalar::Int64(case as i64 - 120));
            for _ in 1..len {
                let raw = (next(&mut seed) % 1_001) as i64 - 500;
                ints.push(match next(&mut seed) % 6 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    _ => Scalar::Int64(raw),
                });
            }
            assert_minmax(case, "int", &ints);

            let mut floats = Vec::with_capacity(len);
            floats.push(Scalar::Float64(case as f64 / 11.0));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                floats.push(match next(&mut seed) % 8 {
                    0 | 1 => Scalar::Float64(f64::NAN),
                    2 => Scalar::Float64(f64::INFINITY),
                    3 => Scalar::Float64(f64::NEG_INFINITY),
                    4 => Scalar::Float64(0.0),
                    5 => Scalar::Float64(-0.0),
                    _ => Scalar::Float64(raw as f64 / 41.0),
                });
            }
            assert_minmax(case, "float", &floats);

            let mut bools = Vec::with_capacity(len);
            bools.push(Scalar::Bool(case & 1 == 0));
            for _ in 1..len {
                bools.push(match next(&mut seed) % 5 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    raw => Scalar::Bool(raw & 1 == 0),
                });
            }
            assert_minmax(case, "bool", &bools);

            let mut utf8 = Vec::with_capacity(len);
            utf8.push(Scalar::Utf8(format!("minmax_{}", case % 17)));
            for pos in 1..len {
                utf8.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    raw => Scalar::Utf8(format!("minmax_{}_{}", raw, pos % 11)),
                });
            }
            assert_minmax(case, "utf8", &utf8);

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 120));
            for _ in 1..len {
                let raw = (next(&mut seed) % 1_003) as i64 - 501;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_minmax(case, "timedelta", &timedeltas);
        }
    }

    #[test]
    fn nanmin_nanmax_mixed_incompatible_types_returns_nan() {
        let vals = vec![Scalar::Int64(5), Scalar::Utf8("hello".into())];
        assert!(super::nanmin(&vals).is_missing());
        assert!(super::nanmax(&vals).is_missing());

        let vals2 = vec![Scalar::Utf8("a".into()), Scalar::Float64(3.0)];
        assert!(super::nanmin(&vals2).is_missing());
        assert!(super::nanmax(&vals2).is_missing());
    }

    #[test]
    fn nanmin_nanmax_compatible_numeric_types_ok() {
        let vals = vec![Scalar::Int64(5), Scalar::Float64(3.0), Scalar::Bool(true)];
        assert_eq!(super::nanmin(&vals), Scalar::Bool(true));
        assert_eq!(super::nanmax(&vals), Scalar::Int64(5));
    }

    #[test]
    fn nanmin_nanmax_timedelta64_returns_timedelta_yic5m() {
        // Per br-frankenpandas-yic5m: nanmin/nanmax on Timedelta64 returns
        // the smallest/largest Timedelta64 — was silently NaN before
        // because Timedelta64.to_f64() errors and the catch-all swallowed it.
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(3 * one_hour),
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
        ];
        assert_eq!(super::nanmin(&vals), Scalar::Timedelta64(one_hour));
        assert_eq!(super::nanmax(&vals), Scalar::Timedelta64(3 * one_hour));
    }

    #[test]
    fn nanmin_nanmax_timedelta64_skips_nat_yic5m() {
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(Timedelta::NAT),
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(Timedelta::NAT),
        ];
        assert_eq!(super::nanmin(&vals), Scalar::Timedelta64(one_hour));
        assert_eq!(super::nanmax(&vals), Scalar::Timedelta64(2 * one_hour));
    }

    #[test]
    fn nanmedian_odd_count() {
        let vals = vec![
            Scalar::Float64(3.0),
            Scalar::Null(NullKind::Null),
            Scalar::Float64(1.0),
            Scalar::Float64(2.0),
        ];
        assert_eq!(super::nanmedian(&vals), Scalar::Float64(2.0));
    }

    #[test]
    fn nanmedian_even_count() {
        let vals = vec![
            Scalar::Float64(1.0),
            Scalar::Float64(3.0),
            Scalar::Float64(2.0),
            Scalar::Float64(4.0),
        ];
        assert_eq!(super::nanmedian(&vals), Scalar::Float64(2.5));
    }

    #[test]
    fn nanmedian_matches_numeric_and_timedelta_oracle_oabhi() {
        // Differential vs independent sort-based median oracles
        // (br-frankenpandas-oabhi). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn expected_numeric(values: &[Scalar]) -> Scalar {
            let mut finite = values
                .iter()
                .filter(|value| !value.is_missing())
                .filter_map(|value| value.to_f64().ok())
                .filter(|value| !value.is_nan())
                .collect::<Vec<_>>();
            if finite.is_empty() {
                return Scalar::Null(NullKind::NaN);
            }
            finite.sort_by(|left, right| left.partial_cmp(right).expect("finite values"));
            let mid = finite.len() / 2;
            if finite.len().is_multiple_of(2) {
                Scalar::Float64((finite[mid - 1] + finite[mid]) / 2.0)
            } else {
                Scalar::Float64(finite[mid])
            }
        }

        fn expected_timedelta(values: &[Scalar]) -> Scalar {
            let mut finite = values
                .iter()
                .filter_map(|value| match value {
                    Scalar::Timedelta64(ns) if !value.is_missing() => Some(*ns),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if finite.is_empty() {
                return Scalar::Null(NullKind::NaN);
            }
            finite.sort_unstable();
            let mid = finite.len() / 2;
            let median = if finite.len().is_multiple_of(2) {
                (i128::from(finite[mid - 1]) + i128::from(finite[mid])) / 2
            } else {
                i128::from(finite[mid])
            };
            Scalar::Timedelta64(median as i64)
        }

        fn assert_median(case: usize, family: &str, values: &[Scalar], expected: Scalar) {
            let actual = super::nanmedian(values);
            assert!(
                actual.semantic_eq(&expected),
                "case={case} family={family}: expected {expected:?}, got {actual:?} for {values:?}"
            );
        }

        assert_median(
            usize::MAX,
            "numeric_all_missing",
            &[Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)],
            Scalar::Null(NullKind::NaN),
        );
        assert_median(
            usize::MAX - 1,
            "timedelta_all_missing",
            &[Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)],
            Scalar::Null(NullKind::NaN),
        );
        let beyond_f64_exact_ns = 200 * Timedelta::NANOS_PER_DAY;
        assert_median(
            usize::MAX - 2,
            "timedelta_odd_median_beyond_f64_exactness",
            &[
                Scalar::Timedelta64(beyond_f64_exact_ns),
                Scalar::Timedelta64(beyond_f64_exact_ns + 1),
                Scalar::Timedelta64(beyond_f64_exact_ns + 2),
                Scalar::Timedelta64(Timedelta::NAT),
            ],
            Scalar::Timedelta64(beyond_f64_exact_ns + 1),
        );

        let mut seed = 0x0ab1_1eda_57a7_15e5_u64;
        for case in 0..220 {
            let len = (next(&mut seed) % 79 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 110));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 8 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 251),
                    5 => Scalar::Float64(raw as f64 / 61.0),
                    6 => Scalar::Float64(0.0),
                    _ => Scalar::Float64(-0.0),
                });
            }
            assert_median(case, "numeric", &numeric, expected_numeric(&numeric));

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 110));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_median(
                case,
                "timedelta",
                &timedeltas,
                expected_timedelta(&timedeltas),
            );
        }
    }

    #[test]
    fn nanvar_nanstd_nansem_match_numeric_and_timedelta_oracle_k7apg() {
        // Differential vs independent variance/std/sem oracles
        // (br-frankenpandas-k7apg). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn numeric_samples(values: &[Scalar]) -> Vec<f64> {
            values
                .iter()
                .filter(|value| !value.is_missing())
                .filter_map(|value| value.to_f64().ok())
                .collect()
        }

        fn timedelta_samples(values: &[Scalar]) -> Vec<f64> {
            values
                .iter()
                .filter_map(|value| match value {
                    Scalar::Timedelta64(ns) if !value.is_missing() => Some(*ns as f64),
                    _ => None,
                })
                .collect()
        }

        fn reductions_from_samples(samples: &[f64], ddof: usize) -> Option<(f64, f64, f64)> {
            if samples.len() <= ddof {
                return None;
            }
            let mean = samples.iter().sum::<f64>() / samples.len() as f64;
            let sum_sq = samples
                .iter()
                .map(|value| (value - mean).powi(2))
                .sum::<f64>();
            let var = sum_sq / (samples.len() - ddof) as f64;
            let std = var.sqrt();
            let sem = std / (samples.len() as f64).sqrt();
            Some((var, std, sem))
        }

        fn expected_numeric(values: &[Scalar], ddof: usize) -> (Scalar, Scalar, Scalar) {
            let samples = numeric_samples(values);
            let Some((var, std, sem)) = reductions_from_samples(&samples, ddof) else {
                let missing = Scalar::Null(NullKind::NaN);
                return (missing.clone(), missing.clone(), missing);
            };
            (
                Scalar::Float64(var),
                Scalar::Float64(std),
                Scalar::Float64(sem),
            )
        }

        fn expected_timedelta(values: &[Scalar], ddof: usize) -> (Scalar, Scalar, Scalar) {
            let samples = timedelta_samples(values);
            if samples.is_empty() {
                let missing = Scalar::Timedelta64(Timedelta::NAT);
                return (missing.clone(), missing.clone(), missing);
            }
            let Some((var, std, sem)) = reductions_from_samples(&samples, ddof) else {
                let missing = Scalar::Timedelta64(i64::MIN);
                return (missing.clone(), missing.clone(), missing);
            };
            (
                Scalar::Timedelta64(var as i64),
                Scalar::Timedelta64(std as i64),
                Scalar::Timedelta64(sem as i64),
            )
        }

        fn assert_reductions(
            case: usize,
            family: &str,
            values: &[Scalar],
            ddof: usize,
            expected: (Scalar, Scalar, Scalar),
        ) {
            let (expected_var, expected_std, expected_sem) = expected;
            let actual_var = super::nanvar(values, ddof);
            let actual_std = super::nanstd(values, ddof);
            let actual_sem = super::nansem(values, ddof);
            assert!(
                actual_var.semantic_eq(&expected_var),
                "case={case} family={family} ddof={ddof}: expected var {expected_var:?}, got {actual_var:?} for {values:?}"
            );
            assert!(
                actual_std.semantic_eq(&expected_std),
                "case={case} family={family} ddof={ddof}: expected std {expected_std:?}, got {actual_std:?} for {values:?}"
            );
            assert!(
                actual_sem.semantic_eq(&expected_sem),
                "case={case} family={family} ddof={ddof}: expected sem {expected_sem:?}, got {actual_sem:?} for {values:?}"
            );
        }

        let numeric_all_missing = [Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert_reductions(
            usize::MAX,
            "numeric_all_missing",
            &numeric_all_missing,
            0,
            expected_numeric(&numeric_all_missing, 0),
        );

        let td_all_missing = [Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)];
        assert_reductions(
            usize::MAX - 1,
            "timedelta_all_missing",
            &td_all_missing,
            0,
            expected_timedelta(&td_all_missing, 0),
        );

        let mut seed = 0x7a11_c0de_5eed_0421_u64;
        for case in 0..240 {
            let len = (next(&mut seed) % 83 + 1) as usize;
            let ddof = (next(&mut seed) % 4) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Float64(case as f64 / 13.0));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 8 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 251),
                    5 => Scalar::Float64(raw as f64 / 73.0),
                    6 => Scalar::Float64(0.0),
                    _ => Scalar::Float64(-0.0),
                });
            }
            assert_reductions(
                case,
                "numeric",
                &numeric,
                ddof,
                expected_numeric(&numeric, ddof),
            );

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 120));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_reductions(
                case,
                "timedelta",
                &timedeltas,
                ddof,
                expected_timedelta(&timedeltas, ddof),
            );
        }
    }

    #[test]
    fn nanvar_population() {
        let vals = vec![
            Scalar::Float64(2.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
            Scalar::Float64(7.0),
            Scalar::Float64(9.0),
        ];
        let var = super::nanvar(&vals, 0);
        assert!(matches!(var, Scalar::Float64(_)), "expected Float64");
        if let Scalar::Float64(v) = var {
            assert!((v - 4.0).abs() < 1e-10);
        }
    }

    #[test]
    fn nanvar_sample_ddof1() {
        let vals = vec![
            Scalar::Float64(2.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
            Scalar::Float64(7.0),
            Scalar::Float64(9.0),
        ];
        let var = super::nanvar(&vals, 1);
        assert!(matches!(var, Scalar::Float64(_)), "expected Float64");
        if let Scalar::Float64(v) = var {
            assert!((v - 32.0 / 7.0).abs() < 1e-10);
        }
    }

    #[test]
    fn nanvar_insufficient_values_returns_nan() {
        let vals = vec![Scalar::Float64(5.0)];
        assert!(super::nanvar(&vals, 1).is_missing());
    }

    #[test]
    fn nanstd_is_sqrt_of_var() {
        let vals = vec![
            Scalar::Float64(2.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
            Scalar::Float64(7.0),
            Scalar::Float64(9.0),
        ];
        let std = super::nanstd(&vals, 0);
        assert!(matches!(std, Scalar::Float64(_)), "expected Float64");
        if let Scalar::Float64(v) = std {
            assert!((v - 2.0).abs() < 1e-10);
        }
    }

    #[test]
    fn nanmedian_timedelta64_preserves_dtype_j8ntk() {
        // Per br-frankenpandas-j8ntk: pandas td_series.median() returns
        // Timedelta64; was silently NaN before via collect_finite.
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        assert_eq!(super::nanmedian(&vals), Scalar::Timedelta64(2 * one_hour));
    }

    #[test]
    fn nanstd_timedelta64_preserves_dtype_j8ntk() {
        // Per br-frankenpandas-j8ntk: pandas td_series.std() returns
        // Timedelta64. Check Timedelta64 output and reasonable magnitude
        // for population std of [1h, 2h, 3h] = sqrt(2/3) * 1h.
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let vals = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        let std = super::nanstd(&vals, 0);
        assert!(matches!(std, Scalar::Timedelta64(_)));
        if let Scalar::Timedelta64(ns) = std {
            let expected = (2.0_f64 / 3.0).sqrt() * one_hour as f64;
            assert!(
                (ns as f64 - expected).abs() < 1e6,
                "expected ~{expected} ns, got {ns}"
            );
        }
    }

    #[test]
    fn nanstd_nansem_timedelta64_insufficient_returns_nat_j8ntk() {
        let one_hour = 3_600 * 1_000_000_000_i64;
        let vals = vec![Scalar::Timedelta64(one_hour)];
        // ddof=1 with n=1 → underflow, returns NaT
        assert_eq!(super::nanstd(&vals, 1), Scalar::Timedelta64(Timedelta::NAT));
        assert_eq!(super::nansem(&vals, 1), Scalar::Timedelta64(Timedelta::NAT));
    }

    #[test]
    fn nanops_with_mixed_types() {
        let vals = vec![
            Scalar::Bool(true),
            Scalar::Int64(3),
            Scalar::Float64(6.0),
            Scalar::Null(NullKind::Null),
        ];
        assert_eq!(super::nansum(&vals), Scalar::Float64(10.0));
        assert_eq!(super::nancount(&vals), Scalar::Int64(3));
    }

    #[test]
    fn nanops_all_missing_returns_identity() {
        let vals = vec![Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert_eq!(super::nansum(&vals), Scalar::Float64(0.0));
        assert!(super::nanmean(&vals).is_missing());
        assert!(super::nanmedian(&vals).is_missing());
        assert!(super::nanvar(&vals, 0).is_missing());
        assert!(super::nanstd(&vals, 0).is_missing());
    }

    // ── Timedelta tests ────────────────────────────────────────────────

    #[test]
    fn timedelta_parse_simple_units() {
        use super::Timedelta;
        assert_eq!(Timedelta::parse("1d").unwrap(), Timedelta::NANOS_PER_DAY);
        assert_eq!(
            Timedelta::parse("2h").unwrap(),
            2 * Timedelta::NANOS_PER_HOUR
        );
        assert_eq!(
            Timedelta::parse("30m").unwrap(),
            30 * Timedelta::NANOS_PER_MIN
        );
        assert_eq!(
            Timedelta::parse("45s").unwrap(),
            45 * Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::parse("100ms").unwrap(),
            100 * Timedelta::NANOS_PER_MILLI
        );
        assert_eq!(
            Timedelta::parse("500us").unwrap(),
            500 * Timedelta::NANOS_PER_MICRO
        );
        assert_eq!(Timedelta::parse("1000ns").unwrap(), 1000);
    }

    #[test]
    fn timedelta_parse_zero_valued_compound() {
        use super::Timedelta;
        // Each of these is a Timedelta of zero, not a parse failure. Verified
        // against live pandas 2.2.3: every form below yields
        // `Timedelta('0 days 00:00:00')`. A guard in `parse_compound` used to
        // reject them all except the bare "0", which made
        // `to_timedelta(["10 seconds", "1 second", "0 seconds"])` raise on the
        // third element only.
        for s in [
            "0 seconds",
            "0 second",
            "0 sec",
            "0s",
            "0 days",
            "0d",
            "0 hours",
            "0.0 hours",
            "0 minutes",
            "0ms",
            "0us",
            "0ns",
            "0",
            "0 days 0 seconds",
        ] {
            assert_eq!(Timedelta::parse(s).unwrap(), 0, "parse({s:?}) should be 0");
        }
        // The sign is carried by the caller, so a negative zero is still zero.
        assert_eq!(Timedelta::parse("-0 seconds").unwrap(), 0);
        // Removing the guard must NOT admit garbage: an unknown unit and a
        // missing number are still rejected inside the loop.
        assert!(Timedelta::parse("0 fortnights").is_err());
        assert!(Timedelta::parse("seconds").is_err());
    }

    #[test]
    fn timedelta_parse_compound() {
        use super::Timedelta;
        let expected = Timedelta::NANOS_PER_DAY
            + 2 * Timedelta::NANOS_PER_HOUR
            + 30 * Timedelta::NANOS_PER_MIN;
        assert_eq!(Timedelta::parse("1d 2h 30m").unwrap(), expected);
        assert_eq!(Timedelta::parse("1d2h30m").unwrap(), expected);
    }

    #[test]
    fn timedelta_parse_leading_sign_spares_the_clock_part() {
        use super::Timedelta;
        const S: i64 = Timedelta::NANOS_PER_SEC;
        // Verified vs pandas 2.2.3 Timedelta(...).total_seconds(); the second
        // is how pandas prints a negative Timedelta.
        assert_eq!(Timedelta::parse("-1 days 02:03:04").unwrap(), -79_016 * S);
        assert_eq!(Timedelta::parse("-1 days +02:03:04").unwrap(), -79_016 * S);
        assert_eq!(
            Timedelta::parse("-3 days +23:59:59.5").unwrap(),
            -172_800 * S - S / 2
        );
        assert_eq!(Timedelta::parse("-0 days 01:00:00").unwrap(), 3_600 * S);
        // Without a clock part after a unit, the whole value is negated.
        assert_eq!(Timedelta::parse("-1d2h").unwrap(), -93_600 * S);
        assert_eq!(Timedelta::parse("-02:03:04").unwrap(), -7_384 * S);
        // A sign inside the string is pandas' "only leading negative signs".
        assert!(Timedelta::parse("-1 days -02:03:04").is_err());
        assert!(Timedelta::parse("1 days -02:00:00").is_err());
    }

    #[test]
    fn timedelta_parse_iso8601_matches_pandas_tdiso() {
        use super::Timedelta;
        // Verified vs pandas 2.2.3 Timedelta(...).value.
        assert_eq!(Timedelta::parse("P1DT2H3M4S").unwrap(), 93_784_000_000_000);
        assert_eq!(Timedelta::parse("PT1H").unwrap(), 3_600_000_000_000);
        assert_eq!(Timedelta::parse("PT1H30M").unwrap(), 5_400_000_000_000);
        assert_eq!(Timedelta::parse("P1D").unwrap(), 86_400_000_000_000);
        assert_eq!(Timedelta::parse("P2W").unwrap(), 1_209_600_000_000_000);
        assert_eq!(Timedelta::parse("PT0.5S").unwrap(), 500_000_000);
        // pandas quirks: T ignored, M is minutes everywhere, units in any order.
        assert_eq!(Timedelta::parse("P1M").unwrap(), 60_000_000_000);
        assert_eq!(Timedelta::parse("P1H").unwrap(), 3_600_000_000_000);
        assert_eq!(Timedelta::parse("PT1D").unwrap(), 86_400_000_000_000);
        assert_eq!(Timedelta::parse("P1D1H").unwrap(), 90_000_000_000_000);
        assert_eq!(Timedelta::parse("-P1DT2H").unwrap(), -93_600_000_000_000);
        // Rejected like pandas: years, lowercase, bare P/PT.
        assert!(Timedelta::parse("P1Y").is_err());
        assert!(Timedelta::parse("p1d").is_err());
        assert!(Timedelta::parse("P").is_err());
        assert!(Timedelta::parse("PT").is_err());
    }

    #[test]
    fn timedelta_parse_time_format() {
        use super::Timedelta;
        let expected = Timedelta::NANOS_PER_HOUR
            + 30 * Timedelta::NANOS_PER_MIN
            + 45 * Timedelta::NANOS_PER_SEC;
        assert_eq!(Timedelta::parse("01:30:45").unwrap(), expected);
    }

    #[test]
    fn timedelta_parse_time_fraction_rejects_unicode_without_panic() {
        use super::{Timedelta, TimedeltaError};
        let err = Timedelta::parse("00:00:00.\u{00e9}\u{00e9}\u{00e9}\u{00e9}\u{00e9}")
            .expect_err("non-ASCII fractional seconds must reject");
        assert!(matches!(err, TimedeltaError::InvalidFormat(_)));
    }

    #[test]
    fn timedelta_parse_time_format_rejects_overflow_without_panic() {
        use super::{Timedelta, TimedeltaError};
        let err = Timedelta::parse("9223372036854775807:00")
            .expect_err("oversized hour component must reject");
        assert!(matches!(err, TimedeltaError::InvalidFormat(_)));
    }

    #[test]
    fn timedelta_parse_rejects_huge_value_overflow_zw3mg() {
        // Per br-frankenpandas-zw3mg: the compound parser used a raw
        // `as i64` cast that silently saturated to i64::MAX when the
        // product of (decimal-digit f64) × unit multiplier overflows.
        // Use a large literal (no scientific notation — the lexer only
        // accepts digits, '.', '-'). 1e18 days × NANOS_PER_DAY (~8.64e13)
        // overflows i64.
        use super::{Timedelta, TimedeltaError};
        let huge = format!("{} days", "9".repeat(18));
        assert!(matches!(
            Timedelta::parse(&huge).expect_err("9...(18 9s) days must overflow"),
            TimedeltaError::Overflow
        ));
    }

    #[test]
    fn timedelta_parse_nat() {
        use super::Timedelta;
        assert_eq!(Timedelta::parse("NaT").unwrap(), Timedelta::NAT);
        assert_eq!(Timedelta::parse("nat").unwrap(), Timedelta::NAT);
    }

    #[test]
    fn timedelta_parse_negative() {
        use super::Timedelta;
        assert_eq!(Timedelta::parse("-1d").unwrap(), -Timedelta::NANOS_PER_DAY);
    }

    #[test]
    fn timedelta_components() {
        use super::Timedelta;
        let nanos = Timedelta::NANOS_PER_DAY
            + Timedelta::NANOS_PER_HOUR
            + Timedelta::NANOS_PER_MIN
            + Timedelta::NANOS_PER_SEC
            + Timedelta::NANOS_PER_MILLI
            + 2 * Timedelta::NANOS_PER_MICRO
            + 3;
        let comp = Timedelta::components(nanos);
        assert_eq!(comp.days, 1);
        assert_eq!(comp.hours, 1);
        assert_eq!(comp.minutes, 1);
        assert_eq!(comp.seconds, 1);
        assert_eq!(comp.milliseconds, 1);
        assert_eq!(comp.microseconds, 2);
        assert_eq!(comp.nanoseconds, 3);
    }

    #[test]
    fn timedelta_negative_components_floor_div() {
        use super::Timedelta;
        // pandas floor-normalizes negative timedeltas: pd.Timedelta(-1,'s') has
        // days=-1, seconds=86399, components=(-1, 23, 59, 59, 0, 0, 0).
        let neg_1s = -Timedelta::NANOS_PER_SEC;
        assert_eq!(Timedelta::days(neg_1s), Some(-1));
        assert_eq!(Timedelta::seconds(neg_1s), Some(86399));
        assert_eq!(Timedelta::microseconds(neg_1s), Some(0));
        assert_eq!(Timedelta::nanoseconds(neg_1s), Some(0));
        let comp = Timedelta::components(neg_1s);
        assert_eq!(
            (
                comp.days,
                comp.hours,
                comp.minutes,
                comp.seconds,
                comp.milliseconds,
                comp.microseconds,
                comp.nanoseconds
            ),
            (-1, 23, 59, 59, 0, 0, 0)
        );

        // pd.Timedelta(-86401,'s'): days=-2, seconds=86399.
        let neg = -86_401 * Timedelta::NANOS_PER_SEC;
        assert_eq!(Timedelta::days(neg), Some(-2));
        assert_eq!(Timedelta::seconds(neg), Some(86399));
    }

    /// br-frankenpandas-timedelta-nat-days-returns-zero-406ni.
    ///
    /// All four component helpers returned `0` for `NaT`, one of them behind a
    /// comment asserting "pandas returns 0 for NaT.days (no error)". MEASURED,
    /// live pandas 2.2.3: `pd.NaT.days` is **nan**, and
    /// `pd.to_timedelta([1, None, -1], unit='s').dt.days` is float64
    /// `[0.0, nan, -1.0]`.
    ///
    /// ⚠️ `0` IS THE ONE WRONG ANSWER THAT LOOKS RIGHT. It is a legal value for
    /// three of these four accessors — `seconds`, `microseconds` and
    /// `nanoseconds` all legitimately return 0 for a whole number of days — so a
    /// caller cannot distinguish "midnight" from "missing" by inspecting the
    /// result. That is the fail-open-as-plausible-data class, and it is why the
    /// fix is the return TYPE and not a corrected comment.
    #[test]
    fn timedelta_components_are_missing_for_nat_not_zero_406ni() {
        use super::Timedelta;
        assert_eq!(Timedelta::days(Timedelta::NAT), None);
        assert_eq!(Timedelta::seconds(Timedelta::NAT), None);
        assert_eq!(Timedelta::microseconds(Timedelta::NAT), None);
        assert_eq!(Timedelta::nanoseconds(Timedelta::NAT), None);

        // NON-VACUITY: a whole number of days legitimately answers 0 for the
        // three sub-day components, so `Some(0)` and `None` must be reachable
        // from the same accessor. A test that only checked NaT could pass
        // against a helper that returned `None` unconditionally.
        let one_day = Timedelta::NANOS_PER_DAY;
        assert_eq!(Timedelta::days(one_day), Some(1));
        assert_eq!(Timedelta::seconds(one_day), Some(0));
        assert_eq!(Timedelta::microseconds(one_day), Some(0));
        assert_eq!(Timedelta::nanoseconds(one_day), Some(0));
    }

    #[test]
    fn timedelta_total_seconds() {
        use super::Timedelta;
        let nanos = 90_000_000_000i64; // 90 seconds
        assert!((Timedelta::total_seconds(nanos) - 90.0).abs() < 1e-9);
        assert!(Timedelta::total_seconds(Timedelta::NAT).is_nan());
    }

    #[test]
    fn timedelta_format_basic() {
        use super::Timedelta;
        assert_eq!(Timedelta::format(Timedelta::NAT), "NaT");
        assert_eq!(
            Timedelta::format(Timedelta::NANOS_PER_DAY),
            "1 days 00:00:00"
        );
        assert_eq!(
            Timedelta::format(Timedelta::NANOS_PER_DAY + 2 * Timedelta::NANOS_PER_HOUR),
            "1 days 02:00:00"
        );
    }

    #[test]
    fn timedelta_format_subsecond_matches_pandas() {
        use super::Timedelta;
        // pandas str(Timedelta) uses 6 fractional digits (microseconds) unless a
        // sub-microsecond (nanosecond) component is present, then 9 digits.
        // Verified vs live pandas 2.2.3.
        assert_eq!(
            Timedelta::format(1_500_000_000), // 1.5s
            "0 days 00:00:01.500000"
        );
        assert_eq!(
            Timedelta::format(1_000_000), // 1ms
            "0 days 00:00:00.001000"
        );
        assert_eq!(
            Timedelta::format(123_456_000), // 123456us
            "0 days 00:00:00.123456"
        );
        // Nanosecond component -> 9 digits.
        assert_eq!(
            Timedelta::format(500), // 500ns
            "0 days 00:00:00.000000500"
        );
        assert_eq!(Timedelta::format(123_456_789), "0 days 00:00:00.123456789");
    }

    #[test]
    fn timedelta_format_negative_uses_python_borrow_form() {
        use super::Timedelta;
        // pandas/Python normalize negatives via floor division: the days count
        // goes negative, the time remainder stays non-negative, and a '+' joins
        // them. Verified vs live pandas 2.2.3.
        assert_eq!(Timedelta::format(-1_000_000_000), "-1 days +23:59:59");
        assert_eq!(
            Timedelta::format(-Timedelta::NANOS_PER_DAY),
            "-1 days +00:00:00"
        );
        assert_eq!(
            Timedelta::format(-25 * Timedelta::NANOS_PER_HOUR),
            "-2 days +23:00:00"
        );
        assert_eq!(
            Timedelta::format(-1_500_000_000),
            "-1 days +23:59:58.500000"
        );
        assert_eq!(Timedelta::format(-500), "-1 days +23:59:59.999999500");
        assert_eq!(Timedelta::format(-1), "-1 days +23:59:59.999999999");
    }

    #[test]
    #[ignore = "foreground release attribution harness"]
    fn timedelta_format_single_buffer_ab_5ro9h() {
        use std::{hint::black_box, time::Instant};

        use super::Timedelta;

        fn former(nanos: i64) -> String {
            if nanos == Timedelta::NAT {
                return "NaT".to_string();
            }

            let days = nanos.div_euclid(Timedelta::NANOS_PER_DAY);
            let rem = nanos.rem_euclid(Timedelta::NANOS_PER_DAY);
            let hours = rem / Timedelta::NANOS_PER_HOUR;
            let minutes = (rem % Timedelta::NANOS_PER_HOUR) / Timedelta::NANOS_PER_MIN;
            let seconds = (rem % Timedelta::NANOS_PER_MIN) / Timedelta::NANOS_PER_SEC;
            let frac = rem % Timedelta::NANOS_PER_SEC;

            let time_part = format!("{hours:02}:{minutes:02}:{seconds:02}");
            let sep = if days < 0 { "+" } else { "" };
            if frac > 0 {
                if frac % 1_000 == 0 {
                    format!("{days} days {sep}{time_part}.{:06}", frac / 1_000)
                } else {
                    format!("{days} days {sep}{time_part}.{frac:09}")
                }
            } else {
                format!("{days} days {sep}{time_part}")
            }
        }

        fn candidate(nanos: i64) -> String {
            Timedelta::format(nanos)
        }

        fn elapsed(values: &[i64], format: fn(i64) -> String) -> u128 {
            let started = Instant::now();
            let mut digest = 0_usize;
            for &value in values {
                digest = digest.wrapping_add(black_box(format(black_box(value))).len());
            }
            black_box(digest);
            started.elapsed().as_nanos()
        }

        fn median(samples: &mut [u128]) -> u128 {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        let mut seed = 0x8f42_67a1_b3d9_c50e_u64;
        let values: Vec<i64> = (0..16_384)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let magnitude = (seed & i64::MAX as u64) as i64;
                match i % 4 {
                    0 => magnitude - magnitude % Timedelta::NANOS_PER_SEC,
                    1 => magnitude,
                    2 => -(magnitude - magnitude % Timedelta::NANOS_PER_MICRO),
                    _ => -magnitude,
                }
            })
            .collect();

        for &value in &[
            Timedelta::NAT,
            0,
            1,
            -1,
            Timedelta::NANOS_PER_DAY,
            -Timedelta::NANOS_PER_DAY,
            i64::MAX,
            i64::MIN + 1,
        ] {
            assert_eq!(former(value), candidate(value));
        }
        for &value in &values {
            assert_eq!(former(value), candidate(value));
        }

        for _ in 0..2 {
            black_box(elapsed(&values, former));
            black_box(elapsed(&values, candidate));
        }

        let mut former_samples = Vec::with_capacity(18);
        let mut candidate_samples = Vec::with_capacity(18);
        for block in 0_usize..9 {
            if block.is_multiple_of(2) {
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, candidate));
                candidate_samples.push(elapsed(&values, candidate));
                former_samples.push(elapsed(&values, former));
            } else {
                candidate_samples.push(elapsed(&values, candidate));
                former_samples.push(elapsed(&values, former));
                former_samples.push(elapsed(&values, former));
                candidate_samples.push(elapsed(&values, candidate));
            }
        }

        let former_p50 = median(&mut former_samples);
        let candidate_p50 = median(&mut candidate_samples);
        eprintln!(
            "TIMEDELTA_FORMAT_SINGLE_BUFFER_AB rows={} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} ratio={:.6}",
            values.len(),
            former_p50 as f64 / candidate_p50 as f64,
        );
        eprintln!("TIMEDELTA_FORMAT_SINGLE_BUFFER_AB former_samples_ns={former_samples:?}");
        eprintln!("TIMEDELTA_FORMAT_SINGLE_BUFFER_AB candidate_samples_ns={candidate_samples:?}");
    }

    #[test]
    fn timedelta_isoformat_basic() {
        use super::Timedelta;
        assert_eq!(Timedelta::isoformat(Timedelta::NAT), "NaT");
        assert_eq!(Timedelta::isoformat(0), "P0DT0H0M0S");
        assert_eq!(Timedelta::isoformat(Timedelta::NANOS_PER_DAY), "P1DT0H0M0S");
        assert_eq!(
            Timedelta::isoformat(
                Timedelta::NANOS_PER_DAY
                    + 2 * Timedelta::NANOS_PER_HOUR
                    + 30 * Timedelta::NANOS_PER_MIN
                    + 45 * Timedelta::NANOS_PER_SEC
            ),
            "P1DT2H30M45S"
        );
        assert_eq!(
            Timedelta::isoformat(Timedelta::NANOS_PER_SEC + 500_000_000),
            "P0DT0H0M1.5S"
        );
        // TEST-CHANGE (fvsao.68): this pinned "-P1DT1H0M0S"; pandas 2.2.3's
        // pd.Timedelta(-90000000000000).isoformat() is "P-2DT23H0M0S" (whole
        // days rounded down, then a non-negative clock), and -1ns is
        // "P-1DT23H59M59.999999999S" (both measured live).
        assert_eq!(
            Timedelta::isoformat(-(Timedelta::NANOS_PER_DAY + Timedelta::NANOS_PER_HOUR)),
            "P-2DT23H0M0S"
        );
        assert_eq!(Timedelta::isoformat(-1), "P-1DT23H59M59.999999999S");
    }

    #[test]
    #[ignore = "foreground release attribution harness"]
    fn timedelta_isoformat_single_buffer_ab_7jra1() {
        use std::{hint::black_box, time::Instant};

        use super::Timedelta;

        fn former_impl(nanos: i64) -> String {
            if nanos == Timedelta::NAT {
                return "NaT".to_string();
            }

            let negative = nanos < 0;
            let abs_nanos = nanos.saturating_abs();
            let days = abs_nanos / Timedelta::NANOS_PER_DAY;
            let remaining = abs_nanos % Timedelta::NANOS_PER_DAY;
            let hours = remaining / Timedelta::NANOS_PER_HOUR;
            let remaining = remaining % Timedelta::NANOS_PER_HOUR;
            let minutes = remaining / Timedelta::NANOS_PER_MIN;
            let remaining = remaining % Timedelta::NANOS_PER_MIN;
            let seconds = remaining / Timedelta::NANOS_PER_SEC;
            let sub_sec_nanos = remaining % Timedelta::NANOS_PER_SEC;

            let mut result = String::new();
            if negative {
                result.push('-');
            }

            result.push_str(&format!("P{days}DT{hours}H{minutes}M"));

            if sub_sec_nanos == 0 {
                result.push_str(&format!("{seconds}S"));
            } else {
                let frac = format!("{sub_sec_nanos:09}");
                let trimmed = frac.trim_end_matches('0');
                result.push_str(&format!("{seconds}.{trimmed}S"));
            }

            result
        }

        fn elapsed(values: &[i64], format: impl Fn(i64) -> String) -> u128 {
            let start = Instant::now();
            let mut digest = 0_usize;
            for &value in values {
                digest = digest.wrapping_add(black_box(format(black_box(value))).len());
            }
            black_box(digest);
            start.elapsed().as_nanos()
        }

        fn median(values: &mut [u128]) -> u128 {
            values.sort_unstable();
            values[values.len() / 2]
        }

        let mut seed = 0x7d5a_4c31_91e2_b607_u64;
        let values: Vec<i64> = (0..16_384)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let magnitude =
                    (seed & i64::MAX as u64) as i64 % (3_650 * Timedelta::NANOS_PER_DAY);
                match i % 4 {
                    0 => magnitude - magnitude % Timedelta::NANOS_PER_SEC,
                    1 => magnitude,
                    2 => -(magnitude - magnitude % Timedelta::NANOS_PER_MICRO),
                    _ => -magnitude,
                }
            })
            .collect();

        // The former implementation wrote a negative duration "-P..."; since
        // fvsao.68 it is pandas' "P-..." form, so the two agree on
        // non-negative durations only (the timing still covers both signs).
        for &value in &[Timedelta::NAT, 0, 1, Timedelta::NANOS_PER_DAY, i64::MAX] {
            assert_eq!(former_impl(value), Timedelta::isoformat(value));
        }
        for &value in values.iter().filter(|value| **value >= 0) {
            assert_eq!(former_impl(value), Timedelta::isoformat(value));
        }

        for _ in 0..2 {
            black_box(elapsed(&values, former_impl));
            black_box(elapsed(&values, Timedelta::isoformat));
        }

        let mut former = Vec::with_capacity(18);
        let mut candidate = Vec::with_capacity(18);
        for block in 0..9 {
            if block % 2 == 0 {
                former.push(elapsed(&values, former_impl));
                candidate.push(elapsed(&values, Timedelta::isoformat));
                candidate.push(elapsed(&values, Timedelta::isoformat));
                former.push(elapsed(&values, former_impl));
            } else {
                candidate.push(elapsed(&values, Timedelta::isoformat));
                former.push(elapsed(&values, former_impl));
                former.push(elapsed(&values, former_impl));
                candidate.push(elapsed(&values, Timedelta::isoformat));
            }
        }

        let former_p50 = median(&mut former);
        let candidate_p50 = median(&mut candidate);
        eprintln!(
            "ISOFORMAT_AB rows={} former_p50_ns={} candidate_p50_ns={} ratio={:.6} former_ns_per_row={:.3} candidate_ns_per_row={:.3}",
            values.len(),
            former_p50,
            candidate_p50,
            former_p50 as f64 / candidate_p50 as f64,
            former_p50 as f64 / values.len() as f64,
            candidate_p50 as f64 / values.len() as f64,
        );
        eprintln!("ISOFORMAT_AB former_samples_ns={former:?}");
        eprintln!("ISOFORMAT_AB candidate_samples_ns={candidate:?}");
    }

    #[test]
    fn timedelta_floor_ceil_round() {
        use super::Timedelta;
        let nanos = Timedelta::NANOS_PER_HOUR + 30 * Timedelta::NANOS_PER_MIN;

        // floor: rounds down
        assert_eq!(Timedelta::floor(nanos, "h"), Timedelta::NANOS_PER_HOUR);
        assert_eq!(Timedelta::floor(nanos, "d"), 0);

        // ceil: rounds up
        assert_eq!(Timedelta::ceil(nanos, "h"), 2 * Timedelta::NANOS_PER_HOUR);
        assert_eq!(Timedelta::ceil(nanos, "d"), Timedelta::NANOS_PER_DAY);

        // round: rounds to nearest (banker's rounding on tie)
        assert_eq!(Timedelta::round(nanos, "h"), 2 * Timedelta::NANOS_PER_HOUR);

        // NaT preserved
        assert_eq!(Timedelta::floor(Timedelta::NAT, "h"), Timedelta::NAT);
        assert_eq!(Timedelta::ceil(Timedelta::NAT, "h"), Timedelta::NAT);
        assert_eq!(Timedelta::round(Timedelta::NAT, "h"), Timedelta::NAT);

        // Invalid freq returns NAT
        assert_eq!(Timedelta::floor(nanos, "invalid"), Timedelta::NAT);
    }

    #[test]
    fn timedelta_floor_ceil_negative_use_euclidean_rounding_t79yh() {
        use super::Timedelta;

        assert_eq!(
            Timedelta::floor(-1, "s"),
            -Timedelta::NANOS_PER_SEC,
            "floor(-1ns, 1s)"
        );
        assert_eq!(Timedelta::ceil(-1, "s"), 0, "ceil(-1ns, 1s)");
        assert_eq!(
            Timedelta::floor(-1_500_000_000, "s"),
            -2 * Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::ceil(-1_500_000_000, "s"),
            -Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::floor(-Timedelta::NANOS_PER_SEC, "s"),
            -Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::ceil(-Timedelta::NANOS_PER_SEC, "s"),
            -Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::floor(1_500_000_000, "s"),
            Timedelta::NANOS_PER_SEC
        );
        assert_eq!(
            Timedelta::ceil(1_500_000_000, "s"),
            2 * Timedelta::NANOS_PER_SEC
        );
    }

    #[test]
    fn timedelta_scalar_dtype() {
        let td = Scalar::Timedelta64(86_400_000_000_000);
        assert_eq!(td.dtype(), DType::Timedelta64);
    }

    #[test]
    fn timedelta_scalar_is_missing() {
        use super::Timedelta;
        let valid = Scalar::Timedelta64(1000);
        let nat = Scalar::Timedelta64(Timedelta::NAT);
        assert!(!valid.is_missing());
        assert!(nat.is_missing());
    }

    #[test]
    fn dtype_utf8_deserializes_legacy_aliases() {
        let dtype: DType = serde_json::from_str("\"str\"").unwrap();
        assert_eq!(dtype, DType::Utf8);

        let dtype: DType = serde_json::from_str("\"string\"").unwrap();
        assert_eq!(dtype, DType::Utf8);
    }

    #[test]
    fn datetime64_dtype_carries_timezone_00ze3() {
        let naive = DType::datetime64_naive();
        assert_eq!(naive.timezone(), None);
        assert_eq!(naive.display_name(), "datetime64[ns]");

        let aware = DType::datetime64_tz("America/New_York");
        assert_eq!(aware.timezone(), Some("America/New_York"));
        assert_eq!(aware.display_name(), "datetime64[ns, America/New_York]");
        assert_ne!(aware, naive, "timezone must participate in dtype identity");

        let json = serde_json::to_string(&aware).expect("serialize timezone dtype");
        assert_eq!(
            serde_json::from_str::<DType>(&json).expect("deserialize timezone dtype"),
            aware
        );
    }

    #[test]
    fn scalar_utf8_deserializes_legacy_aliases() {
        let scalar: Scalar = serde_json::from_str(r#"{"kind":"str","value":"x"}"#).unwrap();
        assert_eq!(scalar, Scalar::Utf8("x".to_owned()));

        let scalar: Scalar = serde_json::from_str(r#"{"kind":"string","value":"y"}"#).unwrap();
        assert_eq!(scalar, Scalar::Utf8("y".to_owned()));
    }

    #[test]
    fn nancumsum_skips_nulls_and_accumulates() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(2.0),
            Scalar::Float64(3.0),
        ];
        let out = super::nancumsum(&values);
        assert!(matches!(out[0], Scalar::Float64(v) if (v - 1.0).abs() < 1e-9));
        assert!(out[1].is_missing());
        assert!(matches!(out[2], Scalar::Float64(v) if (v - 3.0).abs() < 1e-9));
        assert!(matches!(out[3], Scalar::Float64(v) if (v - 6.0).abs() < 1e-9));
    }

    #[test]
    fn nancumprod_skips_nulls_and_multiplies() {
        let values = vec![
            Scalar::Float64(2.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(3.0),
            Scalar::Float64(4.0),
        ];
        let out = super::nancumprod(&values);
        assert!(matches!(out[0], Scalar::Float64(v) if (v - 2.0).abs() < 1e-9));
        assert!(out[1].is_missing());
        assert!(matches!(out[2], Scalar::Float64(v) if (v - 6.0).abs() < 1e-9));
        assert!(matches!(out[3], Scalar::Float64(v) if (v - 24.0).abs() < 1e-9));
    }

    #[test]
    fn nancummax_tracks_running_max() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Float64(3.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(2.0),
            Scalar::Float64(5.0),
        ];
        let out = super::nancummax(&values);
        assert_eq!(out[0], Scalar::Float64(1.0));
        assert_eq!(out[1], Scalar::Float64(3.0));
        assert!(out[2].is_missing());
        assert_eq!(out[3], Scalar::Float64(3.0));
        assert_eq!(out[4], Scalar::Float64(5.0));
    }

    #[test]
    fn nancummin_tracks_running_min() {
        let values = vec![
            Scalar::Float64(5.0),
            Scalar::Float64(3.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(4.0),
            Scalar::Float64(1.0),
        ];
        let out = super::nancummin(&values);
        assert_eq!(out[0], Scalar::Float64(5.0));
        assert_eq!(out[1], Scalar::Float64(3.0));
        assert!(out[2].is_missing());
        assert_eq!(out[3], Scalar::Float64(3.0));
        assert_eq!(out[4], Scalar::Float64(1.0));
    }

    #[test]
    fn nancumsum_timedelta64_preserves_dtype_x0x91() {
        // Per br-frankenpandas-x0x91: pandas td_series.cumsum() returns
        // Timedelta64 running sums. Was silently NaN before.
        let one_hour = 3_600 * 1_000_000_000_i64;
        let values = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        let out = super::nancumsum(&values);
        assert_eq!(out[0], Scalar::Timedelta64(one_hour));
        assert_eq!(out[1], Scalar::Timedelta64(3 * one_hour));
        assert_eq!(out[2], Scalar::Timedelta64(6 * one_hour));
    }

    #[test]
    fn nancummax_nancummin_timedelta64_preserves_dtype_x0x91() {
        let one_hour = 3_600 * 1_000_000_000_i64;
        let values = vec![
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(5 * one_hour),
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        let mx = super::nancummax(&values);
        assert_eq!(mx[0], Scalar::Timedelta64(2 * one_hour));
        assert_eq!(mx[1], Scalar::Timedelta64(5 * one_hour));
        assert_eq!(mx[2], Scalar::Timedelta64(5 * one_hour));
        assert_eq!(mx[3], Scalar::Timedelta64(5 * one_hour));

        let mn = super::nancummin(&values);
        assert_eq!(mn[0], Scalar::Timedelta64(2 * one_hour));
        assert_eq!(mn[1], Scalar::Timedelta64(2 * one_hour));
        assert_eq!(mn[2], Scalar::Timedelta64(one_hour));
        assert_eq!(mn[3], Scalar::Timedelta64(one_hour));
    }

    #[test]
    fn nancumulative_timedelta64_skips_nat_x0x91() {
        let one_hour = 3_600 * 1_000_000_000_i64;
        let values = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(Timedelta::NAT),
            Scalar::Timedelta64(2 * one_hour),
        ];
        let cs = super::nancumsum(&values);
        assert_eq!(cs[0], Scalar::Timedelta64(one_hour));
        assert!(cs[1].is_missing());
        assert_eq!(cs[2], Scalar::Timedelta64(3 * one_hour));
    }

    #[test]
    fn nancumulative_matches_numeric_and_timedelta_oracle_k63oz() {
        // Differential vs independent cumulative nanops oracles
        // (br-frankenpandas-k63oz). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3202034522624059733)
                .wrapping_add(4354685564936845319);
            *seed
        }

        fn assert_vec(case: usize, family: &str, op: &str, actual: &[Scalar], expected: &[Scalar]) {
            assert_eq!(
                actual.len(),
                expected.len(),
                "case={case} family={family} op={op}: length mismatch"
            );
            for (pos, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
                assert!(
                    actual.semantic_eq(expected),
                    "case={case} family={family} op={op} pos={pos}: expected {expected:?}, got {actual:?}"
                );
            }
        }

        fn expected_numeric(
            values: &[Scalar],
        ) -> (Vec<Scalar>, Vec<Scalar>, Vec<Scalar>, Vec<Scalar>) {
            let mut sum = Vec::with_capacity(values.len());
            let mut prod = Vec::with_capacity(values.len());
            let mut max = Vec::with_capacity(values.len());
            let mut min = Vec::with_capacity(values.len());
            let mut running_sum = 0.0_f64;
            let mut running_prod = 1.0_f64;
            let mut running_max: Option<f64> = None;
            let mut running_min: Option<f64> = None;

            for value in values {
                if value.is_missing() {
                    sum.push(Scalar::Null(NullKind::NaN));
                    prod.push(Scalar::Null(NullKind::NaN));
                    max.push(Scalar::Null(NullKind::NaN));
                    min.push(Scalar::Null(NullKind::NaN));
                    continue;
                }
                let Ok(value) = value.to_f64() else {
                    sum.push(Scalar::Null(NullKind::NaN));
                    prod.push(Scalar::Null(NullKind::NaN));
                    max.push(Scalar::Null(NullKind::NaN));
                    min.push(Scalar::Null(NullKind::NaN));
                    continue;
                };
                if value.is_nan() {
                    sum.push(Scalar::Null(NullKind::NaN));
                    prod.push(Scalar::Null(NullKind::NaN));
                    max.push(Scalar::Null(NullKind::NaN));
                    min.push(Scalar::Null(NullKind::NaN));
                    continue;
                }
                running_sum += value;
                running_prod *= value;
                running_max = Some(running_max.map_or(value, |current| current.max(value)));
                running_min = Some(running_min.map_or(value, |current| current.min(value)));
                sum.push(Scalar::Float64(running_sum));
                prod.push(Scalar::Float64(running_prod));
                max.push(Scalar::Float64(running_max.expect("initialized")));
                min.push(Scalar::Float64(running_min.expect("initialized")));
            }

            (sum, prod, max, min)
        }

        fn expected_timedelta(values: &[Scalar]) -> (Vec<Scalar>, Vec<Scalar>, Vec<Scalar>) {
            let mut sum = Vec::with_capacity(values.len());
            let mut max = Vec::with_capacity(values.len());
            let mut min = Vec::with_capacity(values.len());
            let mut running_sum = 0_i128;
            let mut running_max: Option<i64> = None;
            let mut running_min: Option<i64> = None;

            for value in values {
                if value.is_missing() {
                    sum.push(Scalar::Null(NullKind::NaT));
                    max.push(Scalar::Null(NullKind::NaT));
                    min.push(Scalar::Null(NullKind::NaT));
                    continue;
                }
                let Scalar::Timedelta64(ns) = value else {
                    sum.push(Scalar::Null(NullKind::NaT));
                    max.push(Scalar::Null(NullKind::NaT));
                    min.push(Scalar::Null(NullKind::NaT));
                    continue;
                };
                running_sum = running_sum.saturating_add(i128::from(*ns));
                running_max = Some(running_max.map_or(*ns, |current| current.max(*ns)));
                running_min = Some(running_min.map_or(*ns, |current| current.min(*ns)));
                // br-frankenpandas-opz27: mirror the production contract (NaT
                // outside the representable range), not the old clamp.
                sum.push(super::timedelta_ns_to_scalar(running_sum));
                max.push(Scalar::Timedelta64(running_max.expect("initialized")));
                min.push(Scalar::Timedelta64(running_min.expect("initialized")));
            }

            (sum, max, min)
        }

        let mut seed = 0xc0de_c63a_5eed_0421_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 89 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 8 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 251),
                    5 => Scalar::Float64(raw as f64 / 79.0),
                    6 => Scalar::Float64(0.0),
                    _ => Scalar::Float64(-0.0),
                });
            }
            let (sum, prod, max, min) = expected_numeric(&numeric);
            assert_vec(case, "numeric", "cumsum", &super::nancumsum(&numeric), &sum);
            assert_vec(
                case,
                "numeric",
                "cumprod",
                &super::nancumprod(&numeric),
                &prod,
            );
            assert_vec(case, "numeric", "cummax", &super::nancummax(&numeric), &max);
            assert_vec(case, "numeric", "cummin", &super::nancummin(&numeric), &min);

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            let (td_sum, td_max, td_min) = expected_timedelta(&timedeltas);
            assert_vec(
                case,
                "timedelta",
                "cumsum",
                &super::nancumsum(&timedeltas),
                &td_sum,
            );
            assert_vec(
                case,
                "timedelta",
                "cummax",
                &super::nancummax(&timedeltas),
                &td_max,
            );
            assert_vec(
                case,
                "timedelta",
                "cummin",
                &super::nancummin(&timedeltas),
                &td_min,
            );
        }
    }

    #[test]
    fn nanquantile_linear_interpolation_matches_numpy() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Float64(2.0),
            Scalar::Float64(3.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
        ];
        // median
        let q = super::nanquantile(&values, 0.5);
        assert!(matches!(q, Scalar::Float64(v) if (v - 3.0).abs() < 1e-9));
        // 25th percentile: interpolate between 2.0 and 3.0 at pos 1.0 → 2.0
        let q25 = super::nanquantile(&values, 0.25);
        assert!(matches!(q25, Scalar::Float64(v) if (v - 2.0).abs() < 1e-9));
    }

    #[test]
    fn nanquantile_ignores_nulls() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(3.0),
        ];
        let q = super::nanquantile(&values, 0.5);
        assert!(matches!(q, Scalar::Float64(v) if (v - 2.0).abs() < 1e-9));
    }

    #[test]
    fn nanquantile_empty_and_out_of_range_yield_null() {
        assert!(super::nanquantile(&[], 0.5).is_missing());
        assert!(super::nanquantile(&[Scalar::Float64(1.0)], 1.5).is_missing());
        assert!(super::nanquantile(&[Scalar::Float64(1.0)], -0.1).is_missing());
    }

    #[test]
    fn nanquantile_timedelta64_preserves_dtype_5djk7() {
        // Per br-frankenpandas-5djk7: pandas td_series.quantile(q) returns
        // Timedelta64 — was silently NaN before via collect_finite.
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let vals = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
            Scalar::Timedelta64(4 * one_hour),
            Scalar::Timedelta64(5 * one_hour),
        ];
        assert_eq!(
            super::nanquantile(&vals, 0.5),
            Scalar::Timedelta64(3 * one_hour)
        );
        assert_eq!(
            super::nanquantile(&vals, 0.0),
            Scalar::Timedelta64(one_hour)
        );
        assert_eq!(
            super::nanquantile(&vals, 1.0),
            Scalar::Timedelta64(5 * one_hour)
        );
    }

    #[test]
    fn nanquantile_timedelta64_linear_interpolation_5djk7() {
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let vals = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        // Linear interpolation: at q=0.5, midpoint = 2h
        assert_eq!(
            super::nanquantile(&vals, 0.5),
            Scalar::Timedelta64(2 * one_hour)
        );
    }

    #[test]
    fn nanquantile_matches_numeric_and_timedelta_oracle_ecb7r() {
        // Differential vs independent sort-based quantile oracles
        // (br-frankenpandas-ecb7r). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3202034522624059733)
                .wrapping_add(4354685564936845319);
            *seed
        }

        fn interpolated(sorted: &[f64], q: f64) -> f64 {
            if sorted.len() == 1 {
                return sorted[0];
            }
            let pos = q * (sorted.len() - 1) as f64;
            let lo = pos.floor() as usize;
            let hi = pos.ceil() as usize;
            if lo == hi {
                sorted[lo]
            } else {
                let weight = pos - lo as f64;
                sorted[lo] + (sorted[hi] - sorted[lo]) * weight
            }
        }

        fn expected_numeric(values: &[Scalar], q: f64) -> Scalar {
            if !(0.0..=1.0).contains(&q) {
                return Scalar::Null(NullKind::NaN);
            }
            let mut samples = values
                .iter()
                .filter(|value| !value.is_missing())
                .filter_map(|value| value.to_f64().ok())
                .collect::<Vec<_>>();
            if samples.is_empty() {
                return Scalar::Null(NullKind::NaN);
            }
            samples.sort_by(|left, right| left.partial_cmp(right).expect("finite values"));
            Scalar::Float64(interpolated(&samples, q))
        }

        fn expected_timedelta(values: &[Scalar], q: f64) -> Scalar {
            if !(0.0..=1.0).contains(&q) {
                return Scalar::Null(NullKind::NaN);
            }
            let mut samples = values
                .iter()
                .filter_map(|value| match value {
                    Scalar::Timedelta64(ns) if !value.is_missing() => Some(*ns as f64),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if samples.is_empty() {
                // Per br-frankenpandas-k7apg: a NaT-only Timedelta input stays in
                // the Timedelta family (pandas returns NaT, not float NaN).
                return Scalar::Timedelta64(Timedelta::NAT);
            }
            samples.sort_by(|left, right| left.partial_cmp(right).expect("finite values"));
            Scalar::Timedelta64(interpolated(&samples, q) as i64)
        }

        fn assert_quantile(case: usize, family: &str, values: &[Scalar], q: f64, expected: Scalar) {
            let actual = super::nanquantile(values, q);
            assert!(
                actual.semantic_eq(&expected),
                "case={case} family={family} q={q}: expected {expected:?}, got {actual:?} for {values:?}"
            );
        }

        let numeric_all_missing = [Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert_quantile(
            usize::MAX,
            "numeric_all_missing",
            &numeric_all_missing,
            0.5,
            expected_numeric(&numeric_all_missing, 0.5),
        );
        assert_quantile(
            usize::MAX - 1,
            "numeric_out_of_range",
            &[Scalar::Float64(1.0), Scalar::Float64(2.0)],
            1.25,
            Scalar::Null(NullKind::NaN),
        );

        let td_all_missing = [Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)];
        assert_quantile(
            usize::MAX - 2,
            "timedelta_all_missing",
            &td_all_missing,
            0.5,
            expected_timedelta(&td_all_missing, 0.5),
        );
        assert_quantile(
            usize::MAX - 3,
            "timedelta_out_of_range",
            &[Scalar::Timedelta64(1), Scalar::Timedelta64(2)],
            -0.25,
            Scalar::Null(NullKind::NaN),
        );

        let mut seed = 0x4a17_1e5e_0b5e_a11d_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 83 + 1) as usize;
            let q = match next(&mut seed) % 8 {
                0 => 0.0,
                1 => 0.25,
                2 => 0.5,
                3 => 0.75,
                4 => 1.0,
                _ => (next(&mut seed) % 1_001) as f64 / 1_000.0,
            };

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 8 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 251),
                    5 => Scalar::Float64(raw as f64 / 67.0),
                    6 => Scalar::Float64(0.0),
                    _ => Scalar::Float64(-0.0),
                });
            }
            assert_quantile(case, "numeric", &numeric, q, expected_numeric(&numeric, q));

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_quantile(
                case,
                "timedelta",
                &timedeltas,
                q,
                expected_timedelta(&timedeltas, q),
            );
        }
    }

    #[test]
    fn nanargmax_returns_first_position() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(2.0),
        ];
        assert_eq!(super::nanargmax(&values), Some(2));
    }

    #[test]
    fn nanargmin_returns_first_position() {
        let values = vec![
            Scalar::Float64(3.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(1.0),
            Scalar::Float64(1.0),
        ];
        assert_eq!(super::nanargmin(&values), Some(2));
    }

    #[test]
    fn nanargmax_all_missing_returns_none() {
        let values = vec![Scalar::Null(NullKind::NaN), Scalar::Null(NullKind::Null)];
        assert_eq!(super::nanargmax(&values), None);
        assert_eq!(super::nanargmin(&values), None);
    }

    #[test]
    fn nanargmax_nanargmin_match_numeric_and_timedelta_oracle_unkj6() {
        // Differential vs independent first-tie arg oracles
        // (br-frankenpandas-unkj6). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn expected_numeric(values: &[Scalar], find_max: bool) -> Option<usize> {
            let mut best: Option<(usize, f64)> = None;
            for (idx, value) in values.iter().enumerate() {
                if value.is_missing() {
                    continue;
                }
                let Ok(value) = value.to_f64() else {
                    continue;
                };
                if value.is_nan() {
                    continue;
                }
                match best {
                    None => best = Some((idx, value)),
                    Some((_, current))
                        if (find_max && value > current) || (!find_max && value < current) =>
                    {
                        best = Some((idx, value));
                    }
                    _ => {}
                }
            }
            best.map(|(idx, _)| idx)
        }

        fn expected_timedelta(values: &[Scalar], find_max: bool) -> Option<usize> {
            let mut best: Option<(usize, i64)> = None;
            for (idx, value) in values.iter().enumerate() {
                if value.is_missing() {
                    continue;
                }
                let Scalar::Timedelta64(ns) = value else {
                    continue;
                };
                match best {
                    None => best = Some((idx, *ns)),
                    Some((_, current))
                        if (find_max && *ns > current) || (!find_max && *ns < current) =>
                    {
                        best = Some((idx, *ns));
                    }
                    _ => {}
                }
            }
            best.map(|(idx, _)| idx)
        }

        fn assert_args(
            case: usize,
            family: &str,
            values: &[Scalar],
            expected_min: Option<usize>,
            expected_max: Option<usize>,
        ) {
            assert_eq!(
                super::nanargmin(values),
                expected_min,
                "case={case} family={family}: nanargmin mismatch for {values:?}"
            );
            assert_eq!(
                super::nanargmax(values),
                expected_max,
                "case={case} family={family}: nanargmax mismatch for {values:?}"
            );
        }

        let all_missing = [Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert_args(usize::MAX, "numeric_all_missing", &all_missing, None, None);
        let td_all_missing = [Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)];
        assert_args(
            usize::MAX - 1,
            "timedelta_all_missing",
            &td_all_missing,
            None,
            None,
        );
        let positive_int64_endpoint = [
            Scalar::Int64(i64::MAX - 1),
            Scalar::Null(NullKind::Null),
            Scalar::Int64(i64::MAX),
        ];
        assert_args(
            usize::MAX - 2,
            "int64_positive_endpoint_exact_order",
            &positive_int64_endpoint,
            Some(0),
            Some(2),
        );
        let negative_int64_endpoint = [
            Scalar::Int64(i64::MIN + 2),
            Scalar::Null(NullKind::NaN),
            Scalar::Int64(i64::MIN + 1),
        ];
        assert_args(
            usize::MAX - 3,
            "int64_negative_endpoint_exact_order",
            &negative_int64_endpoint,
            Some(2),
            Some(0),
        );

        let mut seed = 0xa126_5eed_ed9e_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 83 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 130));
            if len > 1 {
                numeric.push(Scalar::Int64(case as i64 - 130));
            }
            for _ in numeric.len()..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 9 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 211),
                    5 => Scalar::Float64(raw as f64 / 47.0),
                    6 => Scalar::Float64(0.0),
                    7 => Scalar::Float64(-0.0),
                    _ => Scalar::Float64(raw.signum() as f64 * f64::INFINITY),
                });
            }
            assert_args(
                case,
                "numeric",
                &numeric,
                expected_numeric(&numeric, false),
                expected_numeric(&numeric, true),
            );

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            if len > 1 {
                timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            }
            for _ in timedeltas.len()..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_args(
                case,
                "timedelta",
                &timedeltas,
                expected_timedelta(&timedeltas, false),
                expected_timedelta(&timedeltas, true),
            );
        }
    }

    #[test]
    fn nansem_matches_std_over_sqrt_n() {
        let values = vec![
            Scalar::Float64(2.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
            Scalar::Float64(7.0),
            Scalar::Float64(9.0),
        ];
        // numpy/scipy: std(ddof=1) = 2.138089935299395; sem = std/sqrt(8) = 0.7559
        let sem = super::nansem(&values, 1);
        assert!(matches!(sem, Scalar::Float64(_)));
        let Scalar::Float64(v) = sem else {
            return;
        };
        assert!((v - 0.7559289460184544).abs() < 1e-9);
    }

    #[test]
    fn nansem_grouped_is_sqrt_var_over_n_7hxqv() {
        // pandas 2.2.3: Series([1.0, 4.0]).groupby([0, 0]).sem() == 1.5 while
        // Series([1.0, 4.0]).sem() == 1.4999999999999998.
        let values = [
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(4.0),
        ];
        assert_eq!(super::nansem_grouped(&values, 1), Scalar::Float64(1.5));
        // NEGATIVE: Series.sem keeps std / sqrt(n).
        assert_eq!(
            super::nansem(&values, 1),
            Scalar::Float64(1.499_999_999_999_999_8)
        );
        assert!(super::nansem_grouped(&values[..1], 1).is_missing());
    }

    #[test]
    fn grouped_reducers_add_as_pandas_group_kernels_xhogl() {
        // pandas 2.2.3 groupby of ten 0.1: sum 1.0, mean 0.1, var 0.0 - a
        // plain fold gives 0.9999999999999999, 0.09999999999999999 and
        // 2.1e-34 (br-frankenpandas-xhogl).
        let tenths: Vec<Scalar> = (0..10).map(|_| Scalar::Float64(0.1)).collect();
        assert_eq!(super::nansum_grouped(&tenths), Scalar::Float64(1.0));
        assert_eq!(super::nanmean_grouped(&tenths), Scalar::Float64(0.1));
        assert_eq!(super::nanvar_grouped(&tenths, 1), Scalar::Float64(0.0));
        assert_eq!(super::nanstd_grouped(&tenths, 1), Scalar::Float64(0.0));
        // NEGATIVE: the Series reductions keep their plain fold.
        assert_eq!(
            super::nansum(&tenths),
            Scalar::Float64(0.999_999_999_999_999_9)
        );
        // An inf keeps the sum inf (the compensation would go NaN).
        let mut sum = super::KahanSum::default();
        for value in [1.0, f64::INFINITY, 2.0] {
            sum.add(value);
        }
        assert_eq!(sum.sum(), f64::INFINITY);
        // Missing values are skipped; too few for ddof is missing.
        let gapped = [
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(4.0),
        ];
        assert_eq!(super::nanmean_grouped(&gapped), Scalar::Float64(2.5));
        assert_eq!(super::nanvar_grouped(&gapped, 1), Scalar::Float64(4.5));
        assert!(super::nanvar_grouped(&gapped[..1], 1).is_missing());
        // Timedelta input keeps the exact integer paths.
        let spans = [Scalar::Timedelta64(1), Scalar::Timedelta64(2)];
        assert_eq!(super::nansum_grouped(&spans), super::nansum(&spans));
    }

    #[test]
    fn grouped_skew_is_pandas_online_group_skew_vjfq9() {
        // pandas 2.2.3 groupby skew of [1, 4, 8] is 0.42327316026800615 - a
        // two-pass form gives 0.4232731602680071 (br-frankenpandas-vjfq9).
        let group = [
            Scalar::Float64(1.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(4.0),
            Scalar::Float64(8.0),
        ];
        assert_eq!(
            super::nanskew_grouped(&group),
            Scalar::Float64(0.423_273_160_268_006_15)
        );
        // 2922 values: pandas raises (n - 1) ** 0.5 with libm pow, which is not
        // sqrt's answer for n - 1 = 2921 (sqrt gives -0.002284383734800802).
        let long: Vec<Scalar> = (0..2922_i32)
            .map(|i| Scalar::Float64(f64::from((i * 7919) % 1000) / 7.0))
            .collect();
        let glibc_pow = Scalar::Float64(-0.002_284_383_734_800_801_4);
        // That is pandas on glibc, the oracle's platform. pandas' Cython
        // `** 0.5` calls the platform's pow, as fp does, and Apple's libm
        // returns sqrt's answer for 2921 (CI 36847809394 macos-latest), so
        // another libm may give that one - never anything else
        // (br-frankenpandas-3bo1g).
        if cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert_eq!(super::nanskew_grouped(&long), glibc_pow);
        } else {
            let sqrt = Scalar::Float64(-0.002_284_383_734_800_802);
            assert!([glibc_pow, sqrt].contains(&super::nanskew_grouped(&long)));
        }
        // A constant group is 0; below 3 values missing; an inf poisons its
        // group (pandas skips only NaN), where dropping it would leave [1, 2, 5].
        let constant = [7.0; 3].map(Scalar::Float64);
        assert_eq!(super::nanskew_grouped(&constant), Scalar::Float64(0.0));
        assert!(super::nanskew_grouped(&group[..2]).is_missing());
        let with_inf = [1.0, f64::INFINITY, 2.0, 5.0].map(Scalar::Float64);
        assert!(super::nanskew_grouped(&with_inf).is_missing());
    }

    #[test]
    fn nansem_single_buffer_matches_former_numeric_bits_jgwg4() {
        fn former(values: &[Scalar], ddof: usize) -> Scalar {
            let nums = super::collect_finite(values);
            if nums.len() <= ddof {
                return Scalar::Null(NullKind::NaN);
            }
            match super::nanstd(values, ddof) {
                Scalar::Float64(std) => Scalar::Float64(std / (nums.len() as f64).sqrt()),
                other => other,
            }
        }

        fn assert_same_bits(values: &[Scalar], ddof: usize) {
            let expected = former(values, ddof);
            let actual = super::nansem(values, ddof);
            match (&expected, &actual) {
                (Scalar::Float64(expected), Scalar::Float64(actual)) => {
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "values={values:?} ddof={ddof}"
                    );
                }
                _ => assert!(
                    actual.semantic_eq(&expected),
                    "values={values:?} ddof={ddof}: expected {expected:?}, got {actual:?}"
                ),
            }
        }

        let mut generated = Vec::with_capacity(4_096);
        for idx in 0..4_096_i64 {
            generated.push(match idx % 257 {
                0 => Scalar::Null(NullKind::NaN),
                1 => Scalar::Float64(-0.0),
                2 => Scalar::Float64(0.0),
                _ if idx % 2 == 0 => Scalar::Int64(idx - 2_048),
                _ => Scalar::Float64((idx - 2_048) as f64 / 17.0),
            });
        }

        let cases = [
            Vec::new(),
            vec![Scalar::Int64(1)],
            vec![
                Scalar::Null(NullKind::Null),
                Scalar::Float64(f64::NAN),
                Scalar::Int64(i64::MIN),
                Scalar::Int64(i64::MAX),
                Scalar::Float64(-0.0),
                Scalar::Float64(0.0),
            ],
            generated,
        ];
        for values in &cases {
            for ddof in [0, 1, values.len(), values.len().saturating_add(1)] {
                assert_same_bits(values, ddof);
            }
        }
    }

    #[test]
    #[ignore = "foreground release A/B harness"]
    fn nansem_single_buffer_allocator_preconditioned_ab_jgwg4() {
        const ROWS: usize = 262_144;
        const BATCH: usize = 8;
        const BLOCKS: usize = 9;
        const PRECONDITION_CALLS: usize = 2;

        fn former(values: &[Scalar], ddof: usize) -> Scalar {
            let nums = super::collect_finite(values);
            if nums.len() <= ddof {
                return Scalar::Null(NullKind::NaN);
            }
            match super::nanstd(values, ddof) {
                Scalar::Float64(std) => Scalar::Float64(std / (nums.len() as f64).sqrt()),
                other => other,
            }
        }

        fn evaluate(values: &[Scalar], candidate: bool) -> Scalar {
            let values = std::hint::black_box(values);
            if candidate {
                super::nansem(values, 1)
            } else {
                former(values, 1)
            }
        }

        fn elapsed_ns(values: &[Scalar], candidate: bool) -> u128 {
            for _ in 0..PRECONDITION_CALLS {
                std::hint::black_box(evaluate(values, candidate));
            }
            let started = std::time::Instant::now();
            for _ in 0..BATCH {
                std::hint::black_box(evaluate(values, candidate));
            }
            started.elapsed().as_nanos()
        }

        fn median(mut samples: Vec<u128>) -> u128 {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        fn spread(a: u128, b: u128) -> f64 {
            a.abs_diff(b) as f64 / ((a + b) as f64 / 2.0)
        }

        let values = (0..ROWS)
            .map(|idx| {
                if idx % 257 == 0 {
                    Scalar::Null(NullKind::NaN)
                } else {
                    Scalar::Int64((idx % 8_191) as i64 - 4_095)
                }
            })
            .collect::<Vec<_>>();

        let expected_bits = match former(&values, 1) {
            Scalar::Float64(value) => Some(value.to_bits()),
            _ => None,
        };
        let actual_bits = match super::nansem(&values, 1) {
            Scalar::Float64(value) => Some(value.to_bits()),
            _ => None,
        };
        assert!(
            expected_bits.is_some(),
            "numeric nansem must return Float64"
        );
        assert_eq!(actual_bits, expected_bits, "A/B output bits");

        std::hint::black_box(evaluate(&values, false));
        std::hint::black_box(evaluate(&values, true));

        let body_started = std::time::Instant::now();
        let mut former_a = Vec::with_capacity(BLOCKS);
        let mut former_b = Vec::with_capacity(BLOCKS);
        let mut candidate_a = Vec::with_capacity(BLOCKS);
        let mut candidate_b = Vec::with_capacity(BLOCKS);
        for block in 0..BLOCKS {
            let order = if block % 2 == 0 {
                [(false, 0), (true, 0), (true, 1), (false, 1)]
            } else {
                [(true, 1), (false, 1), (false, 0), (true, 0)]
            };
            for (candidate, duplicate) in order {
                let elapsed = elapsed_ns(&values, candidate);
                match (candidate, duplicate) {
                    (false, 0) => former_a.push(elapsed),
                    (false, _) => former_b.push(elapsed),
                    (true, 0) => candidate_a.push(elapsed),
                    (true, _) => candidate_b.push(elapsed),
                }
            }
        }

        let former_a = median(former_a) / BATCH as u128;
        let former_b = median(former_b) / BATCH as u128;
        let candidate_a = median(candidate_a) / BATCH as u128;
        let candidate_b = median(candidate_b) / BATCH as u128;
        let former_mean = (former_a + former_b) as f64 / 2.0;
        let candidate_mean = (candidate_a + candidate_b) as f64 / 2.0;
        println!(
            "NANSEM_SINGLE_BUFFER_AB rows={ROWS} former_a_ns={former_a} former_b_ns={former_b} candidate_a_ns={candidate_a} candidate_b_ns={candidate_b} former_spread={:.6} candidate_spread={:.6} speedup={:.6} body_seconds={:.6}",
            spread(former_a, former_b),
            spread(candidate_a, candidate_b),
            former_mean / candidate_mean,
            body_started.elapsed().as_secs_f64()
        );
    }

    #[test]
    fn nansem_empty_returns_null() {
        assert!(super::nansem(&[], 1).is_missing());
        assert!(super::nansem(&[Scalar::Float64(1.0)], 1).is_missing());
    }

    #[test]
    fn nanptp_returns_max_minus_min() {
        let values = vec![
            Scalar::Float64(3.0),
            Scalar::Null(NullKind::NaN),
            Scalar::Float64(7.0),
            Scalar::Float64(1.0),
        ];
        assert_eq!(super::nanptp(&values), Scalar::Float64(6.0));
    }

    #[test]
    fn nanptp_empty_returns_null() {
        assert!(super::nanptp(&[]).is_missing());
        assert!(super::nanptp(&[Scalar::Null(NullKind::NaN)]).is_missing());
    }

    #[test]
    fn nanptp_timedelta64_preserves_dtype_u2g0r() {
        // Per br-frankenpandas-u2g0r: ptp on Timedelta64 returns Timedelta64.
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let values = vec![
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(5 * one_hour),
            Scalar::Timedelta64(2 * one_hour),
        ];
        assert_eq!(super::nanptp(&values), Scalar::Timedelta64(4 * one_hour));
    }

    #[test]
    fn nanptp_matches_numeric_and_timedelta_oracle_affjt() {
        // Differential vs independent max-min oracles
        // (br-frankenpandas-affjt). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3202034522624059733)
                .wrapping_add(4354685564936845319);
            *seed
        }

        fn expected_numeric(values: &[Scalar]) -> Scalar {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            let mut seen = false;
            for value in values {
                if value.is_missing() {
                    continue;
                }
                if let Ok(value) = value.to_f64() {
                    seen = true;
                    lo = lo.min(value);
                    hi = hi.max(value);
                }
            }
            if seen {
                Scalar::Float64(hi - lo)
            } else {
                Scalar::Null(NullKind::NaN)
            }
        }

        fn expected_timedelta(values: &[Scalar]) -> Scalar {
            let mut lo = i64::MAX;
            let mut hi = i64::MIN;
            let mut seen = false;
            for value in values {
                if let Scalar::Timedelta64(ns) = value
                    && !value.is_missing()
                {
                    seen = true;
                    lo = lo.min(*ns);
                    hi = hi.max(*ns);
                }
            }
            if seen {
                Scalar::Timedelta64(hi - lo)
            } else {
                Scalar::Null(NullKind::NaN)
            }
        }

        fn assert_ptp(case: usize, family: &str, values: &[Scalar], expected: Scalar) {
            let actual = super::nanptp(values);
            assert!(
                actual.semantic_eq(&expected),
                "case={case} family={family}: expected {expected:?}, got {actual:?} for {values:?}"
            );
        }

        assert_ptp(
            usize::MAX,
            "numeric_all_missing",
            &[Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)],
            Scalar::Null(NullKind::NaN),
        );
        assert_ptp(
            usize::MAX - 1,
            "timedelta_all_missing",
            &[Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)],
            Scalar::Null(NullKind::NaN),
        );
        let beyond_f64_exact_ns = 200 * Timedelta::NANOS_PER_DAY;
        assert_ptp(
            usize::MAX - 2,
            "timedelta_one_ns_range_beyond_f64_exactness",
            &[
                Scalar::Timedelta64(beyond_f64_exact_ns),
                Scalar::Timedelta64(beyond_f64_exact_ns - 1),
                Scalar::Timedelta64(Timedelta::NAT),
            ],
            Scalar::Timedelta64(1),
        );

        let mut seed = 0xa22f_17ed_57a7_15e5_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 83 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                numeric.push(match next(&mut seed) % 9 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw),
                    5 => Scalar::Float64(raw as f64 / 53.0),
                    6 => Scalar::Float64(0.0),
                    7 => Scalar::Float64(-0.0),
                    _ => Scalar::Float64(raw.signum() as f64 * f64::INFINITY),
                });
            }
            assert_ptp(case, "numeric", &numeric, expected_numeric(&numeric));

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 130));
            for _ in 1..len {
                let raw = (next(&mut seed) % 10_001) as i64 - 5_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_ptp(
                case,
                "timedelta",
                &timedeltas,
                expected_timedelta(&timedeltas),
            );
        }
    }

    #[test]
    fn nanargmax_nanargmin_timedelta64_compare_by_ns_ql1t5() {
        // Per br-frankenpandas-ql1t5: argmax/argmin on Timedelta64 compare
        // i64 ns directly instead of silently skipping via to_f64.
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let values = vec![
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(5 * one_hour),
            Scalar::Timedelta64(one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        assert_eq!(super::nanargmax(&values), Some(1));
        assert_eq!(super::nanargmin(&values), Some(2));
    }

    #[test]
    fn nanprod_timedelta64_returns_null_szq6a() {
        // Per br-frankenpandas-szq6a: pandas raises on Timedelta prod
        // (dimensionally undefined). We surface Null instead of the
        // misleading Float64(1.0) the old empty-iterator default emitted.
        let one_hour: i64 = 3_600 * 1_000_000_000;
        let values = vec![
            Scalar::Timedelta64(2 * one_hour),
            Scalar::Timedelta64(3 * one_hour),
        ];
        assert!(super::nanprod(&values).is_missing());
    }

    #[test]
    fn nanprod_matches_numeric_and_timedelta_oracle_9938h() {
        // Differential vs independent product oracles
        // (br-frankenpandas-9938h). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn expected_numeric(values: &[Scalar]) -> Scalar {
            let mut product = 1.0_f64;
            for value in values {
                if value.is_missing() {
                    continue;
                }
                if let Ok(value) = value.to_f64() {
                    product *= value;
                }
            }
            Scalar::Float64(product)
        }

        fn expected_timedelta(values: &[Scalar]) -> Scalar {
            if values
                .iter()
                .any(|value| matches!(value, Scalar::Timedelta64(_)) && !value.is_missing())
            {
                Scalar::Null(NullKind::NaN)
            } else {
                Scalar::Float64(1.0)
            }
        }

        fn assert_prod(case: usize, family: &str, values: &[Scalar], expected: Scalar) {
            let actual = super::nanprod(values);
            assert!(
                actual.semantic_eq(&expected),
                "case={case} family={family}: expected {expected:?}, got {actual:?} for {values:?}"
            );
        }

        let all_missing = [Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)];
        assert_prod(
            usize::MAX,
            "numeric_all_missing",
            &all_missing,
            Scalar::Float64(1.0),
        );

        let td_all_missing = [Scalar::Timedelta64(i64::MIN), Scalar::Null(NullKind::NaN)];
        assert_prod(
            usize::MAX - 1,
            "timedelta_all_missing",
            &td_all_missing,
            expected_timedelta(&td_all_missing),
        );

        let mut seed = 0x6e0d_9938_a11c_0de5_u64;
        for case in 0..280 {
            let len = (next(&mut seed) % 89 + 1) as usize;

            let mut numeric = Vec::with_capacity(len);
            numeric.push(Scalar::Int64((case % 17) as i64 - 8));
            for _ in 1..len {
                let raw = (next(&mut seed) % 2_001) as i64 - 1_000;
                numeric.push(match next(&mut seed) % 9 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Null(NullKind::NaN),
                    2 => Scalar::Float64(f64::NAN),
                    3 => Scalar::Bool(raw & 1 == 0),
                    4 => Scalar::Int64(raw % 19),
                    5 => Scalar::Float64(raw as f64 / 97.0),
                    6 => Scalar::Float64(0.0),
                    7 => Scalar::Float64(-0.0),
                    _ => Scalar::Float64(1.0),
                });
            }
            assert_prod(case, "numeric", &numeric, expected_numeric(&numeric));

            let mut timedeltas = Vec::with_capacity(len);
            timedeltas.push(Scalar::Timedelta64(case as i64 - 140));
            for _ in 1..len {
                let raw = (next(&mut seed) % 10_001) as i64 - 5_000;
                timedeltas.push(match next(&mut seed) % 7 {
                    0 => Scalar::Null(NullKind::Null),
                    1 => Scalar::Timedelta64(i64::MIN),
                    _ => Scalar::Timedelta64(raw),
                });
            }
            assert_prod(
                case,
                "timedelta",
                &timedeltas,
                expected_timedelta(&timedeltas),
            );
        }
    }

    #[test]
    fn nanskew_symmetric_distribution_near_zero() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Float64(2.0),
            Scalar::Float64(3.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
        ];
        // Perfectly symmetric -> skew = 0
        let skew = super::nanskew(&values);
        assert!(matches!(skew, Scalar::Float64(_)));
        let Scalar::Float64(v) = skew else {
            return;
        };
        assert!(v.abs() < 1e-9);
    }

    #[test]
    fn nanskew_too_few_values_returns_null() {
        assert!(super::nanskew(&[]).is_missing());
        assert!(super::nanskew(&[Scalar::Float64(1.0), Scalar::Float64(2.0)]).is_missing());
    }

    #[test]
    fn nankurt_symmetric_uniform_distribution() {
        let values = vec![
            Scalar::Float64(1.0),
            Scalar::Float64(2.0),
            Scalar::Float64(3.0),
            Scalar::Float64(4.0),
            Scalar::Float64(5.0),
        ];
        // pandas kurt([1,2,3,4,5]) = -1.2
        let kurt = super::nankurt(&values);
        assert!(matches!(kurt, Scalar::Float64(_)));
        let Scalar::Float64(v) = kurt else {
            return;
        };
        assert!((v + 1.2).abs() < 1e-9);
    }

    #[test]
    fn nankurt_too_few_values_returns_null() {
        let vals: Vec<Scalar> = (0..3).map(|i| Scalar::Float64(i as f64)).collect();
        assert!(super::nankurt(&vals).is_missing());
    }

    #[test]
    fn nanskew_constant_series_returns_zero() {
        let values = vec![
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
            Scalar::Float64(5.0),
        ];
        assert_eq!(super::nanskew(&values), Scalar::Float64(0.0));
        assert_eq!(
            super::nankurt(&[
                Scalar::Float64(5.0),
                Scalar::Float64(5.0),
                Scalar::Float64(5.0),
                Scalar::Float64(5.0),
            ]),
            Scalar::Float64(0.0)
        );
    }

    #[test]
    fn nanskew_nankurt_match_numeric_oracle_jr7zk() {
        // Differential vs independent bias-corrected moment oracles
        // (br-frankenpandas-jr7zk). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn samples(values: &[Scalar]) -> Vec<f64> {
            values
                .iter()
                .filter(|value| !value.is_missing())
                .filter_map(|value| value.to_f64().ok())
                .collect()
        }

        fn expected_skew(values: &[Scalar]) -> Scalar {
            let samples = samples(values);
            let n = samples.len() as f64;
            if n < 3.0 {
                return Scalar::Null(NullKind::NaN);
            }
            let mean = samples.iter().sum::<f64>() / n;
            let m2 = samples
                .iter()
                .map(|value| (value - mean).powi(2))
                .sum::<f64>();
            let m3 = samples
                .iter()
                .map(|value| (value - mean).powi(3))
                .sum::<f64>();
            let s2 = m2 / (n - 1.0);
            if s2 == 0.0 {
                return Scalar::Float64(0.0);
            }
            Scalar::Float64((n / ((n - 1.0) * (n - 2.0))) * (m3 / s2.powf(1.5)))
        }

        fn expected_kurt(values: &[Scalar]) -> Scalar {
            let samples = samples(values);
            let n = samples.len() as f64;
            if n < 4.0 {
                return Scalar::Null(NullKind::NaN);
            }
            let mean = samples.iter().sum::<f64>() / n;
            let m2 = samples
                .iter()
                .map(|value| (value - mean).powi(2))
                .sum::<f64>();
            let m4 = samples
                .iter()
                .map(|value| (value - mean).powi(4))
                .sum::<f64>();
            let s2 = m2 / (n - 1.0);
            if s2 == 0.0 {
                return Scalar::Float64(0.0);
            }
            let adj = (n * (n + 1.0)) / ((n - 1.0) * (n - 2.0) * (n - 3.0));
            let sub = (3.0 * (n - 1.0).powi(2)) / ((n - 2.0) * (n - 3.0));
            Scalar::Float64(adj * (m4 / (s2 * s2)) - sub)
        }

        fn assert_moments(case: usize, values: &[Scalar]) {
            let expected_skew = expected_skew(values);
            let expected_kurt = expected_kurt(values);
            let actual_skew = super::nanskew(values);
            let actual_kurt = super::nankurt(values);
            assert!(
                actual_skew.semantic_eq(&expected_skew),
                "case={case}: expected skew {expected_skew:?}, got {actual_skew:?} for {values:?}"
            );
            assert!(
                actual_kurt.semantic_eq(&expected_kurt),
                "case={case}: expected kurt {expected_kurt:?}, got {actual_kurt:?} for {values:?}"
            );
        }

        assert_moments(
            usize::MAX,
            &[Scalar::Null(NullKind::Null), Scalar::Float64(f64::NAN)],
        );
        assert_moments(
            usize::MAX - 1,
            &[
                Scalar::Float64(7.0),
                Scalar::Float64(7.0),
                Scalar::Float64(7.0),
                Scalar::Float64(7.0),
            ],
        );

        let mut seed = 0x5ce7_9a55_a11c_0de5_u64;
        for case in 0..260 {
            let len = (next(&mut seed) % 89 + 1) as usize;
            let mut values = Vec::with_capacity(len);
            if case % 11 == 0 {
                values.extend((0..len).map(|_| Scalar::Float64(3.0)));
            } else {
                values.push(Scalar::Float64(case as f64 / 19.0));
                for _ in 1..len {
                    let raw = (next(&mut seed) % 20_001) as i64 - 10_000;
                    values.push(match next(&mut seed) % 8 {
                        0 => Scalar::Null(NullKind::Null),
                        1 => Scalar::Null(NullKind::NaN),
                        2 => Scalar::Float64(f64::NAN),
                        3 => Scalar::Bool(raw & 1 == 0),
                        4 => Scalar::Int64(raw % 251),
                        5 => Scalar::Float64(raw as f64 / 83.0),
                        6 => Scalar::Float64(0.0),
                        _ => Scalar::Float64(-0.0),
                    });
                }
            }
            assert_moments(case, &values);
        }
    }

    // ── Interval tests (br-frankenpandas-j8k4) ──────────────────────────

    #[test]
    fn interval_default_closed_is_right() {
        assert_eq!(IntervalClosed::default(), IntervalClosed::Right);
    }

    #[test]
    fn interval_left_and_right_closed_helpers() {
        assert!(IntervalClosed::Left.left_closed());
        assert!(!IntervalClosed::Left.right_closed());
        assert!(!IntervalClosed::Right.left_closed());
        assert!(IntervalClosed::Right.right_closed());
        assert!(IntervalClosed::Both.left_closed());
        assert!(IntervalClosed::Both.right_closed());
        assert!(!IntervalClosed::Neither.left_closed());
        assert!(!IntervalClosed::Neither.right_closed());
    }

    #[test]
    fn interval_display_matches_pandas_notation() {
        assert_eq!(
            Interval::new(0.0, 5.0, IntervalClosed::Right).to_string(),
            "(0.0, 5.0]"
        );
        assert_eq!(
            Interval::new(0.0, 5.0, IntervalClosed::Left).to_string(),
            "[0.0, 5.0)"
        );
        assert_eq!(
            Interval::new(0.0, 5.0, IntervalClosed::Both).to_string(),
            "[0.0, 5.0]"
        );
        assert_eq!(
            Interval::new(0.0, 5.0, IntervalClosed::Neither).to_string(),
            "(0.0, 5.0)"
        );
        assert_eq!(
            Interval::new(2.5, 3.5, IntervalClosed::Right).to_string(),
            "(2.5, 3.5]"
        );
        assert_eq!(
            Interval::new(-1.0, 0.0, IntervalClosed::Right).to_string(),
            "(-1.0, 0.0]"
        );
        assert_eq!(
            Interval::new(1e20, 2e20, IntervalClosed::Right).to_string(),
            "(1e+20, 2e+20]"
        );
    }

    #[test]
    fn interval_length_and_mid() {
        let i = Interval::new(2.0, 10.0, IntervalClosed::Right);
        assert_eq!(i.length(), 8.0);
        assert_eq!(i.mid(), 6.0);
    }

    #[test]
    fn interval_contains_matches_closed_policy() {
        let right = Interval::new(0.0, 5.0, IntervalClosed::Right);
        assert!(!right.contains(0.0));
        assert!(right.contains(2.5));
        assert!(right.contains(5.0));

        let left = Interval::new(0.0, 5.0, IntervalClosed::Left);
        assert!(left.contains(0.0));
        assert!(left.contains(2.5));
        assert!(!left.contains(5.0));

        let both = Interval::new(0.0, 5.0, IntervalClosed::Both);
        assert!(both.contains(0.0));
        assert!(both.contains(5.0));

        let neither = Interval::new(0.0, 5.0, IntervalClosed::Neither);
        assert!(!neither.contains(0.0));
        assert!(!neither.contains(5.0));
        assert!(neither.contains(2.5));
    }

    #[test]
    fn interval_contains_nan_returns_false() {
        let i = Interval::new(0.0, 10.0, IntervalClosed::Both);
        assert!(!i.contains(f64::NAN));
    }

    #[test]
    fn interval_is_empty_matches_pandas() {
        // pd.Interval(3, 3, 'right').is_empty → True
        assert!(Interval::new(3.0, 3.0, IntervalClosed::Right).is_empty());
        assert!(Interval::new(3.0, 3.0, IntervalClosed::Left).is_empty());
        assert!(Interval::new(3.0, 3.0, IntervalClosed::Neither).is_empty());
        // pd.Interval(3, 3, 'both').is_empty → False (single point)
        assert!(!Interval::new(3.0, 3.0, IntervalClosed::Both).is_empty());
        // Non-degenerate intervals are never empty.
        assert!(!Interval::new(0.0, 5.0, IntervalClosed::Right).is_empty());
    }

    #[test]
    fn interval_overlaps_disjoint_returns_false() {
        let a = Interval::new(0.0, 1.0, IntervalClosed::Right);
        let b = Interval::new(2.0, 3.0, IntervalClosed::Right);
        assert!(!a.overlaps(&b));
        assert!(!b.overlaps(&a));
    }

    #[test]
    fn interval_overlaps_nested_returns_true() {
        let outer = Interval::new(0.0, 10.0, IntervalClosed::Right);
        let inner = Interval::new(3.0, 7.0, IntervalClosed::Right);
        assert!(outer.overlaps(&inner));
        assert!(inner.overlaps(&outer));
    }

    #[test]
    fn interval_overlaps_touching_respects_closed_policy() {
        // (0, 1] touching (1, 2] at point 1.
        let right_right = (
            Interval::new(0.0, 1.0, IntervalClosed::Right),
            Interval::new(1.0, 2.0, IntervalClosed::Right),
        );
        // right_right.0 is closed at 1; right_right.1 is open at 1 → no overlap.
        assert!(!right_right.0.overlaps(&right_right.1));

        // [0, 1] touching [1, 2] — both closed at 1 → overlap.
        let both_both = (
            Interval::new(0.0, 1.0, IntervalClosed::Both),
            Interval::new(1.0, 2.0, IntervalClosed::Both),
        );
        assert!(both_both.0.overlaps(&both_both.1));
    }

    #[test]
    fn interval_roundtrips_through_serde_json() {
        let i = Interval::new(1.5, 3.25, IntervalClosed::Both);
        let json = serde_json::to_string(&i).expect("serialize");
        let back: Interval = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(i, back);
    }

    #[test]
    fn interval_serde_default_closed_is_right_when_missing() {
        // JSON payloads that omit `closed` deserialize with the pandas default.
        let back: Interval =
            serde_json::from_str(r#"{"left":0.0,"right":5.0}"#).expect("deserialize");
        assert_eq!(back.closed, IntervalClosed::Right);
    }

    // ── Period tests (br-frankenpandas-epoj) ────────────────────────────

    #[test]
    fn period_freq_parses_canonical_aliases() {
        assert_eq!(PeriodFreq::parse("A"), Some(PeriodFreq::ANNUAL));
        assert_eq!(PeriodFreq::parse("Y"), Some(PeriodFreq::ANNUAL));
        assert_eq!(PeriodFreq::parse("Q"), Some(PeriodFreq::QUARTERLY));
        assert_eq!(PeriodFreq::parse("M"), Some(PeriodFreq::Monthly));
        assert_eq!(PeriodFreq::parse("W"), Some(PeriodFreq::WEEKLY));
        assert_eq!(PeriodFreq::parse("D"), Some(PeriodFreq::Daily));
        assert_eq!(PeriodFreq::parse("B"), Some(PeriodFreq::Business));
        assert_eq!(PeriodFreq::parse("H"), Some(PeriodFreq::Hourly));
        assert_eq!(PeriodFreq::parse("T"), Some(PeriodFreq::Minutely));
        assert_eq!(PeriodFreq::parse("min"), Some(PeriodFreq::Minutely));
        assert_eq!(PeriodFreq::parse("S"), Some(PeriodFreq::Secondly));
    }

    #[test]
    fn period_freq_parse_is_case_insensitive() {
        assert_eq!(PeriodFreq::parse("quarterly"), Some(PeriodFreq::QUARTERLY));
        assert_eq!(PeriodFreq::parse("MONTHLY"), Some(PeriodFreq::Monthly));
    }

    #[test]
    fn period_freq_rejects_unknown_aliases() {
        assert_eq!(PeriodFreq::parse("nanosec"), None);
        assert_eq!(PeriodFreq::parse(""), None);
        assert_eq!(PeriodFreq::parse("xyz"), None);
    }

    #[test]
    fn period_freq_alias_roundtrip() {
        for freq in [
            PeriodFreq::ANNUAL,
            PeriodFreq::QUARTERLY,
            PeriodFreq::Monthly,
            PeriodFreq::WEEKLY,
            PeriodFreq::Daily,
            PeriodFreq::Business,
            PeriodFreq::Hourly,
            PeriodFreq::Minutely,
            PeriodFreq::Secondly,
            PeriodFreq::Milliseconds,
            PeriodFreq::Microseconds,
            PeriodFreq::Nanoseconds,
        ] {
            assert_eq!(PeriodFreq::parse(&freq.alias()), Some(freq));
        }
    }

    /// Anchored aliases parse to their anchor and print back; the shifts move
    /// a month count / week start onto the fiscal calendar; a W-MON label
    /// spans Tuesday..Monday (live pandas 2.2.3: Period('2024-03-01', 'W-MON')
    /// is '2024-02-27/2024-03-04', ordinal 2827; br-frankenpandas-39h5n).
    #[test]
    fn anchored_period_freqs_parse_print_and_shift_39h5n() {
        for month in 1..=12_u8 {
            for freq in [PeriodFreq::Annual(month), PeriodFreq::Quarterly(month)] {
                assert_eq!(PeriodFreq::parse(&freq.alias()), Some(freq));
            }
        }
        for day in 0..7_u8 {
            assert_eq!(
                PeriodFreq::parse(&PeriodFreq::Weekly(day).alias()),
                Some(PeriodFreq::Weekly(day))
            );
        }
        assert_eq!(PeriodFreq::parse("Y-JUN"), Some(PeriodFreq::Annual(6)));
        assert_eq!(PeriodFreq::parse("A-JUN"), Some(PeriodFreq::Annual(6)));
        assert_eq!(PeriodFreq::parse("q-jan"), Some(PeriodFreq::Quarterly(1)));
        assert_eq!(PeriodFreq::parse("W-MON"), Some(PeriodFreq::Weekly(0)));
        assert_eq!(PeriodFreq::parse("Q-DEC"), Some(PeriodFreq::QUARTERLY));
        // NEGATIVE: not an anchor, or not an anchorable frequency.
        assert_eq!(PeriodFreq::parse("Q-XYZ"), None);
        assert_eq!(PeriodFreq::parse("M-JAN"), None);
        assert_eq!(PeriodFreq::parse("W-JAN"), None);
        assert_eq!(PeriodFreq::Annual(6).fiscal_month_shift(), 6);
        assert_eq!(PeriodFreq::Quarterly(1).fiscal_month_shift(), 11);
        assert_eq!(PeriodFreq::QUARTERLY.fiscal_month_shift(), 0);
        assert_eq!(PeriodFreq::Weekly(0).week_start_shift(), 1);
        assert_eq!(PeriodFreq::WEEKLY.week_start_shift(), 0);
        assert_eq!(
            Period::new(2827, PeriodFreq::Weekly(0)).to_string(),
            "2024-02-27/2024-03-04"
        );
        assert_eq!(
            Period::new(2826, PeriodFreq::Weekly(5)).to_string(),
            "2024-02-25/2024-03-02"
        );
        assert_eq!(
            Period::new(220, PeriodFreq::Quarterly(1)).to_string(),
            "2025Q1"
        );
    }

    /// The three sub-second frequencies pandas' `to_period` accepts and this
    /// crate used to reject. Transcribed from live pandas 2.2.3 on
    /// `Timestamp('2024-03-15 10:30:45.123456789')`.
    #[test]
    fn period_freq_subsecond_units_match_pandas() {
        // Aliases and resolution words.
        assert_eq!(PeriodFreq::Milliseconds.alias(), "ms");
        assert_eq!(PeriodFreq::Microseconds.alias(), "us");
        assert_eq!(PeriodFreq::Nanoseconds.alias(), "ns");
        assert_eq!(PeriodFreq::Milliseconds.resolution(), Some("millisecond"));
        assert_eq!(PeriodFreq::Microseconds.resolution(), Some("microsecond"));
        assert_eq!(PeriodFreq::Nanoseconds.resolution(), Some("nanosecond"));

        // ⚠️ THE ONE CASE-SENSITIVE ALIAS. pandas reads bare "MS" as month start
        // and refuses it here, while every other casing of "ms" is milliseconds.
        assert_eq!(PeriodFreq::parse("ms"), Some(PeriodFreq::Milliseconds));
        assert_eq!(PeriodFreq::parse("Ms"), Some(PeriodFreq::Milliseconds));
        assert_eq!(PeriodFreq::parse("mS"), Some(PeriodFreq::Milliseconds));
        assert_eq!(PeriodFreq::parse("MS"), None);
        // us/ns are case-insensitive in pandas, so both casings resolve.
        assert_eq!(PeriodFreq::parse("us"), Some(PeriodFreq::Microseconds));
        assert_eq!(PeriodFreq::parse("US"), Some(PeriodFreq::Microseconds));
        assert_eq!(PeriodFreq::parse("ns"), Some(PeriodFreq::Nanoseconds));
        assert_eq!(PeriodFreq::parse("NS"), Some(PeriodFreq::Nanoseconds));

        // Ordinals are unit counts since the epoch; labels pad the fraction to
        // the full width of the frequency and never trim trailing zeros.
        assert_eq!(
            Period::new(1_710_498_645_123, PeriodFreq::Milliseconds).calendar_string(),
            "2024-03-15 10:30:45.123"
        );
        assert_eq!(
            Period::new(1_710_498_645_123_456, PeriodFreq::Microseconds).calendar_string(),
            "2024-03-15 10:30:45.123456"
        );
        assert_eq!(
            Period::new(1_710_498_645_123_456_789, PeriodFreq::Nanoseconds).calendar_string(),
            "2024-03-15 10:30:45.123456789"
        );

        // A whole-second instant still shows its zero fraction, and the
        // pre-epoch ordinals are the FLOOR, not a truncation toward zero:
        // Timestamp('1969-12-31 23:59:59.999') at 'ms' has ordinal -1.
        assert_eq!(
            Period::new(0, PeriodFreq::Milliseconds).calendar_string(),
            "1970-01-01 00:00:00.000"
        );
        assert_eq!(
            Period::new(-1, PeriodFreq::Milliseconds).calendar_string(),
            "1969-12-31 23:59:59.999"
        );
        assert_eq!(
            Period::new(-1_000, PeriodFreq::Microseconds).calendar_string(),
            "1969-12-31 23:59:59.999000"
        );
        assert_eq!(
            Period::new(-999_999, PeriodFreq::Nanoseconds).calendar_string(),
            "1969-12-31 23:59:59.999000001"
        );
    }

    #[test]
    fn period_freq_anchored_aliases_are_pandas_canonical_h2wiv() {
        assert_eq!(PeriodFreq::ANNUAL.alias(), "Y-DEC");
        assert_eq!(PeriodFreq::QUARTERLY.alias(), "Q-DEC");
        assert_eq!(PeriodFreq::WEEKLY.alias(), "W-SUN");

        assert_eq!(PeriodFreq::parse("A"), Some(PeriodFreq::ANNUAL));
        assert_eq!(PeriodFreq::parse("Y"), Some(PeriodFreq::ANNUAL));
        assert_eq!(PeriodFreq::parse("Y-DEC"), Some(PeriodFreq::ANNUAL));
        assert_eq!(PeriodFreq::parse("Q"), Some(PeriodFreq::QUARTERLY));
        assert_eq!(PeriodFreq::parse("Q-DEC"), Some(PeriodFreq::QUARTERLY));
        assert_eq!(PeriodFreq::parse("W"), Some(PeriodFreq::WEEKLY));
        assert_eq!(PeriodFreq::parse("W-SUN"), Some(PeriodFreq::WEEKLY));
    }

    #[test]
    fn period_freq_intraday_aliases_are_pandas_canonical_8kfdo() {
        assert_eq!(PeriodFreq::Hourly.alias(), "h");
        assert_eq!(PeriodFreq::Minutely.alias(), "min");
        assert_eq!(PeriodFreq::Secondly.alias(), "s");

        assert_eq!(PeriodFreq::parse("H"), Some(PeriodFreq::Hourly));
        assert_eq!(PeriodFreq::parse("T"), Some(PeriodFreq::Minutely));
        assert_eq!(PeriodFreq::parse("S"), Some(PeriodFreq::Secondly));
    }

    /// The resolution table is the COMPONENT WORD, never the frequency alias.
    /// Transcribed from live pandas 2.2.3: `pd.PeriodIndex([ts], freq=f).resolution`
    /// for each f, with W and B raising AttributeError.
    #[test]
    fn period_freq_resolution_is_the_component_word_not_the_alias() {
        assert_eq!(PeriodFreq::ANNUAL.resolution(), Some("year"));
        assert_eq!(PeriodFreq::QUARTERLY.resolution(), Some("quarter"));
        assert_eq!(PeriodFreq::Monthly.resolution(), Some("month"));
        assert_eq!(PeriodFreq::Daily.resolution(), Some("day"));
        assert_eq!(PeriodFreq::Hourly.resolution(), Some("hour"));
        assert_eq!(PeriodFreq::Minutely.resolution(), Some("minute"));
        assert_eq!(PeriodFreq::Secondly.resolution(), Some("second"));

        // pandas raises AttributeError for these two rather than answering.
        assert_eq!(PeriodFreq::WEEKLY.resolution(), None);
        assert_eq!(PeriodFreq::Business.resolution(), None);

        // The bug this replaces was the alias table copied into the resolution
        // slot, so pin the two apart: no frequency may report the same string
        // for both. (Every pandas alias is short and lowercase-ish; every
        // resolution word is a full English noun -- they never coincide.)
        for freq in [
            PeriodFreq::ANNUAL,
            PeriodFreq::QUARTERLY,
            PeriodFreq::Monthly,
            PeriodFreq::WEEKLY,
            PeriodFreq::Daily,
            PeriodFreq::Business,
            PeriodFreq::Hourly,
            PeriodFreq::Minutely,
            PeriodFreq::Secondly,
        ] {
            assert_ne!(
                Some(freq.alias().as_str()),
                freq.resolution(),
                "{freq:?} reports its alias as its resolution again"
            );
        }
    }

    #[test]
    fn period_scalar_accessors_match_pandas_star8() {
        let period = Period::new(600, PeriodFreq::Monthly);

        assert_eq!(period.ordinal(), 600);
        assert_eq!(period.freq(), PeriodFreq::Monthly);
        assert_eq!(period.freqstr(), "M");
    }

    #[test]
    fn period_multiplied_frequencies_parse_and_roundtrip_tus8r() {
        for (alias, canonical, base, multiplier) in [
            ("2D", "2D", PeriodFreq::Daily, 2),
            ("+3H", "3h", PeriodFreq::Hourly, 3),
            ("15min", "15min", PeriodFreq::Minutely, 15),
            ("2W-FRI", "2W-FRI", PeriodFreq::Weekly(4), 2),
            ("2M", "2M", PeriodFreq::Monthly, 2),
            ("2Q-JAN", "2Q-JAN", PeriodFreq::Quarterly(1), 2),
            ("2Y-JUN", "2Y-JUN", PeriodFreq::Annual(6), 2),
            ("2B", "2B", PeriodFreq::Business, 2),
            ("2ms", "2ms", PeriodFreq::Milliseconds, 2),
            ("3us", "3us", PeriodFreq::Microseconds, 3),
            ("4ns", "4ns", PeriodFreq::Nanoseconds, 4),
        ] {
            let freq = PeriodFreq::parse(alias).expect("valid multiplied frequency");
            assert_eq!(freq.base(), base, "{alias}");
            assert_eq!(freq.multiplier(), multiplier, "{alias}");
            assert_eq!(freq.alias(), canonical, "{alias}");
            assert_eq!(PeriodFreq::parse(&freq.alias()), Some(freq));
            assert_eq!(freq.resolution(), None);
            let encoded = serde_json::to_string(&freq).expect("serializable frequency");
            assert_eq!(serde_json::from_str::<PeriodFreq>(&encoded).unwrap(), freq);
        }
        assert_eq!(PeriodFreq::parse("1D"), Some(PeriodFreq::Daily));
        for invalid in ["0D", "-1D", "2MS", "2 3D", "2", "9223372036854775808D"] {
            assert_eq!(PeriodFreq::parse(invalid), None, "{invalid}");
        }
        assert!(
            serde_json::from_str::<PeriodFreq>(r#"{"MULTIPLE":{"unit":"DAILY","count":0}}"#,)
                .is_err()
        );
    }

    /// Expected boundaries and labels measured against pandas 2.2.3 at
    /// Timestamp('2024-02-28 13:47:59.123456789'). The ordinal stays in base
    /// units, the label names the first base period, and the end spans n.
    #[test]
    fn period_multiplied_boundaries_and_labels_match_pandas_tus8r() {
        let nanos = 1_709_128_079_123_456_789;
        for (alias, ordinal, label, start, end) in [
            (
                "2D",
                19_781,
                "2024-02-28",
                1_709_078_400_000_000_000,
                1_709_251_199_999_999_999,
            ),
            (
                "3h",
                474_757,
                "2024-02-28 13:00",
                1_709_125_200_000_000_000,
                1_709_135_999_999_999_999,
            ),
            (
                "15min",
                28_485_467,
                "2024-02-28 13:47",
                1_709_128_020_000_000_000,
                1_709_128_919_999_999_999,
            ),
            (
                "2W-FRI",
                2_826,
                "2024-02-24/2024-03-01",
                1_708_732_800_000_000_000,
                1_709_942_399_999_999_999,
            ),
            (
                "2M",
                649,
                "2024-02",
                1_706_745_600_000_000_000,
                1_711_929_599_999_999_999,
            ),
            (
                "2Q-JAN",
                220,
                "2025Q1",
                1_706_745_600_000_000_000,
                1_722_470_399_999_999_999,
            ),
            (
                "2Y-JUN",
                54,
                "2024",
                1_688_169_600_000_000_000,
                1_751_327_999_999_999_999,
            ),
            (
                "2B",
                14_129,
                "2024-02-28",
                1_709_078_400_000_000_000,
                1_709_251_199_999_999_999,
            ),
            (
                "2ms",
                1_709_128_079_123,
                "2024-02-28 13:47:59.123",
                1_709_128_079_123_000_000,
                1_709_128_079_124_999_999,
            ),
            (
                "3us",
                1_709_128_079_123_456,
                "2024-02-28 13:47:59.123456",
                1_709_128_079_123_456_000,
                1_709_128_079_123_458_999,
            ),
            (
                "4ns",
                nanos,
                "2024-02-28 13:47:59.123456789",
                nanos,
                nanos + 3,
            ),
        ] {
            let freq = PeriodFreq::parse(alias).expect("valid multiplied frequency");
            let period = Period::from_timestamp_nanos(nanos, freq).expect("in-range timestamp");
            assert_eq!(period.ordinal, ordinal, "{alias}");
            assert_eq!(period.to_string(), label, "{alias}");
            assert_eq!(period.start_nanos(), Some(start), "{alias}");
            assert_eq!(period.end_nanos(), Some(end), "{alias}");
            assert_eq!(period.shift(1).ordinal, ordinal + freq.multiplier());
            assert_eq!(period.shift(-1).ordinal, ordinal - freq.multiplier());
            assert_eq!(period.shift(1).diff(&period), Some(freq.multiplier()));
            assert_eq!(
                period.asfreq(alias).unwrap().ordinal,
                ordinal + freq.multiplier() - 1
            );
            assert_eq!(period.asfreq_with_how(alias, "start").unwrap(), period);
        }

        // Business spans exclude weekends, while calendar fields still
        // describe the first base day or month of a multi-period span.
        let business = Period::new(14_091, PeriodFreq::parse("2B").unwrap());
        assert_eq!(business.end_nanos(), Some(1_704_758_399_999_999_999));
        assert_eq!(business.shift(1).to_string(), "2024-01-09");
        let month = Period::new(649, PeriodFreq::parse("2M").unwrap());
        assert_eq!(
            (month.year(), month.month(), month.day()),
            (Some(2024), Some(2), Some(29))
        );
        let quarter = Period::new(220, PeriodFreq::parse("2Q-JAN").unwrap());
        assert_eq!(
            (quarter.year(), quarter.quarter(), quarter.qyear()),
            (Some(2024), Some(1), Some(2025))
        );
    }

    #[test]
    fn period_multiplied_ranges_keep_negative_ordinals_and_nat_tus8r() {
        let freq = PeriodFreq::parse("3h").unwrap();
        let before_epoch = Period::from_timestamp_nanos(-1, freq).unwrap();
        assert_eq!(before_epoch.ordinal, -1);
        assert_eq!(before_epoch.start_nanos(), Some(-3_600_000_000_000));
        assert_eq!(before_epoch.end_nanos(), Some(7_199_999_999_999));
        assert_eq!(
            super::period_range(before_epoch, 3)
                .iter()
                .map(|period| period.ordinal)
                .collect::<Vec<_>>(),
            vec![-1, 2, 5],
        );
        assert!(super::period_range(before_epoch, 0).is_empty());
        let nat = Period::new(i64::MIN, freq);
        assert!(nat.shift(1).is_nat());
        assert!(nat.asfreq("2D").unwrap().is_nat());
        assert_eq!(nat.end_nanos(), None);
        assert_eq!(Period::new(i64::MAX, freq).end_nanos(), None);
        assert_eq!(Period::new(-100, freq).shift(i64::MAX).ordinal, i64::MAX);
    }

    #[test]
    fn period_parse_common_pandas_ordinals_avm08() {
        assert_eq!(
            Period::parse("2024").unwrap(),
            Period::new(54, PeriodFreq::ANNUAL)
        );
        assert_eq!(
            Period::parse("2024Q1").unwrap(),
            Period::new(216, PeriodFreq::QUARTERLY)
        );
        assert_eq!(
            Period::parse("2024-01").unwrap(),
            Period::new(648, PeriodFreq::Monthly)
        );
        assert_eq!(
            Period::parse("2024-01-15").unwrap(),
            Period::new(19_737, PeriodFreq::Daily)
        );
        assert!(Period::parse("216").is_err());
    }

    #[test]
    fn period_shift_advances_ordinal() {
        let q1 = Period::new(216, PeriodFreq::QUARTERLY);
        let q2 = q1.shift(1);
        assert_eq!(q2.ordinal, 217);
        assert_eq!(q2.freq, PeriodFreq::QUARTERLY);
        let q0 = q1.shift(-1);
        assert_eq!(q0.ordinal, 215);
    }

    #[test]
    fn period_shift_saturates_on_overflow() {
        let p = Period::new(i64::MAX - 2, PeriodFreq::Daily);
        assert_eq!(p.shift(100).ordinal, i64::MAX);
        let p = Period::new(i64::MIN + 2, PeriodFreq::Daily);
        assert_eq!(p.shift(-100).ordinal, i64::MIN);
    }

    #[test]
    fn period_diff_returns_period_count() {
        let a = Period::new(216, PeriodFreq::QUARTERLY);
        let b = Period::new(220, PeriodFreq::QUARTERLY);
        assert_eq!(b.diff(&a), Some(4));
        assert_eq!(a.diff(&b), Some(-4));
    }

    #[test]
    fn period_diff_rejects_mismatched_freq() {
        let monthly = Period::new(100, PeriodFreq::Monthly);
        let quarterly = Period::new(100, PeriodFreq::QUARTERLY);
        assert_eq!(monthly.diff(&quarterly), None);
        assert_eq!(quarterly.diff(&monthly), None);
    }

    #[test]
    fn period_cmp_same_freq_respects_ordinal_order() {
        use std::cmp::Ordering;
        let a = Period::new(10, PeriodFreq::Monthly);
        let b = Period::new(20, PeriodFreq::Monthly);
        assert_eq!(a.cmp_same_freq(&b), Some(Ordering::Less));
        assert_eq!(b.cmp_same_freq(&a), Some(Ordering::Greater));
        assert_eq!(a.cmp_same_freq(&a), Some(Ordering::Equal));
    }

    #[test]
    fn period_cmp_cross_freq_returns_none() {
        let m = Period::new(1, PeriodFreq::Monthly);
        let q = Period::new(1, PeriodFreq::QUARTERLY);
        assert_eq!(m.cmp_same_freq(&q), None);
    }

    #[test]
    fn period_arithmetic_matches_seeded_oracles_bac28() {
        use std::cmp::Ordering;

        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn freq_for(raw: u64) -> PeriodFreq {
            // All TWELVE frequencies. This stopped at nine, so no property
            // test here ever generated a sub-second period.
            match raw % 12 {
                0 => PeriodFreq::ANNUAL,
                1 => PeriodFreq::QUARTERLY,
                2 => PeriodFreq::Monthly,
                3 => PeriodFreq::WEEKLY,
                4 => PeriodFreq::Daily,
                5 => PeriodFreq::Business,
                6 => PeriodFreq::Hourly,
                7 => PeriodFreq::Minutely,
                8 => PeriodFreq::Secondly,
                9 => PeriodFreq::Milliseconds,
                10 => PeriodFreq::Microseconds,
                _ => PeriodFreq::Nanoseconds,
            }
        }

        fn different_freq(freq: PeriodFreq) -> PeriodFreq {
            match freq {
                PeriodFreq::Annual(_) => PeriodFreq::QUARTERLY,
                PeriodFreq::Quarterly(_) => PeriodFreq::Monthly,
                PeriodFreq::Monthly => PeriodFreq::WEEKLY,
                PeriodFreq::Weekly(_) => PeriodFreq::Daily,
                PeriodFreq::Daily => PeriodFreq::Business,
                PeriodFreq::Business => PeriodFreq::Hourly,
                PeriodFreq::Hourly => PeriodFreq::Minutely,
                PeriodFreq::Minutely => PeriodFreq::Secondly,
                // The cycle closes through the sub-second units, so every
                // frequency still maps to a DIFFERENT one — the only property
                // this helper owes its callers.
                PeriodFreq::Secondly => PeriodFreq::Milliseconds,
                PeriodFreq::Milliseconds => PeriodFreq::Microseconds,
                PeriodFreq::Microseconds => PeriodFreq::Nanoseconds,
                PeriodFreq::Nanoseconds => PeriodFreq::ANNUAL,
                PeriodFreq::Multiple(_) => freq.base(),
            }
        }

        fn assert_period_case(
            case: usize,
            freq: PeriodFreq,
            ordinal: i64,
            shift_by: i64,
            other_ordinal: i64,
        ) {
            let period = Period::new(ordinal, freq);
            let shifted = period.shift(shift_by);
            assert_eq!(
                shifted.ordinal,
                ordinal.saturating_add(shift_by),
                "case {case}: shift ordinal"
            );
            assert_eq!(shifted.freq, freq, "case {case}: shift freq");

            let same_freq_other = Period::new(other_ordinal, freq);
            assert_eq!(
                period.diff(&same_freq_other),
                Some(ordinal.saturating_sub(other_ordinal)),
                "case {case}: same-freq diff"
            );
            assert_eq!(
                period.cmp_same_freq(&same_freq_other),
                Some(ordinal.cmp(&other_ordinal)),
                "case {case}: same-freq cmp"
            );

            let cross_freq_other = Period::new(other_ordinal, different_freq(freq));
            assert_eq!(
                period.diff(&cross_freq_other),
                None,
                "case {case}: cross-freq diff"
            );
            assert_eq!(
                period.cmp_same_freq(&cross_freq_other),
                None,
                "case {case}: cross-freq cmp"
            );
        }

        assert_period_case(usize::MAX, PeriodFreq::Daily, i64::MAX - 2, 10, i64::MIN);
        assert_period_case(
            usize::MAX - 1,
            PeriodFreq::Daily,
            i64::MIN + 2,
            -10,
            i64::MAX,
        );
        assert_eq!(
            Period::new(10, PeriodFreq::Monthly)
                .cmp_same_freq(&Period::new(10, PeriodFreq::Monthly)),
            Some(Ordering::Equal)
        );

        let mut seed = 0xbac2_8d1f_0d1c_5eed_u64;
        for case in 0..260 {
            let freq = freq_for(next(&mut seed));
            let ordinal = match case % 53 {
                0 => i64::MAX - (next(&mut seed) % 8) as i64,
                1 => i64::MIN + (next(&mut seed) % 8) as i64,
                _ => (next(&mut seed) % 200_001) as i64 - 100_000,
            };
            let shift_by = match case % 47 {
                0 => 512,
                1 => -512,
                _ => (next(&mut seed) % 4097) as i64 - 2048,
            };
            let other_ordinal = match case % 41 {
                0 => i64::MAX,
                1 => i64::MIN,
                _ => (next(&mut seed) % 200_001) as i64 - 100_000,
            };
            assert_period_case(case, freq, ordinal, shift_by, other_ordinal);
        }
    }

    #[test]
    fn period_display_is_pandas_calendar_string() {
        // Ordinal 216 on the quarterly axis (1970Q1 == 0) is 1970 + 54y = 2024Q1.
        assert_eq!(
            Period::new(216, PeriodFreq::QUARTERLY).to_string(),
            "2024Q1"
        );
        // 1970 + 54 == 2024 on the annual axis.
        assert_eq!(Period::new(54, PeriodFreq::ANNUAL).to_string(), "2024");
        // 1970-01 == 0 -> 2024-03 is 54*12 + 2 == 650 months.
        assert_eq!(Period::new(650, PeriodFreq::Monthly).to_string(), "2024-03");
        // Day 0 == 1970-01-01; 2024-01-15.
        assert_eq!(
            Period::new(fp_days("2024-01-15"), PeriodFreq::Daily).to_string(),
            "2024-01-15"
        );
        assert_eq!(
            Scalar::Period(Period::new(i64::MIN, PeriodFreq::Daily)).to_string(),
            "NaT"
        );
    }

    /// The two frequencies whose ordinal is NOT a day count. Both rendered
    /// through `civil_from_days` and came out decades wrong; the test above
    /// covered Y/Q/M/D and never touched either, which is how it survived.
    ///
    /// Every string is `str(pd.Period(ordinal=..., freq=...))` on live pandas
    /// 2.2.3, and FrankenPandas' own ordinals were confirmed to agree with
    /// pandas' at each sampled date before these were taken.
    #[test]
    fn weekly_and_business_periods_do_not_index_days() {
        // ⚠️ WEEKLY IS A RANGE, not a date: the ordinal counts WEEKS from the
        // Monday 1969-12-22, and pandas prints the seven days it spans.
        // Ordinal 2829 is the week of 2024-03-15 and used to render
        // "1977-09-30" — the result of reading a week count as a day count.
        for (ordinal, want) in [
            (0_i64, "1969-12-22/1969-12-28"),
            (1, "1969-12-29/1970-01-04"),
            (2829, "2024-03-11/2024-03-17"),
            (1540, "1999-06-28/1999-07-04"),
            (15237, "2261-12-30/2262-01-05"),
            // Pre-epoch, where Euclidean division matters.
            (-1, "1969-12-15/1969-12-21"),
            (-2829, "1915-10-04/1915-10-10"),
        ] {
            assert_eq!(
                Period::new(ordinal, PeriodFreq::WEEKLY).to_string(),
                want,
                "weekly ordinal {ordinal}"
            );
        }

        // ⚠️ BUSINESS COUNTS BUSINESS DAYS — five per week — so consecutive
        // ordinals skip the weekend. Ordinal 14141 is 2024-03-15 and used to
        // render "2008-09-19".
        for (ordinal, want) in [
            (0_i64, "1970-01-01"), // a Thursday: the epoch anchors the cycle
            (1, "1970-01-02"),     // Friday
            (2, "1970-01-05"),     // Monday — the weekend is SKIPPED
            (3, "1970-01-06"),
            (4, "1970-01-07"),
            (5, "1970-01-08"),
            (14141, "2024-03-15"),
            (76179, "2262-01-01"),
            // A Sunday input rolls FORWARD when the ordinal is taken, so 7697
            // is the Monday 1999-07-05 rather than 1999-07-04.
            (7697, "1999-07-05"),
            (-1, "1969-12-31"),
            (-5, "1969-12-25"),
            (-6, "1969-12-24"),
        ] {
            assert_eq!(
                Period::new(ordinal, PeriodFreq::Business).to_string(),
                want,
                "business ordinal {ordinal}"
            );
        }

        // Five business ordinals per seven calendar days, checked as a property
        // rather than as a table: the same arithmetic the forward map in
        // fp-index uses, read backwards.
        for ordinal in -400_i64..400 {
            let rendered = Period::new(ordinal, PeriodFreq::Business).to_string();
            let later = Period::new(ordinal + 5, PeriodFreq::Business).to_string();
            assert_ne!(rendered, later, "business ordinals must not repeat");
        }

        assert_eq!(Period::new(i64::MIN, PeriodFreq::WEEKLY).to_string(), "NaT");
        assert_eq!(
            Period::new(i64::MIN, PeriodFreq::Business).to_string(),
            "NaT"
        );
    }

    fn period_display_former_profile(period: &Period) -> String {
        let calendar = period.calendar_string();
        let mut rendered = String::new();
        rendered.push_str(&calendar);
        rendered
    }

    fn measure_period_renderer(periods: &[Period], render: impl Fn(&Period) -> String) -> u128 {
        use std::{hint::black_box, time::Instant};

        let started = Instant::now();
        let mut checksum = 0usize;
        for period in periods {
            let rendered = render(black_box(period));
            checksum = checksum.wrapping_add(rendered.len());
            drop(black_box(rendered));
        }
        black_box(checksum);
        started.elapsed().as_nanos()
    }

    #[test]
    #[ignore = "release-only attribution probe for br-frankenpandas-6pqra"]
    fn profile_period_display_direct_sink_ab_6pqra() {
        const FREQUENCIES: [PeriodFreq; 9] = [
            PeriodFreq::ANNUAL,
            PeriodFreq::QUARTERLY,
            PeriodFreq::Monthly,
            PeriodFreq::WEEKLY,
            PeriodFreq::Daily,
            PeriodFreq::Business,
            PeriodFreq::Hourly,
            PeriodFreq::Minutely,
            PeriodFreq::Secondly,
        ];
        const SAMPLES: usize = 10;

        let periods = (0..65_536)
            .map(|index| {
                let ordinal = if index % 4093 == 0 {
                    i64::MIN
                } else {
                    ((index as i64 * 7_919) % 4_000_001) - 2_000_000
                };
                Period::new(ordinal, FREQUENCIES[index % FREQUENCIES.len()])
            })
            .collect::<Vec<_>>();

        for period in &periods {
            assert_eq!(period_display_former_profile(period), period.to_string());
        }

        for _ in 0..2 {
            measure_period_renderer(&periods, period_display_former_profile);
            measure_period_renderer(&periods, Period::to_string);
        }

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut public_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample % 2 == 0 {
                former_ns.push(measure_period_renderer(
                    &periods,
                    period_display_former_profile,
                ));
                public_ns.push(measure_period_renderer(&periods, Period::to_string));
            } else {
                public_ns.push(measure_period_renderer(&periods, Period::to_string));
                former_ns.push(measure_period_renderer(
                    &periods,
                    period_display_former_profile,
                ));
            }
        }
        former_ns.sort_unstable();
        public_ns.sort_unstable();
        let former_p50 = former_ns[SAMPLES / 2];
        let public_p50 = public_ns[SAMPLES / 2];
        let former_p95 = former_ns[SAMPLES - 1];
        let public_p95 = public_ns[SAMPLES - 1];
        println!("PROFILE_PERIOD_DISPLAY_FORMER_NS={former_ns:?}");
        println!("PROFILE_PERIOD_DISPLAY_PUBLIC_NS={public_ns:?}");
        println!(
            "PROFILE_PERIOD_DISPLAY_P50_RATIO={:.6}",
            former_p50 as f64 / public_p50 as f64
        );
        println!(
            "PROFILE_PERIOD_DISPLAY_P95_RATIO={:.6}",
            former_p95 as f64 / public_p95 as f64
        );
    }

    #[cfg(test)]
    fn fp_days(ymd: &str) -> i64 {
        Period::parse(ymd).expect("daily period").ordinal
    }

    #[test]
    fn period_roundtrips_through_serde_json() {
        let p = Period::new(42, PeriodFreq::WEEKLY);
        let json = serde_json::to_string(&p).expect("serialize");
        let back: Period = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(p, back);
    }

    // ── period_range tests (br-frankenpandas-2jef — epoj Phase 2) ───────

    use super::period_range;

    #[test]
    fn period_range_zero_periods_is_empty() {
        let start = Period::new(216, PeriodFreq::QUARTERLY);
        assert!(period_range(start, 0).is_empty());
    }

    #[test]
    fn period_range_single_period_returns_start_only() {
        let start = Period::new(216, PeriodFreq::QUARTERLY);
        let r = period_range(start, 1);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0], start);
    }

    #[test]
    fn period_range_increments_ordinal_by_one_per_step() {
        let start = Period::new(216, PeriodFreq::QUARTERLY);
        let r = period_range(start, 4);
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].ordinal, 216);
        assert_eq!(r[1].ordinal, 217);
        assert_eq!(r[2].ordinal, 218);
        assert_eq!(r[3].ordinal, 219);
    }

    #[test]
    fn period_range_preserves_frequency() {
        let start = Period::new(0, PeriodFreq::Monthly);
        let r = period_range(start, 12);
        assert!(r.iter().all(|p| p.freq == PeriodFreq::Monthly));
    }

    #[test]
    fn period_range_negative_starting_ordinal_works() {
        // Ordinal axis is signed — pre-epoch periods are valid.
        let start = Period::new(-3, PeriodFreq::ANNUAL);
        let r = period_range(start, 5);
        assert_eq!(
            r.iter().map(|p| p.ordinal).collect::<Vec<_>>(),
            vec![-3, -2, -1, 0, 1]
        );
    }

    #[test]
    fn period_range_large_n_does_not_panic() {
        // 1024 monthly periods — large enough to catch any allocation bug.
        let start = Period::new(0, PeriodFreq::Monthly);
        let r = period_range(start, 1024);
        assert_eq!(r.len(), 1024);
        assert_eq!(r[1023].ordinal, 1023);
    }

    #[test]
    fn period_range_matches_seeded_ordinal_oracle_z3zh2() {
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *seed
        }

        fn freq_for(raw: u64) -> PeriodFreq {
            // All TWELVE frequencies. This stopped at nine, so no property
            // test here ever generated a sub-second period.
            match raw % 12 {
                0 => PeriodFreq::ANNUAL,
                1 => PeriodFreq::QUARTERLY,
                2 => PeriodFreq::Monthly,
                3 => PeriodFreq::WEEKLY,
                4 => PeriodFreq::Daily,
                5 => PeriodFreq::Business,
                6 => PeriodFreq::Hourly,
                7 => PeriodFreq::Minutely,
                8 => PeriodFreq::Secondly,
                9 => PeriodFreq::Milliseconds,
                10 => PeriodFreq::Microseconds,
                _ => PeriodFreq::Nanoseconds,
            }
        }

        fn assert_oracle_case(case: usize, start: Period, periods: usize) {
            let got = period_range(start, periods);
            assert_eq!(got.len(), periods, "case {case}: length");

            for (position, period) in got.iter().enumerate() {
                let expected_ordinal = start.ordinal.saturating_add(position as i64);
                assert_eq!(
                    period.ordinal, expected_ordinal,
                    "case {case}: ordinal at {position}"
                );
                assert_eq!(period.freq, start.freq, "case {case}: freq at {position}");
            }
        }

        assert_oracle_case(usize::MAX, Period::new(42, PeriodFreq::Monthly), 0);
        assert_oracle_case(
            usize::MAX - 1,
            Period::new(i64::MAX - 3, PeriodFreq::Daily),
            8,
        );

        let mut seed = 0x9e21_0d1c_5eed_0421_u64;
        for case in 0..260 {
            let freq = freq_for(next(&mut seed));
            let periods = (next(&mut seed) % 80) as usize;
            let start_ordinal = if case % 37 == 0 {
                i64::MAX - 7
            } else {
                (next(&mut seed) % 20_001) as i64 - 10_000
            };
            assert_oracle_case(case, Period::new(start_ordinal, freq), periods);
        }
    }

    // ── interval_range tests (br-frankenpandas-xaom) ────────────────────

    use super::{TypeError, interval_range, interval_range_by_periods, interval_range_by_step};

    #[test]
    fn interval_range_by_periods_matches_pandas_default_case() {
        // pd.interval_range(0, 10, periods=5) → [(0,2],(2,4],(4,6],(6,8],(8,10]]
        let bins = interval_range_by_periods(0.0, 10.0, 5, IntervalClosed::Right);
        assert_eq!(bins.len(), 5);
        for (i, bin) in bins.iter().enumerate() {
            assert_eq!(bin.left, (i as f64) * 2.0);
            assert_eq!(bin.right, ((i + 1) as f64) * 2.0);
            assert_eq!(bin.closed, IntervalClosed::Right);
        }
    }

    #[test]
    fn interval_range_by_periods_final_edge_is_exact_end() {
        // Guards against accumulated float drift on the last right edge.
        let bins = interval_range_by_periods(0.0, 1.0, 7, IntervalClosed::Right);
        assert_eq!(bins.last().unwrap().right, 1.0);
    }

    #[test]
    fn interval_range_by_periods_zero_periods_is_empty() {
        assert!(interval_range_by_periods(0.0, 10.0, 0, IntervalClosed::Right).is_empty());
    }

    #[test]
    fn interval_range_by_periods_reversed_range_is_empty() {
        // pandas: pd.interval_range(10, 0, periods=5) → IntervalIndex([]).
        assert!(interval_range_by_periods(10.0, 0.0, 5, IntervalClosed::Right).is_empty());
    }

    #[test]
    fn interval_range_by_periods_preserves_closed_policy() {
        for closed in [
            IntervalClosed::Left,
            IntervalClosed::Right,
            IntervalClosed::Both,
            IntervalClosed::Neither,
        ] {
            let bins = interval_range_by_periods(0.0, 4.0, 2, closed);
            assert!(bins.iter().all(|b| b.closed == closed));
        }
    }

    #[test]
    fn interval_range_by_step_matches_pandas_default_case() {
        // pd.interval_range(0, 10, freq=2) → [(0,2],(2,4],(4,6],(6,8],(8,10]]
        let bins = interval_range_by_step(0.0, 10.0, 2.0, IntervalClosed::Right).expect("ok");
        assert_eq!(bins.len(), 5);
        assert_eq!(bins[0].left, 0.0);
        assert_eq!(bins[4].right, 10.0);
    }

    #[test]
    fn interval_range_by_step_rejects_non_positive_step() {
        assert!(matches!(
            interval_range_by_step(0.0, 10.0, 0.0, IntervalClosed::Right),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
        assert!(matches!(
            interval_range_by_step(0.0, 10.0, -2.0, IntervalClosed::Right),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
        assert!(matches!(
            interval_range_by_step(0.0, 10.0, f64::NAN, IntervalClosed::Right),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
        assert!(matches!(
            interval_range_by_step(0.0, 10.0, f64::INFINITY, IntervalClosed::Right),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
    }

    #[test]
    fn interval_range_by_step_rejects_non_dividing_step() {
        // pandas: pd.interval_range(0, 10, freq=3) → ValueError
        // (span=10 not divisible by step=3). Reject with IntervalStepDoesNotDivide.
        assert!(matches!(
            interval_range_by_step(0.0, 10.0, 3.0, IntervalClosed::Right),
            Err(TypeError::IntervalStepDoesNotDivide { .. })
        ));
    }

    #[test]
    fn interval_range_by_step_reversed_range_is_empty() {
        let bins = interval_range_by_step(10.0, 0.0, 2.0, IntervalClosed::Right).expect("ok");
        assert!(bins.is_empty());
    }

    #[test]
    fn interval_range_by_step_degenerate_zero_span_is_empty() {
        let bins = interval_range_by_step(5.0, 5.0, 1.0, IntervalClosed::Right).expect("ok");
        assert!(bins.is_empty());
    }

    #[test]
    fn interval_range_by_step_accepts_float_step_within_tolerance() {
        // step=0.1 ten times == 1.0 but float arithmetic produces 0.9999...
        let bins = interval_range_by_step(0.0, 1.0, 0.1, IntervalClosed::Right).expect("ok");
        assert_eq!(bins.len(), 10);
        assert_eq!(bins.last().unwrap().right, 1.0);
    }

    #[test]
    fn interval_range_unified_api_tests() {
        // Case 1: start, end, periods
        let r1 = interval_range(Some(0.0), Some(10.0), Some(5), None, None).expect("ok");
        assert_eq!(r1.len(), 5);
        assert_eq!(r1[0].left, 0.0);
        assert_eq!(r1[0].right, 2.0);
        assert_eq!(r1[4].right, 10.0);
        assert_eq!(r1[0].closed, IntervalClosed::Right);

        // Case 2: start, end, freq
        let r2 = interval_range(Some(0.0), Some(10.0), None, Some(2.0), None).expect("ok");
        assert_eq!(r2.len(), 5);
        assert_eq!(r2[0].left, 0.0);
        assert_eq!(r2[4].right, 10.0);

        // Case 3: start, periods, freq
        let r3 = interval_range(
            Some(0.0),
            None,
            Some(5),
            Some(2.0),
            Some(IntervalClosed::Both),
        )
        .expect("ok");
        assert_eq!(r3.len(), 5);
        assert_eq!(r3[0].left, 0.0);
        assert_eq!(r3[4].right, 10.0);
        assert_eq!(r3[0].closed, IntervalClosed::Both);

        // Case 4: end, periods, freq
        let r4 = interval_range(
            None,
            Some(10.0),
            Some(5),
            Some(2.0),
            Some(IntervalClosed::Left),
        )
        .expect("ok");
        assert_eq!(r4.len(), 5);
        assert_eq!(r4[0].left, 0.0);
        assert_eq!(r4[4].right, 10.0);
        assert_eq!(r4[0].closed, IntervalClosed::Left);

        // Errors: not exactly 3 arguments
        assert!(matches!(
            interval_range(None, None, None, None, None),
            Err(TypeError::IntervalRangeParameterCount)
        ));
        assert!(matches!(
            interval_range(Some(0.0), Some(10.0), None, None, None),
            Err(TypeError::IntervalRangeParameterCount)
        ));
        assert!(matches!(
            interval_range(Some(0.0), Some(10.0), Some(5), Some(2.0), None),
            Err(TypeError::IntervalRangeParameterCount)
        ));

        // Errors: non-positive freq
        assert!(matches!(
            interval_range(Some(0.0), None, Some(5), Some(-1.0), None),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
        assert!(matches!(
            interval_range(Some(0.0), None, Some(5), Some(0.0), None),
            Err(TypeError::InvalidIntervalStep { .. })
        ));
    }

    #[test]
    fn interval_range_matches_seeded_arithmetic_oracle_t9ozf() {
        // Differential vs independent interval edge oracles
        // (br-frankenpandas-t9ozf). Seeded LCG, no mocks.
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(2862933555777941757)
                .wrapping_add(3037000493);
            *seed
        }

        fn closed_for(raw: u64) -> IntervalClosed {
            match raw % 4 {
                0 => IntervalClosed::Left,
                1 => IntervalClosed::Right,
                2 => IntervalClosed::Both,
                _ => IntervalClosed::Neither,
            }
        }

        fn assert_interval(
            case: usize,
            kind: &str,
            pos: usize,
            actual: &Interval,
            expected: &Interval,
        ) {
            assert!(
                (actual.left - expected.left).abs() < 1e-12,
                "case={case} kind={kind} pos={pos}: expected left {}, got {}",
                expected.left,
                actual.left
            );
            assert!(
                (actual.right - expected.right).abs() < 1e-12,
                "case={case} kind={kind} pos={pos}: expected right {}, got {}",
                expected.right,
                actual.right
            );
            assert_eq!(
                actual.closed, expected.closed,
                "case={case} kind={kind} pos={pos}: closed mismatch"
            );
        }

        fn expected_by_periods(
            start: f64,
            end: f64,
            periods: usize,
            closed: IntervalClosed,
        ) -> Vec<Interval> {
            if periods == 0 || !start.is_finite() || !end.is_finite() || start >= end {
                return Vec::new();
            }
            let step = (end - start) / periods as f64;
            (0..periods)
                .map(|pos| {
                    let left = start + step * pos as f64;
                    let right = if pos + 1 == periods {
                        end
                    } else {
                        start + step * (pos + 1) as f64
                    };
                    Interval::new(left, right, closed)
                })
                .collect()
        }

        fn expected_by_step(
            start: f64,
            end: f64,
            step: f64,
            closed: IntervalClosed,
        ) -> Vec<Interval> {
            if start >= end {
                return Vec::new();
            }
            let count = ((end - start) / step).round() as usize;
            (0..count)
                .map(|pos| {
                    let left = start + step * pos as f64;
                    let right = if pos + 1 == count {
                        end
                    } else {
                        start + step * (pos + 1) as f64
                    };
                    Interval::new(left, right, closed)
                })
                .collect()
        }

        assert!(interval_range_by_periods(5.0, 5.0, 4, IntervalClosed::Right).is_empty());
        assert!(interval_range_by_periods(5.0, 4.0, 4, IntervalClosed::Right).is_empty());
        assert!(
            interval_range_by_step(5.0, 5.0, 1.0, IntervalClosed::Right)
                .expect("zero span")
                .is_empty()
        );

        let mut seed = 0x171e_7a11_c0de_5eed_u64;
        for case in 0..220 {
            let start = (next(&mut seed) % 2_001) as f64 / 10.0 - 100.0;
            let periods = (next(&mut seed) % 24 + 1) as usize;
            let width = (next(&mut seed) % 1_000 + 1) as f64 / 4.0;
            let end = start + width;
            let closed = closed_for(next(&mut seed));

            let actual = interval_range_by_periods(start, end, periods, closed);
            let expected = expected_by_periods(start, end, periods, closed);
            assert_eq!(
                actual.len(),
                expected.len(),
                "case={case} periods: length mismatch"
            );
            for (pos, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
                assert_interval(case, "periods", pos, actual, expected);
            }

            let step_count = (next(&mut seed) % 20 + 1) as usize;
            let step = (next(&mut seed) % 25 + 1) as f64;
            let step_end = start + step * step_count as f64;
            let actual = interval_range_by_step(start, step_end, step, closed).expect("divides");
            let expected = expected_by_step(start, step_end, step, closed);
            assert_eq!(
                actual.len(),
                expected.len(),
                "case={case} step: length mismatch"
            );
            for (pos, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
                assert_interval(case, "step", pos, actual, expected);
            }
        }
    }

    // ── Timedelta arithmetic tests (br-frankenpandas-4r56 Phase 1) ──────

    use super::Timedelta;

    #[test]
    fn timedelta_add_sums_non_nat() {
        let one_hour = Timedelta::NANOS_PER_HOUR;
        let one_day = Timedelta::NANOS_PER_DAY;
        assert_eq!(Timedelta::add(one_hour, one_day), one_hour + one_day);
    }

    #[test]
    fn timedelta_add_propagates_nat() {
        assert_eq!(Timedelta::add(Timedelta::NAT, 100), Timedelta::NAT);
        assert_eq!(Timedelta::add(100, Timedelta::NAT), Timedelta::NAT);
        assert_eq!(
            Timedelta::add(Timedelta::NAT, Timedelta::NAT),
            Timedelta::NAT
        );
    }

    #[test]
    fn timedelta_add_returns_nat_on_overflow() {
        // CORRECTED br-frankenpandas-lgyy8. This test previously asserted
        // `add(i64::MAX - 10, 100) == i64::MAX`, i.e. that positive overflow
        // yields a finite, plausible duration. Live pandas 2.2.3 raises
        // OverflowError for `pd.Timedelta.max + pd.Timedelta('1ns')` and never
        // returns a fabricated finite value, so the old expectation encoded a
        // fail-open bug. Overflow is now NaT in BOTH directions.
        assert_eq!(Timedelta::add(i64::MAX - 10, 100), Timedelta::NAT);
        // Negative side is unchanged: i64::MIN IS the NaT sentinel, so this
        // already surfaced as missing (pandas: Timedelta.min + -1ns -> NaT).
        assert_eq!(Timedelta::add(i64::MIN + 10, -100), Timedelta::NAT);
    }

    #[test]
    fn timedelta_sub_subtracts_non_nat() {
        let one_hour = Timedelta::NANOS_PER_HOUR;
        assert_eq!(
            Timedelta::sub(one_hour, Timedelta::NANOS_PER_MIN),
            one_hour - Timedelta::NANOS_PER_MIN
        );
    }

    #[test]
    fn timedelta_sub_propagates_nat() {
        assert_eq!(Timedelta::sub(Timedelta::NAT, 100), Timedelta::NAT);
        assert_eq!(Timedelta::sub(100, Timedelta::NAT), Timedelta::NAT);
    }

    #[test]
    fn timedelta_neg_flips_sign_non_nat() {
        assert_eq!(Timedelta::neg(5), -5);
        assert_eq!(Timedelta::neg(-5), 5);
        assert_eq!(Timedelta::neg(0), 0);
    }

    #[test]
    fn timedelta_neg_preserves_nat() {
        assert_eq!(Timedelta::neg(Timedelta::NAT), Timedelta::NAT);
    }

    #[test]
    fn timedelta_abs_returns_magnitude() {
        assert_eq!(Timedelta::abs(-5), 5);
        assert_eq!(Timedelta::abs(5), 5);
        assert_eq!(Timedelta::abs(0), 0);
        assert_eq!(Timedelta::abs(Timedelta::NAT), Timedelta::NAT);
    }

    #[test]
    fn neg_and_abs_at_the_representable_floor_are_not_overflow_fyr1z() {
        // br-frankenpandas-fyr1z. Until this test existed, `neg`/`abs` were
        // only exercised at ±5 and 0, and the doc comment on `neg` asserted
        // the OPPOSITE of pandas: "pandas: `-pd.Timedelta.min` is NaT since
        // min == -max - 1 cannot be negated". Both halves are false, so an
        // implementer trusting the comment could have replaced
        // `saturating_neg()` with a NaT arm and broken parity without failing
        // a single existing assertion. Measured against the installed oracle,
        // pandas 2.2.3:
        //   pd.Timedelta.min.value                 == -9223372036854775807
        //   -pd.Timedelta.min                      -> Timedelta.max (NOT NaT)
        //   abs(pd.Timedelta.min)                  -> Timedelta.max (NOT NaT)
        //   -Series([Timedelta.min])               -> [Timedelta.max]
        //   Series([Timedelta.min]).abs()          -> [Timedelta.max]
        //
        // The reason there is no overflow to handle: pandas' representable
        // range is symmetric about zero because i64::MIN is spent on the NaT
        // sentinel, exactly as it is here.
        const MAX: i64 = i64::MAX;
        const MIN_OK: i64 = i64::MIN + 1; // most-negative NON-NaT value

        // The range really is symmetric — this is the premise the old comment
        // denied, and everything below follows from it.
        assert_eq!(MIN_OK, -MAX);
        assert_eq!(Timedelta::NAT, i64::MIN);

        // The cases the false comment would have turned into NaT.
        assert_eq!(Timedelta::neg(MIN_OK), MAX);
        assert_eq!(Timedelta::neg(MAX), MIN_OK);
        assert_eq!(Timedelta::abs(MIN_OK), MAX);
        assert_eq!(Timedelta::abs(MAX), MAX);

        // Round-tripping the floor must be exact, not sticky at a saturation
        // clamp: a `saturating_*` impl that ever clamped would land on
        // i64::MIN here and read as NaT.
        assert_eq!(Timedelta::neg(Timedelta::neg(MIN_OK)), MIN_OK);
        assert_ne!(Timedelta::neg(MIN_OK), Timedelta::NAT);
        assert_ne!(Timedelta::abs(MIN_OK), Timedelta::NAT);

        // NaT itself is still the one input that stays NaT — the guard, not a
        // saturation branch, is what handles it.
        assert_eq!(Timedelta::neg(Timedelta::NAT), Timedelta::NAT);
        assert_eq!(Timedelta::abs(Timedelta::NAT), Timedelta::NAT);
    }

    #[test]
    fn overflow_divergence_surface_is_only_where_pandas_refuses_fyr1z() {
        // br-frankenpandas-fyr1z, the decision bead for DISC-018. The bead was
        // filed on the premise "pandas raises; FP returns NaT", which would
        // make EVERY overflow a divergence. Probing live pandas 2.2.3 refutes
        // that: on the vectorized surface — the one users actually meet —
        // pandas returns NaT itself in several of these cases, so FP already
        // agrees there and a blanket "STRICT raises" mode would INTRODUCE
        // divergence rather than remove it.
        //
        // This test pins the agreement half. It is the negative control for
        // the divergence half already pinned by
        // `arithmetic_overflow_never_fabricates_a_finite_value_lgyy8`.
        const MAX: i64 = i64::MAX;
        const MIN_OK: i64 = i64::MIN + 1;

        // ── AGREEMENT: pandas returns NaT here too, measured ───────────────
        // Series([Timedelta.max]) / 0    -> [NaT]
        // Series([Timedelta.max]) // 0   -> [NaT]
        // Series([Timedelta.max]) / 0.0  -> [NaT]
        assert_eq!(Timedelta::div_scalar(MAX, 0), Timedelta::NAT);
        assert_eq!(Timedelta::div_scalar(MIN_OK, 0), Timedelta::NAT);
        assert_eq!(Timedelta::div_scalar(0, 0), Timedelta::NAT);

        // Series([Timedelta.min]) - Timedelta('1ns') -> [NaT], because the
        // result lands exactly on the i64::MIN sentinel. FP and pandas agree
        // — but only by SENTINEL COLLISION, not by policy. One further step
        // (`min - 2ns`) is `OverflowError: Overflow in int64 addition` in
        // pandas while FP still says NaT, which is the real divergence. A
        // test that only checked the 1ns case would therefore prove nothing;
        // both depths are asserted so the pair stays honest.
        assert_eq!(Timedelta::sub(MIN_OK, 1), Timedelta::NAT); // pandas: NaT
        assert_eq!(Timedelta::sub(MIN_OK, 2), Timedelta::NAT); // pandas: RAISES
        assert!(Timestamp::from_nanos(MIN_OK).sub_timedelta(1).is_nat());
        assert!(Timestamp::from_nanos(MIN_OK).sub_timedelta(2).is_nat());

        // ── DIVERGENCE: pandas refuses, FP surfaces NaT ────────────────────
        // Kept adjacent to the agreement cases so the boundary between the
        // two halves is visible in one place; DISC-018 is the prose record.
        assert_eq!(Timedelta::add(MAX, 1), Timedelta::NAT);
        assert_eq!(Timedelta::mul_scalar(MAX, 2), Timedelta::NAT);
        assert!(Timestamp::from_nanos(MAX).add_timedelta(1).is_nat());

        // ── CONTROL: representable results are untouched by any of this ────
        assert_eq!(Timedelta::div_scalar(MAX, 1), MAX);
        assert_eq!(Timedelta::div_scalar(-100, 3), -34); // floor, not trunc
        assert_eq!(Timedelta::div_scalar(100, -3), -34);
        assert_eq!(Timedelta::sub(MIN_OK + 2, 1), MIN_OK + 1);
    }

    #[test]
    fn timedelta_mul_scalar_scales() {
        let three_hours = Timedelta::NANOS_PER_HOUR * 3;
        assert_eq!(
            Timedelta::mul_scalar(Timedelta::NANOS_PER_HOUR, 3),
            three_hours
        );
        assert_eq!(Timedelta::mul_scalar(100, 0), 0);
        assert_eq!(Timedelta::mul_scalar(100, -2), -200);
    }

    #[test]
    fn timedelta_mul_scalar_returns_nat_on_overflow() {
        // CORRECTED br-frankenpandas-lgyy8: previously asserted i64::MAX.
        // pandas `pd.Timedelta.max * 2` raises OverflowError.
        assert_eq!(Timedelta::mul_scalar(i64::MAX, 2), Timedelta::NAT);
        assert_eq!(Timedelta::mul_scalar(i64::MIN + 1, 2), Timedelta::NAT);
    }

    #[test]
    fn from_unit_nan_is_nat_and_overflow_is_err_8v92m() {
        use super::TimedeltaError;

        // br-frankenpandas-8v92m. Rust's float->int `as` maps NaN to 0 and
        // saturates infinities, so the unguarded
        //     Ok((value * multiplier as f64).round() as i64)
        // failed OPEN twice: NaN became a ZERO DURATION, and inf/1e30 became a
        // finite plausible ~106751-day duration. Live pandas 2.2.3:
        //   pd.Timedelta(nan, unit='s')   -> NaT
        //   pd.Timedelta(inf, unit='s')   -> OutOfBoundsTimedelta
        //                                    "Cannot cast inf from s to 'ns' without overflow."
        //   pd.Timedelta(1e30, unit='s')  -> OutOfBoundsTimedelta
        //   pd.Timedelta(1.5, unit='s')   -> Timedelta('0 days 00:00:01.5')  <- must NOT change
        // The guard is copied from the two siblings that already had it
        // (br-frankenpandas-zw3mg), which is why `parse` behaviour is pinned
        // below too: all three copies must now agree.

        // ── NaN -> NaT, NOT zero. This is the load-bearing case: an impl that
        // returns Ok(0) fails, and so does one that returns Err, because
        // pandas gives NaT rather than raising.
        assert_eq!(Timedelta::from_unit(f64::NAN, "s"), Ok(Timedelta::NAT));
        assert_ne!(Timedelta::from_unit(f64::NAN, "s"), Ok(0));
        assert_eq!(Timedelta::from_unit(f64::NAN, "D"), Ok(Timedelta::NAT));

        // ── non-finite / out-of-range -> Overflow, not a saturated duration.
        assert_eq!(
            Timedelta::from_unit(f64::INFINITY, "s"),
            Err(TimedeltaError::Overflow)
        );
        assert_eq!(
            Timedelta::from_unit(f64::NEG_INFINITY, "s"),
            Err(TimedeltaError::Overflow)
        );
        assert_eq!(
            Timedelta::from_unit(1e30, "s"),
            Err(TimedeltaError::Overflow)
        );
        assert_eq!(
            Timedelta::from_unit(1e30, "D"),
            Err(TimedeltaError::Overflow)
        );

        // ── CONTROL: ordinary values must be untouched, bit-for-bit. An
        // over-eager guard that rejected anything large would fail here.
        assert_eq!(Timedelta::from_unit(1.5, "s"), Ok(1_500_000_000));
        assert_eq!(Timedelta::from_unit(0.0, "s"), Ok(0));
        assert_eq!(Timedelta::from_unit(-2.5, "s"), Ok(-2_500_000_000));
        assert_eq!(Timedelta::from_unit(1.0, "D"), Ok(Timedelta::NANOS_PER_DAY));
        assert_eq!(
            Timedelta::from_unit(3.0, "h"),
            Ok(3 * Timedelta::NANOS_PER_HOUR)
        );
        // Just inside the representable range still returns its exact product,
        // so the boundary is pinned from the accepting side as well.
        let big_days = 100_000.0_f64;
        let expected = (big_days * Timedelta::NANOS_PER_DAY as f64).round() as i64;
        assert_eq!(Timedelta::from_unit(big_days, "D"), Ok(expected));
        assert!(expected > 0, "fixture must stay in range to be a control");

        // ── an unknown unit is still InvalidFormat, NOT Overflow — the unit
        // check must keep running before the range check.
        assert!(matches!(
            Timedelta::from_unit(1.0, "nonsense-unit"),
            Err(TimedeltaError::InvalidFormat(_))
        ));
        assert!(matches!(
            Timedelta::from_unit(f64::NAN, "nonsense-unit"),
            Err(TimedeltaError::InvalidFormat(_)),
        ));

        // ── the already-guarded sibling is unchanged. NOTE the input shape:
        // the compound lexer accepts only digits, '.' and '-', so scientific
        // notation is an InvalidFormat, not an Overflow — the overflow case
        // needs a long decimal literal (this is zw3mg's own fixture).
        let huge = format!("{} days", "9".repeat(18));
        assert!(matches!(
            Timedelta::parse(&huge),
            Err(TimedeltaError::Overflow)
        ));
        assert!(matches!(
            Timedelta::parse("1e100 days"),
            Err(TimedeltaError::InvalidFormat(_))
        ));
    }

    #[test]
    fn rounding_and_ms_us_overflow_never_fabricates_a_finite_value_kyd16() {
        // br-frankenpandas-kyd16, the sibling sweep of lgyy8. Three defects:
        //   (1) Timedelta::round used UNCHECKED `(quotient + 1) * unit_nanos`
        //       on the round-up branch — debug PANIC, release WRAP to a
        //       large-negative duration.
        //   (2) Timedelta::floor/ceil and Timestamp::ceil_to/round_to
        //       saturated to i64::MAX, a finite plausible duration / ~year-2262
        //       instant handed back as real data — while their own sibling
        //       Timestamp::floor_to was ALREADY checked.
        //   (3) Timestamp::from_millis/from_micros saturated likewise, while
        //       their neighbour `fromtimestamp` already returned NaT.
        // Live pandas 2.2.3 raises on every one of these and names the cause:
        //   Timestamp.max.ceil('D')/round('D') -> OutOfBoundsDatetime
        //       "Cannot round 2262-04-11 23:47:16.854775807 to freq=<Day> without overflow"
        //   Timestamp.min.floor('D')           -> OutOfBoundsDatetime (same)
        //   Timedelta.max.ceil('D')/round('D') -> OutOfBoundsTimedelta (same shape)
        //   Timedelta.min.floor('D')           -> OutOfBoundsTimedelta (same)
        // ...but Timestamp.max.floor('D') is an ordinary in-range answer and
        // must NOT change. Both halves are asserted below.
        const MAX: i64 = i64::MAX;
        const MIN_OK: i64 = i64::MIN + 1;
        const DAY: i64 = Timedelta::NANOS_PER_DAY;

        // ── (1) round(): must not panic, must not wrap negative ────────────
        let rounded = Timedelta::round(MAX, "D");
        assert_eq!(
            rounded,
            Timedelta::NAT,
            "rounding i64::MAX up to a whole day overflows; the old unchecked \
             multiply panicked in debug and wrapped in release"
        );
        // The wrap signature specifically: a positive input must never round
        // to a negative duration. This fails for a wrapping impl even if the
        // debug panic is somehow avoided.
        assert!(
            rounded == Timedelta::NAT || rounded > 0,
            "a positive duration must never round to a negative one"
        );
        assert_eq!(Timedelta::round(MIN_OK, "D"), Timedelta::NAT);

        // ── (2) floor/ceil overflow -> NaT, not a fabricated finite value ──
        assert_eq!(Timedelta::ceil(MAX, "D"), Timedelta::NAT);
        assert_eq!(Timedelta::floor(MIN_OK, "D"), Timedelta::NAT);
        assert!(Timestamp::from_nanos(MAX).ceil_to(DAY).is_nat());
        assert!(Timestamp::from_nanos(MAX).round_to(DAY).is_nat());
        assert!(Timestamp::from_nanos(MIN_OK).floor_to(DAY).is_nat());
        assert!(Timestamp::from_nanos(MIN_OK).round_to(DAY).is_nat());

        // ── (3) ms/us constructors out of range -> NaT ─────────────────────
        assert!(Timestamp::from_millis(MAX, None).is_nat());
        assert!(Timestamp::from_millis(MIN_OK, None).is_nat());
        assert!(Timestamp::from_micros(MAX, None).is_nat());
        assert!(Timestamp::from_micros(MIN_OK, Some("US/Eastern")).is_nat());

        // ── CONTROL: in-range rounding is untouched. An implementation that
        // NaT'd too eagerly — or that treated "near the limit" as overflow —
        // fails every assertion below.
        //
        // Timestamp.max.floor('D') is the exact case pandas ANSWERS rather
        // than raising, so it pins the boundary from the other side.
        let max_floor = Timestamp::from_nanos(MAX).floor_to(DAY);
        assert!(!max_floor.is_nat(), "Timestamp.max.floor(D) must succeed");
        assert_eq!(max_floor.nanos, (MAX / DAY) * DAY);
        assert_eq!(Timedelta::floor(MAX, "D"), (MAX / DAY) * DAY);
        assert_eq!(
            Timedelta::ceil(MIN_OK, "D"),
            (MIN_OK.div_euclid(DAY) + 1) * DAY
        );

        // Ordinary values, bit-for-bit.
        let hour = Timedelta::NANOS_PER_HOUR;
        assert_eq!(Timedelta::floor(90 * 60 * 1_000_000_000, "h"), hour);
        assert_eq!(Timedelta::ceil(90 * 60 * 1_000_000_000, "h"), 2 * hour);
        assert_eq!(Timedelta::round(90 * 60 * 1_000_000_000, "h"), 2 * hour);
        assert_eq!(Timedelta::round(-90 * 60 * 1_000_000_000, "h"), -2 * hour);
        assert_eq!(Timedelta::round(29 * 60 * 1_000_000_000, "h"), 0);
        assert_eq!(Timestamp::from_millis(1_500, None).nanos, 1_500_000_000);
        assert_eq!(Timestamp::from_micros(-2_000, None).nanos, -2_000_000);
        assert_eq!(
            Timestamp::from_nanos(hour + 1).floor_to(hour).nanos,
            hour,
            "in-range floor unchanged"
        );
        assert_eq!(
            Timestamp::from_nanos(hour + 1).ceil_to(hour).nanos,
            2 * hour,
            "in-range ceil unchanged"
        );

        // NaT / degenerate-unit inputs unchanged.
        assert_eq!(Timedelta::round(Timedelta::NAT, "D"), Timedelta::NAT);
        assert_eq!(Timedelta::floor(Timedelta::NAT, "D"), Timedelta::NAT);
        assert_eq!(Timedelta::ceil(1_000, "nonsense-unit"), Timedelta::NAT);
        assert!(Timestamp::nat().ceil_to(DAY).is_nat());
        assert!(Timestamp::from_nanos(0).round_to(0).is_nat());
        // A non-overflowing round still carries its zone.
        assert_eq!(
            Timestamp::from_nanos_tz(hour + 1, "US/Eastern")
                .ceil_to(hour)
                .tz
                .as_deref(),
            Some("US/Eastern")
        );
    }

    #[test]
    fn timedelta_mul_scalar_propagates_nat() {
        assert_eq!(Timedelta::mul_scalar(Timedelta::NAT, 5), Timedelta::NAT);
    }

    #[test]
    fn arithmetic_overflow_never_fabricates_a_finite_value_lgyy8() {
        // br-frankenpandas-lgyy8. The bug: these six helpers used
        // `saturating_*`, so POSITIVE overflow returned i64::MAX — a valid,
        // finite, plausible duration / ~year-2262 instant — as if it were real
        // data. (Negative overflow landed on i64::MIN, which IS the NaT
        // sentinel, so that direction already surfaced as missing.) Live
        // pandas 2.2.3 never returns a fabricated finite value on overflow in
        // either direction, scalar or vectorized:
        //   pd.Timedelta.max + Timedelta('1ns')  -> OverflowError
        //   pd.Timestamp.max + Timedelta('1ns')  -> OutOfBoundsDatetime
        //   pd.Timestamp.min - pd.Timestamp.max  -> OutOfBoundsDatetime
        //   pd.Timedelta.max * 2                 -> OverflowError
        //   pd.Timedelta.min + Timedelta('-1ns') -> NaT
        //
        // Every assertion below is a case a saturating implementation FAILS.
        const MAX: i64 = i64::MAX;
        const MIN_OK: i64 = i64::MIN + 1; // most-negative NON-NaT value

        // ── positive overflow: the actual bug ──────────────────────────────
        assert_eq!(Timedelta::add(MAX, 1), Timedelta::NAT);
        assert_eq!(Timedelta::add(MAX - 10, 100), Timedelta::NAT);
        assert_eq!(Timedelta::sub(MAX, -1), Timedelta::NAT);
        assert_eq!(Timedelta::mul_scalar(MAX, 2), Timedelta::NAT);
        assert_eq!(Timedelta::mul_scalar(MAX / 2 + 2, 2), Timedelta::NAT);
        assert!(Timestamp::from_nanos(MAX).add_timedelta(1).is_nat());
        assert!(Timestamp::from_nanos(MAX).sub_timedelta(-1).is_nat());
        // Timestamp.max - Timestamp.min: the true difference is ~2^64, far
        // outside i64. Saturation returned MAX (a ~292-year duration presented
        // as the real answer); pandas raises OutOfBoundsDatetime.
        assert_eq!(
            Timestamp::from_nanos(MAX).sub_timestamp(&Timestamp::from_nanos(MIN_OK)),
            Timedelta::NAT
        );

        // ── negative overflow: unchanged, still NaT ────────────────────────
        assert_eq!(Timedelta::add(MIN_OK, -1), Timedelta::NAT);
        assert_eq!(Timedelta::add(MIN_OK, -2), Timedelta::NAT);
        assert_eq!(Timedelta::sub(MIN_OK, 1), Timedelta::NAT);
        assert_eq!(Timedelta::mul_scalar(MIN_OK, 2), Timedelta::NAT);
        assert!(Timestamp::from_nanos(MIN_OK).sub_timedelta(1).is_nat());
        assert!(Timestamp::from_nanos(MIN_OK).add_timedelta(-1).is_nat());
        assert_eq!(
            Timestamp::from_nanos(MIN_OK).sub_timestamp(&Timestamp::from_nanos(MAX)),
            Timedelta::NAT
        );

        // ── the boundary: the largest REPRESENTABLE results must still be
        // returned exactly. This is what stops the fix from being bought with
        // an over-eager NaT that swallows valid arithmetic — an implementation
        // that NaT'd one step early fails here, as does one that NaT'd on any
        // operand near the limits.
        assert_eq!(Timedelta::add(MAX - 1, 1), MAX);
        assert_eq!(Timedelta::add(MAX, 0), MAX);
        assert_eq!(Timedelta::sub(MAX, 1), MAX - 1);
        assert_eq!(Timedelta::add(MIN_OK + 1, -1), MIN_OK);
        assert_eq!(Timedelta::mul_scalar(MAX / 2, 2), (MAX / 2) * 2);
        assert_eq!(Timedelta::mul_scalar(MIN_OK, 1), MIN_OK);
        assert_eq!(Timestamp::from_nanos(MAX - 1).add_timedelta(1).nanos, MAX);
        assert_eq!(
            Timestamp::from_nanos(MIN_OK + 1).sub_timedelta(1).nanos,
            MIN_OK
        );
        assert_eq!(
            Timestamp::from_nanos(MAX).sub_timestamp(&Timestamp::from_nanos(0)),
            MAX
        );
        // Ordinary values are untouched bit-for-bit.
        assert_eq!(Timedelta::add(1_000, 2_345), 3_345);
        assert_eq!(Timedelta::sub(1_000, 2_345), -1_345);
        assert_eq!(Timedelta::mul_scalar(-7, 6), -42);

        // ── a result landing EXACTLY on i64::MIN is representable, but i64::MIN
        // IS the NaT sentinel, so it must read as NaT rather than as the most
        // negative duration. pandas agrees: Timedelta.min + -1ns -> NaT. Note
        // `MIN_OK - 1 == i64::MIN` does not overflow, so this case survives the
        // switch from saturating_* to checked_* only because the sentinel and
        // the clamp coincide — assert it explicitly rather than by accident.
        assert_eq!(MIN_OK - 1, i64::MIN);
        assert_eq!(Timedelta::sub(MIN_OK, 1), Timedelta::NAT);
        assert_eq!(Timedelta::add(MIN_OK, 0), MIN_OK);

        // ── NaT operands still propagate, and tz no longer rides along with a
        // fabricated instant: an overflowed Timestamp is the canonical NaT.
        assert!(Timestamp::nat().add_timedelta(1).is_nat());
        assert!(
            Timestamp::from_nanos(0)
                .add_timedelta(Timedelta::NAT)
                .is_nat()
        );
        let tzed = Timestamp::from_nanos_tz(MAX, "US/Eastern");
        let overflowed = tzed.add_timedelta(1);
        assert!(overflowed.is_nat());
        assert_eq!(overflowed.tz, None, "an overflow NaT carries no zone");
        // ...while a NON-overflowing shift still preserves the zone.
        assert_eq!(
            Timestamp::from_nanos_tz(0, "US/Eastern")
                .add_timedelta(Timedelta::NANOS_PER_DAY)
                .tz
                .as_deref(),
            Some("US/Eastern")
        );
    }

    #[test]
    fn timedelta_div_scalar_floor_divides() {
        // Floor division (matches Python / pandas): -100 // 3 == -34, not -33.
        assert_eq!(Timedelta::div_scalar(100, 3), 33);
        assert_eq!(Timedelta::div_scalar(-100, 3), -34);
        assert_eq!(Timedelta::div_scalar(100, -3), -34);
        assert_eq!(Timedelta::div_scalar(-100, -3), 33);
    }

    #[test]
    fn timedelta_div_scalar_zero_divisor_returns_nat() {
        assert_eq!(Timedelta::div_scalar(100, 0), Timedelta::NAT);
    }

    #[test]
    fn timedelta_div_scalar_min_neg_one_propagates_nat() {
        // i64::MIN aliases NaT, so `div_scalar(i64::MIN, _)` propagates NaT
        // — the `i64::MIN / -1` arithmetic-overflow case is subsumed.
        assert_eq!(Timedelta::div_scalar(i64::MIN, -1), Timedelta::NAT);
        // (i64::MIN + 1) is a real timedelta; `/ -1` does not overflow.
        assert_eq!(Timedelta::div_scalar(i64::MIN + 1, -1), i64::MAX);
    }

    #[test]
    fn timedelta_div_scalar_propagates_nat() {
        assert_eq!(Timedelta::div_scalar(Timedelta::NAT, 10), Timedelta::NAT);
    }

    #[test]
    fn timedelta_div_timedelta_returns_float_ratio() {
        let two_hours = Timedelta::NANOS_PER_HOUR * 2;
        let one_hour = Timedelta::NANOS_PER_HOUR;
        assert!((Timedelta::div_timedelta(two_hours, one_hour) - 2.0).abs() < 1e-12);
        assert!((Timedelta::div_timedelta(one_hour, two_hours) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn timedelta_div_timedelta_nat_returns_nan() {
        assert!(Timedelta::div_timedelta(Timedelta::NAT, 100).is_nan());
        assert!(Timedelta::div_timedelta(100, Timedelta::NAT).is_nan());
    }

    // ── Timestamp tests (br-frankenpandas-9p0u — 4r56 Phase 2) ──────────

    use super::Timestamp;

    #[test]
    fn timestamp_from_nanos_is_naive_utc() {
        let ts = Timestamp::from_nanos(1_700_000_000_000_000_000);
        assert_eq!(ts.nanos, 1_700_000_000_000_000_000);
        assert_eq!(ts.tz, None);
        assert!(!ts.is_nat());
    }

    #[test]
    fn timestamp_from_nanos_tz_carries_tz_name() {
        let ts = Timestamp::from_nanos_tz(1_700_000_000_000_000_000, "US/Eastern");
        assert_eq!(ts.tz.as_deref(), Some("US/Eastern"));
    }

    #[test]
    fn timestamp_now_returns_current_time() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        let ts = Timestamp::now();
        let after = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        assert!(ts.nanos >= before);
        assert!(ts.nanos <= after);
        assert!(!ts.is_nat());
    }

    #[test]
    fn timestamp_today_returns_midnight() {
        let ts = Timestamp::today();
        assert!(!ts.is_nat());
        // Today should be normalized (midnight), so hour/min/sec should be 0
        assert_eq!(ts.hour(), Some(0));
        assert_eq!(ts.minute(), Some(0));
        assert_eq!(ts.second(), Some(0));
    }

    #[test]
    fn timestamp_add_timedelta_shifts_nanos_and_preserves_tz() {
        let ts = Timestamp::from_nanos_tz(0, "US/Eastern");
        let one_day = Timedelta::NANOS_PER_DAY;
        let shifted = ts.add_timedelta(one_day);
        assert_eq!(shifted.nanos, one_day);
        assert_eq!(shifted.tz.as_deref(), Some("US/Eastern"));
    }

    #[test]
    fn timestamp_add_timedelta_returns_nat_on_overflow() {
        // CORRECTED br-frankenpandas-lgyy8: previously asserted i64::MAX, i.e.
        // a finite ~year-2262 instant handed back as real data. pandas
        // `pd.Timestamp.max + pd.Timedelta('1ns')` raises OutOfBoundsDatetime.
        let ts = Timestamp::from_nanos(i64::MAX - 10);
        assert!(ts.add_timedelta(100).is_nat());
    }

    #[test]
    fn timestamp_add_timedelta_propagates_nat() {
        // NaT Timestamp + anything = NaT.
        assert!(Timestamp::nat().add_timedelta(100).is_nat());
        // Timestamp + NaT Timedelta = NaT.
        assert!(
            Timestamp::from_nanos(0)
                .add_timedelta(Timedelta::NAT)
                .is_nat()
        );
    }

    #[test]
    fn timestamp_sub_timedelta_shifts_backward() {
        let ts = Timestamp::from_nanos(1_000);
        let shifted = ts.sub_timedelta(Timedelta::NANOS_PER_MICRO);
        assert_eq!(shifted.nanos, 0);
    }

    #[test]
    fn timestamp_sub_timestamp_returns_timedelta_nanos() {
        let t0 = Timestamp::from_nanos(0);
        let t1 = Timestamp::from_nanos(Timedelta::NANOS_PER_HOUR);
        assert_eq!(t1.sub_timestamp(&t0), Timedelta::NANOS_PER_HOUR);
        assert_eq!(t0.sub_timestamp(&t1), -Timedelta::NANOS_PER_HOUR);
    }

    #[test]
    fn timestamp_sub_timestamp_nat_propagates() {
        let ts = Timestamp::from_nanos(1_000);
        assert_eq!(Timestamp::nat().sub_timestamp(&ts), Timedelta::NAT);
        assert_eq!(ts.sub_timestamp(&Timestamp::nat()), Timedelta::NAT);
    }

    #[test]
    fn timestamp_semantic_eq_treats_two_nat_as_equal() {
        assert!(Timestamp::nat().semantic_eq(&Timestamp::nat()));
        assert!(!Timestamp::nat().semantic_eq(&Timestamp::from_nanos(0)));
        assert!(!Timestamp::from_nanos(0).semantic_eq(&Timestamp::nat()));
    }

    #[test]
    fn timestamp_partial_cmp_orders_by_nanos_nat_is_incomparable() {
        use std::cmp::Ordering;
        let a = Timestamp::from_nanos(0);
        let b = Timestamp::from_nanos(100);
        assert_eq!(a.partial_cmp(&b), Some(Ordering::Less));
        assert_eq!(b.partial_cmp(&a), Some(Ordering::Greater));
        assert_eq!(a.partial_cmp(&a), Some(Ordering::Equal));
        assert_eq!(a.partial_cmp(&Timestamp::nat()), None);
        assert_eq!(Timestamp::nat().partial_cmp(&Timestamp::nat()), None);
    }

    #[test]
    fn time_zone_offsets_and_wall_clock_conversions_follow_pandas() {
        use crate::{
            TimeZoneError, tz_abbreviation, tz_canonical_name, tz_offset_seconds,
            tz_utc_to_wall_nanos, tz_validate, tz_wall_to_utc_nanos,
        };
        let hour = 3_600_000_000_000_i64;
        // 2024-03-10 14:30 UTC: Tokyo is +9h; New York is on EDT (-4h) after
        // 07:00 UTC that day and on EST (-5h) the day before.
        let instant = 1_710_081_000_000_000_000_i64;
        assert_eq!(tz_offset_seconds("Asia/Tokyo", instant), Ok(9 * 3_600));
        assert_eq!(tz_offset_seconds("US/Eastern", instant), Ok(-4 * 3_600));
        assert_eq!(
            tz_offset_seconds("US/Eastern", instant - 24 * hour),
            Ok(-5 * 3_600)
        );
        assert_eq!(tz_offset_seconds("+05:30", 0), Ok(19_800));
        assert_eq!(tz_offset_seconds("UTC+05:30", 0), Ok(19_800));
        assert_eq!(tz_offset_seconds("-03:00", 0), Ok(-10_800));
        assert_eq!(tz_offset_seconds("UTC", instant), Ok(0));
        assert_eq!(
            tz_utc_to_wall_nanos("Asia/Tokyo", instant),
            Ok(instant + 9 * hour)
        );
        // Wall 12:00 in New York on 2024-01-01 is 17:00 UTC, and back.
        let wall_noon = 19_723 * 24 * hour + 12 * hour;
        assert_eq!(
            tz_wall_to_utc_nanos("US/Eastern", wall_noon),
            Ok(wall_noon + 5 * hour)
        );
        assert_eq!(
            tz_utc_to_wall_nanos("US/Eastern", wall_noon + 5 * hour),
            Ok(wall_noon)
        );
        // NaT passes through both ways.
        assert_eq!(tz_wall_to_utc_nanos("US/Eastern", i64::MIN), Ok(i64::MIN));
        assert_eq!(tz_utc_to_wall_nanos("US/Eastern", i64::MIN), Ok(i64::MIN));
        // NEGATIVES: 02:30 on 2024-03-10 does not exist in New York; 01:30
        // on 2024-11-03 happens twice; unknown zones and malformed offsets
        // are pandas' UnknownTimeZoneError.
        let skipped = 19_792 * 24 * hour + 2 * hour + 30 * 60_000_000_000;
        assert_eq!(
            tz_wall_to_utc_nanos("US/Eastern", skipped),
            Err(TimeZoneError::NonExistent("2024-03-10 02:30:00".to_owned()))
        );
        let repeated = 20_030 * 24 * hour + hour + 30 * 60_000_000_000;
        assert_eq!(
            tz_wall_to_utc_nanos("US/Eastern", repeated),
            Err(TimeZoneError::Ambiguous("2024-11-03 01:30:00".to_owned()))
        );
        assert_eq!(
            tz_offset_seconds("Mars/Olympus", 0),
            Err(TimeZoneError::Unknown("Mars/Olympus".to_owned()))
        );
        assert!(tz_validate("+24:00").is_err());
        assert!(tz_validate("+5:30").is_err());
        assert!(tz_validate("Europe/Paris").is_ok());
        // pandas' names: a fixed offset is UTC+HH:MM, a zero one UTC.
        assert_eq!(tz_canonical_name("+05:30").as_deref(), Ok("UTC+05:30"));
        assert_eq!(tz_canonical_name("UTC-03:00").as_deref(), Ok("UTC-03:00"));
        assert_eq!(tz_canonical_name("+00:00").as_deref(), Ok("UTC"));
        assert_eq!(tz_canonical_name("Z").as_deref(), Ok("UTC"));
        assert_eq!(tz_canonical_name("US/Eastern").as_deref(), Ok("US/Eastern"));
        // strftime('%Z'): the abbreviation in force at the instant.
        assert_eq!(tz_abbreviation("US/Eastern", instant).as_deref(), Ok("EDT"));
        assert_eq!(
            tz_abbreviation("US/Eastern", instant - 24 * hour).as_deref(),
            Ok("EST")
        );
        assert_eq!(tz_abbreviation("+05:30", 0).as_deref(), Ok("UTC+05:30"));
    }

    /// pandas' `tz_localize(ambiguous=, nonexistent=)` for one wall time
    /// (br-frankenpandas-84w06), live pandas 2.2.3 in America/New_York:
    /// 02:30 on 2024-03-10 does not exist - shift_forward 03:00-04:00 (07:00
    /// UTC), shift_backward 01:59:59.999999999-05:00, NaT, or +1h 03:30-04:00;
    /// 01:30 on 2024-11-03 happens twice - True (DST) 05:30 UTC, False
    /// (standard) 06:30 UTC, NaT.
    #[test]
    fn tz_localize_policies_follow_pandas_84w06() {
        use super::{
            AmbiguousTime as A, NonexistentTime as N, TimeZoneError,
            tz_wall_to_utc_nanos_with as at,
        };
        let hour = 3_600_000_000_000_i64;
        let minute = 60_000_000_000_i64;
        let skipped = 19_792 * 24 * hour + 2 * hour + 30 * minute;
        let transition = 19_792 * 24 * hour + 7 * hour;
        let zone = "America/New_York";
        assert_eq!(at(zone, skipped, A::Raise, N::ShiftForward), Ok(transition));
        assert_eq!(
            at(zone, skipped, A::Raise, N::ShiftBackward),
            Ok(transition - 1)
        );
        assert_eq!(at(zone, skipped, A::Raise, N::NaT), Ok(i64::MIN));
        assert_eq!(
            at(zone, skipped, A::Raise, N::Shift(hour)),
            Ok(transition + 30 * minute)
        );
        let repeated = 20_030 * 24 * hour + hour + 30 * minute;
        assert_eq!(
            at(zone, repeated, A::Earliest, N::Raise),
            Ok(repeated + 4 * hour)
        );
        assert_eq!(
            at(zone, repeated, A::Latest, N::Raise),
            Ok(repeated + 5 * hour)
        );
        assert_eq!(at(zone, repeated, A::NaT, N::Raise), Ok(i64::MIN));
        // NEGATIVES: the policies leave a wall time that exists once alone,
        // and 'raise' still refuses as before.
        let noon = 19_723 * 24 * hour + 12 * hour;
        assert_eq!(at(zone, noon, A::NaT, N::NaT), Ok(noon + 5 * hour));
        assert_eq!(
            at(zone, skipped, A::NaT, N::Raise),
            Err(TimeZoneError::NonExistent("2024-03-10 02:30:00".to_owned()))
        );
        assert_eq!(
            at(zone, repeated, A::Raise, N::NaT),
            Err(TimeZoneError::Ambiguous("2024-11-03 01:30:00".to_owned()))
        );
    }

    /// The batch conversions answer as the per-value ones, value for value:
    /// whole-hour DST changes, Lord Howe's half hour, a fixed offset and UTC,
    /// over sorted minutes through each change, every hour's edges, random
    /// instants and NaT, under each policy (br-frankenpandas-6pqf3). NEGATIVE: 'raise' still
    /// refuses the first skipped wall time, a skipped one under 'NaT' is NaT
    /// (a reused hour's offset would place it), and a refused time's text
    /// keeps pandas' six or nine digits.
    #[test]
    fn batch_tz_conversions_match_each_value_6pqf3() {
        use super::{
            AmbiguousTime as A, NonexistentTime as N, TimeZoneError, tz_utc_to_wall_nanos,
            tz_utc_to_wall_nanos_all, tz_wall_to_utc_nanos_all, tz_wall_to_utc_nanos_with,
        };
        const HOUR: i64 = 3_600_000_000_000;
        const MINUTE: i64 = 60_000_000_000;
        const DAY: i64 = 24 * HOUR;
        let (year_start, year_end) = (19_723 * DAY, 20_089 * DAY);
        let mut values: Vec<i64> = (year_start..year_end)
            .step_by(usize::try_from(37 * MINUTE).unwrap())
            .collect();
        for hour in (year_start..year_end).step_by(usize::try_from(HOUR).unwrap()) {
            values.extend([hour - 1, hour, hour + 1]);
        }
        for change_day in [19_792, 20_030, 19_813, 20_023, 19_820, 20_002] {
            values.extend((0..2 * 24 * 60).map(|minute| (change_day - 1) * DAY + minute * MINUTE));
        }
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..3_000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            values.push(i64::try_from(state >> 2).unwrap() - 2_000_000_000_000_000_000);
        }
        values.extend([i64::MIN, 19_792 * DAY, i64::MIN]);
        let policies = [
            (A::NaT, N::NaT),
            (A::Earliest, N::ShiftForward),
            (A::Latest, N::ShiftBackward),
            (A::NaT, N::Shift(30 * MINUTE)),
        ];
        for zone in [
            "US/Eastern",
            "Europe/London",
            "Australia/Lord_Howe",
            "+05:30",
            "UTC",
        ] {
            let one_by_one: Result<Vec<i64>, TimeZoneError> = values
                .iter()
                .map(|&nanos| tz_utc_to_wall_nanos(zone, nanos))
                .collect();
            assert_eq!(
                tz_utc_to_wall_nanos_all(zone, &values),
                one_by_one,
                "{zone}"
            );
            for (ambiguous, nonexistent) in policies {
                let one_by_one: Result<Vec<i64>, TimeZoneError> = values
                    .iter()
                    .map(|&wall| tz_wall_to_utc_nanos_with(zone, wall, ambiguous, nonexistent))
                    .collect();
                assert_eq!(
                    tz_wall_to_utc_nanos_all(zone, &values, ambiguous, nonexistent),
                    one_by_one,
                    "{zone} {ambiguous:?} {nonexistent:?}"
                );
            }
            let one_by_one: Result<Vec<i64>, TimeZoneError> = values
                .iter()
                .map(|&wall| tz_wall_to_utc_nanos_with(zone, wall, A::Raise, N::Raise))
                .collect();
            assert_eq!(
                tz_wall_to_utc_nanos_all(zone, &values, A::Raise, N::Raise),
                one_by_one,
                "{zone} raise"
            );
        }
        let skipped = 19_792 * DAY + 2 * HOUR + 30 * MINUTE;
        // 01:10 to 03:30 by 20 minutes: 02:00-03:00 is skipped.
        let run: Vec<i64> = (0..8)
            .map(|step| 19_792 * DAY + HOUR + 10 * MINUTE + step * 20 * MINUTE)
            .collect();
        assert_eq!(
            tz_wall_to_utc_nanos_all("US/Eastern", &run, A::Raise, N::Raise),
            Err(TimeZoneError::NonExistent("2024-03-10 02:10:00".to_owned()))
        );
        let placed = tz_wall_to_utc_nanos_all("US/Eastern", &run, A::Raise, N::NaT).unwrap();
        let expected: Vec<i64> = run
            .iter()
            .enumerate()
            .map(|(step, &wall)| match step {
                0..3 => wall + 5 * HOUR,
                3..6 => i64::MIN,
                _ => wall + 4 * HOUR,
            })
            .collect();
        assert_eq!(placed, expected);
        // Lord Howe's half-hour gap (02:00 -> 02:30 on 2024-10-06): pandas
        // moves 02:10 up to 03:00 (+11:00) or back to 01:59:59.999999999
        // (+10:30), not to the gap's end.
        let howe = 20_002 * DAY + 2 * HOUR + 10 * MINUTE;
        assert_eq!(
            tz_wall_to_utc_nanos_all("Australia/Lord_Howe", &[howe], A::Raise, N::ShiftForward),
            Ok(vec![20_002 * DAY - 8 * HOUR])
        );
        assert_eq!(
            tz_wall_to_utc_nanos_all("Australia/Lord_Howe", &[howe], A::Raise, N::ShiftBackward),
            Ok(vec![20_002 * DAY - 8 * HOUR - 30 * MINUTE - 1])
        );
        for (wall, text) in [
            (skipped + 500_000_000, "2024-03-10 02:30:00.500000"),
            (skipped + 1, "2024-03-10 02:30:00.000000001"),
        ] {
            assert_eq!(
                tz_wall_to_utc_nanos_all("US/Eastern", &[wall], A::Raise, N::Raise),
                Err(TimeZoneError::NonExistent(text.to_owned()))
            );
        }
    }

    #[test]
    fn timestamp_display_matches_phase2_debug_format() {
        assert_eq!(Timestamp::from_nanos(42).to_string(), "Timestamp[42, UTC]");
        assert_eq!(
            Timestamp::from_nanos_tz(42, "US/Eastern").to_string(),
            "Timestamp[42, US/Eastern]"
        );
        assert_eq!(Timestamp::nat().to_string(), "NaT");
    }

    #[test]
    fn a_naive_timestamp_cell_casts_to_its_str_srzqw() {
        // astype(str) of an object column's naive Timestamp is str(Timestamp)
        // - its own fraction, none when whole - not the 'Timestamp[<nanos>]'
        // placeholder (br-frankenpandas-srzqw).
        let text = |nanos: i64| cast_scalar(&Scalar::Datetime64(nanos), DType::Utf8);
        let midnight = 1_711_929_600_000_000_000;
        assert_eq!(
            text(midnight),
            Ok(Scalar::Utf8("2024-04-01 00:00:00".into()))
        );
        assert_eq!(
            text(midnight + 1_000),
            Ok(Scalar::Utf8("2024-04-01 00:00:00.000001".into()))
        );
        assert_eq!(
            text(midnight + 1),
            Ok(Scalar::Utf8("2024-04-01 00:00:00.000000001".into()))
        );
        assert_eq!(
            text(-1),
            Ok(Scalar::Utf8("1969-12-31 23:59:59.999999999".into()))
        );
        assert_eq!(text(Timestamp::NAT), Ok(Scalar::Utf8("NaT".into())));
        // The zoned spelling is the same wall clock and its offset.
        assert_eq!(
            crate::timestamp_text_in_zone(midnight, "US/Eastern"),
            "2024-03-31 20:00:00-04:00"
        );
    }

    #[test]
    fn timestamp_value_and_unit_match_pandas_l0edr() {
        let ts = Timestamp::from_nanos(1_000_000_123);
        assert_eq!(ts.value(), 1_000_000_123);
        assert_eq!(ts.unit(), Some("ns"));

        let nat = Timestamp::nat();
        assert_eq!(nat.value(), Timestamp::NAT);
        assert_eq!(nat.unit(), None);
    }

    #[test]
    fn timestamp_numpy_datetime64_materializers_match_value_twksi() {
        let ts = Timestamp::from_nanos(1_000_000_123);
        assert_eq!(ts.asm8(), ts.value());
        assert_eq!(ts.to_datetime64(), ts.value());
        assert_eq!(ts.to_numpy(), ts.value());

        let nat = Timestamp::nat();
        assert_eq!(nat.asm8(), Timestamp::NAT);
        assert_eq!(nat.to_datetime64(), Timestamp::NAT);
        assert_eq!(nat.to_numpy(), Timestamp::NAT);
    }

    #[test]
    fn timestamp_timestamp_accessor_matches_pandas_microsecond_rounding_py0h3() {
        assert_eq!(Timestamp::from_nanos(0).timestamp(), Ok(0.0));
        assert_eq!(Timestamp::from_nanos(1_500_000_000).timestamp(), Ok(1.5));
        assert_eq!(Timestamp::from_nanos(500).timestamp(), Ok(0.0));
        assert_eq!(Timestamp::from_nanos(501).timestamp(), Ok(0.000001));
        assert_eq!(Timestamp::from_nanos(2_500).timestamp(), Ok(0.000003));

        assert!(matches!(
            Timestamp::from_nanos(-500).timestamp(),
            Ok(value) if value == -0.0 && value.is_sign_negative()
        ));
        assert_eq!(Timestamp::from_nanos(-2_500).timestamp(), Ok(-0.000003));
        assert_eq!(
            Timestamp::nat().timestamp(),
            Err(TypeError::ValueIsMissing {
                kind: NullKind::NaT,
            })
        );
    }

    #[test]
    fn timestamp_roundtrips_through_serde_json() {
        let naive = Timestamp::from_nanos(1_700_000_000_000_000_000);
        let json = serde_json::to_string(&naive).expect("serialize");
        let back: Timestamp = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(naive, back);

        let tz_aware = Timestamp::from_nanos_tz(1_700_000_000_000_000_000, "US/Eastern");
        let json = serde_json::to_string(&tz_aware).expect("serialize");
        let back: Timestamp = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(tz_aware, back);
    }

    #[test]
    fn timestamp_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Timestamp>();
    }

    // ── Timestamp rounding tests (br-frankenpandas-5h6n) ────────────────

    #[test]
    fn timestamp_pre_epoch_accessors_floor_not_truncate() {
        // br-frankenpandas-wkjtw: pre-1970 instants with a sub-day part used to
        // truncate toward zero, landing on the wrong calendar day. -1 ns is
        // 1969-12-31 23:59:59.999999999 UTC.
        let ts = Timestamp::from_nanos(-1);
        assert_eq!(ts.year(), Some(1969));
        assert_eq!(ts.month(), Some(12));
        assert_eq!(ts.day(), Some(31));
        assert_eq!(ts.hour(), Some(23));
        assert_eq!(ts.minute(), Some(59));
        assert_eq!(ts.second(), Some(59));
        assert_eq!(ts.microsecond(), Some(999_999));
        assert_eq!(ts.nanosecond(), Some(999));
        // 1969-12-31 is a Wednesday (pandas Monday=0 -> 2).
        assert_eq!(ts.dayofweek(), Some(2));

        // 1969-12-31 12:00:00 — the classic truncation case (-43200 s).
        let noon = Timestamp::from_nanos(-43200 * Timedelta::NANOS_PER_SEC);
        assert_eq!(noon.year(), Some(1969));
        assert_eq!(noon.month(), Some(12));
        assert_eq!(noon.day(), Some(31));
        assert_eq!(noon.hour(), Some(12));

        // Exact midnight pre-epoch was already correct; keep it green.
        let midnight = Timestamp::from_nanos(-Timedelta::NANOS_PER_DAY);
        assert_eq!(midnight.year(), Some(1969));
        assert_eq!(midnight.day(), Some(31));
        assert_eq!(midnight.hour(), Some(0));
    }

    #[test]
    fn timestamp_floor_to_rounds_down() {
        // 12:34:56 → floor by 1H → 12:00:00
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let twelve_thirty_four =
            twelve_h + Timedelta::NANOS_PER_MIN * 34 + Timedelta::NANOS_PER_SEC * 56;
        let ts = Timestamp::from_nanos(twelve_thirty_four);
        let floored = ts.floor_to(h);
        assert_eq!(floored.nanos, twelve_h);
    }

    #[test]
    fn timestamp_floor_to_handles_already_aligned() {
        // 12:00:00 floored by 1H → 12:00:00 (no change).
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let ts = Timestamp::from_nanos(twelve_h);
        assert_eq!(ts.floor_to(h).nanos, twelve_h);
    }

    #[test]
    fn timestamp_floor_to_handles_negative_nanos() {
        // -100 ns floored by 60 ns:
        //   div_euclid(-100, 60) = -2 (since -2*60=-120, rem=20 ≥ 0).
        //   result = -2 * 60 = -120.
        let ts = Timestamp::from_nanos(-100);
        assert_eq!(ts.floor_to(60).nanos, -120);
    }

    #[test]
    fn timestamp_floor_to_returns_nat_on_axis_underflow_30hdi() {
        let ts = Timestamp::from_nanos(i64::MIN + 1);
        assert!(ts.floor_to(10).is_nat());

        let safe = Timestamp::from_nanos(i64::MIN + 10);
        assert_eq!(safe.floor_to(10).nanos, i64::MIN + 8);

        let tz = Timestamp::from_nanos_tz(-100, "UTC").floor_to(60);
        assert_eq!(tz.nanos, -120);
        assert_eq!(tz.tz.as_deref(), Some("UTC"));
    }

    #[test]
    fn timestamp_ceil_to_rounds_up() {
        // 12:34:56 → ceil by 1H → 13:00:00.
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let thirteen_h = h * 13;
        let twelve_thirty_four =
            twelve_h + Timedelta::NANOS_PER_MIN * 34 + Timedelta::NANOS_PER_SEC * 56;
        let ts = Timestamp::from_nanos(twelve_thirty_four);
        assert_eq!(ts.ceil_to(h).nanos, thirteen_h);
    }

    #[test]
    fn timestamp_ceil_to_no_op_on_aligned() {
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let ts = Timestamp::from_nanos(twelve_h);
        assert_eq!(ts.ceil_to(h).nanos, twelve_h);
    }

    #[test]
    fn timestamp_round_to_rounds_to_nearest() {
        // 12:30:01 (one second past the half-hour): round to 1H → 13:00:00.
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let twelve_thirty_one_sec =
            twelve_h + Timedelta::NANOS_PER_MIN * 30 + Timedelta::NANOS_PER_SEC;
        let ts = Timestamp::from_nanos(twelve_thirty_one_sec);
        assert_eq!(ts.round_to(h).nanos, h * 13);

        // 12:29:59 (one second before half): round to 1H → 12:00:00.
        let twelve_twenty_nine_sec =
            twelve_h + Timedelta::NANOS_PER_MIN * 29 + Timedelta::NANOS_PER_SEC * 59;
        let ts = Timestamp::from_nanos(twelve_twenty_nine_sec);
        assert_eq!(ts.round_to(h).nanos, twelve_h);
    }

    #[test]
    fn timestamp_round_to_bankers_tie_to_even() {
        // Tie cases: rem == unit/2 exactly. Pick even-multiple floor.
        // unit=10, so half=5. nanos=5: floor=0 (even), so → 0.
        // nanos=15: floor=1 (odd), so → 20.
        // nanos=25: floor=2 (even), so → 20.
        // nanos=35: floor=3 (odd), so → 40.
        assert_eq!(Timestamp::from_nanos(5).round_to(10).nanos, 0);
        assert_eq!(Timestamp::from_nanos(15).round_to(10).nanos, 20);
        assert_eq!(Timestamp::from_nanos(25).round_to(10).nanos, 20);
        assert_eq!(Timestamp::from_nanos(35).round_to(10).nanos, 40);
    }

    #[test]
    fn timestamp_round_to_zero_unit_returns_nat() {
        let ts = Timestamp::from_nanos(100);
        assert!(ts.round_to(0).is_nat());
        assert!(ts.floor_to(0).is_nat());
        assert!(ts.ceil_to(0).is_nat());
    }

    #[test]
    fn timestamp_round_to_negative_unit_returns_nat() {
        let ts = Timestamp::from_nanos(100);
        assert!(ts.round_to(-10).is_nat());
        assert!(ts.floor_to(-10).is_nat());
        assert!(ts.ceil_to(-10).is_nat());
    }

    #[test]
    fn timestamp_rounding_propagates_nat() {
        let nat = Timestamp::nat();
        assert!(nat.floor_to(60).is_nat());
        assert!(nat.ceil_to(60).is_nat());
        assert!(nat.round_to(60).is_nat());
    }

    #[test]
    fn timestamp_rounding_preserves_tz() {
        let ts = Timestamp::from_nanos_tz(100, "US/Eastern");
        assert_eq!(ts.floor_to(60).tz.as_deref(), Some("US/Eastern"));
        assert_eq!(ts.ceil_to(60).tz.as_deref(), Some("US/Eastern"));
        assert_eq!(ts.round_to(60).tz.as_deref(), Some("US/Eastern"));
    }

    // ── Timestamp string-unit rounding tests (br-frankenpandas-lbsx) ────

    #[test]
    fn timestamp_floor_to_unit_h_rounds_to_hour() {
        let h = Timedelta::NANOS_PER_HOUR;
        let twelve_h = h * 12;
        let twelve_thirty_four =
            twelve_h + Timedelta::NANOS_PER_MIN * 34 + Timedelta::NANOS_PER_SEC * 56;
        let ts = Timestamp::from_nanos(twelve_thirty_four);
        assert_eq!(ts.floor_to_unit("H").nanos, twelve_h);
        assert_eq!(ts.floor_to_unit("h").nanos, twelve_h);
        assert_eq!(ts.floor_to_unit("hour").nanos, twelve_h);
        assert_eq!(ts.floor_to_unit("hours").nanos, twelve_h);
        assert_eq!(ts.floor_to_unit("hr").nanos, twelve_h);
    }

    #[test]
    fn timestamp_ceil_to_unit_d_rounds_to_day() {
        // 12:34:56 → ceil to 1 day → 24:00:00 (next day).
        let h = Timedelta::NANOS_PER_HOUR;
        let d = Timedelta::NANOS_PER_DAY;
        let twelve_thirty_four = h * 12 + Timedelta::NANOS_PER_MIN * 34;
        let ts = Timestamp::from_nanos(twelve_thirty_four);
        assert_eq!(ts.ceil_to_unit("D").nanos, d);
        assert_eq!(ts.ceil_to_unit("day").nanos, d);
        assert_eq!(ts.ceil_to_unit("days").nanos, d);
    }

    #[test]
    fn timestamp_round_to_unit_min_rounds_to_minute() {
        // 12:34:31 → round to 1 minute → 12:35:00.
        let m = Timedelta::NANOS_PER_MIN;
        let twelve_thirty_four_thirty_one =
            Timedelta::NANOS_PER_HOUR * 12 + m * 34 + Timedelta::NANOS_PER_SEC * 31;
        let ts = Timestamp::from_nanos(twelve_thirty_four_thirty_one);
        let expected = Timedelta::NANOS_PER_HOUR * 12 + m * 35;
        assert_eq!(ts.round_to_unit("min").nanos, expected);
        assert_eq!(ts.round_to_unit("T").nanos, expected); // pandas pre-2.2 alias
        assert_eq!(ts.round_to_unit("minute").nanos, expected);
    }

    #[test]
    fn timestamp_floor_ceil_round_aliases_match_unit_methods_li897() {
        let ts = Timestamp::from_nanos(
            Timedelta::NANOS_PER_HOUR * 12
                + Timedelta::NANOS_PER_MIN * 34
                + Timedelta::NANOS_PER_SEC * 31,
        );

        assert_eq!(ts.floor("H"), ts.floor_to_unit("H"));
        assert_eq!(ts.ceil("D"), ts.ceil_to_unit("D"));
        assert_eq!(ts.round("min"), ts.round_to_unit("min"));
    }

    #[test]
    fn timestamp_normalize_floors_to_day_and_preserves_tz_455op() {
        let ts = Timestamp::from_nanos_tz(
            Timedelta::NANOS_PER_DAY * 3
                + Timedelta::NANOS_PER_HOUR * 12
                + Timedelta::NANOS_PER_MIN * 34,
            "US/Eastern",
        );
        let normalized = ts.normalize();

        assert_eq!(normalized.nanos, Timedelta::NANOS_PER_DAY * 3);
        assert_eq!(normalized.tz.as_deref(), Some("US/Eastern"));
        assert!(Timestamp::nat().normalize().is_nat());
        for nanos in [
            i64::MIN + 1,
            -Timedelta::NANOS_PER_DAY - 1,
            -Timedelta::NANOS_PER_DAY,
            -1,
            0,
            Timedelta::NANOS_PER_DAY - 1,
            Timedelta::NANOS_PER_DAY,
            i64::MAX,
        ] {
            let timestamp = Timestamp::from_nanos(nanos);
            assert_eq!(timestamp.normalize(), timestamp.floor_to_unit("D"));
        }
    }

    #[test]
    #[ignore = "foreground profile-first A/B"]
    fn timestamp_normalize_direct_day_profile_dk721() {
        use std::{hint::black_box, time::Instant};

        fn former(timestamp: &Timestamp) -> Timestamp {
            timestamp.floor_to_unit("D")
        }

        fn candidate(timestamp: &Timestamp) -> Timestamp {
            timestamp.normalize()
        }

        fn elapsed(input: &[Timestamp], normalize: impl Fn(&Timestamp) -> Timestamp) -> u128 {
            let started = Instant::now();
            let mut checksum = 0_u64;
            for timestamp in input {
                let normalized = normalize(black_box(timestamp));
                checksum = checksum.rotate_left(7) ^ normalized.nanos as u64;
            }
            black_box(checksum);
            started.elapsed().as_nanos()
        }

        fn percentile(samples: &mut [u128], percent: usize) -> u128 {
            samples.sort_unstable();
            let rank = (samples.len() * percent).div_ceil(100).saturating_sub(1);
            samples[rank]
        }

        let parity_cases = [
            Timestamp::nat(),
            Timestamp::from_nanos(i64::MIN + 1),
            Timestamp::from_nanos(-Timedelta::NANOS_PER_DAY - 1),
            Timestamp::from_nanos(-Timedelta::NANOS_PER_DAY),
            Timestamp::from_nanos(-1),
            Timestamp::from_nanos(0),
            Timestamp::from_nanos(Timedelta::NANOS_PER_DAY - 1),
            Timestamp::from_nanos(Timedelta::NANOS_PER_DAY),
            Timestamp::from_nanos(i64::MAX),
            Timestamp::from_nanos_tz(-1, "US/Eastern"),
            Timestamp::from_nanos_tz(
                Timedelta::NANOS_PER_DAY + Timedelta::NANOS_PER_HOUR,
                "Asia/Tokyo",
            ),
        ];
        for timestamp in &parity_cases {
            assert_eq!(former(timestamp), candidate(timestamp));
            assert_eq!(timestamp.normalize(), former(timestamp));
        }

        const ROWS: usize = 16_384;
        const SAMPLES: usize = 20;
        let input = (0..ROWS)
            .map(|index| {
                let day = index as i64 % 4_096 - 2_048;
                let offset = ((index as u64).wrapping_mul(6_364_136_223_846_793_005_u64)
                    % Timedelta::NANOS_PER_DAY as u64) as i64;
                Timestamp::from_nanos(day * Timedelta::NANOS_PER_DAY + offset)
            })
            .collect::<Vec<_>>();
        for timestamp in &input {
            assert_eq!(former(timestamp), candidate(timestamp));
        }

        for _ in 0..3 {
            black_box(elapsed(&input, former));
            black_box(elapsed(&input, candidate));
        }

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut candidate_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample % 2 == 0 {
                former_ns.push(elapsed(&input, former));
                candidate_ns.push(elapsed(&input, candidate));
            } else {
                candidate_ns.push(elapsed(&input, candidate));
                former_ns.push(elapsed(&input, former));
            }
        }

        let mut former_sorted = former_ns.clone();
        let mut candidate_sorted = candidate_ns.clone();
        let former_p50 = percentile(&mut former_sorted, 50);
        let former_p95 = percentile(&mut former_sorted, 95);
        let former_p99 = percentile(&mut former_sorted, 99);
        let candidate_p50 = percentile(&mut candidate_sorted, 50);
        let candidate_p95 = percentile(&mut candidate_sorted, 95);
        let candidate_p99 = percentile(&mut candidate_sorted, 99);
        println!(
            "TIMESTAMP_NORMALIZE_DIRECT_DAY rows={ROWS} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} speedup_p50={:.6} former_p95_ns={former_p95} candidate_p95_ns={candidate_p95} speedup_p95={:.6} former_p99_ns={former_p99} candidate_p99_ns={candidate_p99} speedup_p99={:.6} former_samples={former_ns:?} candidate_samples={candidate_ns:?}",
            former_p50 as f64 / candidate_p50 as f64,
            former_p95 as f64 / candidate_p95 as f64,
            former_p99 as f64 / candidate_p99 as f64,
        );
    }

    #[test]
    fn timestamp_unit_rounding_unknown_unit_returns_nat() {
        let ts = Timestamp::from_nanos(100);
        assert!(ts.floor_to_unit("fortnight").is_nat());
        assert!(ts.ceil_to_unit("century").is_nat());
        assert!(ts.round_to_unit("xyz").is_nat());
    }

    /// pd.Timestamp('2024-03-15 13:47:21').round('15min') is 13:45 (a
    /// multiple of a unit was unknown here: NaT).
    #[test]
    fn timestamp_rounding_reads_a_multiple_of_a_unit_3agof() {
        let (min, sec) = (Timedelta::NANOS_PER_MIN, Timedelta::NANOS_PER_SEC);
        let base = 1_710_460_800 * sec; // 2024-03-15 00:00:00
        let ts = Timestamp::from_nanos(base + 13 * Timedelta::NANOS_PER_HOUR + 47 * min + 21 * sec);
        let at = |minutes: i64, seconds: i64| base + minutes * min + seconds * sec;
        assert_eq!(ts.round("15min").nanos, at(13 * 60 + 45, 0));
        assert_eq!(ts.floor("15min").nanos, at(13 * 60 + 45, 0));
        assert_eq!(ts.ceil("15min").nanos, at(14 * 60, 0));
        assert_eq!(ts.round("30s").nanos, at(13 * 60 + 47, 30));
        assert_eq!(ts.ceil("1D").nanos, base + Timedelta::NANOS_PER_DAY);
        // 2024-03-15 is 19797 days after the epoch: the 7-day floor is day
        // 19796 (2024-03-14), as pandas'.
        assert_eq!(ts.floor("7D").nanos, 19_796 * Timedelta::NANOS_PER_DAY);
        // NEGATIVE: a calendar frequency is no fixed length.
        assert!(ts.round("ME").is_nat());
    }

    #[test]
    fn timestamp_unit_rounding_propagates_nat() {
        let nat = Timestamp::nat();
        assert!(nat.floor_to_unit("H").is_nat());
        assert!(nat.ceil_to_unit("H").is_nat());
        assert!(nat.round_to_unit("H").is_nat());
    }

    #[test]
    fn timestamp_unit_rounding_preserves_tz() {
        let ts = Timestamp::from_nanos_tz(Timedelta::NANOS_PER_HOUR * 12 + 100, "US/Eastern");
        assert_eq!(ts.floor_to_unit("H").tz.as_deref(), Some("US/Eastern"));
        assert_eq!(ts.ceil_to_unit("H").tz.as_deref(), Some("US/Eastern"));
        assert_eq!(ts.round_to_unit("H").tz.as_deref(), Some("US/Eastern"));
    }

    #[test]
    fn timedelta_unit_to_nanos_is_now_public_and_matches_pandas_aliases() {
        // Public surface check: pandas alias core set.
        assert_eq!(
            Timedelta::unit_to_nanos("W"),
            Some(Timedelta::NANOS_PER_WEEK)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("D"),
            Some(Timedelta::NANOS_PER_DAY)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("H"),
            Some(Timedelta::NANOS_PER_HOUR)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("min"),
            Some(Timedelta::NANOS_PER_MIN)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("s"),
            Some(Timedelta::NANOS_PER_SEC)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("ms"),
            Some(Timedelta::NANOS_PER_MILLI)
        );
        assert_eq!(
            Timedelta::unit_to_nanos("us"),
            Some(Timedelta::NANOS_PER_MICRO)
        );
        assert_eq!(Timedelta::unit_to_nanos("ns"), Some(1));
        // Empty string → days (pandas default).
        assert_eq!(Timedelta::unit_to_nanos(""), Some(Timedelta::NANOS_PER_DAY));
        // Unknown alias → None.
        assert_eq!(Timedelta::unit_to_nanos("century"), None);
    }

    #[test]
    fn timestamp_isoformat_basic() {
        let ts = Timestamp::from_nanos(0);
        assert_eq!(ts.isoformat(), "1970-01-01T00:00:00");

        let ts_utc = Timestamp::from_nanos_tz(0, "UTC");
        assert_eq!(ts_utc.isoformat(), "1970-01-01T00:00:00+00:00");

        let ts_fixed_offset = Timestamp::from_nanos_tz(0, "UTC+05:30");
        assert_eq!(
            ts_fixed_offset.isoformat(),
            "1970-01-01T05:30:00+05:30",
            "a fixed-offset timestamp must render local wall time rather than a UTC instant with an annotation"
        );

        let ts_tz = Timestamp::from_nanos_tz(
            Timedelta::NANOS_PER_DAY
                + Timedelta::NANOS_PER_HOUR * 14
                + Timedelta::NANOS_PER_MIN * 30,
            "America/New_York",
        );
        assert_eq!(ts_tz.isoformat(), "1970-01-02T09:30:00-05:00");

        assert_eq!(Timestamp::nat().isoformat(), "NaT");
    }

    #[test]
    fn timestamp_isoformat_pre_epoch_subsecond_uses_floor_day_263m5() {
        assert_eq!(
            Timestamp::from_nanos(-1).isoformat(),
            "1969-12-31T23:59:59.999999999"
        );
        assert_eq!(
            Timestamp::from_nanos(-Timedelta::NANOS_PER_SEC).isoformat(),
            "1969-12-31T23:59:59"
        );
        assert_eq!(
            Timestamp::from_nanos(-Timedelta::NANOS_PER_DAY).isoformat(),
            "1969-12-31T00:00:00"
        );
        assert_eq!(
            Timestamp::from_nanos_tz(-1, "UTC").isoformat(),
            "1969-12-31T23:59:59.999999999+00:00"
        );
    }

    #[test]
    fn timestamp_isoformat_preserves_nanosecond_fraction_4r99y() {
        assert_eq!(
            Timestamp::from_nanos(123_456_789).isoformat(),
            "1970-01-01T00:00:00.123456789"
        );
        assert_eq!(
            Timestamp::from_nanos(123_456_000).isoformat(),
            "1970-01-01T00:00:00.123456"
        );
        assert_eq!(
            Timestamp::from_nanos(123_000_000).isoformat(),
            "1970-01-01T00:00:00.123000"
        );
        assert_eq!(
            Timestamp::from_nanos_tz(1, "UTC").isoformat(),
            "1970-01-01T00:00:00.000000001+00:00"
        );
    }

    fn timestamp_isoformat_former_q8g50(timestamp: &Timestamp) -> String {
        if timestamp.is_nat() {
            return "NaT".to_owned();
        }
        let Some(tz) = &timestamp.tz else {
            return Timestamp::from_nanos(timestamp.nanos).isoformat();
        };
        if let Ok(offset_secs) = crate::tz_offset_seconds(tz, timestamp.nanos)
            && let Some(display_nanos) = timestamp
                .nanos
                .checked_add(i64::from(offset_secs) * Timedelta::NANOS_PER_SEC)
        {
            let base = Timestamp::from_nanos(display_nanos).isoformat();
            let sign = if offset_secs < 0 { '-' } else { '+' };
            let total_minutes = offset_secs.unsigned_abs() / 60;
            return format!(
                "{base}{sign}{:02}:{:02}",
                total_minutes / 60,
                total_minutes % 60
            );
        }
        let base = Timestamp::from_nanos(timestamp.nanos).isoformat();
        format!("{base}[{tz}]")
    }

    #[test]
    fn timestamp_isoformat_one_buffer_matches_former_q8g50() {
        let nanos = [
            Timestamp::NAT,
            -Timedelta::NANOS_PER_DAY - 1,
            -Timedelta::NANOS_PER_SEC,
            -1,
            0,
            1,
            123_456_000,
            123_456_789,
            i64::MAX,
        ];
        let timezones = [
            None,
            Some("UTC"),
            Some("America/New_York"),
            Some(""),
            Some("Etc/Γ"),
        ];
        for value in nanos {
            for timezone in timezones {
                let timestamp = Timestamp {
                    nanos: value,
                    tz: timezone.map(str::to_owned),
                };
                assert_eq!(
                    timestamp.isoformat(),
                    timestamp_isoformat_former_q8g50(&timestamp),
                    "nanos={value} timezone={timezone:?}"
                );
            }
        }
    }

    #[test]
    #[ignore = "foreground release A/B only"]
    fn timestamp_isoformat_one_buffer_ab_q8g50() {
        use std::{hint::black_box, time::Instant};

        const ITEMS: usize = 8_192;
        const SAMPLES: usize = 10;

        fn elapsed(values: &[Timestamp], render: fn(&Timestamp) -> String) -> u128 {
            let started = Instant::now();
            let mut checksum = 0usize;
            for timestamp in black_box(values) {
                checksum = checksum.wrapping_add(black_box(render(black_box(timestamp))).len());
            }
            black_box(checksum);
            started.elapsed().as_nanos()
        }

        let values = (0..ITEMS)
            .map(|idx| {
                let nanos = (idx as i64 - ITEMS as i64 / 2) * 1_000_123_456_789;
                let timezone = if idx.is_multiple_of(2) {
                    "UTC"
                } else {
                    "America/New_York"
                };
                Timestamp::from_nanos_tz(nanos, timezone)
            })
            .collect::<Vec<_>>();
        for timestamp in &values {
            assert_eq!(
                timestamp.isoformat(),
                timestamp_isoformat_former_q8g50(timestamp)
            );
        }

        black_box(elapsed(&values, timestamp_isoformat_former_q8g50));
        black_box(elapsed(&values, Timestamp::isoformat));

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut one_buffer_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample.is_multiple_of(2) {
                former_ns.push(elapsed(&values, timestamp_isoformat_former_q8g50));
                one_buffer_ns.push(elapsed(&values, Timestamp::isoformat));
            } else {
                one_buffer_ns.push(elapsed(&values, Timestamp::isoformat));
                former_ns.push(elapsed(&values, timestamp_isoformat_former_q8g50));
            }
        }
        former_ns.sort_unstable();
        one_buffer_ns.sort_unstable();
        let former_p50 = former_ns[SAMPLES / 2];
        let one_buffer_p50 = one_buffer_ns[SAMPLES / 2];
        println!(
            "timestamp_isoformat_one_buffer_ab items={ITEMS} samples={SAMPLES} former_p50_ns={former_p50} one_buffer_p50_ns={one_buffer_p50} speedup={:.6}x",
            former_p50 as f64 / one_buffer_p50 as f64
        );
        println!("former_samples_ns={former_ns:?}");
        println!("one_buffer_samples_ns={one_buffer_ns:?}");
    }

    #[test]
    fn timestamp_strftime_basic() {
        let ts = Timestamp::from_nanos(
            Timedelta::NANOS_PER_DAY * 365
                + Timedelta::NANOS_PER_HOUR * 9
                + Timedelta::NANOS_PER_MIN * 15,
        );
        assert_eq!(ts.strftime("%Y-%m-%d"), "1971-01-01");
        assert_eq!(ts.strftime("%H:%M:%S"), "09:15:00");
        assert_eq!(ts.strftime("%Y/%m/%d %H:%M"), "1971/01/01 09:15");
        // TEST-CHANGE: this pinned `%%Y` -> `%1971`; Python (CPython 3.13,
        // measured) prints `%%` as a literal `%` and echoes unknown `%Q`.
        assert_eq!(ts.strftime("%%Y|%%%m|%Q|%|λ"), "%Y|%01|%Q|%|λ");
        assert_eq!(Timestamp::nat().strftime("%Y-%m-%d"), "NaT");
    }

    #[test]
    fn strftime_follows_python_directives_and_zones() {
        // 1971-01-01 09:15 (a Friday; ISO week 53 of 1970). Expected texts
        // are CPython 3.13's datetime.strftime on Linux.
        let ts = Timestamp::from_nanos(
            Timedelta::NANOS_PER_DAY * 365
                + Timedelta::NANOS_PER_HOUR * 9
                + Timedelta::NANOS_PER_MIN * 15,
        );
        assert_eq!(
            ts.strftime("%-d %_m %^a %e %k %l %P %C %g %D %F %T %R %r %h %n %t|"),
            "1  1 FRI  1  9  9 am 19 70 01/01/71 1971-01-01 09:15:00 09:15 09:15:00 AM Jan \n \t|"
        );
        assert_eq!(
            ts.strftime("%a %A %b %B %c|%x %X|%I %p %j %U %W %w %y"),
            "Fri Friday Jan January Fri Jan  1 09:15:00 1971|01/01/71 09:15:00|09 AM 001 00 00 5 71"
        );
        // 2021-01-03: a Sunday, ISO 2020-W53-7.
        let sunday = Timestamp::parse("2021-01-03").expect("date");
        assert_eq!(sunday.strftime("%G-%V-%u %U %W %j"), "2020-53-7 01 00 003");
        // Microseconds only; a trailing lone percent stays; naive %z / %Z empty.
        let fraction = Timestamp::parse("2024-03-05 14:07:09.123456789").expect("ts");
        assert_eq!(fraction.strftime("%f|%z|%Z|abc%"), "123456|||abc%");
        // A tz-aware Timestamp prints its wall clock and zone.
        let eastern = Timestamp::from_nanos_tz(fraction.nanos, "US/Eastern");
        assert_eq!(
            eastern.strftime("%Y-%m-%d %H:%M %z %Z"),
            "2024-03-05 09:07 -0500 EST"
        );
        assert_eq!(
            crate::strftime_in_zone(fraction.nanos, "%H:%M %z", Some("+05:30")),
            "19:37 +0530"
        );
    }

    #[test]
    fn timestamp_strftime_floors_pre_epoch_instants_1pmlp() {
        let apollo = Timestamp::parse("1969-07-20T20:17:40").unwrap();
        assert_eq!(
            apollo.strftime("%Y-%m-%d %H:%M:%S.%f"),
            "1969-07-20 20:17:40.000000"
        );

        // The smallest negative instant catches both truncation defects:
        // second flooring and day flooring.
        let one_ns_before_epoch = Timestamp::from_nanos(-1);
        assert_eq!(
            one_ns_before_epoch.strftime("%Y-%m-%d %H:%M:%S.%f"),
            "1969-12-31 23:59:59.999999"
        );
    }

    #[test]
    #[ignore = "foreground normal-release attribution harness"]
    fn timestamp_strftime_one_buffer_profile_8qzbo() {
        use std::{hint::black_box, time::Instant};

        const ITEMS: usize = 8_192;
        const SAMPLES: usize = 10;
        const FORMAT: &str = "%Y-%m-%d %H:%M:%S.%f|%Y%m%d|%%Y|λ%Q";

        fn former(timestamp: &Timestamp, format: &str) -> String {
            if timestamp.is_nat() {
                return "NaT".to_string();
            }
            let total_secs = timestamp.nanos / Timedelta::NANOS_PER_SEC;
            let sub_nanos = timestamp.nanos.rem_euclid(Timedelta::NANOS_PER_SEC) as u64;

            let days_since_epoch = total_secs / 86400;
            let secs_of_day = (total_secs % 86400 + 86400) % 86400;
            let days = days_since_epoch + 719_468;
            let era = (if days >= 0 { days } else { days - 146_096 }) / 146_097;
            let doe = days - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = if m <= 2 { y + 1 } else { y };
            let hour = secs_of_day / 3600;
            let minute = (secs_of_day % 3600) / 60;
            let second = secs_of_day % 60;
            let micros = sub_nanos / 1000;

            format
                .replace("%Y", &format!("{year:04}"))
                .replace("%m", &format!("{m:02}"))
                .replace("%d", &format!("{d:02}"))
                .replace("%H", &format!("{hour:02}"))
                .replace("%M", &format!("{minute:02}"))
                .replace("%S", &format!("{second:02}"))
                .replace("%f", &format!("{micros:06}"))
        }

        fn elapsed(timestamps: &[Timestamp], formatter: fn(&Timestamp, &str) -> String) -> u128 {
            let started = Instant::now();
            let mut digest = 0_usize;
            for timestamp in timestamps {
                let value = formatter(black_box(timestamp), black_box(FORMAT));
                digest = digest.wrapping_add(value.len());
                digest ^= usize::from(value.as_bytes().first().copied().unwrap_or_default());
                black_box(value);
            }
            black_box(digest);
            started.elapsed().as_nanos()
        }

        fn percentile(samples: &mut [u128], pct: usize) -> u128 {
            samples.sort_unstable();
            let rank = (samples.len() * pct).div_ceil(100).saturating_sub(1);
            samples[rank]
        }

        let edge_timestamps = [
            Timestamp::nat(),
            Timestamp::from_nanos(i64::MIN + 1),
            Timestamp::from_nanos(-1_234_567_890),
            Timestamp::from_nanos(0),
            Timestamp::from_nanos(1_735_732_800_123_456_789),
            Timestamp::from_nanos(i64::MAX),
        ];
        let edge_formats = [
            "",
            "%Y-%m-%d %H:%M:%S.%f",
            "%Y%Y%m%m%d%d%H%H%M%M%S%S%f%f",
            "%%Y|%%%m|%Q|%|λ",
            FORMAT,
        ];
        for timestamp in &edge_timestamps {
            for format in edge_formats {
                assert_eq!(former(timestamp, format), timestamp.strftime(format));
            }
        }

        let timestamps = (0..ITEMS)
            .map(|index| {
                let centered = index as i64 - ITEMS as i64 / 2;
                Timestamp::from_nanos(centered * 987_654_321_123_456)
            })
            .collect::<Vec<_>>();
        for timestamp in &timestamps {
            assert_eq!(former(timestamp, FORMAT), timestamp.strftime(FORMAT));
        }

        black_box(elapsed(&timestamps, former));
        black_box(elapsed(&timestamps, Timestamp::strftime));

        let mut former_samples = Vec::with_capacity(SAMPLES);
        let mut public_samples = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample.is_multiple_of(2) {
                former_samples.push(elapsed(&timestamps, former));
                public_samples.push(elapsed(&timestamps, Timestamp::strftime));
            } else {
                public_samples.push(elapsed(&timestamps, Timestamp::strftime));
                former_samples.push(elapsed(&timestamps, former));
            }
        }
        let former_p50 = percentile(&mut former_samples, 50);
        let former_p95 = percentile(&mut former_samples, 95);
        let public_p50 = percentile(&mut public_samples, 50);
        let public_p95 = percentile(&mut public_samples, 95);
        println!(
            "TIMESTAMP_STRFTIME_AB items={ITEMS} samples={SAMPLES} former_p50_ns={former_p50} former_p95_ns={former_p95} public_p50_ns={public_p50} public_p95_ns={public_p95} p50_speedup={:.6} p95_speedup={:.6}",
            former_p50 as f64 / public_p50 as f64,
            former_p95 as f64 / public_p95 as f64,
        );
        println!("TIMESTAMP_STRFTIME_AB former_samples_ns={former_samples:?}");
        println!("TIMESTAMP_STRFTIME_AB public_samples_ns={public_samples:?}");
    }

    #[test]
    fn timestamp_day_name_and_month_name() {
        let ts = Timestamp::from_nanos(0);
        assert_eq!(ts.day_name(), "Thursday");
        assert_eq!(ts.month_name(), "January");

        let ts2 = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 365);
        assert_eq!(ts2.day_name(), "Friday");
        assert_eq!(ts2.month_name(), "January");

        assert_eq!(Timestamp::nat().day_name(), "NaT");
        assert_eq!(Timestamp::nat().month_name(), "NaT");
    }

    #[test]
    fn timestamp_replace_validates_components_zw0y2() {
        let ts = Timestamp::parse("2024-01-15T10:30:45.123456789").unwrap();
        let replaced = ts.replace(
            Some(2024),
            Some(2),
            Some(29),
            Some(23),
            Some(59),
            Some(58),
            Some(987_654),
            Some(321),
        );
        assert_eq!(replaced.year(), Some(2024));
        assert_eq!(replaced.month(), Some(2));
        assert_eq!(replaced.day(), Some(29));
        assert_eq!(replaced.hour(), Some(23));
        assert_eq!(replaced.minute(), Some(59));
        assert_eq!(replaced.second(), Some(58));
        assert_eq!(replaced.microsecond(), Some(987_654));
        assert_eq!(replaced.nanosecond(), Some(321));

        let tz = Timestamp::from_nanos_tz(ts.nanos, "UTC");
        assert_eq!(
            tz.replace(None, Some(2), Some(29), None, None, None, None, None)
                .tz
                .as_deref(),
            Some("UTC")
        );

        assert!(
            ts.replace(None, Some(13), None, None, None, None, None, None)
                .is_nat()
        );
        assert!(
            ts.replace(Some(2023), Some(2), Some(29), None, None, None, None, None)
                .is_nat()
        );
        assert!(
            ts.replace(None, None, None, Some(24), None, None, None, None)
                .is_nat()
        );
        assert!(
            ts.replace(None, None, None, None, Some(60), None, None, None)
                .is_nat()
        );
        assert!(
            ts.replace(None, None, None, None, None, Some(60), None, None)
                .is_nat()
        );
        assert!(
            ts.replace(None, None, None, None, None, None, Some(1_000_000), None)
                .is_nat()
        );
        assert!(
            ts.replace(None, None, None, None, None, None, None, Some(1_000))
                .is_nat()
        );
        assert!(
            Timestamp::nat()
                .replace(Some(2024), Some(1), Some(1), None, None, None, None, None)
                .is_nat()
        );
    }

    /// br-frankenpandas-dzz6x: `replace` validates every component EXCEPT the
    /// year, and i64 nanoseconds run out around year 2262. The old unchecked
    /// multiply wrapped in release mode and handed back a plausible-looking
    /// in-range instant for an unrepresentable year — the exact failure a naive
    /// implementation still produces, so each far-out year below is a real
    /// negative case, not a restatement of the code.
    #[test]
    fn timestamp_replace_returns_nat_on_nanosecond_overflow_dzz6x() {
        let ts = Timestamp::parse("2024-01-15T10:30:45.123456789").unwrap();

        for year in [3000, 10_000, 300_000, i64::MAX / 400] {
            let out = ts.replace(Some(year), None, None, None, None, None, None, None);
            assert!(
                out.is_nat(),
                "replace(year={year}) is unrepresentable in i64 ns and must be \
                 NaT, got nanos={:?} (year {:?}) — this is the silent wrap",
                out.nanos,
                out.year()
            );
        }
        for year in [-3000, -100_000, i64::MIN / 400] {
            let out = ts.replace(Some(year), None, None, None, None, None, None, None);
            assert!(out.is_nat(), "replace(year={year}) must be NaT");
        }

        // Boundary: i64 ns tops out at 106_751 days from the epoch, so 2262 is
        // representable at the start of the year and 2263 is not. This pins the
        // fix to the real limit — a guard that merely rejected "big" years by
        // some rounder cutoff would fail one side of this pair.
        let in_range = ts.replace(
            Some(2262),
            Some(1),
            Some(1),
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            Some(0),
        );
        assert!(
            !in_range.is_nat(),
            "2262-01-01 is representable and must survive"
        );
        assert_eq!(in_range.year(), Some(2262));
        assert!(
            ts.replace(
                Some(2263),
                Some(12),
                Some(31),
                Some(23),
                Some(59),
                Some(59),
                Some(999_999),
                Some(999)
            )
            .is_nat(),
            "end of 2263 exceeds the i64 ns axis and must be NaT"
        );

        // In-range results are untouched by the checked arithmetic, including
        // the timezone, so the guard cannot have been bought with a behavior
        // change on the normal path.
        let unchanged = ts.replace(
            Some(1999),
            Some(6),
            Some(30),
            Some(12),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
        );
        assert_eq!(unchanged.year(), Some(1999));
        assert_eq!(unchanged.month(), Some(6));
        assert_eq!(unchanged.day(), Some(30));
        assert_eq!(unchanged.hour(), Some(12));
        assert_eq!(unchanged.minute(), Some(1));
        assert_eq!(unchanged.second(), Some(2));
        assert_eq!(unchanged.microsecond(), Some(3));
        assert_eq!(unchanged.nanosecond(), Some(4));
        let tz = Timestamp::from_nanos_tz(ts.nanos, "UTC");
        assert_eq!(
            tz.replace(Some(1999), None, None, None, None, None, None, None)
                .tz
                .as_deref(),
            Some("UTC")
        );
    }

    #[test]
    fn timestamp_component_accessors() {
        let ts = Timestamp::from_nanos(0);
        assert_eq!(ts.year(), Some(1970));
        assert_eq!(ts.month(), Some(1));
        assert_eq!(ts.day(), Some(1));
        assert_eq!(ts.hour(), Some(0));
        assert_eq!(ts.minute(), Some(0));
        assert_eq!(ts.second(), Some(0));
        assert_eq!(ts.microsecond(), Some(0));
        assert_eq!(ts.nanosecond(), Some(0));

        let ts2 = Timestamp::from_nanos(
            Timedelta::NANOS_PER_DAY * 365
                + Timedelta::NANOS_PER_HOUR * 14
                + Timedelta::NANOS_PER_MIN * 30
                + Timedelta::NANOS_PER_SEC * 45
                + 123_456_789,
        );
        assert_eq!(ts2.year(), Some(1971));
        assert_eq!(ts2.month(), Some(1));
        assert_eq!(ts2.day(), Some(1));
        assert_eq!(ts2.hour(), Some(14));
        assert_eq!(ts2.minute(), Some(30));
        assert_eq!(ts2.second(), Some(45));
        assert_eq!(ts2.microsecond(), Some(123456));
        assert_eq!(ts2.nanosecond(), Some(789));

        assert_eq!(Timestamp::nat().year(), None);
        assert_eq!(Timestamp::nat().month(), None);
        assert_eq!(Timestamp::nat().day(), None);
    }

    #[test]
    fn timestamp_dayofweek_dayofyear_quarter() {
        let ts = Timestamp::from_nanos(0);
        assert_eq!(ts.dayofweek(), Some(3));
        assert_eq!(ts.weekday(), Some(3));
        assert_eq!(ts.dayofyear(), Some(1));
        assert_eq!(ts.quarter(), Some(1));

        let ts2 = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 90);
        assert_eq!(ts2.quarter(), Some(2));

        let ts3 = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 365);
        assert_eq!(ts3.dayofyear(), Some(1));
        assert_eq!(ts3.dayofweek(), Some(4));

        assert_eq!(Timestamp::nat().dayofweek(), None);
        assert_eq!(Timestamp::nat().dayofyear(), None);
        assert_eq!(Timestamp::nat().quarter(), None);
    }

    #[test]
    fn timestamp_is_boundary_methods() {
        let jan1 = Timestamp::from_nanos(0);
        assert_eq!(jan1.is_leap_year(), Some(false));
        assert_eq!(jan1.is_month_start(), Some(true));
        assert_eq!(jan1.is_month_end(), Some(false));
        assert_eq!(jan1.is_quarter_start(), Some(true));
        assert_eq!(jan1.is_quarter_end(), Some(false));
        assert_eq!(jan1.is_year_start(), Some(true));
        assert_eq!(jan1.is_year_end(), Some(false));

        let dec31 = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 364);
        assert_eq!(dec31.is_month_start(), Some(false));
        assert_eq!(dec31.is_month_end(), Some(true));
        assert_eq!(dec31.is_quarter_end(), Some(true));
        assert_eq!(dec31.is_year_end(), Some(true));

        assert_eq!(Timestamp::nat().is_leap_year(), None);
        assert_eq!(Timestamp::nat().is_month_start(), None);
    }

    #[test]
    fn timestamp_days_in_month() {
        let jan = Timestamp::from_nanos(0);
        assert_eq!(jan.days_in_month(), Some(31));
        assert_eq!(jan.daysinmonth(), Some(31));

        let feb_non_leap = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 31);
        assert_eq!(feb_non_leap.days_in_month(), Some(28));

        assert_eq!(Timestamp::nat().days_in_month(), None);
    }

    #[test]
    fn timestamp_weekofyear() {
        let jan1 = Timestamp::from_nanos(0);
        assert_eq!(jan1.weekofyear(), Some(1));
        assert_eq!(jan1.week(), Some(1));

        let jan8 = Timestamp::from_nanos(Timedelta::NANOS_PER_DAY * 7);
        assert_eq!(jan8.weekofyear(), Some(2));

        assert_eq!(Timestamp::nat().weekofyear(), None);
        assert_eq!(Timestamp::nat().week(), None);
    }

    #[test]
    fn timestamp_weekofyear_iso_53_week_boundaries() {
        // ISO-8601 53-week-year boundaries vs pandas 2.2.3 isocalendar().week.
        // (br-frankenpandas-xmfmd) Date -> nanos via days since 1970-01-01.
        fn week_of(date_days: i64) -> Option<i64> {
            Timestamp::from_nanos(date_days * Timedelta::NANOS_PER_DAY).weekofyear()
        }
        // Days from 1970-01-01 for each date (UTC, no tz).
        // 2021-01-01 -> week 53 (2020 is a 53-week year); FP used to give 52.
        assert_eq!(week_of(18_628), Some(53)); // 2021-01-01
        // 2016-01-01 -> week 53 (2015 is a 53-week year).
        assert_eq!(week_of(16_801), Some(53)); // 2016-01-01
        // 2026-12-31 -> week 53; FP used to give 1.
        assert_eq!(week_of(20_818), Some(53)); // 2026-12-31
        // 2020-12-31 -> week 53.
        assert_eq!(week_of(18_627), Some(53)); // 2020-12-31
        // Cases that must stay correct (non-53 boundaries):
        assert_eq!(week_of(19_358), Some(52)); // 2023-01-01 -> week 52
        assert_eq!(week_of(20_087), Some(1)); // 2024-12-30 -> week 1
        assert_eq!(week_of(18_260), Some(1)); // 2019-12-30 -> week 1
    }

    #[test]
    fn iso_weeks_in_year_53_week_years() {
        use super::iso_weeks_in_year;
        // Known 53-week years; everything else is 52.
        for y in [2004, 2009, 2015, 2020, 2026] {
            assert_eq!(iso_weeks_in_year(y), 53, "{y} should have 53 ISO weeks");
        }
        for y in [2018, 2019, 2021, 2022, 2023, 2024] {
            assert_eq!(iso_weeks_in_year(y), 52, "{y} should have 52 ISO weeks");
        }
    }

    #[test]
    fn timestamp_to_unit() {
        let ts = Timestamp::from_nanos(1_000_000_000);
        assert_eq!(ts.to_unit("ns"), Some(1_000_000_000));
        assert_eq!(ts.to_unit("us"), Some(1_000_000));
        assert_eq!(ts.to_unit("ms"), Some(1_000));
        assert_eq!(ts.to_unit("s"), Some(1));
        assert_eq!(ts.to_unit("invalid"), None);

        assert_eq!(Timestamp::nat().to_unit("ns"), None);
    }

    #[test]
    fn timestamp_toordinal() {
        // 2026-01-01 is ordinal 738886 (days since Jan 1, year 1)
        // Days from Unix epoch: 738886 - 719163 = 19723
        let nanos_2026_01_01 = 19723_i64 * 24 * 60 * 60 * 1_000_000_000;
        let ts = Timestamp::from_nanos(nanos_2026_01_01);
        assert_eq!(ts.toordinal(), Some(738886));

        // NaT returns None
        assert_eq!(Timestamp::nat().toordinal(), None);
    }

    #[test]
    fn timestamp_fromordinal() {
        // Round-trip test: create a timestamp from ordinal derived from toordinal
        // First create a known timestamp
        let nanos_2026_01_01 = 19723_i64 * 24 * 60 * 60 * 1_000_000_000;
        let ts_orig = Timestamp::from_nanos(nanos_2026_01_01);
        let ordinal = ts_orig.toordinal().unwrap();

        // Now convert back using fromordinal
        let ts = Timestamp::fromordinal(ordinal);
        assert_eq!(ts.year(), ts_orig.year());
        assert_eq!(ts.month(), ts_orig.month());
        assert_eq!(ts.day(), ts_orig.day());

        // Invalid ordinal returns NaT
        let nat = Timestamp::fromordinal(0);
        assert!(nat.is_nat());
    }

    #[test]
    fn timestamp_fromordinal_guards_nanosecond_overflow_ycvrd() {
        const EPOCH_ORDINAL: i64 = 719_163;
        let max_day_offset = i64::MAX / Timedelta::NANOS_PER_DAY;
        let max_valid_ordinal = EPOCH_ORDINAL + max_day_offset;

        let max_valid = Timestamp::fromordinal(max_valid_ordinal);
        assert!(!max_valid.is_nat());
        assert_eq!(max_valid.nanos, max_day_offset * Timedelta::NANOS_PER_DAY);

        assert!(Timestamp::fromordinal(max_valid_ordinal + 1).is_nat());
        assert!(Timestamp::fromordinal(i64::MAX).is_nat());
    }

    #[test]
    fn timestamp_ordinal_matches_seeded_epoch_oracle_l2f0p() {
        const EPOCH_ORDINAL: i64 = 719_163;
        const DAY: i64 = Timedelta::NANOS_PER_DAY;

        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3202034522624059733)
                .wrapping_add(4354685564936845319);
            *seed
        }

        fn assert_ordinal_case(case: usize, day_offset: i64, subday_nanos: i64) {
            let nanos = day_offset.saturating_mul(DAY).saturating_add(subday_nanos);
            let ts = Timestamp::from_nanos(nanos);
            let expected_day_offset = nanos.div_euclid(DAY);
            let expected_ordinal = EPOCH_ORDINAL + expected_day_offset;

            assert_eq!(
                ts.toordinal(),
                Some(expected_ordinal),
                "case {case}: toordinal"
            );

            let midnight = Timestamp::fromordinal(expected_ordinal);
            assert_eq!(
                midnight.nanos,
                expected_day_offset * DAY,
                "case {case}: fromordinal nanos"
            );
            assert_eq!(
                midnight.toordinal(),
                Some(expected_ordinal),
                "case {case}: fromordinal roundtrip"
            );
        }

        assert_eq!(Timestamp::nat().toordinal(), None);
        assert!(Timestamp::fromordinal(0).is_nat());
        assert!(Timestamp::fromordinal(-1).is_nat());

        assert_ordinal_case(usize::MAX, -1, DAY - 1);
        assert_ordinal_case(usize::MAX - 1, 0, -1);
        assert_ordinal_case(usize::MAX - 2, 19_723, 0);

        let mut seed = 0x1f20_f0d1_0a11_0d1e_u64;
        for case in 0..260 {
            let day_offset = (next(&mut seed) % 40_001) as i64 - 10_000;
            let subday_nanos = match case % 7 {
                0 => 0,
                1 => DAY - 1,
                2 => -1,
                _ => (next(&mut seed) % (2 * DAY as u64 - 1)) as i64 - (DAY - 1),
            };
            assert_ordinal_case(case, day_offset, subday_nanos);
        }
    }

    /// br-frankenpandas-94o1u: `parse_date` bounds the month and the day but
    /// parses the YEAR as an unbounded i64, and i64 nanoseconds top out around
    /// 2262. The old unchecked composition wrapped in release, so these inputs
    /// returned `Ok` holding a plausible in-range instant instead of failing —
    /// on the INGESTION path, where the input is untrusted. Each case below is
    /// a real negative case: a naive implementation still returns Ok here.
    #[test]
    fn timestamp_parse_rejects_unrepresentable_years_94o1u() {
        for s in [
            "300000-01-01",
            "10000000-06-15T12:30:45",
            "999999999-01-01",
            "-300000-01-01",
            "-99999999-12-31T23:59:59",
        ] {
            let got = Timestamp::parse(s);
            assert!(
                got.is_err(),
                "parse({s:?}) is unrepresentable in i64 ns and must be Err, got {:?} \
                 — this is the silent wrap",
                got.map(|ts| (ts.nanos, ts.year()))
            );
        }

        // Boundary: the i64 ns axis reaches into 2262 but not 2263. Pins the
        // guard to the real limit — a cutoff at some rounder year fails a side.
        let ok = Timestamp::parse("2262-01-01").expect("2262-01-01 is representable");
        assert_eq!(ok.year(), Some(2262));
        assert!(
            Timestamp::parse("2263-12-31T23:59:59").is_err(),
            "end of 2263 exceeds the i64 ns axis and must be Err"
        );

        // A rejected year must not poison the normal path: ordinary parses,
        // including every accepted shape (date-only, T- and space-separated,
        // fractional seconds, tz suffix), still succeed and are unchanged.
        assert_eq!(Timestamp::parse("2024-01-15").unwrap().year(), Some(2024));
        assert_eq!(
            Timestamp::parse("2024-01-15T10:30:45").unwrap().hour(),
            Some(10)
        );
        assert_eq!(
            Timestamp::parse("2024-01-15 10:30:45").unwrap().minute(),
            Some(30)
        );
        assert_eq!(
            Timestamp::parse("2024-01-15T10:30:45.123456789")
                .unwrap()
                .nanosecond(),
            Some(789)
        );
        assert_eq!(
            Timestamp::parse("2024-01-15T00:00:00Z").unwrap().year(),
            Some(2024)
        );
        // Pre-epoch (negative nanos) is representable and must keep working.
        assert_eq!(Timestamp::parse("1900-01-01").unwrap().year(), Some(1900));
    }

    #[test]
    fn timestamp_parse_iso8601_date_only() {
        let ts = Timestamp::parse("2024-01-15").unwrap();
        assert_eq!(ts.year(), Some(2024));
        assert_eq!(ts.month(), Some(1));
        assert_eq!(ts.day(), Some(15));
        assert_eq!(ts.hour(), Some(0));
        assert_eq!(ts.minute(), Some(0));
        assert_eq!(ts.second(), Some(0));
    }

    #[test]
    fn timestamp_parse_iso8601_datetime() {
        let ts = Timestamp::parse("2024-01-15T10:30:45").unwrap();
        assert_eq!(ts.year(), Some(2024));
        assert_eq!(ts.month(), Some(1));
        assert_eq!(ts.day(), Some(15));
        assert_eq!(ts.hour(), Some(10));
        assert_eq!(ts.minute(), Some(30));
        assert_eq!(ts.second(), Some(45));
    }

    #[test]
    fn timestamp_parse_space_separator() {
        let ts = Timestamp::parse("2024-01-15 10:30:45").unwrap();
        assert_eq!(ts.year(), Some(2024));
        assert_eq!(ts.hour(), Some(10));
    }

    #[test]
    fn timestamp_parse_with_fractional_seconds() {
        let ts = Timestamp::parse("2024-01-15T10:30:45.123456789").unwrap();
        assert_eq!(ts.second(), Some(45));
        assert_eq!(ts.microsecond(), Some(123456));
        assert_eq!(ts.nanosecond(), Some(789));
    }

    #[test]
    fn timestamp_parse_utc_timezone() {
        let ts = Timestamp::parse("2024-01-15T10:30:45Z").unwrap();
        assert_eq!(ts.tz, Some("UTC".to_string()));
    }

    #[test]
    fn timestamp_parse_offset_timezone() {
        let ts = Timestamp::parse("2024-01-15T10:30:45+05:30").unwrap();
        assert_eq!(ts.tz, Some("+05:30".to_string()));
        // The instant is the wall time less the offset (it was the wall
        // time read as UTC).
        let utc = |text: &str| Timestamp::parse(text).unwrap().nanos;
        assert_eq!(ts.nanos, utc("2024-01-15T05:00:45"));

        let ts = Timestamp::parse("2024-01-15T10:30:45-05:30").unwrap();
        assert_eq!(ts.tz, Some("-05:30".to_string()));
        assert_eq!(ts.nanos, utc("2024-01-15T16:00:45"));
        // 'Z' is UTC itself.
        assert_eq!(
            Timestamp::parse("2024-01-15T10:30:45Z").unwrap().nanos,
            utc("2024-01-15T10:30:45")
        );
    }

    #[test]
    fn timestamp_parse_rejects_invalid_timezone_offsets_0v676() {
        assert!(Timestamp::parse("2024-01-15T10:30:45+bad").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45+0500").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45+24:00").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45+05:60").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45-25:00").is_err());
    }

    #[test]
    fn timestamp_parse_nat() {
        let ts = Timestamp::parse("NaT").unwrap();
        assert!(ts.is_nat());
        let ts2 = Timestamp::parse("nat").unwrap();
        assert!(ts2.is_nat());
    }

    #[test]
    fn timestamp_parse_invalid() {
        assert!(Timestamp::parse("not a date").is_err());
        assert!(Timestamp::parse("2024-13-01").is_err()); // invalid month
        assert!(Timestamp::parse("2024-01-32").is_err()); // invalid day
    }

    #[test]
    fn timestamp_parse_rejects_invalid_fractional_seconds_87se2() {
        assert!(Timestamp::parse("2024-01-15T10:30:45.").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45.abc").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45.-1").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45.１２３").is_err());
        assert!(Timestamp::parse("2024-01-15T10:30:45.123456789x").is_err());

        let ts = Timestamp::parse("2024-01-15T10:30:45.123456789987").unwrap();
        assert_eq!(ts.second(), Some(45));
        assert_eq!(ts.microsecond(), Some(123456));
        assert_eq!(ts.nanosecond(), Some(789));
    }

    #[test]
    #[ignore = "foreground profile-first A/B"]
    fn timestamp_parse_fraction_digit_fold_profile_pdiku() {
        use std::{hint::black_box, time::Instant};

        const CALLS: usize = 131_072;
        const SAMPLES: usize = 12;
        type ParsedTime = Option<(u32, u32, u32, u64)>;
        const VALID: [&str; 16] = [
            "00:00:00.0",
            "01:02:03.1",
            "02:03:04.01",
            "03:04:05.001",
            "04:05:06.0001",
            "05:06:07.00001",
            "06:07:08.000001",
            "07:08:09.0000001",
            "08:09:10.00000001",
            "09:10:11.000000001",
            "10:11:12.123456789",
            "11:12:13.999999999",
            "12:13:14.123456789987",
            "13:14:15.000000000001",
            "14:15:16.101010101010",
            "23:59:59.987654321234",
        ];

        #[inline(never)]
        fn former(s: &str) -> ParsedTime {
            let (time_str, frac_str) = match s.split_once('.') {
                Some((time, frac)) => (time, Some(frac)),
                None => (s, None),
            };
            let parts: Vec<&str> = time_str.split(':').collect();
            if parts.is_empty() || parts.len() > 3 {
                return None;
            }
            let hour: u32 = parts.first().and_then(|p| p.parse().ok())?;
            let minute: u32 = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
            let second: u32 = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);

            if hour > 23 || minute > 59 || second > 59 {
                return None;
            }

            let nanos = match frac_str {
                None => 0,
                Some(frac) => {
                    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    let truncated = &frac[..frac.len().min(9)];
                    let padded = format!("{truncated:0<9}");
                    padded.parse::<u64>().ok()?
                }
            };

            Some((hour, minute, second, nanos))
        }

        #[inline(never)]
        fn candidate(s: &str) -> ParsedTime {
            Timestamp::parse_time(s)
        }

        fn elapsed(inputs: &[&str], parser: fn(&str) -> ParsedTime) -> u128 {
            let started = Instant::now();
            for input in black_box(inputs) {
                black_box(parser(black_box(*input)));
            }
            started.elapsed().as_nanos()
        }

        fn percentile(samples: &[u128], percent: usize) -> u128 {
            let mut sorted = samples.to_vec();
            sorted.sort_unstable();
            let rank = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
            sorted[rank]
        }

        let invalid = [
            "",
            "24:00:00.1",
            "12:60:00.1",
            "12:00:60.1",
            "12:00:00.",
            "12:00:00.abc",
            "12:00:00.-1",
            "12:00:00.１２３",
            "12:00:00.123456789x",
            "12:00:00.1.2",
            "12:00:00:01.1",
        ];
        for input in VALID.iter().chain(invalid.iter()) {
            assert_eq!(candidate(input), former(input), "input={input:?}");
        }

        let inputs = (0..CALLS)
            .map(|index| VALID[index % VALID.len()])
            .collect::<Vec<_>>();
        for _ in 0..2 {
            black_box(elapsed(&inputs, former));
            black_box(elapsed(&inputs, candidate));
        }

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut candidate_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample.is_multiple_of(2) {
                former_ns.push(elapsed(&inputs, former));
                candidate_ns.push(elapsed(&inputs, candidate));
            } else {
                candidate_ns.push(elapsed(&inputs, candidate));
                former_ns.push(elapsed(&inputs, former));
            }
        }

        let former_p50 = percentile(&former_ns, 50);
        let former_p95 = percentile(&former_ns, 95);
        let former_p99 = percentile(&former_ns, 99);
        let candidate_p50 = percentile(&candidate_ns, 50);
        let candidate_p95 = percentile(&candidate_ns, 95);
        let candidate_p99 = percentile(&candidate_ns, 99);
        println!(
            "TIMESTAMP_FRACTION_PARSE calls={CALLS} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} speedup_p50={:.6} former_p95_ns={former_p95} candidate_p95_ns={candidate_p95} speedup_p95={:.6} former_p99_ns={former_p99} candidate_p99_ns={candidate_p99} speedup_p99={:.6} former_samples={former_ns:?} candidate_samples={candidate_ns:?}",
            former_p50 as f64 / candidate_p50 as f64,
            former_p95 as f64 / candidate_p95 as f64,
            former_p99 as f64 / candidate_p99 as f64,
        );
    }

    #[test]
    fn timestamp_parse_matches_seeded_iso_component_oracle_1u7a0() {
        fn next(seed: &mut u64) -> u64 {
            *seed = seed
                .wrapping_mul(3935559000370003845)
                .wrapping_add(2691343689449507681);
            *seed
        }

        fn leap(year: i64) -> bool {
            (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
        }

        fn month_len(year: i64, month: u32) -> u32 {
            match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if leap(year) => 29,
                2 => 28,
                _ => 0,
            }
        }

        struct Components {
            year: i64,
            month: u32,
            day: u32,
            hour: u32,
            minute: u32,
            second: u32,
            nanos: u64,
        }

        fn assert_components(case: usize, text: &str, expected: Components) {
            let ts = Timestamp::parse(text).expect("seeded valid timestamp");
            let Components {
                year,
                month,
                day,
                hour,
                minute,
                second,
                nanos,
            } = expected;
            assert_eq!(ts.year(), Some(year), "case {case}: year");
            assert_eq!(ts.month(), Some(month as i64), "case {case}: month");
            assert_eq!(ts.day(), Some(day as i64), "case {case}: day");
            assert_eq!(ts.hour(), Some(hour as i64), "case {case}: hour");
            assert_eq!(ts.minute(), Some(minute as i64), "case {case}: minute");
            assert_eq!(ts.second(), Some(second as i64), "case {case}: second");
            assert_eq!(
                ts.microsecond(),
                Some((nanos / 1000) as i64),
                "case {case}: microsecond"
            );
            assert_eq!(
                ts.nanosecond(),
                Some((nanos % 1000) as i64),
                "case {case}: nanosecond"
            );
        }

        assert!(Timestamp::parse("NaT").expect("NaT parses").is_nat());
        assert!(
            Timestamp::parse("nAt")
                .expect("mixed-case NaT parses")
                .is_nat()
        );
        assert!(Timestamp::parse("1900-02-29").is_err());
        assert!(Timestamp::parse("2001-04-31").is_err());
        assert!(Timestamp::parse("2024-00-15").is_err());

        assert_components(
            usize::MAX,
            "2000-02-29",
            Components {
                year: 2000,
                month: 2,
                day: 29,
                hour: 0,
                minute: 0,
                second: 0,
                nanos: 0,
            },
        );
        assert_components(
            usize::MAX - 1,
            "2024-02-29T23:59:59.000000001",
            Components {
                year: 2024,
                month: 2,
                day: 29,
                hour: 23,
                minute: 59,
                second: 59,
                nanos: 1,
            },
        );

        let mut seed = 0x15e0_1d50_1f0a_cade_u64;
        for case in 0..260 {
            let year = 1900 + (next(&mut seed) % 201) as i64;
            let month = 1 + (next(&mut seed) % 12) as u32;
            let day = 1 + (next(&mut seed) % month_len(year, month) as u64) as u32;
            let hour = (next(&mut seed) % 24) as u32;
            let minute = (next(&mut seed) % 60) as u32;
            let second = (next(&mut seed) % 60) as u32;
            let nanos = next(&mut seed) % 1_000_000_000;

            match case % 4 {
                0 => {
                    let text = format!("{year:04}-{month:02}-{day:02}");
                    assert_components(
                        case,
                        &text,
                        Components {
                            year,
                            month,
                            day,
                            hour: 0,
                            minute: 0,
                            second: 0,
                            nanos: 0,
                        },
                    );
                }
                1 => {
                    let text =
                        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
                    assert_components(
                        case,
                        &text,
                        Components {
                            year,
                            month,
                            day,
                            hour,
                            minute,
                            second,
                            nanos: 0,
                        },
                    );
                }
                2 => {
                    let text =
                        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
                    assert_components(
                        case,
                        &text,
                        Components {
                            year,
                            month,
                            day,
                            hour,
                            minute,
                            second,
                            nanos: 0,
                        },
                    );
                }
                _ => {
                    let text = format!(
                        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{nanos:09}"
                    );
                    assert_components(
                        case,
                        &text,
                        Components {
                            year,
                            month,
                            day,
                            hour,
                            minute,
                            second,
                            nanos,
                        },
                    );
                }
            }
        }
    }

    #[test]
    fn period_parse_annual() {
        let p = Period::parse("2024").unwrap();
        assert_eq!(p.freq(), PeriodFreq::ANNUAL);
        assert_eq!(p.ordinal(), 2024 - 1970);
    }

    #[test]
    fn period_parse_quarterly() {
        let p = Period::parse("2024Q1").unwrap();
        assert_eq!(p.freq(), PeriodFreq::QUARTERLY);
        assert_eq!(p.ordinal(), (2024 - 1970) * 4);

        let p2 = Period::parse("2024q3").unwrap();
        assert_eq!(p2.freq(), PeriodFreq::QUARTERLY);
        assert_eq!(p2.ordinal(), (2024 - 1970) * 4 + 2);
    }

    #[test]
    fn period_parse_monthly() {
        let p = Period::parse("2024-01").unwrap();
        assert_eq!(p.freq(), PeriodFreq::Monthly);
        assert_eq!(p.ordinal(), (2024 - 1970) * 12);

        let p2 = Period::parse("2024-12").unwrap();
        assert_eq!(p2.freq(), PeriodFreq::Monthly);
        assert_eq!(p2.ordinal(), (2024 - 1970) * 12 + 11);
    }

    #[test]
    fn period_parse_nat() {
        let p = Period::parse("NaT").unwrap();
        assert_eq!(p.ordinal(), i64::MIN);
    }

    #[test]
    fn period_parse_invalid() {
        assert!(Period::parse("not a period").is_err());
        assert!(Period::parse("2024Q5").is_err()); // invalid quarter
        assert!(Period::parse("2024-13").is_err()); // invalid month
    }

    #[test]
    fn interval_parse_basic() {
        let i = Interval::parse("[0, 1]").unwrap();
        assert_eq!(i.left, 0.0);
        assert_eq!(i.right, 1.0);
        assert_eq!(i.closed, IntervalClosed::Both);

        let i2 = Interval::parse("(0, 1)").unwrap();
        assert_eq!(i2.left, 0.0);
        assert_eq!(i2.right, 1.0);
        assert_eq!(i2.closed, IntervalClosed::Neither);

        let i3 = Interval::parse("[0, 1)").unwrap();
        assert_eq!(i3.closed, IntervalClosed::Left);

        let i4 = Interval::parse("(0, 1]").unwrap();
        assert_eq!(i4.closed, IntervalClosed::Right);
    }

    #[test]
    fn interval_parse_floats() {
        let i = Interval::parse("[-1.5, 2.5)").unwrap();
        assert_eq!(i.left, -1.5);
        assert_eq!(i.right, 2.5);
        assert_eq!(i.closed, IntervalClosed::Left);
    }

    #[test]
    fn interval_parse_invalid() {
        assert!(Interval::parse("invalid").is_err());
        assert!(Interval::parse("[0]").is_err());
        assert!(Interval::parse("0, 1").is_err()); // missing brackets
    }

    fn interval_parse_error_profile(s: &str) -> super::TypeError {
        super::TypeError::ValueNotParseable {
            value: s.to_string(),
            target: "Interval".to_string(),
        }
    }

    #[inline(never)]
    fn interval_parse_former_profile(s: &str) -> Result<Interval, super::TypeError> {
        let s = std::hint::black_box(s).trim();
        if s.len() < 5 {
            return Err(interval_parse_error_profile(s));
        }

        let first_char = s.chars().next().unwrap();
        let last_char = s.chars().last().unwrap();
        let left_closed = match first_char {
            '[' => true,
            '(' => false,
            _ => return Err(interval_parse_error_profile(s)),
        };
        let right_closed = match last_char {
            ']' => true,
            ')' => false,
            _ => return Err(interval_parse_error_profile(s)),
        };
        let closed = match (left_closed, right_closed) {
            (true, true) => IntervalClosed::Both,
            (true, false) => IntervalClosed::Left,
            (false, true) => IntervalClosed::Right,
            (false, false) => IntervalClosed::Neither,
        };

        let inner = &s[1..s.len() - 1];
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() != 2 {
            return Err(interval_parse_error_profile(s));
        }
        let left = parts[0]
            .trim()
            .parse()
            .map_err(|_| interval_parse_error_profile(s))?;
        let right = parts[1]
            .trim()
            .parse()
            .map_err(|_| interval_parse_error_profile(s))?;
        Ok(Interval::new(left, right, closed))
    }

    #[inline(never)]
    fn interval_parse_split_once_profile(s: &str) -> Result<Interval, super::TypeError> {
        Interval::parse(std::hint::black_box(s))
    }

    fn assert_interval_parse_profile_parity(s: &str) {
        match (
            interval_parse_former_profile(s),
            interval_parse_split_once_profile(s),
        ) {
            (Ok(former), Ok(candidate)) => {
                assert_eq!(former.left.to_bits(), candidate.left.to_bits(), "left: {s}");
                assert_eq!(
                    former.right.to_bits(),
                    candidate.right.to_bits(),
                    "right: {s}"
                );
                assert_eq!(former.closed, candidate.closed, "closed: {s}");
            }
            (Err(former), Err(candidate)) => assert_eq!(former, candidate, "error: {s}"),
            (former, candidate) => assert_eq!(
                former.is_ok(),
                candidate.is_ok(),
                "parse result mismatch for {s}: {former:?} != {candidate:?}"
            ),
        }
    }

    #[inline(never)]
    fn measure_interval_parser_profile(
        parser: fn(&str) -> Result<Interval, super::TypeError>,
        inputs: &[&str],
        rounds: usize,
    ) -> u128 {
        use std::{hint::black_box, time::Instant};

        let started = Instant::now();
        let mut checksum = 0_u64;
        for _ in 0..rounds {
            for input in inputs {
                let parsed = parser(black_box(input)).expect("profile input must parse");
                let closed = match parsed.closed {
                    IntervalClosed::Left => 1_u64,
                    IntervalClosed::Right => 2,
                    IntervalClosed::Both => 3,
                    IntervalClosed::Neither => 4,
                };
                checksum = checksum
                    .wrapping_add(parsed.left.to_bits().rotate_left(7))
                    .wrapping_add(parsed.right.to_bits().rotate_right(11))
                    .wrapping_add(closed);
                black_box(parsed);
            }
        }
        black_box(checksum);
        started.elapsed().as_nanos()
    }

    #[test]
    #[ignore = "release-only attribution probe for br-frankenpandas-81jjv"]
    fn profile_interval_parse_endpoint_split_ab_81jjv() {
        const VALID: [&str; 8] = [
            "[0, 1]",
            "(-0.0, 0.0]",
            " [ -1.5e3 , 2.75E-4 ) ",
            "(NaN, -0]",
            "[-inf, inf)",
            "[9.25, -7.5]",
            "(4.9406564584124654e-324, 1.7976931348623157e308)",
            "[-42, 17.125)",
        ];
        const INVALID: [&str; 12] = [
            "invalid",
            "[0]",
            "0, 1",
            "[0 1]",
            "[0, 1, 2]",
            "[0, 1,]",
            "[0,,1]",
            "[, 1]",
            "[0, ]",
            "{0, 1}",
            "[0, 1}",
            "  ⟦0, 1⟧  ",
        ];
        const ROUNDS: usize = 16_384;
        const SAMPLES: usize = 10;

        for input in VALID.iter().chain(INVALID.iter()) {
            assert_interval_parse_profile_parity(input);
        }
        for _ in 0..2 {
            measure_interval_parser_profile(interval_parse_former_profile, &VALID, ROUNDS);
            measure_interval_parser_profile(interval_parse_split_once_profile, &VALID, ROUNDS);
        }

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut candidate_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample % 2 == 0 {
                former_ns.push(measure_interval_parser_profile(
                    interval_parse_former_profile,
                    &VALID,
                    ROUNDS,
                ));
                candidate_ns.push(measure_interval_parser_profile(
                    interval_parse_split_once_profile,
                    &VALID,
                    ROUNDS,
                ));
            } else {
                candidate_ns.push(measure_interval_parser_profile(
                    interval_parse_split_once_profile,
                    &VALID,
                    ROUNDS,
                ));
                former_ns.push(measure_interval_parser_profile(
                    interval_parse_former_profile,
                    &VALID,
                    ROUNDS,
                ));
            }
        }
        former_ns.sort_unstable();
        candidate_ns.sort_unstable();
        let former_p50 = former_ns[SAMPLES / 2];
        let candidate_p50 = candidate_ns[SAMPLES / 2];
        let former_p95 = former_ns[SAMPLES - 1];
        let candidate_p95 = candidate_ns[SAMPLES - 1];
        println!("PROFILE_INTERVAL_PARSE_FORMER_NS={former_ns:?}");
        println!("PROFILE_INTERVAL_PARSE_CANDIDATE_NS={candidate_ns:?}");
        println!(
            "PROFILE_INTERVAL_PARSE_P50_RATIO={:.6}",
            former_p50 as f64 / candidate_p50 as f64
        );
        println!(
            "PROFILE_INTERVAL_PARSE_P95_RATIO={:.6}",
            former_p95 as f64 / candidate_p95 as f64
        );
    }
}

/// `DType::Float64Nullable` — pandas' `Float64Dtype()`, the dtype a nullable
/// Int64 lane widens INTO (br-frankenpandas-qkqfb).
///
/// Every rule asserted here was measured against live pandas 2.2.3 before it was
/// written; the measurement is quoted next to the assertion it justifies.
#[cfg(test)]
mod float64_nullable_qkqfb {
    use super::{DType, NullKind, Scalar, cast_scalar, common_dtype};

    /// THE POINT OF THE DTYPE. A numpy float lane's missing value is a real NaN;
    /// the extension lane's is pd.NA. If both mapped to the same marker the two
    /// flavours would be indistinguishable and the dtype would buy nothing.
    ///
    /// MEASURED, live pandas 2.2.3:
    /// ```text
    ///   pd.Series([1.5, None], dtype="Float64")[1]     -> <NA>   (is pd.NA)
    ///   pd.Series([1.5, None])[1]                      -> nan
    ///   pd.Series([float("nan")], dtype="Float64")[0]  -> <NA>   COERCED
    /// ```
    #[test]
    fn the_two_float_flavours_have_different_missing_markers_qkqfb() {
        assert_eq!(
            Scalar::missing_for_dtype(DType::Float64Nullable),
            Scalar::Null(NullKind::Null),
            "the extension lane stores pd.NA"
        );
        assert_eq!(
            Scalar::missing_for_dtype(DType::Float64),
            Scalar::Null(NullKind::NaN),
            "the numpy lane stores a real NaN"
        );
        // The negative case: collapsing these two is precisely the defect, so
        // assert they are NOT equal rather than only asserting each value.
        assert_ne!(
            Scalar::missing_for_dtype(DType::Float64Nullable),
            Scalar::missing_for_dtype(DType::Float64),
        );
    }

    /// MEASURED: `str(pd.Float64Dtype())` is `"Float64"`, and the numpy dtype is
    /// `"float64"`. dtype-check fixtures assert pandas' SPELLING
    /// (br-frankenpandas-62d1s), so the capital F is load-bearing, not cosmetic.
    #[test]
    fn spelling_is_pandas_spelling_qkqfb() {
        assert_eq!(DType::Float64Nullable.name(), "Float64");
        assert_eq!(DType::Float64.name(), "float64");
        assert_ne!(DType::Float64Nullable.name(), DType::Float64.name());
    }

    /// The serde spelling has to survive a round trip AND stay distinct from the
    /// numpy flavour. `rename_all = "snake_case"` turns `Float64` into
    /// `"float64"`, which is what leaves `"Float64"` free for the extension —
    /// the same trick `Int64Nullable` already relies on. A naive
    /// `#[serde(rename = "Float64")]` on the WRONG variant would collide, and
    /// this test is what would catch it.
    #[test]
    fn serde_round_trips_and_does_not_collide_with_numpy_float64_qkqfb() {
        let ext = serde_json::to_string(&DType::Float64Nullable).expect("serialize");
        let numpy = serde_json::to_string(&DType::Float64).expect("serialize");
        assert_eq!(ext, "\"Float64\"");
        assert_eq!(numpy, "\"float64\"");
        assert_ne!(ext, numpy);

        assert_eq!(
            serde_json::from_str::<DType>(&ext).expect("deserialize"),
            DType::Float64Nullable
        );
        assert_eq!(
            serde_json::from_str::<DType>(&numpy).expect("deserialize"),
            DType::Float64
        );
    }

    /// It is a float, it is numeric, and it is a nullable extension — all three,
    /// or downstream dtype dispatch silently skips it.
    #[test]
    fn predicates_place_it_in_the_right_families_qkqfb() {
        assert!(DType::Float64Nullable.is_floating());
        assert!(DType::Float64Nullable.is_numeric());
        assert!(DType::Float64Nullable.is_any_real_numeric());
        assert!(DType::Float64Nullable.is_nullable());
        assert!(DType::Float64Nullable.is_extension());
        // And NOT these: an integer predicate that accepted it would let a
        // float value through an int-only fast path.
        assert!(!DType::Float64Nullable.is_integer());
        assert!(!DType::Float64Nullable.is_signed_integer());
        assert!(!DType::Float64Nullable.is_bool());
        // MEASURED: pd.Float64Dtype().kind == 'f', matching numpy float64 --
        // the extension reports its UNDERLYING kind, as Int64Nullable does.
        assert_eq!(DType::Float64Nullable.kind(), 'f');
        assert_eq!(DType::Float64Nullable.kind(), DType::Float64.kind());
        assert_eq!(DType::Float64Nullable.itemsize(), 8);
    }

    /// The nullable/non-nullable pairing must be a genuine involution, or a
    /// round trip through either accessor silently changes flavour.
    #[test]
    fn nullable_pairing_is_an_involution_qkqfb() {
        assert_eq!(DType::Float64.to_nullable(), DType::Float64Nullable);
        assert_eq!(DType::Float64Nullable.to_non_nullable(), DType::Float64);
        // Idempotent at both ends.
        assert_eq!(DType::Float64Nullable.to_nullable(), DType::Float64Nullable);
        assert_eq!(DType::Float64.to_non_nullable(), DType::Float64);
        // The other families are untouched by the new variant.
        assert_eq!(DType::Int64.to_nullable(), DType::Int64Nullable);
        assert_eq!(DType::Bool.to_nullable(), DType::BoolNullable);
    }

    /// MEASURED ARITHMETIC, live pandas 2.2.3 -- this function models arithmetic
    /// promotion, not `find_common_type` (see the Bool arms in `common_dtype`):
    /// ```text
    ///   Float64(ext) + float64(numpy)  -> Float64
    ///   Int64(ext)   + Float64(ext)    -> Float64
    ///   boolean(ext) + Float64(ext)    -> Float64
    ///   Float64(ext) - Float64(ext)    -> Float64
    /// ```
    /// The nullable float absorbs every other numeric flavour.
    #[test]
    fn the_nullable_float_absorbs_every_numeric_flavour_qkqfb() {
        for other in [
            DType::Float64,
            DType::Int64,
            DType::Int64Nullable,
            DType::Bool,
            DType::BoolNullable,
            DType::Float64Nullable,
        ] {
            assert_eq!(
                common_dtype(DType::Float64Nullable, other.clone()),
                Ok(DType::Float64Nullable),
                "Float64Nullable + {other:?}"
            );
            // Commutativity is asserted wholesale by
            // common_dtype_lattice_axioms_be314; repeated here because an
            // asymmetric arm makes df1+df2 disagree with df2+df1.
            assert_eq!(
                common_dtype(other.clone(), DType::Float64Nullable),
                Ok(DType::Float64Nullable),
                "{other:?} + Float64Nullable"
            );
        }
        // Null is the lattice identity and must not absorb it.
        assert_eq!(
            common_dtype(DType::Null, DType::Float64Nullable),
            Ok(DType::Float64Nullable)
        );
    }

    /// A PRESENT value crosses between the two float flavours unchanged; only the
    /// MISSING marker is converted.
    ///
    /// MEASURED:
    /// ```text
    ///   pd.Series([1.5,None],dtype="Float64").astype("float64") -> [1.5, nan]
    ///   pd.Series([1,None],  dtype="Int64").astype("Float64")   -> [1.0, <NA>]
    /// ```
    #[test]
    fn casts_preserve_values_and_convert_only_the_marker_qkqfb() {
        let present = Scalar::Float64(1.5);
        assert_eq!(
            cast_scalar(&present, DType::Float64Nullable),
            Ok(Scalar::Float64(1.5))
        );
        assert_eq!(
            cast_scalar(&Scalar::Float64(1.5), DType::Float64),
            Ok(Scalar::Float64(1.5))
        );
        // Int -> nullable float widens the value, as pandas does.
        assert_eq!(
            cast_scalar(&Scalar::Int64(1), DType::Float64Nullable),
            Ok(Scalar::Float64(1.0))
        );
        assert_eq!(
            cast_scalar(&Scalar::Bool(true), DType::Float64Nullable),
            Ok(Scalar::Float64(1.0))
        );

        // THE MARKER CONVERSION, in both directions. This is the assertion a
        // "just alias Float64Nullable to Float64" implementation fails.
        assert_eq!(
            cast_scalar(&Scalar::Null(NullKind::NaN), DType::Float64Nullable),
            Ok(Scalar::Null(NullKind::Null)),
            "numpy NaN entering an extension lane becomes pd.NA"
        );
        assert_eq!(
            cast_scalar(&Scalar::Null(NullKind::Null), DType::Float64),
            Ok(Scalar::Null(NullKind::NaN)),
            "pd.NA entering a numpy lane becomes NaN"
        );
    }

    /// The slice boundary this test used to pin has now been crossed: a
    /// nullable lane widening against a numpy float answers the NULLABLE float.
    /// MEASURED, live pandas 2.2.3, both spellings:
    /// ```text
    ///   find_common_type([Int64, float64])                        ->  Float64
    ///   pd.Series([1,None],dtype="Int64") + pd.Series([1.5,2.5])  ->  Float64
    /// ```
    /// (`Float64` there is the EXTENSION dtype — `Float64Dtype()` — not numpy
    /// `float64`.) br-frankenpandas-qkqfb; unblocks br-frankenpandas-f0aaa.
    #[test]
    fn int64nullable_plus_numpy_float_answers_the_nullable_float_qkqfb() {
        assert_eq!(
            common_dtype(DType::Int64Nullable, DType::Float64),
            Ok(DType::Float64Nullable)
        );
        assert_eq!(
            common_dtype(DType::Float64, DType::Int64Nullable),
            Ok(DType::Float64Nullable)
        );
    }

    /// The BoolNullable sibling, MEASURED on the same pandas:
    /// ```text
    ///   pd.Series([True,None],dtype="boolean") + pd.Series([1.5,2.5,3.5])
    ///       -> Float64   (extension)
    /// ```
    /// The numpy-bool lane is NOT affected and stays on numpy float64, which is
    /// the control that keeps this from being a blanket "nullable everywhere".
    #[test]
    fn boolnullable_plus_numpy_float_answers_the_nullable_float_qkqfb() {
        assert_eq!(
            common_dtype(DType::BoolNullable, DType::Float64),
            Ok(DType::Float64Nullable)
        );
        assert_eq!(
            common_dtype(DType::Bool, DType::Float64),
            Ok(DType::Float64),
            "numpy bool + numpy float stays entirely on the numpy side"
        );
    }

    /// ⚠ WHY THOSE TWO ARMS CANNOT MOVE INDEPENDENTLY. This is the exact triple
    /// that fails if only the Int64Nullable arm is flipped, spelled out so the
    /// coupling survives someone later "simplifying" one arm back:
    /// ```text
    ///   (BoolNullable ∨ Int64) ∨ Float64 = Int64Nullable ∨ Float64 = Float64Nullable
    ///   BoolNullable ∨ (Int64 ∨ Float64) = BoolNullable  ∨ Float64 = ???
    /// ```
    /// `common_dtype_lattice_axioms_be314` sweeps this for all 14 dtypes; this
    /// test names the single witness so a failure is diagnosable without
    /// re-deriving it from a 14³ sweep. (br-frankenpandas-qkqfb)
    #[test]
    fn the_nullable_float_flip_is_associative_on_its_witness_triple_qkqfb() {
        let (bn, i64n, f64d) = (DType::BoolNullable, DType::Int64, DType::Float64);

        let left = common_dtype(
            common_dtype(bn.clone(), i64n.clone()).unwrap(),
            f64d.clone(),
        )
        .unwrap();
        let right = common_dtype(bn, common_dtype(i64n, f64d).unwrap()).unwrap();

        assert_eq!(left, right, "promotion order must not change the result");
        assert_eq!(left, DType::Float64Nullable);
    }
}

/// br-frankenpandas-3gxc6: the Sparse dtype NAME is parameterized in pandas.
///
/// Every expectation below was read off live pandas 2.2.3 before the code was
/// written, via `str(dtype)` / `dtype.name` on a `pd.SparseDtype`.
#[cfg(test)]
mod sparse_dtype_pandas_name_3gxc6 {
    use super::{DType, Scalar, SparseDType};

    fn name(value_dtype: DType, fill: Scalar) -> String {
        SparseDType::new(value_dtype, fill)
            .expect("sparse descriptor")
            .pandas_name()
    }

    /// The row the corpus fixture `fp_p2d_017_series_dtype_sparse_strict`
    /// exercises. FrankenPandas used to answer the bare `"Sparse"`.
    #[test]
    fn int64_fill_zero_is_the_fixture_row() {
        assert_eq!(name(DType::Int64, Scalar::Int64(0)), "Sparse[int64, 0]");
    }

    /// A non-default fill must appear, or the name would be a constant wearing
    /// a parameterized shape.
    #[test]
    fn the_fill_value_is_actually_rendered() {
        assert_eq!(name(DType::Int64, Scalar::Int64(7)), "Sparse[int64, 7]");
        assert_ne!(
            name(DType::Int64, Scalar::Int64(0)),
            name(DType::Int64, Scalar::Int64(7)),
            "two different fills must not collapse to one name"
        );
    }

    /// pandas spells this `nan`, lowercase, not `NaN` and not `None`.
    #[test]
    fn float64_nan_fill_is_lowercase_nan() {
        assert_eq!(
            name(DType::Float64, Scalar::Float64(f64::NAN)),
            "Sparse[float64, nan]"
        );
    }

    /// pandas keeps the trailing `.0` here. A `{}`-style float format would
    /// render `0` and silently make this name collide with the int64 one.
    #[test]
    fn float64_zero_fill_keeps_its_trailing_point_zero() {
        assert_eq!(
            name(DType::Float64, Scalar::Float64(0.0)),
            "Sparse[float64, 0.0]"
        );
        assert_ne!(
            name(DType::Float64, Scalar::Float64(0.0)),
            name(DType::Int64, Scalar::Int64(0)),
            "float64 and int64 zero fills are different dtypes"
        );
    }

    /// Python capitalisation, not Rust's `false`.
    #[test]
    fn bool_fill_uses_python_capitalisation() {
        assert_eq!(
            name(DType::Bool, Scalar::Bool(false)),
            "Sparse[bool, False]"
        );
        assert_eq!(name(DType::Bool, Scalar::Bool(true)), "Sparse[bool, True]");
    }

    /// FP spells its object dtype `object`, which is what pandas prints for a
    /// `SparseDtype(object, nan)`.
    #[test]
    fn utf8_subtype_renders_as_object() {
        let rendered = name(DType::Utf8, Scalar::Null(crate::NullKind::NaN));
        assert!(
            rendered.starts_with("Sparse[object, "),
            "expected an object subtype, got {rendered}"
        );
    }

    /// The bare name is what this bead removed; guard against a regression
    /// that reintroduces it for any constructible descriptor.
    #[test]
    fn no_constructible_descriptor_renders_the_bare_name() {
        for (dtype, fill) in [
            (DType::Int64, Scalar::Int64(0)),
            (DType::Float64, Scalar::Float64(1.5)),
            (DType::Bool, Scalar::Bool(true)),
            (DType::Utf8, Scalar::Utf8("x".to_owned())),
        ] {
            let rendered = name(dtype.clone(), fill);
            assert_ne!(rendered, "Sparse", "bare name regressed for {dtype:?}");
            assert!(
                rendered.starts_with("Sparse[") && rendered.ends_with(']'),
                "malformed sparse name {rendered}"
            );
        }
    }

    #[test]
    fn test_dtype_from_str_and_display() {
        use std::str::FromStr;

        use crate::DType;

        assert_eq!(DType::from_str("int64").unwrap(), DType::Int64);
        assert_eq!(DType::from_str("Int64").unwrap(), DType::Int64Nullable);
        assert_eq!(DType::from_str("float64").unwrap(), DType::Float64);
        assert_eq!(DType::from_str("Float64").unwrap(), DType::Float64Nullable);
        assert_eq!(DType::from_str("bool").unwrap(), DType::Bool);
        assert_eq!(DType::from_str("boolean").unwrap(), DType::BoolNullable);
        assert_eq!(DType::from_str("string").unwrap(), DType::Utf8);
        assert_eq!(DType::from_str("category").unwrap(), DType::Categorical);
        assert_eq!(
            DType::from_str("timedelta64[ns]").unwrap(),
            DType::Timedelta64
        );
        assert_eq!(
            DType::from_str("datetime64[ns]").unwrap(),
            DType::Datetime64 { tz: None }
        );
        assert_eq!(
            DType::from_str("datetime64[ns, UTC]").unwrap(),
            DType::Datetime64 {
                tz: Some("UTC".to_string())
            }
        );
        assert_eq!(DType::from_str("period").unwrap(), DType::Period);
        assert_eq!(DType::from_str("interval").unwrap(), DType::Interval);
        assert_eq!(DType::from_str("sparse").unwrap(), DType::Sparse);

        assert_eq!(format!("{}", DType::Int64), "int64");
        assert_eq!(
            format!(
                "{}",
                DType::Datetime64 {
                    tz: Some("UTC".to_string())
                }
            ),
            "datetime64[ns, UTC]"
        );
    }

    #[test]
    fn test_api_types_inspection_and_infer_dtype() {
        use crate::{
            DType, Scalar,
            api::types::{
                infer_dtype, is_bool_dtype, is_categorical_dtype, is_datetime64_any_dtype,
                is_dtype_equal, is_extension_array_dtype, is_float_dtype, is_int64_dtype,
                is_integer_dtype, is_interval_dtype, is_numeric_dtype, is_object_dtype,
                is_period_dtype, is_scalar, is_signed_integer_dtype, is_sparse, is_string_dtype,
                is_timedelta64_dtype, is_unsigned_integer_dtype, pandas_dtype,
            },
        };

        assert!(is_numeric_dtype(&DType::Int64));
        assert!(is_numeric_dtype(&DType::Float64));
        assert!(!is_numeric_dtype(&DType::Utf8));
        assert!(!is_numeric_dtype(&DType::Bool));

        assert!(is_integer_dtype(&DType::Int64));
        assert!(is_integer_dtype(&DType::Int64Nullable));
        assert!(!is_integer_dtype(&DType::Float64));

        assert!(is_int64_dtype(&DType::Int64));
        assert!(is_int64_dtype(&DType::Int64Nullable));
        assert!(!is_int64_dtype(&DType::Float64));

        assert!(is_object_dtype(&DType::Utf8));
        assert!(!is_object_dtype(&DType::Int64));

        assert!(is_dtype_equal(&DType::Int64, &DType::Int64));
        assert!(is_dtype_equal(&"int64", &DType::Int64));
        assert!(!is_dtype_equal(&DType::Int64, &DType::Float64));

        assert!(is_signed_integer_dtype(&DType::Int64));
        assert!(!is_unsigned_integer_dtype(&DType::Int64));

        assert!(is_float_dtype(&DType::Float64));
        assert!(is_bool_dtype(&DType::Bool));
        assert!(is_string_dtype(&DType::Utf8));
        assert!(is_datetime64_any_dtype(&DType::Datetime64 { tz: None }));
        assert!(is_timedelta64_dtype(&DType::Timedelta64));
        assert!(is_categorical_dtype(&DType::Categorical));
        assert!(is_period_dtype(&DType::Period));
        assert!(is_interval_dtype(&DType::Interval));
        assert!(is_sparse(&DType::Sparse));
        assert!(is_extension_array_dtype(&DType::Categorical));
        assert!(is_scalar(&Scalar::Int64(42)));

        assert_eq!(pandas_dtype("float64").unwrap(), DType::Float64);
        assert!(pandas_dtype("invalid_dtype_xyz").is_err());

        let ints = vec![Scalar::Int64(1), Scalar::Int64(2)];
        assert_eq!(infer_dtype(&ints, true), "integer");

        let floats = vec![Scalar::Float64(1.0), Scalar::Float64(2.5)];
        assert_eq!(infer_dtype(&floats, true), "floating");

        let bools = vec![Scalar::Bool(true), Scalar::Bool(false)];
        assert_eq!(infer_dtype(&bools, true), "boolean");

        let strings = vec![Scalar::Utf8("a".to_string()), Scalar::Utf8("b".to_string())];
        assert_eq!(infer_dtype(&strings, true), "string");

        let mixed = vec![Scalar::Int64(1), Scalar::Utf8("a".to_string())];
        assert_eq!(infer_dtype(&mixed, true), "mixed");

        assert_eq!(infer_dtype(&[], true), "empty");
    }

    #[test]
    fn test_na_nat_sentinels_and_eng_float_format() {
        use super::{
            NA, NAT, NaT, eng_float_format, get_eng_float_format, reset_eng_float_format,
            set_eng_float_format,
        };

        // NA and NAT sentinels
        assert!(NA.is_null());
        assert!(NAT.is_null());
        assert_eq!(NAT, NaT);
        assert_eq!(format!("{NA}"), "None");
        assert_eq!(format!("{NAT}"), "NaT");

        // Engineering float format tests
        assert_eq!(eng_float_format(1000.0, Some(3), false), "1.000E+03");
        assert_eq!(eng_float_format(0.005, Some(3), false), "5.000E-03");
        assert_eq!(eng_float_format(1234567.0, Some(3), false), "1.235E+06");
        assert_eq!(eng_float_format(-9876.54, Some(3), false), "-9.877E+03");
        assert_eq!(eng_float_format(0.0, Some(3), false), "0.000E+00");

        // With prefixes
        assert_eq!(eng_float_format(1000.0, Some(3), true), "1.000k");
        assert_eq!(eng_float_format(0.005, Some(3), true), "5.000m");
        assert_eq!(eng_float_format(1234567.0, Some(3), true), "1.235M");
        assert_eq!(eng_float_format(-9876.54, Some(3), true), "-9.877k");
        assert_eq!(eng_float_format(0.0, Some(3), true), "0.000");
        assert_eq!(eng_float_format(1.5, Some(3), true), "1.500");

        // Special numbers
        assert_eq!(eng_float_format(f64::NAN, Some(3), true), "NaN");
        assert_eq!(eng_float_format(f64::INFINITY, Some(3), true), "inf");
        assert_eq!(eng_float_format(f64::NEG_INFINITY, Some(3), true), "-inf");

        // Configuration helpers
        reset_eng_float_format();
        assert_eq!(get_eng_float_format(), None);
        set_eng_float_format(4, true);
        assert_eq!(get_eng_float_format(), Some((4, true)));
        reset_eng_float_format();
        assert_eq!(get_eng_float_format(), None);
    }

    #[test]
    fn test_options_system() {
        use super::{
            OptionError, OptionValue, describe_option, get_option, option_context, reset_option,
            set_option,
        };

        // Reset to clean state
        reset_option(None).unwrap();

        // 1. Default option checks
        let max_rows = get_option("display.max_rows").unwrap();
        assert_eq!(max_rows.as_int(), Some(60));
        assert_eq!(max_rows, OptionValue::Int(60));
        assert!(!max_rows.is_none());

        // Partial key matching (suffix)
        let min_rows = get_option("min_rows").unwrap();
        assert_eq!(min_rows.as_int(), Some(10));

        // 2. Setting options
        set_option("display.max_rows", 100).unwrap();
        assert_eq!(get_option("display.max_rows").unwrap().as_int(), Some(100));

        set_option("mode.sim_interactive", true).unwrap();
        assert_eq!(
            get_option("mode.sim_interactive").unwrap().as_bool(),
            Some(true)
        );

        set_option("mode.chained_assignment", "raise").unwrap();
        assert_eq!(
            get_option("mode.chained_assignment").unwrap().as_str(),
            Some("raise")
        );

        // 3. OptionError handling
        assert!(matches!(
            get_option("nonexistent.option"),
            Err(OptionError::NotFound { .. })
        ));
        assert!(matches!(
            get_option("display"),
            Err(OptionError::Ambiguous { .. })
        ));

        // 4. describe_option
        let desc = describe_option(Some("max_rows")).unwrap();
        assert!(desc.contains("display.max_rows : [currently: 100]"));

        let desc_all = describe_option(None).unwrap();
        assert!(desc_all.contains("display.width"));
        assert!(desc_all.contains("compute.use_bottleneck"));

        // 5. Scoped option_context
        {
            let _guard = option_context(&[
                ("display.max_rows", OptionValue::Int(999)),
                ("display.precision", OptionValue::Int(2)),
            ])
            .unwrap();

            assert_eq!(get_option("display.max_rows").unwrap().as_int(), Some(999));
            assert_eq!(get_option("display.precision").unwrap().as_int(), Some(2));
        }
        // Restored after guard drop
        assert_eq!(get_option("display.max_rows").unwrap().as_int(), Some(100));
        assert_eq!(get_option("display.precision").unwrap().as_int(), Some(6));

        // 6. Reset single option and all options
        reset_option(Some("display.max_rows")).unwrap();
        assert_eq!(get_option("display.max_rows").unwrap().as_int(), Some(60));

        reset_option(Some("all")).unwrap();
        assert_eq!(
            get_option("mode.chained_assignment").unwrap().as_str(),
            Some("warn")
        );

        // 7. Expanded standard options
        assert_eq!(
            get_option("mode.copy_on_write").unwrap().as_bool(),
            Some(false)
        );
        assert_eq!(
            get_option("mode.data_manager").unwrap().as_str(),
            Some("block")
        );
        assert_eq!(
            get_option("display.large_repr").unwrap().as_str(),
            Some("truncate")
        );
        assert_eq!(
            get_option("display.max_info_columns").unwrap().as_int(),
            Some(100)
        );
        assert_eq!(
            get_option("display.memory_usage").unwrap().as_bool(),
            Some(true)
        );
        assert_eq!(
            get_option("display.colheader_justify").unwrap().as_str(),
            Some("right")
        );
        assert!(get_option("display.chop_threshold").unwrap().is_none());
        assert_eq!(
            get_option("io.parquet.engine").unwrap().as_str(),
            Some("auto")
        );
        assert_eq!(
            get_option("plotting.backend").unwrap().as_str(),
            Some("matplotlib")
        );
        assert_eq!(
            get_option("plotting.matplotlib.register_converters")
                .unwrap()
                .as_bool(),
            Some(true)
        );

        // From<()> for OptionValue
        set_option("display.chop_threshold", ()).unwrap();
        assert!(get_option("display.chop_threshold").unwrap().is_none());
    }

    #[test]
    fn test_scalar_typed_accessors() {
        use super::{Interval, IntervalClosed, Period, PeriodFreq, Scalar};

        let s_i64 = Scalar::Int64(42);
        assert_eq!(s_i64.as_i64(), Some(42));
        assert_eq!(s_i64.as_int(), Some(42));
        assert_eq!(s_i64.as_f64(), None);
        assert_eq!(s_i64.as_float(), None);
        assert_eq!(s_i64.as_bool(), None);
        assert_eq!(s_i64.as_str(), None);

        let s_f64 = Scalar::Float64(2.75);
        assert_eq!(s_f64.as_f64(), Some(2.75));
        assert_eq!(s_f64.as_float(), Some(2.75));
        assert_eq!(s_f64.as_i64(), None);
        assert_eq!(s_f64.as_int(), None);

        let s_bool = Scalar::Bool(true);
        assert_eq!(s_bool.as_bool(), Some(true));
        assert_eq!(s_bool.as_int(), None);

        let s_str = Scalar::Utf8("pandas".to_string());
        assert_eq!(s_str.as_str(), Some("pandas"));
        assert_eq!(s_str.as_bool(), None);

        let s_dt = Scalar::Datetime64(1_000_000_000);
        assert_eq!(s_dt.as_datetime_nanos(), Some(1_000_000_000));
        assert_eq!(s_dt.as_str(), None);

        let s_td = Scalar::Timedelta64(500_000);
        assert_eq!(s_td.as_timedelta_nanos(), Some(500_000));
        assert_eq!(s_td.as_int(), None);

        let s_per = Scalar::Period(Period::new(2024, PeriodFreq::Daily));
        assert_eq!(s_per.as_period_ordinal(), Some(2024));

        let s_iv = Scalar::Interval(Interval::new(0.0, 10.0, IntervalClosed::Both));
        assert_eq!(
            s_iv.as_interval(),
            Some(Interval::new(0.0, 10.0, IntervalClosed::Both))
        );
    }

    #[test]
    fn test_api_submodules_and_types_inspectors() {
        use super::{
            DType, Scalar,
            api::{extensions, indexers, types},
        };

        // api::types scalar inspectors
        assert!(types::is_number(&Scalar::Int64(42)));
        assert!(types::is_number(&Scalar::Float64(42.5)));
        assert!(types::is_number(&Scalar::Bool(true)));
        assert!(!types::is_number(&Scalar::Utf8("pandas".into())));

        assert!(types::is_bool(&Scalar::Bool(false)));
        assert!(!types::is_bool(&Scalar::Int64(0)));

        assert!(types::is_integer(&Scalar::Int64(10)));
        assert!(!types::is_integer(&Scalar::Float64(10.0)));

        assert!(types::is_float(&Scalar::Float64(10.0)));
        assert!(!types::is_float(&Scalar::Int64(10)));

        // api::types dtype inspectors
        assert!(types::is_float64_dtype(&DType::Float64));
        assert!(types::is_float64_dtype(&DType::Float64Nullable));
        assert!(!types::is_float64_dtype(&DType::Int64));
        assert!(!types::is_int32_dtype(&DType::Int64));

        // api::extensions compatibility hooks
        extensions::register_dataframe_accessor("geo");
        extensions::register_series_accessor("geo");
        extensions::register_index_accessor("geo");

        // api::indexers
        let base = indexers::BaseIndexer::new(5, 1);
        assert_eq!(base.window_size, 5);
        assert_eq!(base.step, 1);

        let fwd = indexers::FixedForwardWindowIndexer::new(3);
        assert_eq!(fwd.window_size, 3);

        let var = indexers::VariableOffsetWindowIndexer::new(100);
        assert_eq!(var.index_offset, 100);
    }

    #[test]
    fn test_extension_dtypes_and_parameterized_parsing() {
        use super::{
            AsDType, CategoricalDtype, DType, IntervalClosed, IntervalDtype, PeriodDtype, Scalar,
            SparseDType, api::types, pandas_dtype,
        };

        // CategoricalDtype
        let cat_default = CategoricalDtype::default();
        assert_eq!(cat_default.name(), "category");
        assert_eq!(cat_default.kind(), "O");
        assert!(!cat_default.ordered());
        assert_eq!(cat_default.categories(), None);
        assert_eq!(cat_default.as_dtype(), DType::Categorical);
        assert!(types::is_categorical_dtype(&cat_default));
        assert_eq!(
            cat_default.to_string(),
            "CategoricalDtype(categories=None, ordered=False)"
        );

        let cat_custom =
            CategoricalDtype::new(Some(vec!["low".to_string(), "high".to_string()]), true);
        assert!(cat_custom.ordered());
        assert_eq!(
            cat_custom.categories(),
            Some(&["low".to_string(), "high".to_string()][..])
        );
        assert!(cat_custom.to_string().contains("ordered=True"));

        // PeriodDtype
        let per_default = PeriodDtype::default();
        assert_eq!(per_default.freq(), "D");
        assert_eq!(per_default.name(), "period[D]");
        assert_eq!(per_default.kind(), "O");
        assert_eq!(per_default.as_dtype(), DType::Period);
        assert!(types::is_period_dtype(&per_default));
        assert_eq!(per_default.to_string(), "period[D]");

        let per_custom = PeriodDtype::new("M");
        assert_eq!(per_custom.freq(), "M");
        assert_eq!(per_custom.to_string(), "period[M]");

        // IntervalDtype
        let int_default = IntervalDtype::default();
        assert_eq!(*int_default.subtype(), DType::Float64);
        assert_eq!(int_default.closed(), Some(IntervalClosed::Right));
        assert_eq!(int_default.name(), "interval");
        assert_eq!(int_default.kind(), "O");
        assert_eq!(int_default.as_dtype(), DType::Interval);
        assert!(types::is_interval_dtype(&int_default));
        assert_eq!(int_default.to_string(), "interval[float64, right]");

        let int_custom = IntervalDtype::new(DType::Int64, Some(IntervalClosed::Both));
        assert_eq!(*int_custom.subtype(), DType::Int64);
        assert_eq!(int_custom.closed(), Some(IntervalClosed::Both));
        assert_eq!(int_custom.to_string(), "interval[int64, both]");

        // SparseDType AsDType
        let sp = SparseDType::new(DType::Float64, Scalar::Float64(0.0)).unwrap();
        assert_eq!(sp.as_dtype(), DType::Sparse);
        assert!(types::is_sparse(&sp));

        // Parameterized pandas_dtype parsing
        assert_eq!(pandas_dtype("period[D]").unwrap(), DType::Period);
        assert_eq!(pandas_dtype("Period[M]").unwrap(), DType::Period);
        assert_eq!(pandas_dtype("interval[float64]").unwrap(), DType::Interval);
        assert_eq!(pandas_dtype("Interval[int64]").unwrap(), DType::Interval);
        assert_eq!(pandas_dtype("sparse[float64]").unwrap(), DType::Sparse);
        assert_eq!(pandas_dtype("Sparse[int64, 0]").unwrap(), DType::Sparse);
    }
}

/// `NumericWidth` / `NumpyNumeric` — numpy's narrow numeric dtypes and their
/// promotion (fvsao.23). Expected values are live pandas 2.2.3 / numpy 2.4.6.
#[cfg(test)]
mod numeric_width_fvsao23 {
    use super::{DType, NumericWidth, NumpyNumeric, numpy_pairwise_sum};

    #[test]
    fn float32_sum_is_numpys_pairwise_sum_bit_for_bit() {
        // numpy 2.4.6: a = ((arange(n) * 37) % 1000).astype(float32) *
        // float32(0.013); a.sum().view(uint32). Lengths 5 and 64 are ones
        // where a float64 sum rounded once gives another float32 (NEGATIVE).
        let cases: [(usize, u32); 5] = [
            (5, 1_083_829_126),
            (64, 1_136_679_190),
            (129, 1_145_981_108),
            (1000, 1_170_926_592),
            (4097, 1_188_011_795),
        ];
        for (n, bits) in cases {
            #[allow(clippy::cast_precision_loss)] // below 1000
            let values: Vec<f32> = (0..n)
                .map(|k| ((k * 37) % 1000) as f32 * 0.013_f32)
                .collect();
            assert_eq!(numpy_pairwise_sum(&values).to_bits(), bits, "n={n}");
            if n < 100 {
                #[allow(clippy::cast_possible_truncation)]
                let rounded_once = values.iter().map(|&v| f64::from(v)).sum::<f64>() as f32;
                assert_ne!(rounded_once.to_bits(), bits, "n={n}");
            }
        }
        assert_eq!(numpy_pairwise_sum::<f32>(&[]), 0.0);
    }

    #[test]
    fn names_parse_and_round_trip() {
        for width in NumericWidth::ALL {
            for nullable in [false, true] {
                assert_eq!(
                    NumericWidth::parse(width.name(nullable)),
                    Some((width, nullable))
                );
            }
        }
        for (name, expected) in [
            ("<i4", (NumericWidth::Int32, false)),
            ("f4", (NumericWidth::Float32, false)),
            ("UInt8Dtype", (NumericWidth::UInt8, true)),
        ] {
            assert_eq!(NumericWidth::parse(name), Some(expected), "{name}");
        }
        // The 64-bit names are DType's, not a width: 'i8' is numpy's int64.
        for name in ["int64", "Int64", "float64", "i8", "f8", "int", "float"] {
            assert_eq!(NumericWidth::parse(name), None, "{name}");
        }
    }

    #[test]
    fn wrapping_is_numpys_modular_cast_not_saturation() {
        // pd.Series([1, 2, 300, -5]).astype('int8') -> [1, 2, 44, -5]
        assert_eq!(NumericWidth::Int8.wrap_int(300), Some(44));
        // .astype('uint8') -> [1, 2, 44, 251]; uint16 -5 -> 65531
        assert_eq!(NumericWidth::UInt8.wrap_int(-5), Some(251));
        assert_eq!(NumericWidth::UInt16.wrap_int(-5), Some(65531));
        assert_eq!(NumericWidth::UInt32.wrap_int(-5), Some(4_294_967_291));
        // int8 100 + 100 -> -56; 100 * 2 -> -56
        assert_eq!(NumericWidth::Int8.wrap_int(200), Some(-56));
        assert_eq!(
            NumericWidth::Int32.wrap_int(i64::from(i32::MAX) + 1),
            Some(i64::from(i32::MIN))
        );
        // A wrapped i64 product reduces to the width's product.
        let product = 50_000_i64.wrapping_pow(5);
        assert_eq!(
            NumericWidth::Int32.wrap_int(product),
            Some(i64::from(50_000_i32.wrapping_pow(5)))
        );
        // uint64 at or above 2**63 is refused, never stored negative.
        assert_eq!(NumericWidth::UInt64.wrap_int(-1), None);
        assert_eq!(NumericWidth::UInt64.wrap_int(7), Some(7));
        assert_eq!(NumericWidth::Float32.wrap_int(1), None);
        assert!(NumericWidth::Int8.holds_int(-128) && !NumericWidth::Int8.holds_int(128));
    }

    #[test]
    fn float32_rounding_is_to_nearest_not_truncation() {
        // np.float32(0.1) as float64 -> 0.10000000149011612
        assert_eq!(NumericWidth::round_f32(0.1), 0.100_000_001_490_116_12);
        // float32 0.1 + 0.2 -> 0.30000001192092896 (not float64's
        // 0.30000000000000004)
        let sum =
            NumericWidth::round_f32(NumericWidth::round_f32(0.1) + NumericWidth::round_f32(0.2));
        assert_eq!(sum, 0.300_000_011_920_928_96);
        // 1 + 2**-24 is a tie between 1 and 1 + 2**-23: ties to even -> 1.
        // 1 + 3 * 2**-25 is above the tie: rounds up, where truncation stays 1.
        assert_eq!(NumericWidth::round_f32(1.0 + 2f64.powi(-24)), 1.0);
        let above_tie = 1.0 + 3.0 * 2f64.powi(-25);
        assert_eq!(NumericWidth::round_f32(above_tie), 1.0 + 2f64.powi(-23));
        assert!(NumericWidth::round_f32(f64::NAN).is_nan());
        assert_eq!(NumericWidth::round_f32(1e300), f64::INFINITY);
    }

    #[test]
    fn result_type_matches_numpy_promotion() {
        use NumpyNumeric::{Bool, Float, Int, UInt};
        let cases = [
            (Int(32), Int(64), Int(64)), // int32 + int64 -> int64
            (Int(8), UInt(8), Int(16)),  // int8 + uint8 -> int16
            (Int(16), UInt(8), Int(16)),
            (Int(8), UInt(16), Int(32)),
            (Int(32), UInt(32), Int(64)),
            (Int(64), UInt(64), Float(64)), // no integer holds both
            (UInt(8), UInt(32), UInt(32)),
            (Float(32), Int(8), Float(32)), // float32 * int8 -> float32
            (Float(32), UInt(16), Float(32)),
            (Float(32), Int(32), Float(64)), // float32 * int32 -> float64
            (Float(32), Float(64), Float(64)),
            (Bool, Int(8), Int(8)),
            (Bool, Float(32), Float(32)),
        ];
        for (a, b, expected) in cases {
            assert_eq!(a.result_type(b), expected, "{a:?} {b:?}");
            assert_eq!(b.result_type(a), expected, "{b:?} {a:?}");
        }
        // NEP 50: int32 + 1 -> int32; int32 + 0.5 -> float64;
        // float32 + 0.2 -> float32
        assert_eq!(Int(32).with_python_int(), Int(32));
        assert_eq!(Int(32).with_python_float(), Float(64));
        assert_eq!(Float(32).with_python_float(), Float(32));
        assert_eq!(Bool.with_python_int(), Int(64));
    }

    #[test]
    fn columns_map_to_numpy_dtypes() {
        let cases = [
            (DType::Int64, None, Some(NumpyNumeric::Int(64))),
            (
                DType::Int64Nullable,
                Some(NumericWidth::UInt8),
                Some(NumpyNumeric::UInt(8)),
            ),
            (
                DType::Float64,
                Some(NumericWidth::Float32),
                Some(NumpyNumeric::Float(32)),
            ),
            // A width its storage cannot carry is not a numpy dtype.
            (DType::Float64, Some(NumericWidth::Int8), None),
            (DType::Utf8, None, None),
        ];
        for (dtype, width, expected) in cases {
            assert_eq!(NumpyNumeric::of(&dtype, width), expected, "{dtype:?}");
        }
        for width in NumericWidth::ALL {
            assert_eq!(NumpyNumeric::of_width(width).width(), Some(width));
            assert!(width.fits_storage(&width.storage(false)));
            assert!(width.fits_storage(&width.storage(true)));
        }
        assert_eq!(NumpyNumeric::Int(64).width(), None);
    }

    #[test]
    fn downcast_and_category_code_widths() {
        // to_numeric([1, 2], downcast='integer') -> int8; [1, 300] signed ->
        // int16, unsigned -> uint16
        let int32_max_plus_one = i64::from(i32::MAX) + 1;
        let signed = [
            ((1, 2), Some(NumericWidth::Int8)),
            ((1, 300), Some(NumericWidth::Int16)),
            ((0, int32_max_plus_one), None),
        ];
        for ((low, high), expected) in signed {
            assert_eq!(NumericWidth::smallest_signed(low, high), expected);
        }
        let unsigned = [((1, 300), Some(NumericWidth::UInt16)), ((-1, 3), None)];
        for ((low, high), expected) in unsigned {
            assert_eq!(NumericWidth::smallest_unsigned(low, high), expected);
        }
        // cat.codes: 2 categories int8, 200 int16; 126 int8, 127 int16
        for (categories, expected) in [
            (2, NumericWidth::Int8),
            (126, NumericWidth::Int8),
            (127, NumericWidth::Int16),
            (200, NumericWidth::Int16),
        ] {
            assert_eq!(NumericWidth::for_category_codes(categories), Some(expected));
        }
        assert_eq!(NumericWidth::itemsize(NumericWidth::Int8), 1);
        assert_eq!(NumericWidth::Float32.itemsize(), 4);
    }
}

/// `PandasReductions` against live pandas 2.2.3 / numpy 2.3.5: the bits of
/// `Series(...).sum() / mean() / var() / std() / sem() / skew() / kurt()`
/// over data both sides build with the same integer arithmetic and one
/// division (br-frankenpandas-9iim6).
#[cfg(test)]
mod pandas_reductions_9iim6 {
    use super::{MissingLayout, PandasReductions, ReductionValues};

    /// `((k * 7919 + 13) % 100003) / 7.0 - 7000.0`, times 1e6 where
    /// `k % 5 == 0`; missing where `k % 11 == 3`.
    #[allow(clippy::cast_precision_loss)] // below 100003
    fn floats(n: usize) -> (Vec<f64>, Vec<u64>) {
        let mut present = vec![0_u64; n.div_ceil(64)];
        let values = (0..n)
            .map(|k| {
                if k % 11 != 3 {
                    present[k / 64] |= 1 << (k % 64);
                }
                let base = ((k * 7919 + 13) % 100_003) as f64 / 7.0 - 7000.0;
                if k % 5 == 0 { base * 1e6 } else { base }
            })
            .collect();
        (values, present)
    }

    /// `(k * 7919 + 13) % 100003 * 3_000_000_007`.
    fn ints(n: usize) -> Vec<i64> {
        (0..n)
            .map(|k| i64::try_from((k * 7919 + 13) % 100_003).unwrap() * 3_000_000_007)
            .collect()
    }

    fn assert_bits(got: &[f64], expected: &[u64], case: &str) {
        let got: Vec<u64> = got.iter().map(|value| value.to_bits()).collect();
        assert_eq!(got, expected, "{case}");
    }

    #[test]
    fn numpy_float64_with_nan_matches_pandas_bits() {
        // pandas: s = Series(floats(n)) with NaN at the missing slots.
        let cases: [(usize, [u64; 7]); 7] = [
            (
                7,
                [
                    0xc1ff_1185_2dcb_6db6,
                    0xc1d4_b658_c932_4924,
                    0x43db_301d_4a8d_87a3,
                    0x41e4_db58_e2f1_458e,
                    0x41d1_078f_09d3_9c5c,
                    0xc002_1f47_ceae_1b43,
                    0x4014_c8bc_93df_56e6,
                ],
            ),
            (
                8,
                [
                    0xc1ff_1184_f43d_b6da,
                    0xc1d1_c0de_426c_687d,
                    0x43d7_9d3c_ecd2_da2b,
                    0x41e3_7012_7d6c_71a5,
                    0x41cd_631d_3379_9929,
                    0xc003_b196_82f9_28dc,
                    0x4018_9de2_eba9_5ecc,
                ],
            ),
            (
                127,
                [
                    0x4200_324e_3389_2490,
                    0x4192_0704_ad1e_360d,
                    0x43c9_4a6b_3390_577d,
                    0x41dc_72bf_d6fa_9808,
                    0x41a5_38f5_8417_ae1e,
                    0x3fd0_b6bf_045c_e4d5,
                    0x4017_1585_bf13_21c4,
                ],
            ),
            (
                128,
                [
                    0x4200_324d_7236_db6e,
                    0x4191_df3a_f99d_a2ae,
                    0x43c9_1234_ffb7_4a93,
                    0x41dc_5310_c97c_292c,
                    0x41a5_09f4_cfcf_9206,
                    0x3fd0_d9df_0d68_00b0,
                    0x4017_61b6_5653_ae82,
                ],
            ),
            (
                129,
                [
                    0x4200_324c_d43e_db71,
                    0x4191_b81f_8a1d_61da,
                    0x43c8_daf6_85d3_386f,
                    0x41dc_33ca_af49_8c24,
                    0x41a4_dbc2_8609_a567,
                    0x3fd0_fcc5_39d9_6901,
                    0x4017_ade4_7855_7c25,
                ],
            ),
            (
                1000,
                [
                    0x421a_d4f6_8061_248e,
                    0x417e_39f9_3e1a_a248,
                    0x43c7_9481_cba1_263b,
                    0x41db_7825_28c0_37cc,
                    0x418d_27ba_a0ea_2f9a,
                    0x3fc8_e53a_e277_3d7f,
                    0x4018_3c97_3603_dfd0,
                ],
            ),
            (
                100_000,
                [
                    0x4283_088c_316e_46dc,
                    0x417b_7135_0c27_1185,
                    0x43c7_a0de_3b8e_ea34,
                    0x41db_7f57_6673_8d6b,
                    0x4157_58cc_33fd_4ae6,
                    0x3fc7_f1cf_b14a_14c8,
                    0x4018_06b5_f26a_c384,
                ],
            ),
        ];
        let all = |r: &PandasReductions<'_>| {
            [
                r.sum(),
                r.mean(),
                r.var(1),
                r.std(1),
                r.sem(1),
                r.skew(),
                r.kurt(),
            ]
        };
        for (n, expected) in cases {
            let (values, present) = floats(n);
            let r = PandasReductions::new(
                ReductionValues::Float(&values),
                Some(&present),
                MissingLayout::Numpy,
            );
            assert_bits(&all(&r), &expected, &format!("float64 n={n}"));
            // The same column holding NaN in its missing slots, whole and as
            // a concat's chunks.
            let with_nan: Vec<f64> = values
                .iter()
                .enumerate()
                .map(|(k, &value)| if k % 11 == 3 { f64::NAN } else { value })
                .collect();
            let r = PandasReductions::numpy_nan_missing(ReductionValues::Float(&with_nan));
            assert_bits(&all(&r), &expected, &format!("float64 NaN n={n}"));
            let (head, tail) = with_nan.split_at(n / 3);
            let chunks = [head, tail];
            let r = PandasReductions::numpy_nan_missing(ReductionValues::FloatChunks(&chunks));
            assert_bits(&all(&r), &expected, &format!("float64 NaN chunks n={n}"));
        }
        // NEGATIVE: the present values added left to right are not pandas'.
        let (values, present) = floats(100_000);
        let left_fold: f64 = values
            .iter()
            .enumerate()
            .filter(|&(k, _)| present[k / 64] >> (k % 64) & 1 == 1)
            .map(|(_, value)| value)
            .sum();
        assert_ne!(left_fold.to_bits(), 0x4283_088c_316e_46dc);
    }

    #[test]
    fn numpy_int64_mean_sums_through_the_cast_buffer() {
        // pandas: Series(ints(n)) (int64): mean, var, sem, skew, kurt.
        let cases: [(usize, [u64; 5]); 3] = [
            (
                129,
                [
                    0x42e0_dda2_9987_3f9e,
                    0x45b9_0e2a_887d_aeda,
                    0x429c_34a1_c273_372f,
                    0x3f95_9e9d_c69e_ec88,
                    0xbff3_844b_ba13_eac1,
                ],
            ),
            (
                8193,
                [
                    0x42e1_0d5b_e407_5aa7,
                    0x45b8_3bf5_04f5_f2fc,
                    0x426b_d893_c5c9_85b1,
                    0x3f42_7452_ff15_86c7,
                    0xbff3_318c_611b_b59c,
                ],
            ),
            (
                20_000,
                [
                    0x42e1_0d17_ebf8_272d,
                    0x45b8_3c24_c921_82b6,
                    0x4261_d2a2_f139_68e2,
                    0x3f31_a21c_d4bb_ff52,
                    0xbff3_328c_4edc_26ee,
                ],
            ),
        ];
        for (n, expected) in cases {
            let values = ints(n);
            let r =
                PandasReductions::new(ReductionValues::Int(&values), None, MissingLayout::Numpy);
            let got = [r.mean(), r.var(1), r.sem(1), r.skew(), r.kurt()];
            assert_bits(&got, &expected, &format!("int64 n={n}"));
            // The same values read as chunks give the same bits.
            let (head, tail) = values.split_at(n / 3);
            let (middle, rest) = tail.split_at(1);
            let chunks = [head, middle, &[][..], rest];
            let chunked = PandasReductions::new(
                ReductionValues::IntChunks(&chunks),
                None,
                MissingLayout::Numpy,
            );
            let got = [
                chunked.mean(),
                chunked.var(1),
                chunked.sem(1),
                chunked.skew(),
                chunked.kurt(),
            ];
            assert_bits(&got, &expected, &format!("int64 chunks n={n}"));
        }
    }

    #[test]
    fn masked_columns_add_runs_of_present_values() {
        // pandas: Series(pd.array(floats(n), dtype="Float64")) with NA at the
        // missing slots: sum, mean, var, sem. sum / mean differ from the
        // float64 column's above (n = 129: ...6e against ...71) - the runs.
        let cases: [(usize, [u64; 4]); 3] = [
            (
                129,
                [
                    0x4200_324c_d43e_db6e,
                    0x4191_b81f_8a1d_61d6,
                    0x43c8_daf6_85d3_3872,
                    0x41a4_dbc2_8609_a567,
                ],
            ),
            (
                1000,
                [
                    0x421a_d4f6_8061_2492,
                    0x417e_39f9_3e1a_a24c,
                    0x43c7_9481_cba1_263a,
                    0x418d_27ba_a0ea_2f9a,
                ],
            ),
            (
                100_000,
                [
                    0x4283_088c_316e_46de,
                    0x417b_7135_0c27_1188,
                    0x43c7_a0de_3b8e_ea37,
                    0x4157_58cc_33fd_4ae6,
                ],
            ),
        ];
        for (n, expected) in cases {
            let (values, present) = floats(n);
            let r = PandasReductions::new(
                ReductionValues::Float(&values),
                Some(&present),
                MissingLayout::Masked,
            );
            assert_bits(
                &[r.sum(), r.mean(), r.var(1), r.sem(1)],
                &expected,
                &format!("Float64 n={n}"),
            );
            let (head, tail) = values.split_at(n / 2 + 1);
            let chunks = [head, tail];
            let chunked = PandasReductions::new(
                ReductionValues::FloatChunks(&chunks),
                Some(&present),
                MissingLayout::Masked,
            );
            let got = [
                chunked.sum(),
                chunked.mean(),
                chunked.var(1),
                chunked.sem(1),
            ];
            assert_bits(&got, &expected, &format!("Float64 chunks n={n}"));
        }
        // pandas: pd.array(ints(n), dtype="Int64") with NA where k % 997 == 5:
        // mean and var, the runs summed within numpy's 8192-value buffers.
        for (n, expected) in [
            (8193, [0x42e1_0f35_29c2_807b_u64, 0x45b8_39ed_8746_bdcc]),
            (20_000, [0x42e1_0cf2_cc56_752a, 0x45b8_3c63_72fc_fad5]),
        ] {
            let values = ints(n);
            let mut present = vec![0_u64; n.div_ceil(64)];
            for k in (0..n).filter(|k| k % 997 != 5) {
                present[k / 64] |= 1 << (k % 64);
            }
            let r = PandasReductions::new(
                ReductionValues::Int(&values),
                Some(&present),
                MissingLayout::Masked,
            );
            assert_bits(&[r.mean(), r.var(1)], &expected, &format!("Int64 n={n}"));
        }
    }

    #[test]
    fn edge_cases_match_pandas() {
        let reductions = |values: &[f64], present: Option<&[u64]>| {
            let r = PandasReductions::new(
                ReductionValues::Float(values),
                present,
                MissingLayout::Numpy,
            );
            [r.sum(), r.mean(), r.var(1), r.sem(1), r.skew(), r.kurt()]
        };
        // pandas: [1.5] * 10 -> 15.0 1.5 0.0 0.0 0.0 0.0 (a constant's kurt
        // is 0, not 0 minus the bias term); [2.0] * 3 kurt NaN.
        let constant = reductions(&[1.5; 10], None);
        assert_eq!(constant, [15.0, 1.5, 0.0, 0.0, 0.0, 0.0]);
        assert!(reductions(&[2.0; 3], None)[5].is_nan());
        // [1, 2] skew NaN; [1, 2, 4] skew 0.9352195295828237.
        assert!(reductions(&[1.0, 2.0], None)[4].is_nan());
        assert_eq!(
            reductions(&[1.0, 2.0, 4.0], None)[4],
            0.935_219_529_582_823_7
        );
        // Empty / all missing: sum 0.0, the rest NaN.
        let empty = reductions(&[], None);
        assert_eq!(empty[0], 0.0);
        assert!(empty[1..].iter().all(|value| value.is_nan()));
        let all_missing = reductions(&[3.0; 5], Some(&[0]));
        assert_eq!(all_missing[0], 0.0);
        assert!(all_missing[1].is_nan());
        // -0.0 * 10 sums to 0.0 (numpy adds onto the identity 0.0).
        assert_eq!(
            reductions(&[-0.0; 10], None)[0].to_bits(),
            0.0_f64.to_bits()
        );
        // An inf: sum / mean inf, the spread NaN.
        let inf = reductions(&[1.0, f64::INFINITY, 2.0, 5.0], None);
        assert_eq!(inf[0], f64::INFINITY);
        assert!(inf[2..].iter().all(|value| value.is_nan()));
    }

    #[test]
    fn int64_mean_skipping_is_the_filled_mean_vk7y9() {
        // A datetime64 mean read straight off its nanos, NaT as 0, is the
        // bit-identical mean of the filled copy under its presence bits -
        // across cast-buffer chunks, with NaT anywhere (br-frankenpandas-vk7y9).
        const NAT: i64 = i64::MIN;
        let nanos: Vec<i64> = (0..20_000_i64)
            .map(|k| {
                if k % 13 == 5 {
                    NAT
                } else {
                    1_577_836_800_000_000_000 + k * 3_600_000_000_123
                }
            })
            .collect();
        let mut present = vec![0_u64; nanos.len().div_ceil(64)];
        let filled: Vec<i64> = nanos
            .iter()
            .enumerate()
            .map(|(i, &ns)| {
                if ns == NAT {
                    0
                } else {
                    present[i / 64] |= 1 << (i % 64);
                    ns
                }
            })
            .collect();
        let expected = PandasReductions::new(
            ReductionValues::Int(&filled),
            Some(&present),
            MissingLayout::Numpy,
        )
        .mean();
        assert_eq!(
            PandasReductions::int64_mean_skipping(&nanos, NAT).to_bits(),
            expected.to_bits()
        );
        // NEGATIVE: every slot missing is NaN, not a mean of the zeros.
        assert!(PandasReductions::int64_mean_skipping(&[NAT, NAT], NAT).is_nan());
        assert!(PandasReductions::int64_mean_skipping(&[], NAT).is_nan());
    }
}

/// pandas' default text-to-float64 conversion against live pandas 2.2.3
/// bits: `read_csv(StringIO('x\n' + token), dtype={'x': 'float64'})`
/// (br-frankenpandas-py3c0).
#[cfg(test)]
mod pandas_decimal_py3c0 {
    use super::{PandasDecimal, pandas_decimal_to_f64, pandas_int_to_f64};

    fn bits(token: &str) -> u64 {
        match pandas_decimal_to_f64(token.as_bytes()) {
            PandasDecimal::Value(value) => value.to_bits(),
            other => panic!("{token:?}: {other:?}"),
        }
    }

    #[test]
    fn tokens_convert_to_pandas_bits() {
        let cases = [
            ("9.890295358649789", 0x4023_c7d4_cb12_5ce4),
            ("0.8690736625851781286570704999", 0x3feb_cf73_91d3_c8f1),
            ("0.000000068288360759838675650889", 0x3e72_54bd_8bcd_610b),
            ("-0.0080749473608410608782560", 0xbf80_8999_16a7_63f3),
            ("99999999999999999", 0x4376_3457_85d8_a001),
            ("1234567890123456789012345", 0x44f0_56e0_f36a_6444),
            // 17 leading zeros are the 17 digits kept.
            ("00000000000000000.5", 0x0000_0000_0000_0000),
            ("-00000000000000000.5", 0x8000_0000_0000_0000),
            ("1.5E+10", 0x420b_f08e_b000_0000),
            ("-.5e-3", 0xbf40_624d_d2f1_a9fc),
            ("5.", 0x4014_0000_0000_0000),
            ("1e-320", 0x0000_0000_0000_07e8),
            ("2.5e-310", 0x0000_2e05_5c9a_3f6c),
            ("-1e-400", 0x8000_0000_0000_0000),
            // Below 1e-616: +0.0, the sign dropped.
            ("-1e-700", 0x0000_0000_0000_0000),
            // The exponent wraps as a 32-bit integer.
            ("1e-4294967296", 0x3ff0_0000_0000_0000),
            ("1.7976931348623157e308", 0x7fef_ffff_ffff_ffff),
            ("0.001e310", 0x7fac_7b1f_3cac_7433),
        ];
        for (token, expected) in cases {
            assert_eq!(bits(token), expected, "{token:?}");
        }
        // NEGATIVE: the correctly rounded value is not pandas'.
        let correctly_rounded: f64 = "9.890295358649789".parse().unwrap();
        assert_ne!(correctly_rounded.to_bits(), 0x4023_c7d4_cb12_5ce4);
    }

    #[test]
    fn what_pandas_does_not_read_as_a_float() {
        for token in [
            "1e309",
            "0e400",
            "1.8e308",
            "1e+0000000000000000001",
            "1e-2147483649",
            "1e",
            "1e+",
            "1.5d3",
            "0x10",
            "1_000.5",
            "1..5",
        ] {
            assert_eq!(
                pandas_decimal_to_f64(token.as_bytes()),
                PandasDecimal::Rejected,
                "{token:?}"
            );
        }
        for token in ["inf", "-Infinity", "nan", ".", "-", "e5", "+.e1", "--1", ""] {
            assert_eq!(
                pandas_decimal_to_f64(token.as_bytes()),
                PandasDecimal::NotDecimal,
                "{token:?}"
            );
        }
    }

    #[test]
    fn an_integer_in_a_float_column_takes_the_same_conversion() {
        assert_eq!(pandas_int_to_f64(-42).to_bits(), (-42.0_f64).to_bits());
        assert_eq!(
            pandas_int_to_f64(99_999_999_999_999_999).to_bits(),
            0x4376_3457_85d8_a001
        );
        assert_eq!(
            pandas_int_to_f64(-99_999_999_999_999_999).to_bits(),
            0xc376_3457_85d8_a001
        );
    }

    /// The civil-date month shift is chrono's relativedelta (a date made,
    /// moved and read back) for every day of the month at its edges, leap
    /// and plain years, before and after 1970, sub-second times and month
    /// counts of either sign (br-frankenpandas-4g57c). NEGATIVE: a shift past
    /// datetime64[ns] (either end, or a month count near i64) is None, as
    /// chrono's timestamp is out of range.
    #[test]
    fn calendar_months_match_chrono_relativedelta_4g57c() {
        use chrono::{Datelike, NaiveDate};

        use super::add_calendar_months_nanos;
        let reference = |nanos: i64, months: i64| -> Option<i64> {
            let at = chrono::DateTime::from_timestamp(
                nanos.div_euclid(1_000_000_000),
                u32::try_from(nanos.rem_euclid(1_000_000_000)).ok()?,
            )?
            .naive_utc();
            let total = i64::from(at.year())
                .checked_mul(12)?
                .checked_add(i64::from(at.month0()))?
                .checked_add(months)?;
            let year = i32::try_from(total.div_euclid(12)).ok()?;
            let month = u32::try_from(total.rem_euclid(12)).ok()? + 1;
            let last = (28..=31)
                .rev()
                .find(|day| NaiveDate::from_ymd_opt(year, month, *day).is_some())?;
            NaiveDate::from_ymd_opt(year, month, at.day().min(last))?
                .and_time(at.time())
                .and_utc()
                .timestamp_nanos_opt()
        };
        let day_nanos = 86_400_000_000_000_i64;
        let mut checked = 0;
        for year in [1678, 1699, 1900, 1969, 1970, 2000, 2023, 2024, 2100, 2261] {
            for month in 1..=12 {
                for day in [1, 15, 27, 28, 29, 30, 31] {
                    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
                        continue;
                    };
                    let Some(midnight) = date
                        .and_hms_opt(0, 0, 0)
                        .and_then(|at| at.and_utc().timestamp_nanos_opt())
                    else {
                        continue;
                    };
                    for time in [0, 1, 37_123_456_789, day_nanos - 1] {
                        let nanos = midnight + time;
                        for months in [-2400, -13, -12, -1, 0, 1, 2, 11, 12, 25, 1200] {
                            assert_eq!(
                                add_calendar_months_nanos(nanos, months),
                                reference(nanos, months),
                                "{nanos} + {months} months"
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 30_000, "{checked}");
        // NEGATIVE: out of range at both ends and for absurd month counts.
        let last = i64::MAX - 1;
        assert_eq!(add_calendar_months_nanos(last, 1), None);
        assert_eq!(reference(last, 1), None);
        assert_eq!(add_calendar_months_nanos(i64::MIN + 1, -1), None);
        assert_eq!(add_calendar_months_nanos(0, i64::MAX), None);
        assert_eq!(add_calendar_months_nanos(0, i64::MIN), None);
        assert_eq!(add_calendar_months_nanos(0, 12 * 400), None);
        assert_eq!(super::add_calendar_months_days(i64::MAX, 1), None);
        assert_eq!(super::add_calendar_months_days(0, i64::MAX), None);
        // The clipped day: Jan 31 2024 + 1 month is Feb 29.
        let jan31 = 19_753 * day_nanos;
        assert_eq!(
            add_calendar_months_nanos(jan31, 1),
            Some(19_782 * day_nanos)
        );
    }

    /// A numbered host value equals another as their numbers and hashes as
    /// its number, the host's own eq not asked; an unnumbered one asks it
    /// (br-frankenpandas-jq8qb). NEGATIVE: numbered values of different
    /// numbers differ though the host calls them equal; a numbered value
    /// beside an unnumbered one takes the host's answer.
    #[test]
    fn numbered_host_values_compare_and_hash_by_number_jq8qb() {
        use std::hash::{Hash, Hasher};

        use super::{HostObject, HostValue, ObjectValue};

        struct Numbered(Option<i64>, &'static str);
        impl HostObject for Numbered {
            fn host_eq(&self, other: &dyn HostObject) -> bool {
                other
                    .as_any()
                    .downcast_ref::<Self>()
                    .is_some_and(|other| other.1 == self.1)
            }
            fn host_repr(&self) -> String {
                self.1.to_owned()
            }
            fn host_str(&self) -> String {
                self.1.to_owned()
            }
            fn host_hash(&self) -> Option<u64> {
                Some(self.1.len() as u64)
            }
            fn host_cmp(&self, _other: &dyn HostObject) -> Option<std::cmp::Ordering> {
                None
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn host_number(&self) -> Option<i64> {
                self.0
            }
        }
        let hash = |value: &ObjectValue| {
            let mut hasher = std::hash::DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        };
        let cell = |number, name| ObjectValue::Host(HostValue::new(Numbered(number, name)));
        assert_eq!(cell(Some(7), "a"), cell(Some(7), "b"));
        assert_eq!(hash(&cell(Some(7), "a")), hash(&cell(Some(7), "bb")));
        assert_ne!(cell(Some(7), "a"), cell(Some(8), "a"));
        assert_eq!(cell(Some(7), "a"), cell(None, "a"));
        assert_ne!(cell(Some(7), "a"), cell(None, "b"));
        assert_eq!(cell(None, "a"), cell(None, "a"));
        assert_ne!(cell(None, "a"), cell(None, "b"));
        assert_eq!(hash(&cell(None, "ab")), hash(&cell(None, "cd")));
    }

    #[test]
    fn interval_parse_rejects_multibyte_and_malformed_inputs_without_panic_4qg5w_13() {
        use super::{Interval, IntervalClosed, TypeError};
        for bad in [
            "",
            "   ",
            "€€",
            "€€€€€",
            "[αβγ]",
            "(α, β]",
            "[1, 2, 3]",
            "[1 2]",
            "]1, 2[",
        ] {
            let err = Interval::parse(bad).expect_err("malformed interval must return Err");
            assert!(matches!(err, TypeError::ValueNotParseable { .. }));
        }
        // NEGATIVE: valid intervals still parse identically.
        let parsed = Interval::parse(" [1.5, 3.5) ").expect("valid interval");
        assert_eq!(parsed.left, 1.5);
        assert_eq!(parsed.right, 3.5);
        assert_eq!(parsed.closed, IntervalClosed::Left);
    }

    #[test]
    fn period_scalar_calendar_asfreq_to_timestamp_and_interval_closed_open_match_pandas_uo1wg() {
        use super::{Interval, IntervalClosed, Period, PeriodFreq, Timestamp};

        // 1. Interval closed_left / closed_right / open_left / open_right across all 4 variants
        let right = Interval::new(0.0, 5.0, IntervalClosed::Right);
        assert!(!right.closed_left());
        assert!(right.closed_right());
        assert!(right.open_left());
        assert!(!right.open_right());

        let left = Interval::new(0.0, 5.0, IntervalClosed::Left);
        assert!(left.closed_left());
        assert!(!left.closed_right());
        assert!(!left.open_left());
        assert!(left.open_right());

        let both = Interval::new(0.0, 5.0, IntervalClosed::Both);
        assert!(both.closed_left());
        assert!(both.closed_right());
        assert!(!both.open_left());
        assert!(!both.open_right());

        let neither = Interval::new(0.0, 5.0, IntervalClosed::Neither);
        assert!(!neither.closed_left());
        assert!(!neither.closed_right());
        assert!(neither.open_left());
        assert!(neither.open_right());

        // 2. Period("2024-03", freq="M")
        let p_m = Period::parse("2024-03").expect("2024-03");
        assert_eq!(p_m.year(), Some(2024));
        assert_eq!(p_m.month(), Some(3));
        assert_eq!(p_m.day(), Some(31));
        assert_eq!(p_m.hour(), Some(0));
        assert_eq!(p_m.minute(), Some(0));
        assert_eq!(p_m.second(), Some(0));
        assert_eq!(p_m.quarter(), Some(1));
        assert_eq!(p_m.qyear(), Some(2024));
        assert_eq!(p_m.weekday(), Some(6));
        assert_eq!(p_m.dayofweek(), Some(6));
        assert_eq!(p_m.day_of_week(), Some(6));
        assert_eq!(p_m.dayofyear(), Some(91));
        assert_eq!(p_m.day_of_year(), Some(91));
        assert_eq!(p_m.days_in_month(), Some(31));
        assert_eq!(p_m.daysinmonth(), Some(31));
        assert_eq!(p_m.week(), Some(13));
        assert_eq!(p_m.weekofyear(), Some(13));
        assert_eq!(p_m.is_leap_year(), Some(true));
        assert_eq!(p_m.start_time().value(), 1_709_251_200_000_000_000);
        assert_eq!(p_m.end_time().value(), 1_711_929_599_999_999_999);
        assert_eq!(p_m.to_timestamp("start").unwrap(), p_m.start_time());
        assert_eq!(p_m.to_timestamp("end").unwrap(), p_m.end_time());
        assert_eq!(
            p_m.asfreq("D").unwrap(),
            Period::parse("2024-03-31").unwrap()
        );
        assert_eq!(
            p_m.asfreq_with_how("D", "start").unwrap(),
            Period::parse("2024-03-01").unwrap()
        );
        assert_eq!(p_m.strftime("%Y-%m-%d"), "2024-03-31");

        // 3. Fiscal Quarterly Period("2025Q1", freq="Q-JAN") -> ends 2024-04-30
        let ts_feb = Timestamp::parse("2024-02-15").unwrap();
        let p_qjan = ts_feb.to_period("Q-JAN").unwrap();
        assert_eq!(p_qjan.to_string(), "2025Q1");
        assert_eq!(p_qjan.year(), Some(2024));
        assert_eq!(p_qjan.qyear(), Some(2025));
        assert_eq!(p_qjan.quarter(), Some(1));
        assert_eq!(p_qjan.month(), Some(4));
        assert_eq!(p_qjan.day(), Some(30));
        assert_eq!(p_qjan.days_in_month(), Some(30));
        assert_eq!(p_qjan.start_time().value(), 1_706_745_600_000_000_000);
        assert_eq!(p_qjan.end_time().value(), 1_714_521_599_999_999_999);
        assert_eq!(p_qjan.strftime("%Y-%m-%d"), "2024-04-30");

        // 4. Business Friday Period("2024-03-15", freq="B") -> end_time is Friday 23:59:59.999999999, NOT Sunday
        let p_fri = Timestamp::parse("2024-03-15")
            .unwrap()
            .to_period("B")
            .unwrap();
        assert_eq!(p_fri.day(), Some(15));
        assert_eq!(p_fri.weekday(), Some(4));
        assert_eq!(
            p_fri.end_time().value(),
            p_fri.start_time().value() + 86_400_000_000_000 - 1
        );
        assert_eq!(
            p_fri.asfreq_with_how("D", "E").unwrap(),
            Period::parse("2024-03-15").unwrap()
        );

        // 5. Period::now("D") succeeds and matches Timestamp::now().to_period("D")
        let p_now = Period::now("D").expect("Period::now(D)");
        assert_eq!(p_now.freq(), PeriodFreq::Daily);
        assert!(!p_now.is_nat());

        // 6. NEGATIVE cases: NaT propagation, invalid frequency, invalid `how`
        let p_nat = Period::new(i64::MIN, PeriodFreq::Monthly);
        assert!(p_nat.is_nat());
        assert_eq!(p_nat.year(), None);
        assert_eq!(p_nat.qyear(), None);
        assert_eq!(p_nat.quarter(), None);
        assert_eq!(p_nat.is_leap_year(), None);
        assert!(p_nat.start_time().is_nat());
        assert!(p_nat.end_time().is_nat());
        assert_eq!(p_nat.strftime("%Y-%m-%d"), "NaT");
        assert!(p_nat.asfreq("D").unwrap().is_nat());
        assert_eq!(p_nat.asfreq("D").unwrap().freq(), PeriodFreq::Daily);
        assert!(p_m.asfreq("NOT_A_FREQ").is_err());
        assert!(p_m.asfreq_with_how("D", "middle").is_err());
        assert!(p_m.to_timestamp("middle").is_err());
        assert!(Timestamp::nat().to_period("D").is_err());
    }

    #[test]
    fn timestamp_tz_localize_convert_isoformat_tzname_and_getters_match_pandas_sddfo() {
        use crate::{TimeZoneError, Timestamp, TypeError};

        // 1. Naive Timestamp("2024-01-01 03:30:00") localized to America/New_York (EST, -05:00)
        let ts_naive = Timestamp::parse("2024-01-01T03:30:00").unwrap();
        assert_eq!(ts_naive.value(), 1_704_079_800_000_000_000);
        assert_eq!(ts_naive.tzname(), None);

        let ts_ny = ts_naive.tz_localize(Some("America/New_York"));
        assert_eq!(ts_ny.value(), 1_704_097_800_000_000_000);
        assert_eq!(ts_ny.isoformat(), "2024-01-01T03:30:00-05:00");
        assert_eq!(ts_ny.tzname().as_deref(), Some("EST"));
        assert_eq!(ts_ny.year(), Some(2024));
        assert_eq!(ts_ny.month(), Some(1));
        assert_eq!(ts_ny.day(), Some(1));
        assert_eq!(ts_ny.hour(), Some(3));
        assert_eq!(ts_ny.minute(), Some(30));

        // 2. UTC Timestamp("2024-01-01 03:30:00Z") converted to America/New_York -> 2023-12-31 22:30:00-05:00
        let ts_utc = Timestamp::parse("2024-01-01T03:30:00Z").unwrap();
        let ts_from_utc = ts_utc.tz_convert("America/New_York");
        assert_eq!(ts_from_utc.value(), 1_704_079_800_000_000_000);
        assert_eq!(ts_from_utc.isoformat(), "2023-12-31T22:30:00-05:00");
        assert_eq!(ts_from_utc.tzname().as_deref(), Some("EST"));
        assert_eq!(ts_from_utc.year(), Some(2023));
        assert_eq!(ts_from_utc.month(), Some(12));
        assert_eq!(ts_from_utc.day(), Some(31));
        assert_eq!(ts_from_utc.hour(), Some(22));
        assert_eq!(ts_from_utc.minute(), Some(30));
        assert_eq!(ts_from_utc.dayofweek(), Some(6));
        assert_eq!(ts_from_utc.day_name(), "Sunday");
        assert_eq!(ts_from_utc.month_name(), "December");
        assert_eq!(ts_from_utc.toordinal(), Some(738_885));
        assert_eq!(ts_from_utc.is_year_end(), Some(true));
        assert_eq!(ts_from_utc.is_year_start(), Some(false));

        // 3. Stripping timezone via tz_localize(None) preserves wall clock (2023-12-31 22:30:00 naive)
        let stripped = ts_from_utc.tz_localize(None);
        assert_eq!(stripped.tzinfo(), None);
        assert_eq!(stripped.value(), 1_704_061_800_000_000_000);
        assert_eq!(stripped.isoformat(), "2023-12-31T22:30:00");

        // 4. Summer EDT timestamp has tzname "EDT" and "-04:00" offset
        let ts_summer = Timestamp::parse("2024-07-01T12:00:00")
            .unwrap()
            .tz_localize(Some("America/New_York"));
        assert_eq!(ts_summer.isoformat(), "2024-07-01T12:00:00-04:00");
        assert_eq!(ts_summer.tzname().as_deref(), Some("EDT"));

        // 5. replace(year=2025) on tz-aware Timestamp preserves wall-clock hour/minute in target year
        let replaced = ts_from_utc.replace(Some(2025), None, None, None, None, None, None, None);
        assert_eq!(replaced.value(), 1_767_238_200_000_000_000);
        assert_eq!(replaced.isoformat(), "2025-12-31T22:30:00-05:00");

        // 6. NEGATIVE cases: localizing already-aware or converting naive raises TypeError / folds to NaT
        assert_eq!(
            ts_ny.try_tz_localize(Some("UTC")),
            Err(TypeError::AlreadyTzAware)
        );
        assert!(ts_ny.tz_localize(Some("UTC")).is_nat());
        assert_eq!(
            ts_naive.try_tz_convert(Some("UTC")),
            Err(TypeError::TzNaiveCannotConvert)
        );
        assert!(ts_naive.tz_convert("UTC").is_nat());
        assert!(matches!(
            ts_naive.try_tz_localize(Some("Mars/Olympus")),
            Err(TypeError::TimeZone(TimeZoneError::Unknown(_)))
        ));
        assert!(matches!(
            ts_ny.try_tz_convert(Some("Mars/Olympus")),
            Err(TypeError::TimeZone(TimeZoneError::Unknown(_)))
        ));
    }
}
