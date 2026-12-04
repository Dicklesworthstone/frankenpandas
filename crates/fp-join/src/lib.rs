#![forbid(unsafe_code)]
#![warn(rustdoc::broken_intra_doc_links)]

//! Merge / join engine for **frankenpandas** — implements
//! pandas-shape `pd.merge` / `pd.merge_ordered` / `pd.merge_asof`
//! / `Series.join` for DataFrame and Series operands.
//!
//! ## Why a separate crate
//!
//! Joins have substantial machinery — hash-build phases, asof
//! search, validate-mode integrity checks, bumpalo-backed
//! intermediate buffers — that doesn't belong inside fp-frame's
//! row/column primitives. fp-join layers on top of fp-columnar /
//! fp-index / fp-frame and exposes a merge surface matching the
//! pandas API shape.
//!
//! ## Top-level entry points
//!
//! - [`join_series`] / [`join_series_with_options`]: pandas
//!   `Series.join(other, how=...)`. Returns a [`JoinedSeries`].
//! - [`merge_dataframes`]: index-on-index merge (pandas
//!   `df.merge(other, left_index=True, right_index=True)`).
//! - [`merge_dataframes_on`] / [`merge_dataframes_on_with`] /
//!   [`merge_dataframes_on_with_options`]: column-key merge
//!   (`pd.merge(left, right, on=...)`). Returns a
//!   [`MergedDataFrame`].
//! - [`merge_ordered`]: pandas `pd.merge_ordered(left, right,
//!   on=...)` — preserves ordering for time-series merges.
//! - [`merge_asof`] / [`merge_asof_with_options`]: pandas
//!   `pd.merge_asof(left, right, on=..., direction=...)` for
//!   nearest-key time-aware merges. [`AsofDirection`] /
//!   [`MergeAsofOptions`] tune the search.
//!
//! ## DataFrame extension trait
//!
//! [`DataFrameMergeExt`] adds `df.merge(...)` / `df.join(...)`
//! method-style entry points so callers get fluent chaining
//! after `use fp_join::DataFrameMergeExt;`.
//!
//! ## Tunables
//!
//! - [`JoinType`]: `Inner` / `Left` / `Right` / `Outer` /
//!   `Cross`.
//! - [`MergeValidateMode`]: pandas `validate='one_to_one' |
//!   'one_to_many' | 'many_to_one' | 'many_to_many'` integrity
//!   check before producing the result.
//! - [`JoinExecutionOptions`] / [`MergeExecutionOptions`]:
//!   per-call knobs (suffixes for overlapping columns, indicator
//!   column, sort policy, ...).
//!
//! ## Error reporting
//!
//! [`JoinError`] enumerates the failure modes (key column
//! mismatch, validate-mode violation, dtype mismatch on key
//! column, ...).
//!
//! ## Cross-crate relationships
//!
//! - **fp-columnar** ([`Column`], [`ColumnError`]) for column
//!   storage operations.
//! - **fp-frame** for the `DataFrame` / `Series` value types.
//! - **fp-index** for row alignment plans + label types.
//! - **fp-types** for the underlying scalar machinery.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    mem::size_of,
    sync::{Arc, OnceLock},
};

use bumpalo::{Bump, collections::Vec as BumpVec};
use fp_columnar::{
    Column, ColumnError, Int64DenseCycleWitness, Utf8LowerHexSequence, ValidityMask,
};
use fp_frame::{ColumnStore, FrameError, Series};
use fp_index::{Index, IndexLabel};
use fp_types::{DType, Scalar, TypeError};
// Join build maps key on &IndexLabel / &CompositeJoinKey and are LOOKUP-only:
// output row order comes from probe-side iteration and per-key insertion-order
// position Vecs, never from map iteration. So SipHash -> FxHash (rustc-hash,
// pure safe Rust) is observationally invisible. SipHash over these label/key
// byte images is pathologically slow (cf. fp-index dedup 3-4x); FxHash collapses
// the build+probe hashing cost on the merge hot path.
use rustc_hash::{FxHashMap, FxHashSet};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinType {
    Inner,
    Left,
    Right,
    Outer,
    Cross,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeValidateMode {
    OneToOne,
    OneToMany,
    ManyToOne,
    ManyToMany,
}

impl MergeValidateMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::OneToOne => "one_to_one",
            Self::OneToMany => "one_to_many",
            Self::ManyToOne => "many_to_one",
            Self::ManyToMany => "many_to_many",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JoinedSeries {
    pub index: Index,
    pub left_values: Column,
    pub right_values: Column,
}

#[derive(Debug, Error)]
pub enum JoinError {
    #[error("'<' not supported between instances of '{other}' and 'datetime.date'")]
    UnorderableDateKey { other: String },
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Column(#[from] ColumnError),
}

pub const DEFAULT_ARENA_BUDGET_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinExecutionOptions {
    pub use_arena: bool,
    pub arena_budget_bytes: usize,
}

impl Default for JoinExecutionOptions {
    fn default() -> Self {
        Self {
            use_arena: true,
            arena_budget_bytes: DEFAULT_ARENA_BUDGET_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeExecutionOptions {
    pub indicator_name: Option<String>,
    pub validate_mode: Option<MergeValidateMode>,
    pub suffixes: Option<[Option<String>; 2]>,
    pub sort: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JoinExecutionTrace {
    used_arena: bool,
    output_rows: usize,
    estimated_bytes: usize,
}

pub fn join_series(
    left: &Series,
    right: &Series,
    join_type: JoinType,
) -> Result<JoinedSeries, JoinError> {
    join_series_with_options(left, right, join_type, JoinExecutionOptions::default())
}

pub fn join_series_with_options(
    left: &Series,
    right: &Series,
    join_type: JoinType,
    options: JoinExecutionOptions,
) -> Result<JoinedSeries, JoinError> {
    let (joined, _) = join_series_with_trace(left, right, join_type, options)?;
    Ok(joined)
}

fn join_series_with_trace(
    left: &Series,
    right: &Series,
    join_type: JoinType,
    options: JoinExecutionOptions,
) -> Result<(JoinedSeries, JoinExecutionTrace), JoinError> {
    // AG-02: borrowed-key HashMap eliminates right-index label clones during build phase.
    let right_map = if matches!(join_type, JoinType::Right) {
        FxHashMap::<&IndexLabel, Vec<usize>>::default()
    } else {
        let mut m = FxHashMap::<&IndexLabel, Vec<usize>>::default();
        for (pos, label) in right.index().labels().iter().enumerate() {
            m.entry(label).or_default().push(pos);
        }
        m
    };

    // For Right/Outer joins, also build a left_map.
    let left_map = if matches!(join_type, JoinType::Right | JoinType::Outer) {
        let mut m = FxHashMap::<&IndexLabel, Vec<usize>>::default();
        for (pos, label) in left.index().labels().iter().enumerate() {
            m.entry(label).or_default().push(pos);
        }
        Some(m)
    } else {
        None
    };

    let output_rows = estimate_output_rows(left, right, &right_map, left_map.as_ref(), join_type);
    let estimated_bytes = estimate_intermediate_bytes(output_rows);
    let use_arena = options.use_arena && estimated_bytes <= options.arena_budget_bytes;

    let joined = if use_arena {
        join_series_with_arena(
            left,
            right,
            join_type,
            &right_map,
            left_map.as_ref(),
            output_rows,
        )?
    } else {
        join_series_with_global_allocator(
            left,
            right,
            join_type,
            &right_map,
            left_map.as_ref(),
            output_rows,
        )?
    };

    Ok((
        joined,
        JoinExecutionTrace {
            used_arena: use_arena,
            output_rows,
            estimated_bytes,
        },
    ))
}

fn estimate_output_rows(
    left: &Series,
    right: &Series,
    right_map: &FxHashMap<&IndexLabel, Vec<usize>>,
    left_map: Option<&FxHashMap<&IndexLabel, Vec<usize>>>,
    join_type: JoinType,
) -> usize {
    if matches!(join_type, JoinType::Right) {
        return right
            .index()
            .labels()
            .iter()
            .map(|label| match left_map.as_ref().and_then(|m| m.get(label)) {
                Some(matches) => matches.len(),
                None => 1,
            })
            .sum();
    }

    let left_matched: usize = left
        .index()
        .labels()
        .iter()
        .map(|label| match right_map.get(label) {
            Some(matches) => matches.len(),
            None if matches!(join_type, JoinType::Left | JoinType::Outer) => 1,
            None => 0,
        })
        .sum();

    match join_type {
        JoinType::Inner | JoinType::Left => left_matched,
        JoinType::Right => left_matched,
        JoinType::Cross => left
            .index()
            .labels()
            .len()
            .saturating_mul(right.index().labels().len()),
        JoinType::Outer => {
            // Left-matched rows + unmatched right rows
            let right_unmatched: usize = right
                .index()
                .labels()
                .iter()
                .filter(|label| {
                    !left_map
                        .as_ref()
                        .expect("Outer needs left_map")
                        .contains_key(*label)
                })
                .count();
            left_matched + right_unmatched
        }
    }
}

fn estimate_intermediate_bytes(output_rows: usize) -> usize {
    output_rows.saturating_mul(
        size_of::<Option<usize>>()
            .saturating_mul(2)
            .saturating_add(size_of::<IndexLabel>()),
    )
}

/// Gather a join/merge output column, applying pandas' widening when the join
/// INVENTS a gap in it.
///
/// MEASURED, live pandas 2.2.3. The rule is driven by whether a gap actually
/// lands in THIS column, not by the join type:
///
/// ```text
/// l = DataFrame({'l': [10, 20, 30]}, index=[1,2,3]);  r = DataFrame({'r': [200]}, index=[2])
///   l.join(r, how='left')   -> l int64 [10,20,30]     r float64 [nan, 200.0, nan]
///   l.join(r, how='outer')  -> l int64 [10,20,30]     r float64 [nan, 200.0, nan]
///   l.join(r, how='right')  -> l int64 [20]           r int64   [200]
///   l.join(r, how='inner')  -> l int64 [20]           r int64   [200]
/// ```
///
/// `l` keeps int64 on a LEFT join because it gains no gap; `r` widens on both
/// left and outer because it does. right/inner invent nothing, so nothing
/// widens. This function was previously called only for `JoinType::Outer`,
/// which is why a left merge left `Int64` + `Null(Null)` where pandas has
/// `float64` + `nan`. (br-frankenpandas-nywa8)
///
/// The all-valid guard is the same condition concat needed: a column that
/// ALREADY carried a missing value is nullable, and a nullable int CAN hold the
/// gap, so pandas keeps it. Measured:
///
/// ```text
/// rv as numpy int64        , left merge -> float64 [nan, 5.0, 7.0]
/// rv as nullable  Int64    , left merge -> Int64   [<NA>, 5, <NA>]
/// ```
fn reindex_join_column_with_invented_gap(
    column: &Column,
    positions: &[Option<usize>],
) -> Result<Column, JoinError> {
    if !matches!(
        column.dtype(),
        fp_types::DType::Int64 | fp_types::DType::Float64
    ) {
        return Ok(reindex_non_numeric_join_column_with_invented_gap(
            column, positions,
        )?);
    }

    let has_missing = positions
        .iter()
        .any(|slot| slot.is_none_or(|idx| idx >= column.len()));
    if !has_missing {
        return Ok(column.reindex_by_positions(positions)?);
    }

    // A source that already carries a gap is NULLABLE; pandas keeps the dtype
    // and fills with NA rather than widening. Only an all-valid numpy column
    // has to widen to hold the invented gap. Its mask answers (every cell was
    // made a Scalar to be asked: merge on two indexes, outer, 0.26x pandas;
    // br-frankenpandas-m3z4g).
    if !column.validity().all() {
        return Ok(column.reindex_by_positions(positions)?);
    }

    // Typed Float64-promote gather (br-frankenpandas-1bvcl): all-valid
    // Int64/Float64 sources skip the per-row Scalar clone + cast +
    // Column::new revalidation below — bit-identical (see the method's
    // isomorphism notes in fp-columnar).
    if let Some(column) = column.reindex_promote_float64_by_optional_positions(positions) {
        return Ok(column);
    }

    let values = positions
        .iter()
        .map(|slot| match slot {
            Some(idx) => column
                .values()
                .get(*idx)
                .cloned()
                .unwrap_or(fp_types::Scalar::Null(fp_types::NullKind::NaN)),
            None => fp_types::Scalar::Null(fp_types::NullKind::NaN),
        })
        .map(|value| {
            fp_types::cast_scalar_owned(value, fp_types::DType::Float64).map_err(ColumnError::from)
        })
        .collect::<Result<Vec<_>, ColumnError>>()?;

    Ok(Column::new(fp_types::DType::Float64, values)?)
}

/// Gather a NON-numeric join/merge output column, minting the gap marker pandas
/// uses for that dtype rather than the column's canonical missing.
///
/// A merge that invents a gap does NOT get to fill it with the dtype's own
/// missing value. MEASURED, live pandas 2.2.3, one row invented on each side of
/// `DataFrame({'id':[1,2,3]}).merge(DataFrame({'id':[2],'w':...}), how='left')`:
///
/// ```text
///   w object/str   -> dtype object          [nan, 'x', nan]        float nan
///   w bool         -> dtype object          [nan, True, nan]       float nan
///   w category     -> dtype category        [nan, 'x', nan]        float nan
///   w datetime64   -> dtype datetime64[ns]  [NaT, Timestamp, NaT]  NaT
///   w timedelta64  -> dtype timedelta64[ns] [NaT, Timedelta, NaT]  NaT
/// ```
///
/// So the temporal dtypes already agree with `Scalar::missing_for_dtype` (NaT)
/// and keep the plain gather. The string/bool/categorical lanes do not: their
/// canonical missing is `Null(Null)`, which is right for a SUPPLIED None
/// (nywa8 Rule 2 — object is the dtype that can store one) and wrong for a gap
/// the join INVENTED (Rule 1 — pandas writes a float nan even into an object
/// column). Only this site knows which it is minting, which is the same reason
/// the promotion above could not move into `infer_dtype`.
///
/// THE TWO RULES MEET INSIDE A SINGLE COLUMN, which is what makes a dtype-level
/// table unable to express this. Measured on the composite outer merge behind
/// `fp_p2d_033_dataframe_merge_composite_left_right_alias_outer_hardened`, with
/// `lk2 = ['a', None, 'c']` against `rk2 = ['a', None, 'd']`:
///
/// ```text
///   lk2 dtype object, kinds ['str', 'NoneType', 'str', 'float']
///                                     ^ supplied        ^ invented
/// ```
///
/// Row 1's `None` is data and survives; row 3's gap is the join's and is a nan.
/// Copying the source cell through unchanged and substituting only for an absent
/// position gives exactly that split, so no all-valid guard belongs here — that
/// guard governs the numeric WIDENING above, not the marker.
///
/// ⚠️ pandas ALSO widens a numpy `bool` lane to object when it takes a gap. That
/// is a dtype change FrankenPandas does not make (it keeps `DType::Bool` with the
/// position invalid), and no fixture covers it; only the marker is corrected
/// here. Left as-is deliberately rather than folded in unmeasured — widening bool
/// touches br-frankenpandas-lufpu's bool-family contract and needs its own probe.
///
/// (br-frankenpandas-nywa8)
fn reindex_non_numeric_join_column_with_invented_gap(
    column: &Column,
    positions: &[Option<usize>],
) -> Result<Column, ColumnError> {
    if !matches!(
        column.dtype(),
        fp_types::DType::Utf8 | fp_types::DType::Bool | fp_types::DType::Categorical
    ) {
        return column.reindex_by_positions(positions);
    }

    column.reindex_by_positions_with_absent_scalar(
        positions,
        fp_types::Scalar::Null(fp_types::NullKind::NaN),
    )
}

fn coalesce_utf8_contiguous_key_column(
    left_key_col: &Column,
    right_key_col: &Column,
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
) -> Option<Column> {
    let (left_bytes, left_offsets) = left_key_col.as_utf8_contiguous()?;
    let (right_bytes, right_offsets) = right_key_col.as_utf8_contiguous()?;
    if left_positions.len() != right_positions.len() {
        return None;
    }

    let mut byte_len = 0usize;
    for (left_pos, right_pos) in left_positions.iter().zip(right_positions.iter()) {
        let (bytes, offsets, pos) = match (left_pos, right_pos) {
            (Some(pos), _) => (left_bytes, left_offsets, *pos),
            (None, Some(pos)) => (right_bytes, right_offsets, *pos),
            (None, None) => return None,
        };
        let end = pos.checked_add(1)?;
        let start_offset = *offsets.get(pos)?;
        let end_offset = *offsets.get(end)?;
        if end_offset < start_offset || end_offset > bytes.len() {
            return None;
        }
        byte_len = byte_len.checked_add(end_offset - start_offset)?;
    }

    let mut bytes = Vec::with_capacity(byte_len);
    let mut offsets = Vec::with_capacity(left_positions.len() + 1);
    offsets.push(0);
    for (left_pos, right_pos) in left_positions.iter().zip(right_positions.iter()) {
        let (source_bytes, source_offsets, pos) = match (left_pos, right_pos) {
            (Some(pos), _) => (left_bytes, left_offsets, *pos),
            (None, Some(pos)) => (right_bytes, right_offsets, *pos),
            (None, None) => return None,
        };
        let start = *source_offsets.get(pos)?;
        let end = *source_offsets.get(pos.checked_add(1)?)?;
        bytes.extend_from_slice(source_bytes.get(start..end)?);
        offsets.push(bytes.len());
    }
    Some(Column::from_utf8_contiguous(bytes, offsets))
}

/// Coalesce an all-valid temporal OUTER key directly over raw nanoseconds.
///
/// The optional position tapes already define output order and matched-row
/// precedence. Any malformed tape, nullable input, mixed dtype, out-of-bounds
/// position, or selected NaT declines to the existing Scalar fallback.
fn coalesce_temporal_i64_key_column(
    left_key_col: &Column,
    right_key_col: &Column,
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
) -> Option<Column> {
    if left_positions.len() != right_positions.len()
        || !left_key_col.validity().all()
        || !right_key_col.validity().all()
    {
        return None;
    }

    let (left_keys, right_keys, nat, datetime_dtype) =
        match (left_key_col.dtype(), right_key_col.dtype()) {
            (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
                if left_tz == right_tz =>
            {
                (
                    left_key_col.as_datetime64_slice()?,
                    right_key_col.as_datetime64_slice()?,
                    fp_types::Timestamp::NAT,
                    Some(DType::Datetime64 { tz: left_tz }),
                )
            }
            (DType::Timedelta64, DType::Timedelta64) => (
                left_key_col.as_timedelta64_slice()?,
                right_key_col.as_timedelta64_slice()?,
                fp_types::Timedelta::NAT,
                None,
            ),
            _ => return None,
        };

    let mut data = Vec::with_capacity(left_positions.len());
    for (left_pos, right_pos) in left_positions.iter().zip(right_positions.iter()) {
        let value = match (*left_pos, *right_pos) {
            (Some(pos), _) => *left_keys.get(pos)?,
            (None, Some(pos)) => *right_keys.get(pos)?,
            (None, None) => return None,
        };
        if value == nat {
            return None;
        }
        data.push(value);
    }

    let validity = ValidityMask::all_valid(data.len());
    Some(if let Some(dtype) = datetime_dtype {
        Column::from_datetime64_values_with_validity(data, validity).with_dtype(dtype)
    } else {
        Column::from_timedelta64_values_with_validity(data, validity)
    })
}

enum SharedOptionalUtf8GatherPlan {
    NullableRange {
        null_prefix: usize,
        source_start: usize,
        source_len: usize,
        null_suffix: usize,
    },
    Positions {
        positions: Arc<[usize]>,
        validity: ValidityMask,
    },
}

fn shared_optional_utf8_gather_plan(
    positions: &[Option<usize>],
    source_len: usize,
) -> Option<SharedOptionalUtf8GatherPlan> {
    let mut first_valid = None;
    let mut last_valid_exclusive = 0usize;
    let mut has_missing = false;
    for (out_idx, slot) in positions.iter().enumerate() {
        match slot {
            Some(idx) if *idx < source_len => {
                first_valid.get_or_insert(out_idx);
                last_valid_exclusive = out_idx + 1;
            }
            _ => has_missing = true,
        }
    }
    if !has_missing {
        return None;
    }
    if let Some(first_valid) = first_valid {
        let source_start = positions.get(first_valid).copied().flatten()?;
        let valid_len = last_valid_exclusive - first_valid;
        let valid_window = positions.get(first_valid..last_valid_exclusive)?;
        let contiguous = valid_window
            .iter()
            .enumerate()
            .all(|(offset, slot)| *slot == Some(source_start + offset));
        if contiguous
            && source_start
                .checked_add(valid_len)
                .is_some_and(|end| end <= source_len)
        {
            return Some(SharedOptionalUtf8GatherPlan::NullableRange {
                null_prefix: first_valid,
                source_start,
                source_len: valid_len,
                null_suffix: positions.len() - last_valid_exclusive,
            });
        }
    } else {
        return Some(SharedOptionalUtf8GatherPlan::NullableRange {
            null_prefix: positions.len(),
            source_start: 0,
            source_len: 0,
            null_suffix: 0,
        });
    }

    let mut plan = Vec::with_capacity(positions.len());
    let mut words = vec![0_u64; positions.len().div_ceil(64)];
    for (out_idx, slot) in positions.iter().enumerate() {
        match slot {
            Some(idx) if *idx < source_len => {
                plan.push(*idx);
                words[out_idx / 64] |= 1_u64 << (out_idx % 64);
            }
            _ => plan.push(usize::MAX),
        }
    }
    Some(SharedOptionalUtf8GatherPlan::Positions {
        positions: Arc::from(plan),
        validity: ValidityMask::from_words(words, positions.len()),
    })
}

fn reindex_with_shared_utf8_plan(
    column: &Column,
    positions: &[Option<usize>],
    plan: Option<&SharedOptionalUtf8GatherPlan>,
) -> Result<Column, JoinError> {
    if let Some(column) = plan.and_then(|plan| reindex_eager_utf8_with_plan(column, plan)) {
        return Ok(column);
    }
    // A gap here is one the join invents: NaN, as pandas (it was None;
    // br-frankenpandas-7u2td).
    Ok(reindex_non_numeric_join_column_with_invented_gap(
        column, positions,
    )?)
}

fn reindex_outer_with_shared_utf8_plan(
    column: &Column,
    positions: &[Option<usize>],
    plan: Option<&SharedOptionalUtf8GatherPlan>,
) -> Result<Column, JoinError> {
    if let Some(column) = plan.and_then(|plan| reindex_eager_utf8_with_plan(column, plan)) {
        return Ok(column);
    }
    reindex_join_column_with_invented_gap(column, positions)
}

fn reindex_eager_utf8_with_plan(
    column: &Column,
    plan: &SharedOptionalUtf8GatherPlan,
) -> Option<Column> {
    match plan {
        SharedOptionalUtf8GatherPlan::NullableRange {
            null_prefix,
            source_start,
            source_len,
            null_suffix,
        } => column.reindex_eager_utf8_with_nullable_range(
            *null_prefix,
            *source_start,
            *source_len,
            *null_suffix,
        ),
        SharedOptionalUtf8GatherPlan::Positions {
            positions,
            validity,
        } => column.reindex_eager_utf8_with_shared_plan(Arc::clone(positions), validity.clone()),
    }
}

fn sort_outer_join_rows(
    out_labels: &mut Vec<IndexLabel>,
    left_positions: &mut [Option<usize>],
    right_positions: &mut [Option<usize>],
) {
    if out_labels.len() <= 1 {
        return;
    }

    let mut rows = out_labels
        .drain(..)
        .zip(left_positions.iter().copied())
        .zip(right_positions.iter().copied())
        .map(|((label, left_pos), right_pos)| (label, left_pos, right_pos))
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| left.0.cmp(&right.0));

    for (idx, (label, left_pos, right_pos)) in rows.into_iter().enumerate() {
        out_labels.push(label);
        left_positions[idx] = left_pos;
        right_positions[idx] = right_pos;
    }
}

fn join_series_with_global_allocator(
    left: &Series,
    right: &Series,
    join_type: JoinType,
    right_map: &FxHashMap<&IndexLabel, Vec<usize>>,
    left_map: Option<&FxHashMap<&IndexLabel, Vec<usize>>>,
    output_rows: usize,
) -> Result<JoinedSeries, JoinError> {
    let mut out_labels = Vec::with_capacity(output_rows);
    let mut left_positions = Vec::<Option<usize>>::with_capacity(output_rows);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(output_rows);

    match join_type {
        JoinType::Inner | JoinType::Left | JoinType::Outer => {
            // Iterate left labels: emit matches and (for Left/Outer) unmatched left rows.
            for (left_pos, label) in left.index().labels().iter().enumerate() {
                if let Some(matches) = right_map.get(label) {
                    for right_pos in matches {
                        out_labels.push(label.clone());
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(*right_pos));
                    }
                    continue;
                }

                if matches!(join_type, JoinType::Left | JoinType::Outer) {
                    out_labels.push(label.clone());
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }

            // For Outer: append right labels that have no match in left.
            if matches!(join_type, JoinType::Outer) {
                let left_map = left_map.as_ref().expect("left_map required for Outer join");
                for (right_pos, label) in right.index().labels().iter().enumerate() {
                    if !left_map.contains_key(label) {
                        out_labels.push(label.clone());
                        left_positions.push(None);
                        right_positions.push(Some(right_pos));
                    }
                }
            }
        }
        JoinType::Right => {
            // Iterate right labels: emit matches and unmatched right rows.
            let left_map = left_map.expect("left_map required for Right join");
            for (right_pos, label) in right.index().labels().iter().enumerate() {
                if let Some(matches) = left_map.get(label) {
                    for left_pos in matches {
                        out_labels.push(label.clone());
                        left_positions.push(Some(*left_pos));
                        right_positions.push(Some(right_pos));
                    }
                    continue;
                }

                out_labels.push(label.clone());
                left_positions.push(None);
                right_positions.push(Some(right_pos));
            }
        }
        JoinType::Cross => {
            for (left_pos, left_label) in left.index().labels().iter().enumerate() {
                for (right_pos, _) in right.index().labels().iter().enumerate() {
                    out_labels.push(left_label.clone());
                    left_positions.push(Some(left_pos));
                    right_positions.push(Some(right_pos));
                }
            }
        }
    }

    if matches!(join_type, JoinType::Outer) {
        sort_outer_join_rows(&mut out_labels, &mut left_positions, &mut right_positions);
    }

    // Every join type, not just Outer: the widening is caused by a gap landing
    // in THIS column, and a left join invents gaps on the right side just as an
    // outer join does. The helper is a no-op when no gap is invented, so
    // right/inner are unaffected. (br-frankenpandas-nywa8)
    let left_values = reindex_join_column_with_invented_gap(left.column(), &left_positions)?;
    let right_values = reindex_join_column_with_invented_gap(right.column(), &right_positions)?;

    // Per br-frankenpandas-wp0n6: pandas Series.join preserves shared
    // index name (preserved when both operands agree, None when they differ).
    let shared_name = if left.index().name().eq(&right.index().name()) {
        left.index().name().cloned()
    } else {
        None
    };
    Ok(JoinedSeries {
        index: Index::new(out_labels).rename_index(shared_name),
        left_values,
        right_values,
    })
}

fn join_series_with_arena(
    left: &Series,
    right: &Series,
    join_type: JoinType,
    right_map: &FxHashMap<&IndexLabel, Vec<usize>>,
    left_map: Option<&FxHashMap<&IndexLabel, Vec<usize>>>,
    output_rows: usize,
) -> Result<JoinedSeries, JoinError> {
    let arena = Bump::new();
    let mut out_labels = Vec::with_capacity(output_rows);
    let mut left_positions = BumpVec::<Option<usize>>::with_capacity_in(output_rows, &arena);
    let mut right_positions = BumpVec::<Option<usize>>::with_capacity_in(output_rows, &arena);

    match join_type {
        JoinType::Inner | JoinType::Left | JoinType::Outer => {
            for (left_pos, label) in left.index().labels().iter().enumerate() {
                if let Some(matches) = right_map.get(label) {
                    for right_pos in matches {
                        out_labels.push(label.clone());
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(*right_pos));
                    }
                    continue;
                }

                if matches!(join_type, JoinType::Left | JoinType::Outer) {
                    out_labels.push(label.clone());
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }

            if matches!(join_type, JoinType::Outer) {
                let left_map = left_map.as_ref().expect("left_map required for Outer join");
                for (right_pos, label) in right.index().labels().iter().enumerate() {
                    if !left_map.contains_key(label) {
                        out_labels.push(label.clone());
                        left_positions.push(None);
                        right_positions.push(Some(right_pos));
                    }
                }
            }
        }
        JoinType::Right => {
            let left_map = left_map.expect("left_map required for Right join");
            for (right_pos, label) in right.index().labels().iter().enumerate() {
                if let Some(matches) = left_map.get(label) {
                    for left_pos in matches {
                        out_labels.push(label.clone());
                        left_positions.push(Some(*left_pos));
                        right_positions.push(Some(right_pos));
                    }
                    continue;
                }

                out_labels.push(label.clone());
                left_positions.push(None);
                right_positions.push(Some(right_pos));
            }
        }
        JoinType::Cross => {
            for (left_pos, left_label) in left.index().labels().iter().enumerate() {
                for (right_pos, _) in right.index().labels().iter().enumerate() {
                    out_labels.push(left_label.clone());
                    left_positions.push(Some(left_pos));
                    right_positions.push(Some(right_pos));
                }
            }
        }
    }

    if matches!(join_type, JoinType::Outer) {
        sort_outer_join_rows(
            &mut out_labels,
            left_positions.as_mut_slice(),
            right_positions.as_mut_slice(),
        );
    }

    // Every join type — see the sibling site above (br-frankenpandas-nywa8).
    let left_values =
        reindex_join_column_with_invented_gap(left.column(), left_positions.as_slice())?;
    let right_values =
        reindex_join_column_with_invented_gap(right.column(), right_positions.as_slice())?;

    // Per br-frankenpandas-ceces: pandas Series.join preserves shared
    // index name. Sister to join_series fix (wp0n6).
    let shared_name = if left.index().name().eq(&right.index().name()) {
        left.index().name().cloned()
    } else {
        None
    };
    Ok(JoinedSeries {
        index: Index::new(out_labels).rename_index(shared_name),
        left_values,
        right_values,
    })
}

/// Result of a DataFrame merge operation.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedDataFrame {
    pub index: Index,
    /// br-frankenpandas-u387a: a `ColumnStore`, not a `BTreeMap`. Merge suffix
    /// collisions are one of the pandas cases the duplicate-label work
    /// (br-frankenpandas-ih4t0) has to support, so a map here would just be
    /// the same leak one crate over — it cannot represent the repeated labels
    /// a collision produces.
    pub columns: ColumnStore,
    /// Output column order in pandas' convention (key/left columns in their
    /// source order, then right non-key columns). The `columns` map is sorted,
    /// so this Vec carries the real order for materialization — br-691lh.
    pub column_order: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum JoinKeyComponent {
    /// A host value with a cached equality key (Python's datetime.date day).
    /// Keep its identity distinct from an ordinary integer or a timestamp.
    NumberedHost(i64),
    Present(IndexLabel),
    FloatBits(u64),
    Missing,
}

impl Ord for JoinKeyComponent {
    fn cmp(&self, other: &Self) -> Ordering {
        use JoinKeyComponent::{FloatBits, Missing, NumberedHost, Present};
        match (self, other) {
            (NumberedHost(a), NumberedHost(b)) => a.cmp(b),
            // pandas' safe_sort puts dates in the non-string block, ahead of
            // strings and nulls. Incomparable mixed object keys are checked
            // before sorting.
            (NumberedHost(_), _) => Ordering::Less,
            (_, NumberedHost(_)) => Ordering::Greater,
            (Missing, Missing) => Ordering::Equal,
            (Missing, _) => Ordering::Greater,
            (_, Missing) => Ordering::Less,
            (Present(IndexLabel::Int64(a)), Present(IndexLabel::Int64(b))) => a.cmp(b),
            (Present(IndexLabel::Utf8(a)), Present(IndexLabel::Utf8(b))) => a.cmp(b),
            (Present(IndexLabel::Timedelta64(a)), Present(IndexLabel::Timedelta64(b))) => a.cmp(b),
            (Present(IndexLabel::Datetime64(a)), Present(IndexLabel::Datetime64(b))) => a.cmp(b),
            (Present(IndexLabel::Period(a)), Present(IndexLabel::Period(b))) => a.cmp(b),
            (Present(IndexLabel::Interval(a)), Present(IndexLabel::Interval(b))) => {
                if a.left == b.left && a.right == b.right {
                    // pandas orders equal-endpoint intervals by the spelling
                    // of closed: both, left, neither, right. The core enum's
                    // declaration order is different.
                    let closed_rank = |value: &fp_types::Interval| match (
                        value.closed.left_closed(),
                        value.closed.right_closed(),
                    ) {
                        (true, true) => 0,
                        (true, false) => 1,
                        (false, false) => 2,
                        (false, true) => 3,
                    };
                    closed_rank(a).cmp(&closed_rank(b))
                } else {
                    a.cmp(b)
                }
            }
            // Typed-null labels sort after every concrete label (nulls-last,
            // consistent with the derived IndexLabel Ord) but before Missing.
            // Unreachable today: join key extraction maps missing to Missing,
            // never Present(Null).
            (Present(IndexLabel::Null(a)), Present(IndexLabel::Null(b))) => a.cmp(b),
            (Present(IndexLabel::Null(_)), Present(_)) => Ordering::Greater,
            (Present(_), Present(IndexLabel::Null(_))) => Ordering::Less,
            (Present(IndexLabel::Null(_)), FloatBits(_)) => Ordering::Greater,
            (FloatBits(_), Present(IndexLabel::Null(_))) => Ordering::Less,
            (Present(IndexLabel::Int64(_)), Present(IndexLabel::Utf8(_))) => Ordering::Less,
            (Present(IndexLabel::Utf8(_)), Present(IndexLabel::Int64(_))) => Ordering::Greater,
            (Present(IndexLabel::Timedelta64(_)), Present(IndexLabel::Int64(_))) => {
                Ordering::Greater
            }
            (Present(IndexLabel::Timedelta64(_)), Present(IndexLabel::Utf8(_))) => {
                Ordering::Greater
            }
            (Present(IndexLabel::Int64(_)), Present(IndexLabel::Timedelta64(_))) => Ordering::Less,
            (Present(IndexLabel::Utf8(_)), Present(IndexLabel::Timedelta64(_))) => Ordering::Less,
            (Present(IndexLabel::Datetime64(_)), Present(IndexLabel::Int64(_))) => {
                Ordering::Greater
            }
            (Present(IndexLabel::Datetime64(_)), Present(IndexLabel::Utf8(_))) => Ordering::Greater,
            (Present(IndexLabel::Datetime64(_)), Present(IndexLabel::Timedelta64(_))) => {
                Ordering::Greater
            }
            (Present(IndexLabel::Int64(_)), Present(IndexLabel::Datetime64(_))) => Ordering::Less,
            (Present(IndexLabel::Utf8(_)), Present(IndexLabel::Datetime64(_))) => Ordering::Less,
            (Present(IndexLabel::Timedelta64(_)), Present(IndexLabel::Datetime64(_))) => {
                Ordering::Less
            }
            (Present(IndexLabel::Int64(a)), FloatBits(bits)) => {
                let ord = (*a as f64).total_cmp(&f64::from_bits(*bits));
                if ord == Ordering::Equal {
                    Ordering::Less
                } else {
                    ord
                }
            }
            (FloatBits(bits), Present(IndexLabel::Int64(a))) => {
                let ord = f64::from_bits(*bits).total_cmp(&(*a as f64));
                if ord == Ordering::Equal {
                    Ordering::Greater
                } else {
                    ord
                }
            }
            (Present(IndexLabel::Timedelta64(a)), FloatBits(bits)) => {
                let ord = (*a as f64).total_cmp(&f64::from_bits(*bits));
                if ord == Ordering::Equal {
                    Ordering::Less
                } else {
                    ord
                }
            }
            (FloatBits(bits), Present(IndexLabel::Timedelta64(a))) => {
                let ord = f64::from_bits(*bits).total_cmp(&(*a as f64));
                if ord == Ordering::Equal {
                    Ordering::Greater
                } else {
                    ord
                }
            }
            (Present(IndexLabel::Datetime64(a)), FloatBits(bits)) => {
                let ord = (*a as f64).total_cmp(&f64::from_bits(*bits));
                if ord == Ordering::Equal {
                    Ordering::Less
                } else {
                    ord
                }
            }
            (FloatBits(bits), Present(IndexLabel::Datetime64(a))) => {
                let ord = f64::from_bits(*bits).total_cmp(&(*a as f64));
                if ord == Ordering::Equal {
                    Ordering::Greater
                } else {
                    ord
                }
            }
            (FloatBits(a_bits), FloatBits(b_bits)) => {
                f64::from_bits(*a_bits).total_cmp(&f64::from_bits(*b_bits))
            }
            (FloatBits(_), Present(IndexLabel::Utf8(_))) => Ordering::Less,
            (Present(IndexLabel::Utf8(_)), FloatBits(_)) => Ordering::Greater,
            // Extension values follow strings and integers, so they must
            // also follow floats to keep mixed-key comparisons transitive.
            (FloatBits(_), Present(IndexLabel::Period(_) | IndexLabel::Interval(_))) => {
                Ordering::Less
            }
            (Present(IndexLabel::Period(_) | IndexLabel::Interval(_)), FloatBits(_)) => {
                Ordering::Greater
            }
            // Float64/Bool index labels (br-frankenpandas-i10en). Join key
            // extraction maps float keys to FloatBits and bool keys to Int64, so
            // a Present(Float64)/Present(Bool) join key is unreachable today;
            // these arms only keep the manual `Ord` total (same-variant compares
            // by value, cross-variant by a stable variant rank).
            (Present(IndexLabel::Float64(a)), Present(IndexLabel::Float64(b))) => a.cmp(b),
            (Present(IndexLabel::Bool(a)), Present(IndexLabel::Bool(b))) => a.cmp(b),
            (Present(IndexLabel::Object(a)), Present(IndexLabel::Object(b))) => a.cmp(b),
            (a, b) => join_component_rank(a).cmp(&join_component_rank(b)),
        }
    }
}

/// Stable per-variant fallback for comparisons without a dedicated arm.
/// Numeric keys and their relation to extension keys are handled above.
fn join_component_rank(c: &JoinKeyComponent) -> u8 {
    use JoinKeyComponent::{FloatBits, Missing, NumberedHost, Present};
    match c {
        NumberedHost(_) => 0,
        Present(IndexLabel::Int64(_)) => 1,
        Present(IndexLabel::Float64(_)) => 2,
        Present(IndexLabel::Bool(_)) => 3,
        Present(IndexLabel::Utf8(_)) => 4,
        Present(IndexLabel::Timedelta64(_)) => 5,
        Present(IndexLabel::Datetime64(_)) => 6,
        Present(IndexLabel::Object(_)) => 7,
        Present(IndexLabel::Period(_)) => 8,
        Present(IndexLabel::Interval(_)) => 9,
        Present(IndexLabel::Null(_)) => 10,
        FloatBits(_) => 11,
        Missing => 12,
    }
}

impl PartialOrd for JoinKeyComponent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn scalar_to_key_component(s: &fp_types::Scalar) -> JoinKeyComponent {
    match s {
        fp_types::Scalar::Int64(v) => JoinKeyComponent::Present(IndexLabel::Int64(*v)),
        fp_types::Scalar::Float64(v) if !v.is_nan() => {
            if *v == v.trunc() && *v >= i64::MIN as f64 && *v < 9223372036854775808.0 {
                JoinKeyComponent::Present(IndexLabel::Int64(*v as i64))
            } else {
                JoinKeyComponent::FloatBits(v.to_bits())
            }
        }
        fp_types::Scalar::Utf8(v) => JoinKeyComponent::Present(IndexLabel::Utf8(v.clone())),
        fp_types::Scalar::Bool(b) => JoinKeyComponent::Present(IndexLabel::Int64(i64::from(*b))),
        fp_types::Scalar::Timedelta64(v) if *v != fp_types::Timedelta::NAT => {
            JoinKeyComponent::Present(IndexLabel::Timedelta64(*v))
        }
        fp_types::Scalar::Datetime64(v) if *v != fp_types::Timestamp::NAT => {
            JoinKeyComponent::Present(IndexLabel::Datetime64(*v))
        }
        fp_types::Scalar::Period(value) if !value.is_nat() => {
            JoinKeyComponent::Present(IndexLabel::Period(*value))
        }
        fp_types::Scalar::Interval(value) => {
            JoinKeyComponent::Present(IndexLabel::Interval(value.clone()))
        }
        fp_types::Scalar::Object(object @ fp_types::ObjectValue::Bytes(_)) => {
            JoinKeyComponent::Present(IndexLabel::Object(object.clone()))
        }
        fp_types::Scalar::Object(fp_types::ObjectValue::Host(host)) => host
            .number()
            .map_or(JoinKeyComponent::Missing, JoinKeyComponent::NumberedHost),
        // Enumerate the missing/unsupported representations so adding a new
        // scalar kind cannot silently turn every value of that kind into the
        // same missing join key. Lists and opaque hosts are rejected by
        // validate_object_join_keys before key collection.
        fp_types::Scalar::Null(_)
        | fp_types::Scalar::Float64(_)
        | fp_types::Scalar::Timedelta64(_)
        | fp_types::Scalar::Datetime64(_)
        | fp_types::Scalar::Period(_)
        | fp_types::Scalar::Object(fp_types::ObjectValue::List(_)) => JoinKeyComponent::Missing,
    }
}

/// A row's composite join key. Inline storage for the single-key case (the
/// overwhelmingly common join shape) avoids a heap allocation per row during
/// key extraction; multi-column keys spill to the heap as before. `SmallVec`
/// shares `Vec`'s `Hash`/`Eq`/`Ord`/`Deref<[T]>` semantics, so the join result
/// (key equality, grouping, output order) is bit-identical.
type CompositeJoinKey = smallvec::SmallVec<[JoinKeyComponent; 1]>;

/// `(left_positions, right_positions, out_row_keys)` produced by the merge
/// position-computation phase. `out_row_keys` is `Some` only when the rows must
/// be reordered by join key (sort or outer join).
type MergeRowPositions = (
    Vec<Option<usize>>,
    Vec<Option<usize>>,
    Option<Vec<CompositeJoinKey>>,
);
type JoinPositionBucket = smallvec::SmallVec<[usize; 1]>;

/// Unsupported object keys must fail before either a typed fast path or the
/// generic key collector can mistake them for missing values. Matching the
/// variant avoids calling an opaque host object's repr, hash or equality.
fn validate_object_join_keys(column: &Column) -> Result<(), JoinError> {
    // These representations hold only text and missing markers. Preserve the
    // typed string fast paths without allocating a Scalar/String per key.
    if column.as_utf8_window().is_some() || column.as_nullable_utf8_contiguous().is_some() {
        return Ok(());
    }
    if matches!(column.dtype(), DType::Utf8 | DType::Categorical)
        && column.values().iter().any(|value| match value {
            Scalar::Object(fp_types::ObjectValue::List(_)) => true,
            Scalar::Object(fp_types::ObjectValue::Host(host)) => host.number().is_none(),
            _ => false,
        })
    {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            "list and opaque host object join keys are unsupported".to_owned(),
        )));
    }
    Ok(())
}

fn collect_join_key_columns<'a>(
    frame: &'a fp_frame::DataFrame,
    on: &[&str],
    side: &str,
) -> Result<Vec<&'a Column>, JoinError> {
    let mut key_columns = Vec::with_capacity(on.len());
    for key_name in on {
        let key_column = frame.column(key_name).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "{side} DataFrame missing key column '{key_name}'"
            )))
        })?;
        validate_object_join_keys(key_column)?;
        key_columns.push(key_column);
    }
    Ok(key_columns)
}

fn collect_composite_keys(key_columns: &[&Column]) -> Vec<CompositeJoinKey> {
    let row_count = key_columns.first().map_or(0, |column| column.len());
    let mut out = Vec::with_capacity(row_count);

    for row in 0..row_count {
        let mut parts: CompositeJoinKey = smallvec::SmallVec::with_capacity(key_columns.len());
        for column in key_columns {
            parts.push(scalar_to_key_component(&column.values()[row]));
        }
        out.push(parts);
    }

    out
}

fn collect_single_join_keys(column: &Column) -> Vec<JoinKeyComponent> {
    column
        .values()
        .iter()
        .map(scalar_to_key_component)
        .collect()
}

fn has_duplicate_composite_keys(keys: &[CompositeJoinKey]) -> bool {
    let mut seen = FxHashSet::with_capacity_and_hasher(keys.len(), Default::default());
    for key in keys {
        if !seen.insert(key) {
            return true;
        }
    }
    false
}

/// validate='one_to_one' with repeated keys on both sides, which pandas
/// reports as 'not unique in either left or right dataset'.
const ONE_TO_ONE_BOTH_SIDES_DUPLICATED: &str =
    "merge validate='one_to_one' failed: left and right keys are not unique";

fn validate_merge_cardinality(
    validate_mode: MergeValidateMode,
    left_keys: &[CompositeJoinKey],
    right_keys: &[CompositeJoinKey],
) -> Result<(), JoinError> {
    let fail = |message: &str| {
        Err(JoinError::Frame(FrameError::CompatibilityRejected(
            message.to_owned(),
        )))
    };

    match validate_mode {
        MergeValidateMode::OneToOne => {
            // pandas names both sides when neither is unique ('not unique in
            // either left or right dataset'), else the one that is not (the
            // left failure was reported first whatever the right held;
            // br-frankenpandas-z6jxh).
            match (
                has_duplicate_composite_keys(left_keys),
                has_duplicate_composite_keys(right_keys),
            ) {
                (true, true) => return fail(ONE_TO_ONE_BOTH_SIDES_DUPLICATED),
                (true, false) => {
                    return fail("merge validate='one_to_one' failed: left keys are not unique");
                }
                (false, true) => {
                    return fail("merge validate='one_to_one' failed: right keys are not unique");
                }
                (false, false) => {}
            }
        }
        MergeValidateMode::OneToMany => {
            if has_duplicate_composite_keys(left_keys) {
                return fail("merge validate='one_to_many' failed: left keys are not unique");
            }
        }
        MergeValidateMode::ManyToOne => {
            if has_duplicate_composite_keys(right_keys) {
                return fail("merge validate='many_to_one' failed: right keys are not unique");
            }
        }
        MergeValidateMode::ManyToMany => {}
    }

    Ok(())
}

fn validate_mode_allows_fast_positions(validate_mode: Option<MergeValidateMode>) -> bool {
    matches!(validate_mode, None | Some(MergeValidateMode::ManyToMany))
}

/// Duplicate detection straight off a single all-valid `Int64` key buffer.
///
/// br-frankenpandas-uza04. `has_duplicate_composite_keys` needs a
/// `Vec<CompositeJoinKey>`, which `collect_composite_keys` builds by reading
/// `column.values()[row]` — the 32 B/elem `Scalar` spine plus a `SmallVec` per
/// row. For one all-valid Int64 column the same question is an `FxHashSet<i64>`
/// over the contiguous buffer, pre-sized so the build side never rehashes.
///
/// Returns `None` when this shape does not apply (more than one key column, a
/// non-`Int64` dtype, or any missing value — `as_i64_slice` answers only for
/// all-valid `DType::Int64`), and the caller keeps the generic path, which is
/// also where null-key duplicate semantics stay owned.
fn typed_single_int64_key_has_duplicates(key_columns: &[&Column]) -> Option<bool> {
    let [column] = key_columns else {
        return None;
    };
    let data = column.as_i64_slice()?;
    let mut seen = FxHashSet::with_capacity_and_hasher(data.len(), Default::default());
    Some(!data.iter().all(|&key| seen.insert(key)))
}

/// Typed sibling of [`validate_merge_cardinality`]: enforce the mode off raw
/// key buffers, and report whether it was able to.
///
/// `Ok(true)` means the mode was fully enforced here and PASSED, so the caller
/// may use the fast positions paths. `Ok(false)` means this shape is not
/// covered and the generic path must still run `validate_merge_cardinality`.
/// `Err` is a real validation failure and carries the SAME message the generic
/// checker produces, because the two must be indistinguishable to a caller.
///
/// Precedence matters and is preserved: `OneToOne` reports a left-side failure
/// before looking at the right, exactly as the generic checker does. It also
/// declines outright unless BOTH sides are typed, so it can never report a
/// right-side failure that the generic checker would have pre-empted with a
/// left-side one it could not see.
fn typed_validate_merge_cardinality(
    validate_mode: MergeValidateMode,
    left_key_columns: &[&Column],
    right_key_columns: &[&Column],
) -> Result<bool, JoinError> {
    let fail = |message: &str| {
        Err(JoinError::Frame(FrameError::CompatibilityRejected(
            message.to_owned(),
        )))
    };

    match validate_mode {
        MergeValidateMode::ManyToMany => Ok(true),
        MergeValidateMode::OneToMany => {
            match typed_single_int64_key_has_duplicates(left_key_columns) {
                Some(true) => fail("merge validate='one_to_many' failed: left keys are not unique"),
                Some(false) => Ok(true),
                None => Ok(false),
            }
        }
        MergeValidateMode::ManyToOne => {
            match typed_single_int64_key_has_duplicates(right_key_columns) {
                Some(true) => {
                    fail("merge validate='many_to_one' failed: right keys are not unique")
                }
                Some(false) => Ok(true),
                None => Ok(false),
            }
        }
        MergeValidateMode::OneToOne => {
            // Both sides must be typed before deciding anything: the failure
            // names each side that repeats, so answering from one side alone
            // could surface the wrong message.
            let Some(left_duplicated) = typed_single_int64_key_has_duplicates(left_key_columns)
            else {
                return Ok(false);
            };
            let Some(right_duplicated) = typed_single_int64_key_has_duplicates(right_key_columns)
            else {
                return Ok(false);
            };
            match (left_duplicated, right_duplicated) {
                (true, true) => fail(ONE_TO_ONE_BOTH_SIDES_DUPLICATED),
                (true, false) => {
                    fail("merge validate='one_to_one' failed: left keys are not unique")
                }
                (false, true) => {
                    fail("merge validate='one_to_one' failed: right keys are not unique")
                }
                (false, false) => Ok(true),
            }
        }
    }
}

fn reorder_vec_by_index<T: Clone>(values: &mut Vec<T>, order: &[usize]) {
    let existing = values.clone();
    values.clear();
    values.reserve(order.len());
    for &idx in order {
        values.push(existing[idx].clone());
    }
}

/// Merge sorting follows each pair of source dtypes. Temporal NaT and a
/// compatible categorical's missing code precede its values; ordinary nulls
/// sort last. Categorical values use the left dictionary's order, including
/// unordered dictionaries whose right side is a permutation of the same set.
#[derive(Default)]
struct MergeKeySortOrder {
    missing_first: bool,
    category_ranks: Option<FxHashMap<JoinKeyComponent, usize>>,
}

impl MergeKeySortOrder {
    fn for_columns(left: &Column, right: &Column) -> Self {
        if let (Some(left), Some(right)) = (left.categorical(), right.categorical()) {
            let left_dtype = fp_types::infer_dtype(&left.categories).ok();
            let right_dtype = fp_types::infer_dtype(&right.categories).ok();
            if left.ordered != right.ordered
                || left.categories.len() != right.categories.len()
                || left_dtype.is_none()
                || left_dtype != right_dtype
            {
                return Self::default();
            }
            let ranks: FxHashMap<_, _> = left
                .categories
                .iter()
                .enumerate()
                .map(|(rank, value)| (scalar_to_key_component(value), rank))
                .collect();
            // Category identity includes the categories' dtype: equal-valued
            // integer and floating IntervalIndexes are different dictionaries.
            let compatible = ranks.len() == left.categories.len()
                && !ranks.contains_key(&JoinKeyComponent::Missing)
                && right
                    .categories
                    .iter()
                    .enumerate()
                    .all(|(position, value)| {
                        let Some(&rank) = ranks.get(&scalar_to_key_component(value)) else {
                            return false;
                        };
                        if left.ordered && rank != position {
                            return false;
                        }
                        match (&left.categories[rank], value) {
                            (Scalar::Interval(a), Scalar::Interval(b)) => a.subtype == b.subtype,
                            _ => true,
                        }
                    });
            return if compatible {
                Self {
                    missing_first: true,
                    category_ranks: Some(ranks),
                }
            } else {
                Self::default()
            };
        }
        // A categorical that is coerced to its values during a mixed-dtype
        // merge retains ordinary null ordering, even for temporal categories.
        let temporal = matches!(
            (left.dtype(), right.dtype()),
            (DType::Period, DType::Period)
                | (DType::Timedelta64, DType::Timedelta64)
                | (DType::Datetime64 { .. }, DType::Datetime64 { .. })
        );
        Self {
            missing_first: temporal,
            category_ranks: None,
        }
    }

    fn compare(&self, left: &JoinKeyComponent, right: &JoinKeyComponent) -> Ordering {
        if self.missing_first {
            match (left, right) {
                (JoinKeyComponent::Missing, JoinKeyComponent::Missing) => return Ordering::Equal,
                (JoinKeyComponent::Missing, _) => return Ordering::Less,
                (_, JoinKeyComponent::Missing) => return Ordering::Greater,
                _ => {}
            }
        }
        if let Some(ranks) = &self.category_ranks
            && let (Some(left_rank), Some(right_rank)) = (ranks.get(left), ranks.get(right))
        {
            return left_rank.cmp(right_rank);
        }
        left.cmp(right)
    }
}

/// Numbered host values (dates in the Python binding) sort alongside text
/// and missing values. Python cannot order them against numbers, bytes, or
/// temporal scalars. A categorical with its own ranks needs no such comparison.
fn validate_numbered_host_sort(left: &Column, right: &Column) -> Result<(), JoinError> {
    let contains_date = |column: &Column| {
        matches!(column.dtype(), DType::Utf8 | DType::Categorical)
            && column.as_utf8_window().is_none()
            && column.as_nullable_utf8_contiguous().is_none()
            && column.values().iter().any(|value| {
                matches!(value, Scalar::Object(fp_types::ObjectValue::Host(host)) if host.number().is_some())
            })
    };
    if contains_date(left) || contains_date(right) {
        for value in left.values().iter().chain(right.values()) {
            if !value.is_missing()
                && !matches!(
                    value,
                    Scalar::Utf8(_) | Scalar::Object(fp_types::ObjectValue::Host(_))
                )
            {
                return Err(JoinError::UnorderableDateKey {
                    other: value.python_type_name(),
                });
            }
        }
    }
    Ok(())
}

fn sort_merge_rows_by_join_keys(
    left_keys: &[CompositeJoinKey],
    right_keys: &[CompositeJoinKey],
    left_key_columns: &[&Column],
    right_key_columns: &[&Column],
    left_positions: &mut Vec<Option<usize>>,
    right_positions: &mut Vec<Option<usize>>,
) -> Result<(), JoinError> {
    let n = left_positions.len();
    if n == 0 && (left_keys.is_empty() || right_keys.is_empty()) {
        return Ok(());
    }
    // pandas joins two singleton object indexes directly. When only one is
    // a date it cannot compare the two, so their union keeps input order.
    if let ([left], [right]) = (left_keys, right_keys)
        && let ([left], [right]) = (left.as_slice(), right.as_slice())
        && matches!(left, JoinKeyComponent::NumberedHost(_))
            != matches!(right, JoinKeyComponent::NumberedHost(_))
        && (left_key_columns[0].categorical().is_none()
            || right_key_columns[0].categorical().is_none())
    {
        return Ok(());
    }
    let orders: Vec<_> = left_key_columns
        .iter()
        .zip(right_key_columns)
        .map(|(left, right)| MergeKeySortOrder::for_columns(left, right))
        .collect();
    for ((left, right), order) in left_key_columns.iter().zip(right_key_columns).zip(&orders) {
        if order.category_ranks.is_none() {
            validate_numbered_host_sort(left, right)?;
        }
    }
    if n <= 1 {
        return Ok(());
    }
    // pandas sorts merge output by the join key. The naive O(n·log n) COMPARISON
    // sort re-compares full keys (string compares for Utf8) on every step. Instead
    // FACTORIZE the keys to dense ranks (sort only the DISTINCT keys once, d≪n)
    // then STABLE counting-sort the rows by rank — O(n + d·log d). Crucially, each
    // output row's key is read BY REFERENCE from the already-built left_keys /
    // right_keys via its position (matched / unmatched-left rows take the left key,
    // unmatched-right rows take the right key — exactly what the removed per-row
    // `out_row_keys` clone stored), so the ~n String-owning CompositeJoinKey clones
    // that dominated outer merge are gone. Bit-identical to the prior path: same
    // per-row key, same `cmp`-ordered ranks (over a superset of distinct keys —
    // unused ranks are just empty counting-sort buckets), same stable
    // ascending-index emission within each rank.
    let mut distinct: Vec<&CompositeJoinKey> = {
        let mut set = FxHashSet::default();
        left_keys
            .iter()
            .chain(right_keys.iter())
            .filter(|k| set.insert(*k))
            .collect()
    };
    if orders
        .iter()
        .all(|order| !order.missing_first && order.category_ranks.is_none())
    {
        distinct.sort_unstable();
    } else {
        distinct.sort_unstable_by(|left, right| {
            for ((left, right), order) in left.iter().zip(right.iter()).zip(&orders) {
                let comparison = order.compare(left, right);
                if comparison != Ordering::Equal {
                    return comparison;
                }
            }
            Ordering::Equal
        });
    }
    let d = distinct.len();
    let mut rank_of: FxHashMap<&CompositeJoinKey, u32> = FxHashMap::default();
    rank_of.reserve(d);
    for (r, k) in distinct.iter().enumerate() {
        rank_of.insert(*k, r as u32);
    }
    let left_rank: Vec<u32> = left_keys.iter().map(|k| rank_of[k]).collect();
    let right_rank: Vec<u32> = right_keys.iter().map(|k| rank_of[k]).collect();
    let ranks: Vec<u32> = left_positions
        .iter()
        .zip(right_positions.iter())
        .map(|(lp, rp)| match lp {
            Some(p) => left_rank[*p],
            None => right_rank[rp.expect("an unmatched merge row has a right position")],
        })
        .collect();
    let mut counts = vec![0usize; d + 1];
    for &r in &ranks {
        counts[r as usize + 1] += 1;
    }
    for i in 0..d {
        counts[i + 1] += counts[i];
    }
    // `order[new_slot] = old_idx`, matching the comparison sort's permutation —
    // stable because rows are scattered in ascending original-index order.
    let mut cursor = counts;
    let mut order = vec![0usize; n];
    for (i, &r) in ranks.iter().enumerate() {
        let slot = cursor[r as usize];
        order[slot] = i;
        cursor[r as usize] = slot + 1;
    }
    reorder_vec_by_index(left_positions, &order);
    reorder_vec_by_index(right_positions, &order);
    Ok(())
}

/// Match pandas `libjoin.inner_join(..., sort=False)` when `output_len == left.len()`
/// but not every left row matched once (some left row matched multiple times and
/// another matched zero times, so `left_positions != 0..left.len()`).
///
/// In pandas 2.2.3 `inner_join(..., sort=False)` groups matched rows by the
/// factorized left group codes (`0, 1, 2, ...` in first-seen left order, with
/// single-key missing values assigned the sentinel bucket after all non-null
/// keys) and then reorders by `rev = np.empty(len(left)); rev[left_sorter] = np.arange(len(left))`
/// whenever `len(left_indexer) == len(left)` (br-frankenpandas-ml0az).
fn permute_inner_merge_equal_left_len_positions(
    left_key_columns: &[&Column],
    left_positions: &mut [usize],
    right_positions: &mut [usize],
) {
    let Some(first_col) = left_key_columns.first() else {
        return;
    };
    let left_len = first_col.len();
    if left_len < 2
        || left_positions.len() != left_len
        || right_positions.len() != left_len
        || !left_positions.iter().enumerate().any(|(i, &l)| l != i)
    {
        return;
    }

    let left_codes: Vec<usize> = if left_key_columns.len() == 1 {
        let keys = collect_single_join_keys(first_col);
        let mut code_map = FxHashMap::<JoinKeyComponent, usize>::with_capacity_and_hasher(
            left_len,
            Default::default(),
        );
        let mut next_code = 0usize;
        keys.into_iter()
            .map(|key| {
                if matches!(key, JoinKeyComponent::Missing) {
                    usize::MAX
                } else {
                    *code_map.entry(key).or_insert_with(|| {
                        let code = next_code;
                        next_code += 1;
                        code
                    })
                }
            })
            .collect()
    } else {
        let keys = collect_composite_keys(left_key_columns);
        let mut code_map = FxHashMap::<CompositeJoinKey, usize>::with_capacity_and_hasher(
            left_len,
            Default::default(),
        );
        let mut next_code = 0usize;
        keys.into_iter()
            .map(|key| {
                *code_map.entry(key).or_insert_with(|| {
                    let code = next_code;
                    next_code += 1;
                    code
                })
            })
            .collect()
    };

    let mut left_sorter: Vec<usize> = (0..left_len).collect();
    left_sorter.sort_by_key(|&r| left_codes[r]);

    let mut rev = vec![0usize; left_len];
    for (sorted_pos, orig_row) in left_sorter.into_iter().enumerate() {
        rev[orig_row] = sorted_pos;
    }

    let mut grouped: Vec<(usize, usize)> = left_positions
        .iter()
        .copied()
        .zip(right_positions.iter().copied())
        .collect();
    grouped.sort_by_key(|&(l_pos, _)| left_codes[l_pos]);

    for (out_idx, &sorted_idx) in rev.iter().enumerate() {
        let (l_pos, r_pos) = grouped[sorted_idx];
        left_positions[out_idx] = l_pos;
        right_positions[out_idx] = r_pos;
    }
}

fn push_merge_row_key(out_row_keys: &mut Option<Vec<CompositeJoinKey>>, key: &CompositeJoinKey) {
    if let Some(out_row_keys) = out_row_keys {
        out_row_keys.push(key.clone());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedMergeSuffixes {
    left: Option<String>,
    right: Option<String>,
}

impl Default for ResolvedMergeSuffixes {
    fn default() -> Self {
        Self {
            left: Some("_x".to_owned()),
            right: Some("_y".to_owned()),
        }
    }
}

fn resolve_merge_suffixes(suffixes: Option<[Option<String>; 2]>) -> ResolvedMergeSuffixes {
    match suffixes {
        Some([left, right]) => ResolvedMergeSuffixes { left, right },
        None => ResolvedMergeSuffixes::default(),
    }
}

fn suffix_is_present(suffix: Option<&str>) -> bool {
    suffix.is_some_and(|value| !value.is_empty())
}

fn apply_merge_suffix(name: &str, suffix: Option<&str>) -> String {
    match suffix {
        Some(value) if !value.is_empty() => format!("{name}{value}"),
        _ => name.to_owned(),
    }
}

fn collect_overlapping_column_names(
    left_col_names: &HashSet<&String>,
    right_col_names: &HashSet<&String>,
    excluded_names: &HashSet<&str>,
) -> Vec<String> {
    let mut overlaps = left_col_names
        .iter()
        .filter(|name| right_col_names.contains(*name) && !excluded_names.contains(name.as_str()))
        .map(|name| (*name).clone())
        .collect::<Vec<_>>();
    overlaps.sort();
    overlaps
}

const SMALL_SCHEMA_LINEAR_COLUMN_LOOKUP_LIMIT: usize = 8;

fn column_name_lookup_contains(
    names: &[&String],
    hashed_names: Option<&HashSet<&str>>,
    target: &str,
) -> bool {
    if let Some(hashed_names) = hashed_names {
        hashed_names.contains(target)
    } else {
        names.iter().any(|name| name.as_str() == target)
    }
}

fn ensure_merge_suffixes_for_overlaps(
    overlap_names: &[String],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<(), JoinError> {
    if overlap_names.is_empty() {
        return Ok(());
    }
    if !suffix_is_present(suffixes.left.as_deref()) && !suffix_is_present(suffixes.right.as_deref())
    {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!(
                "columns overlap but no suffix specified: {}",
                overlap_names.join(", ")
            ),
        )));
    }
    Ok(())
}

fn validate_merge_suffixes_intra_frame(
    left_cols: &[&String],
    right_cols: &[&String],
    shared_key_names: &HashSet<&str>,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<(), JoinError> {
    let left_col_names: HashSet<&String> = left_cols.iter().copied().collect();
    let right_col_names: HashSet<&String> = right_cols.iter().copied().collect();
    let overlap_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlap_names, suffixes)?;

    let overlap_set: HashSet<&str> = overlap_names.iter().map(|s| s.as_str()).collect();
    let mut dups = Vec::new();

    // Check left frame for duplicates caused by suffixes
    let mut left_seen_orig = HashSet::new();
    let mut left_orig_dups = HashSet::new();
    for &name in left_cols {
        if !left_seen_orig.insert(name.as_str()) {
            left_orig_dups.insert(name.as_str());
        }
    }

    let mut left_renamed_seen = HashSet::new();
    for &name in left_cols {
        let renamed = if overlap_set.contains(name.as_str()) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        if !left_renamed_seen.insert(renamed.clone()) && !left_orig_dups.contains(name.as_str()) {
            dups.push(renamed);
        }
    }

    // Check right frame for duplicates caused by suffixes (excluding shared keys dropped from right output)
    let right_output_cols: Vec<&String> = right_cols
        .iter()
        .copied()
        .filter(|name| !shared_key_names.contains(name.as_str()))
        .collect();

    let mut right_seen_orig = HashSet::new();
    let mut right_orig_dups = HashSet::new();
    for &name in &right_output_cols {
        if !right_seen_orig.insert(name.as_str()) {
            right_orig_dups.insert(name.as_str());
        }
    }

    let mut right_renamed_seen = HashSet::new();
    for &name in &right_output_cols {
        let renamed = if overlap_set.contains(name.as_str()) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            (*name).clone()
        };
        if !right_renamed_seen.insert(renamed.clone()) && !right_orig_dups.contains(name.as_str()) {
            dups.push(renamed);
        }
    }

    if !dups.is_empty() {
        dups.sort();
        dups.dedup();
        let formatted = format!(
            "{{{}}}",
            dups.iter()
                .map(|d| format!("'{d}'"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!("Passing 'suffixes' which cause duplicate columns {formatted} is not allowed."),
        )));
    }

    Ok(())
}

fn insert_merged_output_column(
    output_columns: &mut ColumnStore,
    order: &mut Vec<String>,
    name: String,
    column: Column,
) -> Result<(), JoinError> {
    order.push(name.clone());
    output_columns.push(name, column);
    Ok(())
}

fn ordered_identity_int64_keys_match(left_key: &Column, right_key: &Column) -> bool {
    if left_key.len() != right_key.len()
        || !matches!(left_key.dtype(), DType::Int64)
        || !matches!(right_key.dtype(), DType::Int64)
        || !left_key.validity().all()
        || !right_key.validity().all()
    {
        return false;
    }

    if let (Some(left), Some(right)) = (left_key.as_i64_slice(), right_key.as_i64_slice()) {
        let mut previous = None;
        let mut strictly_increasing = true;
        for (&left_value, &right_value) in left.iter().zip(right) {
            if left_value != right_value {
                return false;
            }
            if previous.is_some_and(|previous| left_value <= previous) {
                strictly_increasing = false;
                break;
            }
            previous = Some(left_value);
        }
        if strictly_increasing {
            return true;
        }
    }

    // The identity fast path emits a 1:1 positional merge, which is only correct
    // when keys are UNIQUE. With duplicate keys pandas multiplies cardinality
    // (each duplicate on the left cross-joins every duplicate on the right), so
    // identical-but-duplicated keys must fall through to the general cartesian
    // path. (br-frankenpandas-jdupk)
    let mut seen = FxHashSet::<i64>::with_capacity_and_hasher(left_key.len(), Default::default());
    for (left, right) in left_key.values().iter().zip(right_key.values()) {
        match (left, right) {
            (Scalar::Int64(left), Scalar::Int64(right))
                if matches!(left.cmp(right), Ordering::Equal) =>
            {
                if !seen.insert(*left) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn strictly_increasing_int64_key_values(column: &Column) -> Option<&[Scalar]> {
    if column.dtype() != DType::Int64 || !column.validity().all() {
        return None;
    }

    let values = column.values();
    let mut previous = None;
    for value in values {
        let current = match value {
            Scalar::Int64(value) => *value,
            _ => return None,
        };
        if previous.is_some_and(|previous| current <= previous) {
            return None;
        }
        previous = Some(current);
    }
    Some(values)
}

fn all_valid_int64_key_values(column: &Column) -> Option<&[Scalar]> {
    if column.dtype() != DType::Int64 || !column.validity().all() {
        return None;
    }

    let values = column.values();
    if values.iter().all(|value| matches!(value, Scalar::Int64(_))) {
        Some(values)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PositiveAffineI64Witness {
    start: i128,
    step: i128,
    len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AffineInnerPositionPlan {
    left_start: usize,
    left_step: usize,
    right_start: usize,
    right_step: usize,
    len: usize,
}

const AFFINE_I64_INNER_MAX_MORSELS: usize = 64;

fn affine_inner_worker_count() -> usize {
    fp_columnar::cached_available_parallelism().min(AFFINE_I64_INNER_MAX_MORSELS)
}

fn balanced_partition(total: usize, index: usize, parts: usize) -> (usize, usize) {
    debug_assert!(parts > 0);
    debug_assert!(index < parts);
    let base = total / parts;
    let remainder = total % parts;
    let start = index * base + index.min(remainder);
    let end = start + base + usize::from(index < remainder);
    (start, end)
}

fn positive_affine_i64_shape(values: &[i64]) -> Option<PositiveAffineI64Witness> {
    if values.len() < 2 {
        return None;
    }
    let start = i128::from(values[0]);
    let step = i128::from(values[1]) - start;
    // Keeping the step within positive i64 makes every CRT intermediate below
    // fit i128. Rarer two-point sequences spanning more than i64::MAX retain
    // the existing ordered/hash route.
    if step <= 0 || step > i128::from(i64::MAX) {
        return None;
    }
    Some(PositiveAffineI64Witness {
        start,
        step,
        len: values.len(),
    })
}

/// Prove two positive affine i64 key sequences with independent row morsels.
///
/// Every adjacent edge is checked exactly once, including boundaries between
/// morsels. A failed proof simply declines the affine route; no result is
/// emitted from speculative work. Large ordered joins therefore replace two
/// serial O(n) order scans with up to 64 shared-nothing scans while preserving
/// the exact strict-unique certificate required by pandas inner-join semantics.
fn certify_positive_affine_i64_pair(
    left: &[i64],
    right: &[i64],
) -> Option<(PositiveAffineI64Witness, PositiveAffineI64Witness)> {
    let left_shape = positive_affine_i64_shape(left)?;
    let right_shape = positive_affine_i64_shape(right)?;
    let left_edges = left.len() - 1;
    let right_edges = right.len() - 1;
    let max_edges = left_edges.max(right_edges);
    let worker_count = affine_inner_worker_count().min(max_edges.max(1));

    let matches_shape = |values: &[i64], shape: PositiveAffineI64Witness| {
        values
            .windows(2)
            .all(|pair| i128::from(pair[1]) - i128::from(pair[0]) == shape.step)
    };
    if max_edges < DENSE_I64_INNER_PARALLEL_MIN_VALUES || worker_count < 2 {
        return (matches_shape(left, left_shape) && matches_shape(right, right_shape))
            .then_some((left_shape, right_shape));
    }

    let proved = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for worker in 0..worker_count {
            handles.push(scope.spawn(move || {
                let (left_start, left_end) = balanced_partition(left_edges, worker, worker_count);
                let (right_start, right_end) =
                    balanced_partition(right_edges, worker, worker_count);
                let left_ok = (left_start..left_end).all(|idx| {
                    i128::from(left[idx + 1]) - i128::from(left[idx]) == left_shape.step
                });
                let right_ok = (right_start..right_end).all(|idx| {
                    i128::from(right[idx + 1]) - i128::from(right[idx]) == right_shape.step
                });
                left_ok && right_ok
            }));
        }
        handles
            .into_iter()
            .all(|handle| handle.join().expect("affine join proof worker panicked"))
    });
    proved.then_some((left_shape, right_shape))
}

fn positive_i128_gcd(mut left: i128, mut right: i128) -> i128 {
    debug_assert!(left > 0 && right > 0);
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

fn coprime_mod_inverse(value: i128, modulus: i128) -> Option<i128> {
    debug_assert!(value > 0 && modulus > 1);
    let (mut old_remainder, mut remainder) = (value, modulus);
    let (mut old_coefficient, mut coefficient) = (1i128, 0i128);
    while remainder != 0 {
        let quotient = old_remainder / remainder;
        (old_remainder, remainder) = (
            remainder,
            old_remainder.checked_sub(quotient.checked_mul(remainder)?)?,
        );
        (old_coefficient, coefficient) = (
            coefficient,
            old_coefficient.checked_sub(quotient.checked_mul(coefficient)?)?,
        );
    }
    (old_remainder == 1).then(|| old_coefficient.rem_euclid(modulus))
}

fn empty_affine_inner_position_plan() -> AffineInnerPositionPlan {
    AffineInnerPositionPlan {
        left_start: 0,
        left_step: 1,
        right_start: 0,
        right_step: 1,
        len: 0,
    }
}

/// Intersect two certified positive affine sequences analytically.
///
/// The generalized CRT yields the first shared key and the common step. Those
/// map back to affine row selections on each input, so the join needs neither
/// the serial two-pointer merge nor its two O(matches) position vectors.
fn affine_i64_inner_position_plan(
    left: PositiveAffineI64Witness,
    right: PositiveAffineI64Witness,
) -> Option<AffineInnerPositionPlan> {
    let left_last = left
        .start
        .checked_add(left.step.checked_mul(i128::try_from(left.len - 1).ok()?)?)?;
    let right_last = right.start.checked_add(
        right
            .step
            .checked_mul(i128::try_from(right.len - 1).ok()?)?,
    )?;
    let low = left.start.max(right.start);
    let high = left_last.min(right_last);
    if low > high {
        return Some(empty_affine_inner_position_plan());
    }

    let gcd = positive_i128_gcd(left.step, right.step);
    let difference = right.start.checked_sub(left.start)?;
    if difference % gcd != 0 {
        return Some(empty_affine_inner_position_plan());
    }
    let left_reduced = left.step / gcd;
    let right_reduced = right.step / gcd;
    let left_solution = if right_reduced == 1 {
        0
    } else {
        let inverse = coprime_mod_inverse(left_reduced.rem_euclid(right_reduced), right_reduced)?;
        difference
            .checked_div(gcd)?
            .checked_mul(inverse)?
            .rem_euclid(right_reduced)
    };
    let common_step = left.step.checked_mul(right_reduced)?;
    let mut first = left
        .start
        .checked_add(left.step.checked_mul(left_solution)?)?;
    if first < low {
        let delta = low.checked_sub(first)?;
        let jumps = delta
            .checked_add(common_step - 1)?
            .checked_div(common_step)?;
        first = first.checked_add(jumps.checked_mul(common_step)?)?;
    }
    if first > high {
        return Some(empty_affine_inner_position_plan());
    }

    let len = usize::try_from((high - first) / common_step + 1).ok()?;
    let left_start = usize::try_from((first - left.start) / left.step).ok()?;
    let right_start = usize::try_from((first - right.start) / right.step).ok()?;
    let left_step = usize::try_from(common_step / left.step).ok()?;
    let right_step = usize::try_from(common_step / right.step).ok()?;
    debug_assert!(
        left_start
            .checked_add(left_step.saturating_mul(len.saturating_sub(1)))
            .is_some_and(|last| last < left.len)
    );
    debug_assert!(
        right_start
            .checked_add(right_step.saturating_mul(len.saturating_sub(1)))
            .is_some_and(|last| last < right.len)
    );
    Some(AffineInnerPositionPlan {
        left_start,
        left_step,
        right_start,
        right_step,
        len,
    })
}

enum AffineInnerOutputLane<'a> {
    Int64 {
        source: &'a [i64],
        start: usize,
        step: usize,
    },
    Built(Box<Column>),
}

struct AffineInnerOutputSpec<'a> {
    name: String,
    lane: AffineInnerOutputLane<'a>,
}

fn affine_selection_positions(start: usize, step: usize, len: usize) -> Vec<usize> {
    (0..len).map(|idx| start + idx * step).collect()
}

fn affine_inner_output_lane<'a>(
    column: &'a Column,
    start: usize,
    step: usize,
    len: usize,
) -> Option<AffineInnerOutputLane<'a>> {
    if let Some(source) = column.as_i64_slice() {
        return Some(AffineInnerOutputLane::Int64 {
            source,
            start,
            step,
        });
    }
    column.as_f64_slice()?;
    let built = if len == 0 {
        Column::from_f64_values(Vec::new())
    } else if let Some(view) = isize::try_from(step).ok().and_then(|step| {
        column.take_affine_positions_without_materialized_positions(start, step, len)
    }) {
        view
    } else {
        let positions = affine_selection_positions(start, step, len);
        column.take_positions(&positions)
    };
    Some(AffineInnerOutputLane::Built(Box::new(built)))
}

/// Zero-copy Int64 output for a unit-stride side of an affine match.
///
/// Shared inner-join keys are byte-identical on both sides. If either side's
/// matched rows form one contiguous range, reuse that immutable Arc-backed
/// range as a one-chunk output instead of filling an O(matches) key buffer.
fn affine_unit_stride_i64_view(
    column: &Column,
    start: usize,
    step: usize,
    len: usize,
) -> Option<Column> {
    if len == 0 {
        return Some(Column::from_i64_values_owned(Vec::new()));
    }
    if step != 1 {
        return None;
    }
    let (data, base) = column.as_i64_arc_view_source()?;
    let view_start = base.checked_add(start)?;
    view_start
        .checked_add(len)
        .filter(|&end| end <= data.len())?;
    Some(Column::from_i64_all_valid_chunks(
        vec![(data, view_start, len)],
        len,
    ))
}

/// Fill all Int64 affine output lanes by row morsel into disjoint buffers.
/// Float64 lanes are descriptor-only strided views and never enter this fill.
fn build_affine_inner_i64_lanes(sources: &[(&[i64], usize, usize)], len: usize) -> Vec<Vec<i64>> {
    let mut output: Vec<Vec<i64>> = sources.iter().map(|_| vec![0i64; len]).collect();
    if sources.is_empty() || len == 0 {
        return output;
    }
    let worker_count = affine_inner_worker_count().min(len);
    if len < DENSE_I64_INNER_PARALLEL_MIN_VALUES || worker_count < 2 {
        for (lane, &(source, start, step)) in output.iter_mut().zip(sources) {
            for (row, value) in lane.iter_mut().enumerate() {
                *value = source[start + row * step];
            }
        }
        return output;
    }

    let mut bundles: Vec<Vec<&mut [i64]>> = (0..worker_count)
        .map(|_| Vec::with_capacity(output.len()))
        .collect();
    for lane in &mut output {
        let mut remainder = lane.as_mut_slice();
        for (worker, bundle) in bundles.iter_mut().enumerate() {
            let (row_start, row_end) = balanced_partition(len, worker, worker_count);
            let (chunk, tail) = remainder.split_at_mut(row_end - row_start);
            bundle.push(chunk);
            remainder = tail;
        }
    }

    std::thread::scope(|scope| {
        for (worker, mut bundle) in bundles.into_iter().enumerate() {
            let (row_start, _) = balanced_partition(len, worker, worker_count);
            scope.spawn(move || {
                for (lane, &(source, start, step)) in bundle.iter_mut().zip(sources) {
                    for (local_row, value) in lane.iter_mut().enumerate() {
                        *value = source[start + (row_start + local_row) * step];
                    }
                }
            });
        }
    });
    output
}

/// Shared-nothing affine Int64 inner merge.
///
/// This is deliberately narrow but structural: all-valid typed Int64 keys are
/// certified as positive affine sequences; every carried lane must be an
/// all-valid Int64 or Float64. The match relation is then a pair of affine row
/// selections. Float64 payloads become zero-copy strided views, while all
/// Int64 lanes are filled together across row morsels. Any unsupported shape
/// falls through to the general ordered/dense/hash implementations.
fn build_single_key_affine_i64_inner_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    let (Some(left_keys), Some(right_keys)) = (left_key.as_i64_slice(), right_key.as_i64_slice())
    else {
        return Ok(None);
    };
    let Some((left_shape, right_shape)) = certify_positive_affine_i64_pair(left_keys, right_keys)
    else {
        return Ok(None);
    };
    let Some(plan) = affine_i64_inner_position_plan(left_shape, right_shape) else {
        return Ok(None);
    };

    let left_col_names: HashSet<&String> = left.columns().keys().collect();
    let right_col_names: HashSet<&String> = right.columns().keys().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let mut specs = Vec::<AffineInnerOutputSpec<'_>>::new();
    for name in left.column_names() {
        let column = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if name.as_str() == left_on[0] {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let shared_key_view = (name.as_str() == left_on[0] && left_on[0] == right_on[0])
            .then(|| {
                affine_unit_stride_i64_view(left_key, plan.left_start, plan.left_step, plan.len)
                    .or_else(|| {
                        affine_unit_stride_i64_view(
                            right_key,
                            plan.right_start,
                            plan.right_step,
                            plan.len,
                        )
                    })
                    .map(Box::new)
                    .map(AffineInnerOutputLane::Built)
            })
            .flatten();
        let Some(lane) = shared_key_view.or_else(|| {
            affine_inner_output_lane(column, plan.left_start, plan.left_step, plan.len)
        }) else {
            return Ok(None);
        };
        specs.push(AffineInnerOutputSpec {
            name: out_name,
            lane,
        });
    }
    for name in right.column_names() {
        if name.as_str() == right_on[0] && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let column = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        let Some(lane) =
            affine_inner_output_lane(column, plan.right_start, plan.right_step, plan.len)
        else {
            return Ok(None);
        };
        specs.push(AffineInnerOutputSpec {
            name: out_name,
            lane,
        });
    }

    let i64_sources: Vec<(&[i64], usize, usize)> = specs
        .iter()
        .filter_map(|spec| match &spec.lane {
            AffineInnerOutputLane::Int64 {
                source,
                start,
                step,
            } => Some((*source, *start, *step)),
            AffineInnerOutputLane::Built(_) => None,
        })
        .collect();
    let mut i64_lanes = build_affine_inner_i64_lanes(&i64_sources, plan.len).into_iter();
    let index = Index::new_known_unique_int64_unit_range(0, plan.len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    for spec in specs {
        let column = match spec.lane {
            AffineInnerOutputLane::Int64 { .. } => Column::from_i64_values_owned(
                i64_lanes
                    .next()
                    .expect("one filled lane for every affine Int64 output"),
            ),
            AffineInnerOutputLane::Built(column) => *column,
        };
        debug_assert_eq!(column.len(), plan.len);
        insert_merged_output_column(&mut columns, &mut column_order, spec.name, column)?;
    }
    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn ordered_unique_int64_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    // Typed fast path (see ordered_unique_int64_left_match_positions): walk the
    // ordered intersection over raw &[i64] when both keys carry a contiguous
    // Int64 backing, skipping the Vec<Scalar> materialization (32 B/elem, ~64 MB
    // per merge at 1M rows). Bit-identical: same strictly-increasing gate and
    // the same monotone merge emitting the same (left_idx, right_idx) pairs.
    if let (Some(left_values), Some(right_values)) = (
        strictly_increasing_i64_slice(left_key),
        strictly_increasing_i64_slice(right_key),
    ) {
        let mut left_positions =
            Vec::<usize>::with_capacity(left_values.len().min(right_values.len()));
        let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
        let (mut left_idx, mut right_idx) = (0usize, 0usize);
        while left_idx < left_values.len() && right_idx < right_values.len() {
            match left_values[left_idx].cmp(&right_values[right_idx]) {
                Ordering::Equal => {
                    left_positions.push(left_idx);
                    right_positions.push(right_idx);
                    left_idx += 1;
                    right_idx += 1;
                }
                Ordering::Less => left_idx += 1,
                Ordering::Greater => right_idx += 1,
            }
        }
        return Some((left_positions, right_positions));
    }

    let left_values = strictly_increasing_int64_key_values(left_key)?;
    let right_values = strictly_increasing_int64_key_values(right_key)?;

    let mut left_positions = Vec::<usize>::with_capacity(left_values.len().min(right_values.len()));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    let mut left_idx = 0usize;
    let mut right_idx = 0usize;

    while left_idx < left_values.len() && right_idx < right_values.len() {
        let left_value = match &left_values[left_idx] {
            Scalar::Int64(value) => *value,
            _ => return None,
        };
        let right_value = match &right_values[right_idx] {
            Scalar::Int64(value) => *value,
            _ => return None,
        };

        match left_value.cmp(&right_value) {
            Ordering::Equal => {
                left_positions.push(left_idx);
                right_positions.push(right_idx);
                left_idx += 1;
                right_idx += 1;
            }
            Ordering::Less => left_idx += 1,
            Ordering::Greater => right_idx += 1,
        }
    }

    Some((left_positions, right_positions))
}

fn strictly_increasing_utf8_key_spans(column: &Column) -> Option<(&[u8], &[usize])> {
    column.as_strictly_increasing_utf8_contiguous()
}

fn utf8_span<'a>(bytes: &'a [u8], offsets: &[usize], pos: usize) -> &'a [u8] {
    &bytes[offsets[pos]..offsets[pos + 1]]
}

fn utf8_offsets_are_sorted(bytes: &[u8], offsets: &[usize]) -> bool {
    offsets
        .windows(3)
        .all(|window| bytes[window[0]..window[1]] <= bytes[window[1]..window[2]])
}

fn sorted_contiguous_utf8_inner_positions(
    left_bytes: &[u8],
    left_offsets: &[usize],
    right_bytes: &[u8],
    right_offsets: &[usize],
) -> Option<(Vec<usize>, Vec<usize>)> {
    if !utf8_offsets_are_sorted(left_bytes, left_offsets)
        || !utf8_offsets_are_sorted(right_bytes, right_offsets)
    {
        return None;
    }

    let left_n = left_offsets.len() - 1;
    let right_n = right_offsets.len() - 1;
    let mut left_positions = Vec::<usize>::with_capacity(left_n.min(right_n));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    let mut left_pos = 0usize;
    let mut right_pos = 0usize;

    while left_pos < left_n && right_pos < right_n {
        let left_span = utf8_span(left_bytes, left_offsets, left_pos);
        let right_span = utf8_span(right_bytes, right_offsets, right_pos);
        match left_span.cmp(right_span) {
            Ordering::Less => left_pos += 1,
            Ordering::Greater => right_pos += 1,
            Ordering::Equal => {
                let left_start = left_pos;
                let right_start = right_pos;
                while left_pos < left_n
                    && utf8_span(left_bytes, left_offsets, left_pos) == left_span
                {
                    left_pos += 1;
                }
                while right_pos < right_n
                    && utf8_span(right_bytes, right_offsets, right_pos) == right_span
                {
                    right_pos += 1;
                }
                for matched_left in left_start..left_pos {
                    for matched_right in right_start..right_pos {
                        left_positions.push(matched_left);
                        right_positions.push(matched_right);
                    }
                }
            }
        }
    }

    Some((left_positions, right_positions))
}

fn utf8_span_lower_bound(bytes: &[u8], offsets: &[usize], needle: &[u8]) -> usize {
    let mut lo = 0usize;
    let mut hi = offsets.len() - 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if utf8_span(bytes, offsets, mid) < needle {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

fn ordered_unique_utf8_fixed_width(left_key: &Column, right_key: &Column) -> Option<usize> {
    let (_, _, left_width) = left_key.as_fixed_width_strictly_increasing_utf8_contiguous()?;
    let (_, _, right_width) = right_key.as_fixed_width_strictly_increasing_utf8_contiguous()?;
    (left_width == right_width && left_width > 0).then_some(left_width)
}

fn ordered_utf8_lower_hex_overlap_len(
    left_cert: Utf8LowerHexSequence,
    right_cert: Utf8LowerHexSequence,
    left_idx: usize,
    left_n: usize,
    right_idx: usize,
    right_n: usize,
) -> Option<usize> {
    if !left_cert.same_shape(right_cert) {
        return None;
    }
    let left_value = left_cert.value_at(left_idx)?;
    let right_value = right_cert.value_at(right_idx)?;
    if left_value != right_value {
        return None;
    }
    Some(left_n.saturating_sub(left_idx).min(right_n - right_idx))
}

fn lower_hex_overlap_plan_from_certificates(
    left_key: &Column,
    right_key: &Column,
) -> Option<InnerPositionPlan> {
    let (left_prefix, left_cert, left_n) = left_key.as_lower_hex_sequence_utf8()?;
    let (right_prefix, right_cert, right_n) = right_key.as_lower_hex_sequence_utf8()?;
    if !left_cert.same_shape(right_cert) {
        return None;
    }
    if left_prefix != right_prefix {
        return None;
    }

    let left_n = u64::try_from(left_n).ok()?;
    let right_n = u64::try_from(right_n).ok()?;
    if left_n == 0 || right_n == 0 {
        return Some(InnerPositionPlan::Gather {
            left_positions: Vec::new(),
            right_positions: Vec::new(),
        });
    }

    let left_start_value = left_cert.start();
    let right_start_value = right_cert.start();
    let left_end_value = left_start_value.checked_add(left_n)?;
    let right_end_value = right_start_value.checked_add(right_n)?;
    let overlap_start = left_start_value.max(right_start_value);
    let overlap_end = left_end_value.min(right_end_value);
    if overlap_start >= overlap_end {
        return Some(InnerPositionPlan::Gather {
            left_positions: Vec::new(),
            right_positions: Vec::new(),
        });
    }

    let len = usize::try_from(overlap_end.checked_sub(overlap_start)?).ok()?;
    let left_start = usize::try_from(overlap_start.checked_sub(left_start_value)?).ok()?;
    let right_start = usize::try_from(overlap_start.checked_sub(right_start_value)?).ok()?;
    let left_len = usize::try_from(left_n).ok()?;
    let right_len = usize::try_from(right_n).ok()?;
    let left_end = left_start.checked_add(len)?;
    let right_end = right_start.checked_add(len)?;
    if left_end > left_len || right_end > right_len {
        return None;
    }

    Some(InnerPositionPlan::ContiguousRanges {
        left_start,
        right_start,
        len,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InnerPositionPlan {
    Gather {
        left_positions: Vec<usize>,
        right_positions: Vec<usize>,
    },
    ContiguousRanges {
        left_start: usize,
        right_start: usize,
        len: usize,
    },
}

impl InnerPositionPlan {
    #[cfg(test)]
    fn into_positions(self) -> (Vec<usize>, Vec<usize>) {
        match self {
            Self::Gather {
                left_positions,
                right_positions,
            } => (left_positions, right_positions),
            Self::ContiguousRanges {
                left_start,
                right_start,
                len,
            } => (
                (left_start..left_start + len).collect(),
                (right_start..right_start + len).collect(),
            ),
        }
    }
}

/// Hash-free ordered merge for all-valid, strictly increasing contiguous-Utf8
/// keys. This is the string-key analogue of
/// [`ordered_unique_int64_inner_positions`]: each side is unique and already in
/// key order, so a two-cursor byte-span merge emits the exact same 1:1
/// `(left_pos, right_pos)` pairs as the hash path while skipping hash table
/// build/probe entirely. Duplicate or unsorted inputs fall back to the
/// left-major byte-span hash path, preserving pandas row order.
fn ordered_unique_utf8_inner_position_plan(
    left_key: &Column,
    right_key: &Column,
) -> Option<InnerPositionPlan> {
    if let Some(plan) = lower_hex_overlap_plan_from_certificates(left_key, right_key) {
        return Some(plan);
    }

    let (left_bytes, left_offsets) = strictly_increasing_utf8_key_spans(left_key)?;
    let (right_bytes, right_offsets) = strictly_increasing_utf8_key_spans(right_key)?;
    let left_n = left_offsets.len() - 1;
    let right_n = right_offsets.len() - 1;
    let fixed_width = ordered_unique_utf8_fixed_width(left_key, right_key);

    if left_n == 0 || right_n == 0 {
        return Some(InnerPositionPlan::Gather {
            left_positions: Vec::new(),
            right_positions: Vec::new(),
        });
    }

    let mut left_positions = Vec::<usize>::with_capacity(left_n.min(right_n));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());

    let first_left = utf8_span(left_bytes, left_offsets, 0);
    let last_left = utf8_span(left_bytes, left_offsets, left_n - 1);
    let first_right = utf8_span(right_bytes, right_offsets, 0);
    let last_right = utf8_span(right_bytes, right_offsets, right_n - 1);
    if last_left < first_right || last_right < first_left {
        return Some(InnerPositionPlan::Gather {
            left_positions,
            right_positions,
        });
    }

    let mut left_idx = utf8_span_lower_bound(left_bytes, left_offsets, first_right);
    let mut right_idx = if left_idx < left_n {
        utf8_span_lower_bound(
            right_bytes,
            right_offsets,
            utf8_span(left_bytes, left_offsets, left_idx),
        )
    } else {
        right_n
    };
    let mut fixed_width_bulk_attempted = false;

    while left_idx < left_n && right_idx < right_n {
        let left_span = utf8_span(left_bytes, left_offsets, left_idx);
        let right_span = utf8_span(right_bytes, right_offsets, right_idx);

        match left_span.cmp(right_span) {
            Ordering::Equal => {
                if let Some(width) = fixed_width
                    && !fixed_width_bulk_attempted
                {
                    fixed_width_bulk_attempted = true;
                    // This branch is reached only after the current left/right
                    // key spans compare equal. Matching lower-hex shapes then
                    // prove the remaining shifted windows without a full
                    // byte-window memcmp.
                    let lower_hex_sequences = match (
                        left_key.as_lower_hex_sequence_utf8_contiguous(),
                        right_key.as_lower_hex_sequence_utf8_contiguous(),
                    ) {
                        (Some((_, _, left_cert)), Some((_, _, right_cert))) => {
                            Some((left_cert, right_cert))
                        }
                        _ => None,
                    };
                    if let Some((left_cert, right_cert)) = lower_hex_sequences
                        && let Some(run_len) = ordered_utf8_lower_hex_overlap_len(
                            left_cert, right_cert, left_idx, left_n, right_idx, right_n,
                        )
                        && run_len > 1
                    {
                        if left_positions.is_empty() {
                            return Some(InnerPositionPlan::ContiguousRanges {
                                left_start: left_idx,
                                right_start: right_idx,
                                len: run_len,
                            });
                        }
                        left_positions.extend(left_idx..left_idx + run_len);
                        right_positions.extend(right_idx..right_idx + run_len);
                        left_idx += run_len;
                        right_idx += run_len;
                        continue;
                    }
                    let run_len = left_n.saturating_sub(left_idx).min(right_n - right_idx);
                    if run_len > 1
                        && let Some(byte_len) = run_len.checked_mul(width)
                    {
                        let left_start = left_offsets[left_idx];
                        let right_start = right_offsets[right_idx];
                        let left_end = left_start + byte_len;
                        let right_end = right_start + byte_len;
                        if left_end <= left_bytes.len()
                            && right_end <= right_bytes.len()
                            && left_bytes[left_start..left_end]
                                == right_bytes[right_start..right_end]
                        {
                            if left_positions.is_empty() {
                                return Some(InnerPositionPlan::ContiguousRanges {
                                    left_start: left_idx,
                                    right_start: right_idx,
                                    len: run_len,
                                });
                            }
                            left_positions.extend(left_idx..left_idx + run_len);
                            right_positions.extend(right_idx..right_idx + run_len);
                            left_idx += run_len;
                            right_idx += run_len;
                            continue;
                        }
                    }
                }
                left_positions.push(left_idx);
                right_positions.push(right_idx);
                left_idx += 1;
                right_idx += 1;
            }
            Ordering::Less => left_idx += 1,
            Ordering::Greater => right_idx += 1,
        }
    }

    Some(InnerPositionPlan::Gather {
        left_positions,
        right_positions,
    })
}

#[cfg(test)]
fn ordered_unique_utf8_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    ordered_unique_utf8_inner_position_plan(left_key, right_key)
        .map(InnerPositionPlan::into_positions)
}

/// Strictly-increasing check over a column's contiguous `&[i64]` backing,
/// returning the raw slice. The typed analogue of
/// `strictly_increasing_int64_key_values` that skips the `Vec<Scalar>`
/// materialization (32 B/elem) — `as_i64_slice` is `Some` only for an
/// all-valid contiguous Int64 column, the same gate as the Scalar version
/// (dtype Int64 + `validity().all()` + every value `Scalar::Int64`).
fn strictly_increasing_i64_slice(column: &Column) -> Option<&[i64]> {
    let data = column.as_i64_slice()?;
    if data.windows(2).any(|pair| pair[1] <= pair[0]) {
        return None;
    }
    Some(data)
}

/// Find the single matching window of two strictly increasing key slices.
/// A different key anywhere inside the candidate window requires the general
/// merge walk. Disjoint slices have a zero-length window at their boundary.
fn aligned_key_window(left: &[i64], right: &[i64]) -> Option<(usize, usize, usize)> {
    let (left_start, right_start) = match (left.first(), right.first()) {
        (Some(l), Some(r)) if l < r => (left.partition_point(|key| key < r), 0),
        (Some(l), Some(r)) if l > r => (0, right.partition_point(|key| key < l)),
        _ => (0, 0),
    };
    let len = (left.len() - left_start).min(right.len() - right_start);
    (left[left_start..left_start + len] == right[right_start..right_start + len]).then_some((
        left_start,
        right_start,
        len,
    ))
}

/// A contiguous run of source positions with missing rows on either side.
fn padded_position_run(
    output_len: usize,
    leading_gaps: usize,
    source_start: usize,
    len: usize,
) -> Vec<Option<usize>> {
    let mut positions = Vec::with_capacity(output_len);
    positions.resize(leading_gaps, None);
    positions.extend((source_start..source_start + len).map(Some));
    positions.resize(output_len, None);
    positions
}

fn ordered_unique_int64_left_match_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<Vec<Option<usize>>> {
    // Typed fast path: both keys carry a contiguous Int64 backing, so run the
    // ordered two-pointer match over raw `&[i64]` (8 B/elem, cache-friendly)
    // instead of materializing two `Vec<Scalar>` (32 B/elem — ~32 MB per side
    // at 1M rows, the tax that left-join paid but the typed inner path did
    // not). Bit-identical: same strictly-increasing gate and the same
    // monotone walk producing the same `right_idx` per left row.
    if let (Some(left_values), Some(right_values)) = (
        strictly_increasing_i64_slice(left_key),
        strictly_increasing_i64_slice(right_key),
    ) {
        if let Some((left_start, right_start, len)) = aligned_key_window(left_values, right_values)
        {
            return Some(padded_position_run(
                left_values.len(),
                left_start,
                right_start,
                len,
            ));
        }
        let mut right_positions = Vec::<Option<usize>>::with_capacity(left_values.len());
        let mut right_idx = 0usize;
        for &left_value in left_values {
            while right_idx < right_values.len() && right_values[right_idx] < left_value {
                right_idx += 1;
            }
            let matched = match right_values.get(right_idx) {
                Some(&right_value) if right_value == left_value => Some(right_idx),
                _ => None,
            };
            right_positions.push(matched);
        }
        return Some(right_positions);
    }

    let left_values = strictly_increasing_int64_key_values(left_key)?;
    let right_values = strictly_increasing_int64_key_values(right_key)?;

    let mut right_positions = Vec::<Option<usize>>::with_capacity(left_values.len());
    let mut right_idx = 0usize;

    for left_value in left_values {
        let Scalar::Int64(left_value) = left_value else {
            return None;
        };
        while let Some(Scalar::Int64(right_value)) = right_values.get(right_idx)
            && right_value < left_value
        {
            right_idx += 1;
        }

        let matched = match right_values.get(right_idx) {
            Some(Scalar::Int64(right_value)) if right_value == left_value => Some(right_idx),
            Some(Scalar::Int64(_)) | None => None,
            Some(_) => return None,
        };
        right_positions.push(matched);
    }

    Some(right_positions)
}

fn ordered_unique_int64_right_match_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<Vec<Option<usize>>> {
    // Typed fast path (mirror of ordered_unique_int64_left_match_positions):
    // walk over raw &[i64] when both keys carry a contiguous Int64 backing,
    // skipping the Vec<Scalar> materialization (32 B/elem, ~64 MB per merge at
    // 1M rows). Bit-identical: same strictly-increasing gate and the same
    // monotone walk producing the same left_idx per right row.
    if let (Some(left_values), Some(right_values)) = (
        strictly_increasing_i64_slice(left_key),
        strictly_increasing_i64_slice(right_key),
    ) {
        if let Some((left_start, right_start, len)) = aligned_key_window(left_values, right_values)
        {
            return Some(padded_position_run(
                right_values.len(),
                right_start,
                left_start,
                len,
            ));
        }
        let mut left_positions = Vec::<Option<usize>>::with_capacity(right_values.len());
        let mut left_idx = 0usize;
        for &right_value in right_values {
            while left_idx < left_values.len() && left_values[left_idx] < right_value {
                left_idx += 1;
            }
            let matched = match left_values.get(left_idx) {
                Some(&left_value) if left_value == right_value => Some(left_idx),
                _ => None,
            };
            left_positions.push(matched);
        }
        return Some(left_positions);
    }

    let left_values = strictly_increasing_int64_key_values(left_key)?;
    let right_values = strictly_increasing_int64_key_values(right_key)?;

    let mut left_positions = Vec::<Option<usize>>::with_capacity(right_values.len());
    let mut left_idx = 0usize;

    for right_value in right_values {
        let Scalar::Int64(right_value) = right_value else {
            return None;
        };
        while let Some(Scalar::Int64(left_value)) = left_values.get(left_idx)
            && left_value < right_value
        {
            left_idx += 1;
        }

        let matched = match left_values.get(left_idx) {
            Some(Scalar::Int64(left_value)) if left_value == right_value => Some(left_idx),
            Some(Scalar::Int64(_)) | None => None,
            Some(_) => return None,
        };
        left_positions.push(matched);
    }

    Some(left_positions)
}

type OptionalJoinPositions = (Vec<Option<usize>>, Vec<Option<usize>>);

/// Direct-address unique-key fast path for a bounded-span Int64 left/inner
/// join. When the right keys are *unique* within their value span, the
/// counting-sort CSR (count + prefix-sum + scatter + per-bucket emit, over
/// several span-sized `usize` arrays) collapses to a single fill pass over one
/// compact `u32` table (`pos+1`, `0` == empty) plus a single probe pass — ~14x
/// faster at 1M (and faster than open-addressing hashing, no hash/probe).
///
/// Returns `None` (caller falls back to the CSR path) when: a key column is not
/// a contiguous `&[i64]`, the right side is empty, the span exceeds the dense
/// gate, the row count would overflow `u32`, or a *duplicate* right key is seen
/// (then the CSR path's per-bucket emission is required). For unique right keys
/// the emitted `(Some(left_pos), match)` pairs are byte-identical to the CSR
/// path: one row per left key in left order, matching the single right position
/// in its bucket (or `None` when absent / out of span).
fn dense_int64_unique_right_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left_values = left_key.as_i64_slice()?;
    let right_values = right_key.as_i64_slice()?;
    if right_values.is_empty() || left_values.len() > u32::MAX as usize {
        return None;
    }

    let mut min_key = i64::MAX;
    let mut max_key = i64::MIN;
    for &key in right_values {
        min_key = min_key.min(key);
        max_key = max_key.max(key);
    }

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;
    let span_i128 = i128::try_from(span).ok()?;

    // Fill the direct-address table; a non-empty slot means a duplicate right
    // key, so bail to the CSR path (which handles many-to-many emission).
    let mut table = vec![0u32; span];
    for (pos, &key) in right_values.iter().enumerate() {
        let bucket = usize::try_from(i128::from(key) - i128::from(min_key)).ok()?;
        if table[bucket] != 0 {
            return None;
        }
        table[bucket] = (pos as u32).checked_add(1)?;
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(left_values.len());
    let mut right_positions = Vec::<Option<usize>>::with_capacity(left_values.len());
    for (left_pos, &key) in left_values.iter().enumerate() {
        let offset = i128::from(key) - i128::from(min_key);
        let matched = if (0..span_i128).contains(&offset) {
            match table[offset as usize] {
                0 => None,
                slot => Some(slot as usize - 1),
            }
        } else {
            None
        };
        left_positions.push(Some(left_pos));
        right_positions.push(matched);
    }

    Some((left_positions, right_positions))
}

fn dense_int64_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    if let Some(direct) = dense_int64_unique_right_left_positions(left_key, right_key) {
        return Some(direct);
    }
    let left_values = all_valid_int64_key_values(left_key)?;
    let right_values = all_valid_int64_key_values(right_key)?;

    if right_values.is_empty() {
        let left_positions = (0..left_values.len()).map(Some).collect::<Vec<_>>();
        let right_positions = vec![None; left_values.len()];
        return Some((left_positions, right_positions));
    }

    let mut min_key = i64::MAX;
    let mut max_key = i64::MIN;
    for value in right_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        min_key = min_key.min(*key);
        max_key = max_key.max(*key);
    }

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;
    let span_i128 = i128::try_from(span).ok()?;

    let mut right_counts = vec![0usize; span];
    for value in right_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let bucket = usize::try_from(i128::from(*key) - i128::from(min_key)).ok()?;
        right_counts[bucket] = right_counts[bucket].checked_add(1)?;
    }

    let mut right_offsets = Vec::<usize>::with_capacity(span + 1);
    right_offsets.push(0);
    let mut running = 0usize;
    for count in &right_counts {
        running = running.checked_add(*count)?;
        right_offsets.push(running);
    }

    let mut write_offsets = right_offsets[..span].to_vec();
    let mut right_positions_by_bucket = vec![0usize; right_values.len()];
    for (pos, value) in right_values.iter().enumerate() {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let bucket = usize::try_from(i128::from(*key) - i128::from(min_key)).ok()?;
        let write_idx = write_offsets[bucket];
        right_positions_by_bucket[write_idx] = pos;
        write_offsets[bucket] = write_offsets[bucket].checked_add(1)?;
    }

    let mut output_len = 0usize;
    for value in left_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let offset = i128::from(*key) - i128::from(min_key);
        let bucket_rows = if (0..span_i128).contains(&offset) {
            let bucket = usize::try_from(offset).ok()?;
            right_counts[bucket].max(1)
        } else {
            1
        };
        output_len = output_len.checked_add(bucket_rows)?;
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(output_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(output_len);
    for (left_pos, value) in left_values.iter().enumerate() {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let offset = i128::from(*key) - i128::from(min_key);
        if (0..span_i128).contains(&offset) {
            let bucket = usize::try_from(offset).ok()?;
            let start = right_offsets[bucket];
            let end = right_offsets[bucket + 1];
            if start != end {
                for &right_pos in &right_positions_by_bucket[start..end] {
                    left_positions.push(Some(left_pos));
                    right_positions.push(Some(right_pos));
                }
                continue;
            }
        }
        left_positions.push(Some(left_pos));
        right_positions.push(None);
    }

    Some((left_positions, right_positions))
}

/// Direct-address unique-key fast path for a bounded-span Int64 right join —
/// the mirror of [`dense_int64_unique_right_left_positions`]. When the *left*
/// (build-side) keys are unique within their span, a single fill + single probe
/// over one compact `u32` table replaces the CSR. Keeps every right row; bails
/// (caller falls back to the CSR path) on a duplicate left key, non-contiguous
/// backing, empty left, oversized span, or `u32` row overflow.
fn dense_int64_unique_left_right_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left_values = left_key.as_i64_slice()?;
    let right_values = right_key.as_i64_slice()?;
    if left_values.is_empty() || left_values.len() > u32::MAX as usize {
        return None;
    }

    let mut min_key = i64::MAX;
    let mut max_key = i64::MIN;
    for &key in left_values {
        min_key = min_key.min(key);
        max_key = max_key.max(key);
    }

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;
    let span_i128 = i128::try_from(span).ok()?;

    let mut table = vec![0u32; span];
    for (pos, &key) in left_values.iter().enumerate() {
        let bucket = usize::try_from(i128::from(key) - i128::from(min_key)).ok()?;
        if table[bucket] != 0 {
            return None;
        }
        table[bucket] = (pos as u32).checked_add(1)?;
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(right_values.len());
    let mut right_positions = Vec::<Option<usize>>::with_capacity(right_values.len());
    for (right_pos, &key) in right_values.iter().enumerate() {
        let offset = i128::from(key) - i128::from(min_key);
        let matched = if (0..span_i128).contains(&offset) {
            match table[offset as usize] {
                0 => None,
                slot => Some(slot as usize - 1),
            }
        } else {
            None
        };
        left_positions.push(matched);
        right_positions.push(Some(right_pos));
    }

    Some((left_positions, right_positions))
}

fn dense_int64_right_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    if let Some(direct) = dense_int64_unique_left_right_positions(left_key, right_key) {
        return Some(direct);
    }
    let left_values = all_valid_int64_key_values(left_key)?;
    let right_values = all_valid_int64_key_values(right_key)?;

    if left_values.is_empty() {
        let left_positions = vec![None; right_values.len()];
        let right_positions = (0..right_values.len()).map(Some).collect::<Vec<_>>();
        return Some((left_positions, right_positions));
    }

    let mut min_key = i64::MAX;
    let mut max_key = i64::MIN;
    for value in left_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        min_key = min_key.min(*key);
        max_key = max_key.max(*key);
    }

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;
    let span_i128 = i128::try_from(span).ok()?;

    let mut left_counts = vec![0usize; span];
    for value in left_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let bucket = usize::try_from(i128::from(*key) - i128::from(min_key)).ok()?;
        left_counts[bucket] = left_counts[bucket].checked_add(1)?;
    }

    let mut left_offsets = Vec::<usize>::with_capacity(span + 1);
    left_offsets.push(0);
    let mut running = 0usize;
    for count in &left_counts {
        running = running.checked_add(*count)?;
        left_offsets.push(running);
    }

    let mut write_offsets = left_offsets[..span].to_vec();
    let mut left_positions_by_bucket = vec![0usize; left_values.len()];
    for (pos, value) in left_values.iter().enumerate() {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let bucket = usize::try_from(i128::from(*key) - i128::from(min_key)).ok()?;
        let write_idx = write_offsets[bucket];
        left_positions_by_bucket[write_idx] = pos;
        write_offsets[bucket] = write_offsets[bucket].checked_add(1)?;
    }

    let mut output_len = 0usize;
    for value in right_values {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let offset = i128::from(*key) - i128::from(min_key);
        let bucket_rows = if (0..span_i128).contains(&offset) {
            let bucket = usize::try_from(offset).ok()?;
            left_counts[bucket].max(1)
        } else {
            1
        };
        output_len = output_len.checked_add(bucket_rows)?;
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(output_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(output_len);
    for (right_pos, value) in right_values.iter().enumerate() {
        let Scalar::Int64(key) = value else {
            return None;
        };
        let offset = i128::from(*key) - i128::from(min_key);
        if (0..span_i128).contains(&offset) {
            let bucket = usize::try_from(offset).ok()?;
            let start = left_offsets[bucket];
            let end = left_offsets[bucket + 1];
            if start != end {
                for &left_pos in &left_positions_by_bucket[start..end] {
                    left_positions.push(Some(left_pos));
                    right_positions.push(Some(right_pos));
                }
                continue;
            }
        }
        left_positions.push(None);
        right_positions.push(Some(right_pos));
    }

    Some((left_positions, right_positions))
}

/// Direct-address unique-key fast path for a bounded-span Int64 full-outer join.
/// When BOTH key sides are unique within the joint span, two compact `u32`
/// tables (`pos+1`, `0` == empty) plus a single ascending scan over `0..span`
/// replace the CSR's `Vec<Vec<usize>>` (one heap `Vec` per bucket — `span`
/// allocations) and the `Vec<Scalar>` materialization. Bails (caller falls back
/// to the bucket-list CSR) on a duplicate key on either side, non-contiguous
/// backing, oversized span, or `u32` row overflow.
///
/// Bit-identical for unique keys: the CSR emits one row per bucket in ascending
/// key (bucket) order — matched `(Some,Some)`, left-only `(Some,None)`,
/// right-only `(None,Some)` — which is exactly the per-bucket scan here.
fn dense_int64_unique_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left_values = left_key.as_i64_slice()?;
    let right_values = right_key.as_i64_slice()?;
    if left_values.len() > u32::MAX as usize || right_values.len() > u32::MAX as usize {
        return None;
    }

    let mut min_key = i64::MAX;
    let mut max_key = i64::MIN;
    let mut any = false;
    for &key in left_values.iter().chain(right_values.iter()) {
        min_key = min_key.min(key);
        max_key = max_key.max(key);
        any = true;
    }
    if !any {
        return Some((Vec::new(), Vec::new()));
    }

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;

    let mut left_table = vec![0u32; span];
    let mut right_table = vec![0u32; span];
    for (pos, &key) in left_values.iter().enumerate() {
        let bucket = usize::try_from(i128::from(key) - i128::from(min_key)).ok()?;
        if left_table[bucket] != 0 {
            return None;
        }
        left_table[bucket] = (pos as u32).checked_add(1)?;
    }
    for (pos, &key) in right_values.iter().enumerate() {
        let bucket = usize::try_from(i128::from(key) - i128::from(min_key)).ok()?;
        if right_table[bucket] != 0 {
            return None;
        }
        right_table[bucket] = (pos as u32).checked_add(1)?;
    }

    let mut left_positions = Vec::<Option<usize>>::new();
    let mut right_positions = Vec::<Option<usize>>::new();
    for bucket in 0..span {
        match (left_table[bucket], right_table[bucket]) {
            (0, 0) => {}
            (l, 0) => {
                left_positions.push(Some(l as usize - 1));
                right_positions.push(None);
            }
            (0, r) => {
                left_positions.push(None);
                right_positions.push(Some(r as usize - 1));
            }
            (l, r) => {
                left_positions.push(Some(l as usize - 1));
                right_positions.push(Some(r as usize - 1));
            }
        }
    }

    Some((left_positions, right_positions))
}

fn dense_int64_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    if let Some(direct) = dense_int64_unique_outer_positions(left_key, right_key) {
        return Some(direct);
    }
    let left_values = int64_key_values(left_key)?;
    let right_values = int64_key_values(right_key)?;

    let fold_span = |(lo, hi): (i64, i64), &key: &i64| (lo.min(key), hi.max(key));
    let (min_key, max_key) = left_values
        .iter()
        .chain(right_values.iter())
        .fold((i64::MAX, i64::MIN), fold_span);
    if min_key > max_key {
        return Some((Vec::new(), Vec::new()));
    }
    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))?
        .checked_add(1)?;
    let row_count = left_values.len().saturating_add(right_values.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return None;
    }
    let span = usize::try_from(span).ok()?;
    let bucket_of = |key: i64| (i128::from(key) - i128::from(min_key)) as usize;

    // Each side's rows grouped by key in one counting pass - a bucket's
    // start in `starts`, its rows in position order in `rows` - where a Vec
    // a key was allocated, two per possible key, over the keys made Scalars
    // (an outer merge of 50k rows 0.75x pandas; br-frankenpandas-e186m).
    // The pairs come out exactly as before: keys ascending, a key's left
    // rows in order, each with its right rows in order.
    let grouped = |values: &[i64]| {
        let mut starts = vec![0_usize; span + 1];
        for &key in values {
            starts[bucket_of(key) + 1] += 1;
        }
        for bucket in 0..span {
            starts[bucket + 1] += starts[bucket];
        }
        let mut cursor = starts.clone();
        let mut rows = vec![0_usize; values.len()];
        for (pos, &key) in values.iter().enumerate() {
            let slot = &mut cursor[bucket_of(key)];
            rows[*slot] = pos;
            *slot += 1;
        }
        (starts, rows)
    };
    let (left_starts, left_rows) = grouped(&left_values);
    let (right_starts, right_rows) = grouped(&right_values);

    let mut output_len = 0usize;
    for at in 0..span {
        let (lefts, rights) = (
            left_starts[at + 1] - left_starts[at],
            right_starts[at + 1] - right_starts[at],
        );
        let bucket_rows = match (lefts, rights) {
            (0, rights) => rights,
            (lefts, 0) => lefts,
            (lefts, rights) => lefts.checked_mul(rights)?,
        };
        output_len = output_len.checked_add(bucket_rows)?;
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(output_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(output_len);
    for at in 0..span {
        let lefts = &left_rows[left_starts[at]..left_starts[at + 1]];
        let rights = &right_rows[right_starts[at]..right_starts[at + 1]];
        match (lefts.is_empty(), rights.is_empty()) {
            (false, false) => {
                for &left_pos in lefts {
                    for &right_pos in rights {
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(right_pos));
                    }
                }
            }
            (false, true) => {
                for &left_pos in lefts {
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }
            (true, false) => {
                for &right_pos in rights {
                    left_positions.push(None);
                    right_positions.push(Some(right_pos));
                }
            }
            (true, true) => {}
        }
    }

    Some((left_positions, right_positions))
}

/// An all-valid int64 key column's values: its typed buffer, or its Scalar
/// view's ints ([`all_valid_int64_key_values`]).
fn int64_key_values(column: &Column) -> Option<std::borrow::Cow<'_, [i64]>> {
    if column.dtype() != DType::Int64 {
        return None;
    }
    if let Some(values) = column.as_i64_slice() {
        return Some(std::borrow::Cow::Borrowed(values));
    }
    let values = all_valid_int64_key_values(column)?;
    values
        .iter()
        .map(|value| match value {
            Scalar::Int64(key) => Some(*key),
            _ => None,
        })
        .collect::<Option<Vec<i64>>>()
        .map(std::borrow::Cow::Owned)
}

fn ordered_unique_int64_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    // Typed fast path (see ordered_unique_int64_left_match_positions): merge the
    // ordered union over raw &[i64] when both keys carry a contiguous Int64
    // backing, skipping the Vec<Scalar> materialization (32 B/elem, ~64 MB per
    // merge at 1M rows). Bit-identical: same strictly-increasing gate and the
    // same three-way merge emitting the same (Option,Option) position pairs and
    // the same drain order.
    if let (Some(left_values), Some(right_values)) = (
        strictly_increasing_i64_slice(left_key),
        strictly_increasing_i64_slice(right_key),
    ) {
        if let Some((left_start, right_start, matched)) =
            aligned_key_window(left_values, right_values)
        {
            let output_len = (left_values.len() - matched) + right_values.len();
            return Some((
                padded_position_run(output_len, right_start, 0, left_values.len()),
                padded_position_run(output_len, left_start, 0, right_values.len()),
            ));
        }
        let cap = left_values.len().saturating_add(right_values.len());
        // Branch-free steps: each side taken where its key is the smaller
        // (both when equal) and advanced by that flag - the three-way match
        // mispredicted on interleaved keys (two stepped 200k indexes' outer
        // merge 57% of 6.7 ms, 0.47x pandas; br-frankenpandas-m3z4g). The
        // steps counted first, then each side's positions collected over
        // that many steps, written in place: a push a row spilled both
        // vectors' lengths.
        let (mut left_idx, mut right_idx) = (0usize, 0usize);
        let mut steps = 0_usize;
        while left_idx < left_values.len() && right_idx < right_values.len() {
            let (left_value, right_value) = (left_values[left_idx], right_values[right_idx]);
            left_idx += usize::from(left_value <= right_value);
            right_idx += usize::from(right_value <= left_value);
            steps += 1;
        }
        let side = |left_side: bool| {
            let mut positions = Vec::<Option<usize>>::with_capacity(cap);
            let (mut left_at, mut right_at) = (0usize, 0usize);
            positions.extend((0..steps).map(|_| {
                let (left_value, right_value) = (left_values[left_at], right_values[right_at]);
                let take_left = left_value <= right_value;
                let take_right = right_value <= left_value;
                let taken = if left_side {
                    take_left.then_some(left_at)
                } else {
                    take_right.then_some(right_at)
                };
                left_at += usize::from(take_left);
                right_at += usize::from(take_right);
                taken
            }));
            positions
        };
        let mut left_positions = side(true);
        let mut right_positions = side(false);
        // The tails (one of them empty) in bulk: a push a row spilled both
        // lengths, and an outer join of two disjoint indexes is all tail
        // (br-frankenpandas-m3z4g).
        let left_rest = left_values.len() - left_idx;
        left_positions.extend((left_idx..left_values.len()).map(Some));
        right_positions.extend(std::iter::repeat_n(None, left_rest));
        let right_rest = right_values.len() - right_idx;
        left_positions.extend(std::iter::repeat_n(None, right_rest));
        right_positions.extend((right_idx..right_values.len()).map(Some));
        return Some((left_positions, right_positions));
    }

    let left_values = strictly_increasing_int64_key_values(left_key)?;
    let right_values = strictly_increasing_int64_key_values(right_key)?;

    let mut left_positions =
        Vec::<Option<usize>>::with_capacity(left_values.len().saturating_add(right_values.len()));
    let mut right_positions = Vec::<Option<usize>>::with_capacity(left_positions.capacity());
    let mut left_idx = 0usize;
    let mut right_idx = 0usize;

    while left_idx < left_values.len() && right_idx < right_values.len() {
        let left_value = match &left_values[left_idx] {
            Scalar::Int64(value) => *value,
            _ => return None,
        };
        let right_value = match &right_values[right_idx] {
            Scalar::Int64(value) => *value,
            _ => return None,
        };

        match left_value.cmp(&right_value) {
            Ordering::Equal => {
                left_positions.push(Some(left_idx));
                right_positions.push(Some(right_idx));
                left_idx += 1;
                right_idx += 1;
            }
            Ordering::Less => {
                left_positions.push(Some(left_idx));
                right_positions.push(None);
                left_idx += 1;
            }
            Ordering::Greater => {
                left_positions.push(None);
                right_positions.push(Some(right_idx));
                right_idx += 1;
            }
        }
    }

    while left_idx < left_values.len() {
        left_positions.push(Some(left_idx));
        right_positions.push(None);
        left_idx += 1;
    }
    while right_idx < right_values.len() {
        left_positions.push(None);
        right_positions.push(Some(right_idx));
        right_idx += 1;
    }

    Some((left_positions, right_positions))
}

fn identity_merge_column(
    column: &Column,
    row_count: usize,
    identity_positions: &mut Option<Vec<usize>>,
) -> Column {
    if column.validity().all() {
        return column.clone();
    }

    let positions = identity_positions.get_or_insert_with(|| (0..row_count).collect());
    column.take_positions(positions)
}

fn resolve_merge_indicator_name(indicator_name: Option<&str>) -> Result<Option<String>, JoinError> {
    let Some(name) = indicator_name else {
        return Ok(None);
    };
    if name.trim().is_empty() {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            "merge indicator column name must be non-empty".to_owned(),
        )));
    }
    Ok(Some(name.to_owned()))
}

fn build_merge_indicator_column(
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
) -> Column {
    // pandas makes `_merge` a category with the fixed categories
    // [left_only, right_only, both] - all three, in that order, whichever rows
    // appear (br-frankenpandas-hrxn9; it was an object column) - held as each
    // row's code into them, as pandas' Categorical: a String a row made a
    // Scalar-backed categorical every reader re-scanned (the merge paid
    // 10.7 ms for it at 190k rows, `_merge == 'both'` 0.00x pandas;
    // br-frankenpandas-fl3f0).
    let codes = left_positions
        .iter()
        .zip(right_positions.iter())
        .map(|(left_pos, right_pos)| match (left_pos, right_pos) {
            (Some(_), None) => 0,
            (None, Some(_)) => 1,
            (Some(_), Some(_)) => 2,
            (None, None) => -1,
        })
        .collect::<Vec<i32>>();
    let categories = ["left_only", "right_only", "both"]
        .map(|category| fp_types::Scalar::Utf8(category.to_owned()))
        .to_vec();
    Column::from_categorical_codes(codes, fp_types::CategoricalMetadata::new(categories, false))
}

fn ensure_indicator_name_available(
    indicator_name: &str,
    left_col_names: &HashSet<&String>,
    right_col_names: &HashSet<&String>,
    output_columns: &ColumnStore,
) -> Result<(), JoinError> {
    if left_col_names
        .iter()
        .any(|name| name.as_str() == indicator_name)
        || right_col_names
            .iter()
            .any(|name| name.as_str() == indicator_name)
        || output_columns.contains_key(indicator_name)
    {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!("merge indicator column '{indicator_name}' conflicts with an existing column"),
        )));
    }
    Ok(())
}

/// Positional gather that keeps an all-valid Int64 output column TYPED.
///
/// `Column::take_positions` already typed-fast-paths all-valid Float64 (it
/// gathers into a contiguous `Vec<f64>` behind `lazy_all_valid_float64`), but
/// for all-valid Int64 it materializes a `Vec<Scalar::Int64>` (32 B/elem). On
/// the inner-merge output build — one gather per carried column — that Scalar
/// rebuild dominates for integer payloads. Here we gather the contiguous `i64`
/// buffer directly and hand it to `from_i64_values`, which yields the same
/// lazy-typed all-valid Int64 column.
///
/// Bit-identical to `take_positions`: for an all-valid Int64 column the latter
/// produces `Scalar::Int64(slice[pos])` at every output slot with an all-valid
/// mask; `from_i64_values(gathered)` materializes exactly those scalars with the
/// same all-valid mask (no NaN coercion path for i64), and `Column` equality
/// ignores the internal data cache. `as_i64_slice` returns `Some` only for an
/// all-valid, typed-backed Int64 column, so every other dtype / any-missing
/// column falls through to the unchanged `take_positions`.
fn take_positions_typed(column: &Column, positions: &[usize]) -> Column {
    if let Some(slice) = column.as_i64_slice() {
        let mut data = Vec::with_capacity(positions.len());
        for &pos in positions {
            data.push(slice[pos]);
        }
        return Column::from_i64_values(data);
    }
    column.take_positions(positions)
}

#[derive(Clone, Copy)]
enum PositionSelection<'a> {
    Positions(&'a [usize]),
    ContiguousRange { start: usize, len: usize },
}

impl PositionSelection<'_> {
    fn len(self) -> usize {
        match self {
            Self::Positions(positions) => positions.len(),
            Self::ContiguousRange { len, .. } => len,
        }
    }
}

fn take_position_selection_typed(column: &Column, selection: PositionSelection<'_>) -> Column {
    match selection {
        PositionSelection::Positions(positions) => take_positions_typed(column, positions),
        PositionSelection::ContiguousRange { start, len } => {
            column.take_contiguous_range(start, len)
        }
    }
}

fn take_lower_hex_sequence_range(column: &Column, start: usize, len: usize) -> Option<Column> {
    let (prefix, certificate, source_len) = column.as_lower_hex_sequence_utf8()?;
    let end = start.checked_add(len)?;
    if end > source_len {
        return None;
    }
    let start_value = certificate.value_at(start)?;
    Column::from_lower_hex_sequence_utf8(prefix, start_value, len, certificate.hex_width())
}

#[derive(Clone, Copy)]
enum FusedInt64Side {
    Left,
    Right,
}

struct FusedInt64OutputColumn<'a> {
    name: String,
    side: FusedInt64Side,
    values: &'a [i64],
}

struct FusedInt64MergeOptions<'a> {
    suffixes: &'a ResolvedMergeSuffixes,
    require_all_left_keys_matched: bool,
}

#[cfg(not(test))]
const DENSE_I64_INNER_PARALLEL_MIN_VALUES: usize = 1 << 18;
#[cfg(test)]
const DENSE_I64_INNER_PARALLEL_MIN_VALUES: usize = 1;
const DENSE_I64_INNER_PARALLEL_MAX_CHUNKS: usize = 16;

fn join_parallel_thread_count() -> usize {
    static THREAD_COUNT: OnceLock<usize> = OnceLock::new();
    *THREAD_COUNT.get_or_init(|| {
        fp_columnar::cached_available_parallelism().min(DENSE_I64_INNER_PARALLEL_MAX_CHUNKS)
    })
}

struct DenseI64InnerOutputPlan<'a> {
    left_keys: &'a [i64],
    min: i64,
    max: i64,
    offsets: &'a [usize],
    positions: &'a [usize],
    output_len: usize,
}

/// One output lane of the dense i64 inner merge.
enum DenseI64LaneData {
    /// Left lane carried as per-run values plus a shared run-length descriptor
    /// — O(matched) memory, expanded lazily by column consumers
    /// (br-frankenpandas-3ad4n, br-frankenpandas-l4adm).
    RepeatRunLengths {
        values: Vec<i64>,
        run_lens: Arc<[usize]>,
    },
    /// Right lane carried as repeated slices of one bucket-order value tape —
    /// O(right + matched) memory until a consumer forces a contiguous view.
    RepeatedSlices {
        data: Vec<i64>,
        segments: Arc<[(usize, usize)]>,
    },
    /// Fully materialized contiguous values.
    Full(Vec<i64>),
}

/// Row-chunked disjoint-write fill (br-frankenpandas-6bsw3) with lazy
/// repeat-run left lanes (br-frankenpandas-3ad4n).
///
/// One probe walk records every matched left row as `(left_pos,
/// bucket_start, run_len)`. Left lanes are pure repeat runs (each left value
/// repeated `run_len` times), so when the average fanout is >= 2 they are
/// emitted as `(value, run_len)` pairs — O(matched) memory instead of
/// O(output) — and expanded only if a downstream consumer reads the values.
/// Remaining lanes (right lanes always; left lanes too on low-fanout joins
/// where a 16 B run would exceed the expanded bytes) are materialized by the
/// 6bsw3 scheme: up to [`DENSE_I64_INNER_PARALLEL_MAX_CHUNKS`] output-size-
/// balanced chunks of the matched list, each worker filling its disjoint
/// `split_at_mut` slice of every full lane (left repeat-runs via
/// `slice::fill`, right bucket ranges via `copy_from_slice` from the shared
/// muis1 value tapes).
///
/// Bit-identical: the matched list IS the left probe order; expanding a
/// `RepeatRunLengths` lane reproduces exactly the values the `Full` fill
/// writes, and chunks partition the matched list so concatenated output equals
/// the single-threaded walk byte for byte.
fn build_dense_i64_inner_output_data(
    specs: &[FusedInt64OutputColumn<'_>],
    plan: &DenseI64InnerOutputPlan<'_>,
) -> Vec<DenseI64LaneData> {
    // Single probe walk shared by every lane: matched left rows in probe
    // order as (left_pos, bucket_start, run_len).
    let mut matched: Vec<(usize, usize, usize)> = Vec::new();
    for (left_pos, &v) in plan.left_keys.iter().enumerate() {
        if v < plan.min || v > plan.max {
            continue;
        }
        let bucket = (v - plan.min) as usize;
        if bucket + 1 >= plan.offsets.len() {
            continue;
        }
        let start = plan.offsets[bucket];
        let run_len = plan.offsets[bucket + 1] - start;
        if run_len == 0 {
            continue;
        }
        matched.push((left_pos, start, run_len));
    }
    debug_assert_eq!(
        matched
            .iter()
            .map(|&(_, _, run_len)| run_len)
            .sum::<usize>(),
        plan.output_len
    );

    // A (value, run_len) pair is 16 B vs 8 B x run_len expanded: repeat runs
    // only pay when the average fanout is >= 2 (1:1 joins stay materialized).
    let use_repeat_runs = plan.output_len >= matched.len().saturating_mul(2);

    let use_repeated_slices = use_repeat_runs;
    let repeat_run_lens: Option<Arc<[usize]>> = if use_repeat_runs {
        Some(
            matched
                .iter()
                .map(|&(_, _, run_len)| run_len)
                .collect::<Vec<_>>()
                .into(),
        )
    } else {
        None
    };
    let repeated_segments: Option<Arc<[(usize, usize)]>> = if use_repeated_slices {
        Some(
            matched
                .iter()
                .map(|&(_, start, run_len)| (start, run_len))
                .collect::<Vec<_>>()
                .into(),
        )
    } else {
        None
    };

    let full_specs: Vec<usize> = specs
        .iter()
        .enumerate()
        .filter(|(_, spec)| {
            !(use_repeat_runs && matches!(spec.side, FusedInt64Side::Left))
                && !(use_repeated_slices && matches!(spec.side, FusedInt64Side::Right))
        })
        .map(|(idx, _)| idx)
        .collect();

    // Fill the full lanes first (right lanes always; left lanes on
    // low-fanout joins).
    let mut full_data: Vec<Vec<i64>> = Vec::new();
    let thread_count = join_parallel_thread_count();
    if !full_specs.is_empty()
        && plan.output_len >= DENSE_I64_INNER_PARALLEL_MIN_VALUES
        && thread_count > 1
    {
        // Replay buckets from a value tape per right-side column (one gather
        // of right values into bucket order, per br-frankenpandas-muis1),
        // shared read-only across all chunk workers.
        let tapes: Vec<Option<Vec<i64>>> = full_specs
            .iter()
            .map(|&spec_idx| match specs[spec_idx].side {
                FusedInt64Side::Left => None,
                FusedInt64Side::Right => Some(
                    plan.positions
                        .iter()
                        .map(|&right_pos| specs[spec_idx].values[right_pos])
                        .collect(),
                ),
            })
            .collect();

        // Chunk boundaries (matched_idx, out_pos), balanced by OUTPUT size
        // so a few hot buckets cannot starve the other workers.
        let target = plan.output_len.div_ceil(thread_count).max(1);
        let mut boundaries = vec![(0usize, 0usize)];
        let mut cumulative = 0usize;
        let mut next_target = target;
        for (matched_idx, &(_, _, run_len)) in matched.iter().enumerate() {
            cumulative += run_len;
            if cumulative >= next_target && matched_idx + 1 < matched.len() {
                boundaries.push((matched_idx + 1, cumulative));
                next_target = cumulative.saturating_add(target);
            }
        }
        boundaries.push((matched.len(), plan.output_len));
        let chunk_count = boundaries.len() - 1;

        // Pre-size every full lane, then hand each chunk worker its disjoint
        // slice of every lane via progressive split_at_mut.
        let mut column_bufs: Vec<Vec<i64>> = full_specs
            .iter()
            .map(|_| vec![0i64; plan.output_len])
            .collect();
        let mut bundles: Vec<Vec<&mut [i64]>> = (0..chunk_count)
            .map(|_| Vec::with_capacity(full_specs.len()))
            .collect();
        for buf in &mut column_bufs {
            let mut rest: &mut [i64] = buf.as_mut_slice();
            let mut prev = 0usize;
            for (chunk_idx, window) in boundaries.windows(2).enumerate() {
                let (chunk_slice, tail) = rest.split_at_mut(window[1].1 - prev);
                prev = window[1].1;
                rest = tail;
                bundles[chunk_idx].push(chunk_slice);
            }
        }

        let matched = &matched;
        let full_specs = &full_specs;
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(chunk_count);
            for (chunk_idx, mut bundle) in bundles.into_iter().enumerate() {
                let (matched_start, out_start) = boundaries[chunk_idx];
                let (matched_end, out_end) = boundaries[chunk_idx + 1];
                let tapes = &tapes;
                handles.push(scope.spawn(move || {
                    let mut cursor = 0usize;
                    for &(left_pos, start, run_len) in &matched[matched_start..matched_end] {
                        for (slice, (&spec_idx, tape)) in
                            bundle.iter_mut().zip(full_specs.iter().zip(tapes.iter()))
                        {
                            match specs[spec_idx].side {
                                FusedInt64Side::Left => {
                                    slice[cursor..cursor + run_len]
                                        .fill(specs[spec_idx].values[left_pos]);
                                }
                                FusedInt64Side::Right => {
                                    slice[cursor..cursor + run_len].copy_from_slice(
                                        &tape.as_ref().expect("right spec must have a bucket tape")
                                            [start..start + run_len],
                                    );
                                }
                            }
                        }
                        cursor += run_len;
                    }
                    debug_assert_eq!(cursor, out_end - out_start);
                }));
            }
            for handle in handles {
                handle
                    .join()
                    .expect("dense i64 output worker must not panic");
            }
        });
        full_data = column_bufs;
    } else if !full_specs.is_empty() {
        full_data = full_specs
            .iter()
            .map(|_| Vec::<i64>::with_capacity(plan.output_len))
            .collect();
        for &(left_pos, start, run_len) in &matched {
            for (out, &spec_idx) in full_data.iter_mut().zip(full_specs.iter()) {
                match specs[spec_idx].side {
                    FusedInt64Side::Left => {
                        out.resize(out.len() + run_len, specs[spec_idx].values[left_pos]);
                    }
                    FusedInt64Side::Right => {
                        for &right_pos in &plan.positions[start..start + run_len] {
                            out.push(specs[spec_idx].values[right_pos]);
                        }
                    }
                }
            }
        }
        debug_assert!(full_data.iter().all(|data| data.len() == plan.output_len));
    }

    // Assemble lanes in spec order: repeat runs for the lazy left lanes,
    // filled buffers for everything else.
    let mut full_iter = full_data.into_iter();
    specs
        .iter()
        .map(|spec| {
            if use_repeat_runs && matches!(spec.side, FusedInt64Side::Left) {
                DenseI64LaneData::RepeatRunLengths {
                    values: matched
                        .iter()
                        .map(|&(left_pos, _, _)| spec.values[left_pos])
                        .collect(),
                    run_lens: Arc::clone(
                        repeat_run_lens
                            .as_ref()
                            .expect("repeat run lengths must exist"),
                    ),
                }
            } else if use_repeated_slices && matches!(spec.side, FusedInt64Side::Right) {
                DenseI64LaneData::RepeatedSlices {
                    data: plan
                        .positions
                        .iter()
                        .map(|&right_pos| spec.values[right_pos])
                        .collect(),
                    segments: Arc::clone(
                        repeated_segments
                            .as_ref()
                            .expect("repeated slice segments must exist"),
                    ),
                }
            } else {
                DenseI64LaneData::Full(
                    full_iter
                        .next()
                        .expect("full lane buffer must exist for every non-run spec"),
                )
            }
        })
        .collect()
}

/// Which typed lane an output column of the dense inner merge uses, recorded in
/// column-encounter order so the i64 (lazy) and f64 (materialized) builds can be
/// re-interleaved into the original column order (br-frankenpandas-jzrem).
enum DenseInnerSpecKind {
    I64,
    F64,
}

/// One Float64 output lane of the dense inner merge (br-frankenpandas-jzrem).
struct FusedF64OutputColumn<'a> {
    name: String,
    side: FusedInt64Side,
    values: &'a [f64],
}

/// The matched-left-row list `(left_pos, bucket_start, run_len)` in probe order
/// — identical to the walk inside [`build_dense_i64_inner_output_data`], so the
/// Float64 lanes materialize in the exact same row order as the i64 lanes and
/// the flat `take_positions` path.
fn dense_inner_matched_runs(plan: &DenseI64InnerOutputPlan<'_>) -> Vec<(usize, usize, usize)> {
    let mut matched = Vec::new();
    for (left_pos, &v) in plan.left_keys.iter().enumerate() {
        if v < plan.min || v > plan.max {
            continue;
        }
        let bucket = (v - plan.min) as usize;
        if bucket + 1 >= plan.offsets.len() {
            continue;
        }
        let start = plan.offsets[bucket];
        let run_len = plan.offsets[bucket + 1] - start;
        if run_len == 0 {
            continue;
        }
        matched.push((left_pos, start, run_len));
    }
    matched
}

/// Build one Float64 inner-merge output column as a LAZY representation
/// (br-frankenpandas-jzrem) — O(matched + right_len), never the O(output_len)
/// materialization:
///   * a Left column becomes a repeat-values lane: one value per matched run
///     (`values[left_pos]`) over the shared `run_lens` descriptor;
///   * a Right column becomes a repeated-slices lane over the bucket-ordered
///     value tape (`values` gathered by `positions`, one scattered pass) with
///     the shared `segments` descriptor.
///
/// Both materialize, only when a consumer reads them, to exactly the values
/// `take_position_selection_typed` would produce on the flat `(left_positions,
/// right_positions)` vectors — same values, same row order (matched-run probe
/// order == flat position order). Mirrors the i64 lazy lanes the all-Int64 path
/// already emits, so a join whose output is only sized (not consumed) stays
/// near-free instead of writing the whole fanned-out column.
fn build_dense_inner_f64_column(
    side: FusedInt64Side,
    values: &[f64],
    matched: &[(usize, usize, usize)],
    positions: &[usize],
    run_lens: &Arc<[usize]>,
    segments: &Arc<[(usize, usize)]>,
    output_len: usize,
) -> Column {
    match side {
        FusedInt64Side::Left => {
            let run_values: Vec<f64> = matched
                .iter()
                .map(|&(left_pos, _, _)| values[left_pos])
                .collect();
            Column::from_f64_repeat_values_run_lengths(run_values, Arc::clone(run_lens))
        }
        FusedInt64Side::Right => {
            let tape: Vec<f64> = positions.iter().map(|&p| values[p]).collect();
            Column::from_f64_repeated_slices_shared(tape, Arc::clone(segments), output_len)
        }
    }
}

/// Build every Float64 inner-merge output column, one worker per column when the
/// pool is worth it (the fu8f5 column-parallel pattern). Returns `(name, column)`
/// pairs in `specs` order. `run_lens`/`segments` are the shared lazy-lane
/// descriptors derived from the matched-run list (one per matched run).
fn build_dense_inner_f64_columns(
    specs: Vec<FusedF64OutputColumn<'_>>,
    matched: &[(usize, usize, usize)],
    positions: &[usize],
    output_len: usize,
) -> Vec<(String, Column)> {
    if specs.is_empty() {
        return Vec::new();
    }
    let run_lens: Arc<[usize]> = matched.iter().map(|&(_, _, run_len)| run_len).collect();
    let segments: Arc<[(usize, usize)]> = matched
        .iter()
        .map(|&(_, bucket_start, run_len)| (bucket_start, run_len))
        .collect();

    let worker_count = join_parallel_thread_count().min(specs.len());
    if worker_count < 2 {
        return specs
            .into_iter()
            .map(|s| {
                (
                    s.name,
                    build_dense_inner_f64_column(
                        s.side, s.values, matched, positions, &run_lens, &segments, output_len,
                    ),
                )
            })
            .collect();
    }

    let next = std::sync::atomic::AtomicUsize::new(0);
    let specs_ref = &specs;
    let run_lens_ref = &run_lens;
    let segments_ref = &segments;
    let built_by_worker = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next = &next;
            handles.push(scope.spawn(move || {
                let mut local: Vec<(usize, Column)> = Vec::new();
                loop {
                    let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= specs_ref.len() {
                        break;
                    }
                    let s = &specs_ref[idx];
                    local.push((
                        idx,
                        build_dense_inner_f64_column(
                            s.side,
                            s.values,
                            matched,
                            positions,
                            run_lens_ref,
                            segments_ref,
                            output_len,
                        ),
                    ));
                }
                local
            }));
        }
        let mut all: Vec<(usize, Column)> = Vec::new();
        for handle in handles {
            all.extend(
                handle
                    .join()
                    .expect("f64 inner-merge column worker panicked"),
            );
        }
        all
    });

    let mut built: Vec<Option<Column>> = (0..specs.len()).map(|_| None).collect();
    for (idx, column) in built_by_worker {
        built[idx] = Some(column);
    }
    specs
        .into_iter()
        .zip(built)
        .map(|(s, column)| {
            (
                s.name,
                column.expect("every f64 column index is built once"),
            )
        })
        .collect()
}

fn build_single_key_dense_i64_inner_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    options: FusedInt64MergeOptions<'_>,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    // Collect output specs in column-encounter order, accepting BOTH typed
    // all-valid Int64 and typed all-valid Float64 columns (br-frankenpandas-jzrem).
    // Int64 columns keep the lazy repeat-run / repeated-slice representation;
    // Float64 columns are materialized cache-efficiently below. Any other dtype,
    // a nullable column, or a NaN-bearing Float64 (as_f64_slice gates on
    // validity.all()) declines the whole fast path (Ok(None)) and falls back to
    // the flat gather, exactly as before.
    let mut i64_specs = Vec::<FusedInt64OutputColumn<'_>>::new();
    let mut f64_specs = Vec::<FusedF64OutputColumn<'_>>::new();
    let mut order_kinds = Vec::<DenseInnerSpecKind>::new();

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, options.suffixes.left.as_deref())
        } else {
            name.clone()
        };
        if let Some(values) = col.as_i64_slice() {
            i64_specs.push(FusedInt64OutputColumn {
                name: out_name,
                side: FusedInt64Side::Left,
                values,
            });
            order_kinds.push(DenseInnerSpecKind::I64);
        } else if let Some(values) = col.as_f64_slice() {
            f64_specs.push(FusedF64OutputColumn {
                name: out_name,
                side: FusedInt64Side::Left,
                values,
            });
            order_kinds.push(DenseInnerSpecKind::F64);
        } else {
            return Ok(None);
        }
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, options.suffixes.right.as_deref())
        } else {
            name.clone()
        };
        if let Some(values) = col.as_i64_slice() {
            i64_specs.push(FusedInt64OutputColumn {
                name: out_name,
                side: FusedInt64Side::Right,
                values,
            });
            order_kinds.push(DenseInnerSpecKind::I64);
        } else if let Some(values) = col.as_f64_slice() {
            f64_specs.push(FusedF64OutputColumn {
                name: out_name,
                side: FusedInt64Side::Right,
                values,
            });
            order_kinds.push(DenseInnerSpecKind::F64);
        } else {
            return Ok(None);
        }
    }

    ensure_merge_suffixes_for_overlaps(&overlapping_names, options.suffixes)?;

    if left_keys.is_empty() || right_keys.is_empty() {
        if options.require_all_left_keys_matched && !left_keys.is_empty() {
            return Ok(None);
        }
        let mut columns = ColumnStore::new();
        let mut column_order = Vec::with_capacity(order_kinds.len());
        let mut i64_it = i64_specs.into_iter();
        let mut f64_it = f64_specs.into_iter();
        for kind in &order_kinds {
            match kind {
                DenseInnerSpecKind::I64 => {
                    let spec = i64_it.next().expect("i64 spec for each I64 kind");
                    insert_merged_output_column(
                        &mut columns,
                        &mut column_order,
                        spec.name,
                        Column::from_i64_values(Vec::new()),
                    )?;
                }
                DenseInnerSpecKind::F64 => {
                    let spec = f64_it.next().expect("f64 spec for each F64 kind");
                    insert_merged_output_column(
                        &mut columns,
                        &mut column_order,
                        spec.name,
                        Column::from_f64_values(Vec::new()),
                    )?;
                }
            }
        }
        return Ok(Some(MergedDataFrame {
            index: Index::new(Vec::new()),
            columns,
            column_order,
        }));
    }

    let mut min = right_keys[0];
    let mut max = right_keys[0];
    for &v in right_keys {
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
    }
    let span = (max as i128) - (min as i128) + 1;
    if span > (1i128 << 24) || span > 16 * (right_keys.len() as i128) {
        return Ok(None);
    }
    let range = span as usize;

    let mut offsets = vec![0usize; range + 1];
    for &v in right_keys {
        offsets[(v - min) as usize + 1] += 1;
    }
    for i in 0..range {
        offsets[i + 1] += offsets[i];
    }
    let mut positions = vec![0usize; right_keys.len()];
    let mut cursor = offsets.clone();
    for (pos, &v) in right_keys.iter().enumerate() {
        let bucket = (v - min) as usize;
        positions[cursor[bucket]] = pos;
        cursor[bucket] += 1;
    }

    let mut output_len = 0usize;
    let mut all_left_matched_once = true;
    for &v in left_keys {
        if v < min || v > max {
            if options.require_all_left_keys_matched {
                return Ok(None);
            }
            all_left_matched_once = false;
            continue;
        }
        let bucket = (v - min) as usize;
        let bucket_len = offsets[bucket + 1] - offsets[bucket];
        if bucket_len == 0 {
            if options.require_all_left_keys_matched {
                return Ok(None);
            }
            all_left_matched_once = false;
            continue;
        }
        if bucket_len != 1 {
            all_left_matched_once = false;
        }
        let Some(new_output_len) = output_len.checked_add(bucket_len) else {
            return Ok(None);
        };
        output_len = new_output_len;
    }
    // When `output_len == left_keys.len()` via duplicate matches + unmatched
    // left rows, pandas `libjoin.inner_join(..., sort=False)` applies its
    // `len(left_indexer) == len(left)` rev[left_sorter] permutation; hand off
    // to the position-based inner merge path so `permute_inner_merge_equal_left_len_positions`
    // orders the rows identically (br-frankenpandas-ml0az).
    if !options.require_all_left_keys_matched
        && output_len == left_keys.len()
        && !all_left_matched_once
    {
        return Ok(None);
    }

    let output_plan = DenseI64InnerOutputPlan {
        left_keys,
        min,
        max,
        offsets: &offsets,
        positions: &positions,
        output_len,
    };
    let i64_lanes = build_dense_i64_inner_output_data(&i64_specs, &output_plan);
    // Float64 lanes materialized cache-efficiently in the same probe row order
    // (br-frankenpandas-jzrem); the matched-run walk is only needed when there
    // are Float64 columns to build.
    let matched = if f64_specs.is_empty() {
        Vec::new()
    } else {
        dense_inner_matched_runs(&output_plan)
    };
    let f64_columns = build_dense_inner_f64_columns(f64_specs, &matched, &positions, output_len);

    // Lazy unit-range output index: identical labels (0..output_len as
    // IndexLabel::Int64, materialized on demand), pre-proven unique and
    // ascending — skips the eager Vec<IndexLabel> build for huge join outputs.
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(order_kinds.len());
    let mut i64_it = i64_specs.into_iter().zip(i64_lanes);
    let mut f64_it = f64_columns.into_iter();
    for kind in &order_kinds {
        match kind {
            DenseInnerSpecKind::I64 => {
                let (spec, lane) = i64_it.next().expect("i64 lane for each I64 kind");
                let column = match lane {
                    DenseI64LaneData::RepeatRunLengths { values, run_lens } => {
                        Column::from_i64_repeat_values_run_lengths(values, run_lens)
                    }
                    DenseI64LaneData::RepeatedSlices { data, segments } => {
                        Column::from_i64_repeated_slices_shared(data, segments, output_len)
                    }
                    DenseI64LaneData::Full(data) => Column::from_i64_values(data),
                };
                debug_assert_eq!(column.len(), output_len);
                insert_merged_output_column(&mut columns, &mut column_order, spec.name, column)?;
            }
            DenseInnerSpecKind::F64 => {
                let (name, column) = f64_it.next().expect("f64 column for each F64 kind");
                debug_assert_eq!(column.len(), output_len);
                insert_merged_output_column(&mut columns, &mut column_order, name, column)?;
            }
        }
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn push_join_invalid_range(ranges: &mut Vec<(usize, usize)>, start: usize, len: usize) {
    if len == 0 {
        return;
    }
    if let Some((last_start, last_len)) = ranges.last_mut()
        && last_start.checked_add(*last_len) == Some(start)
    {
        *last_len += len;
        return;
    }
    ranges.push((start, len));
}

fn dense_cycle_key_at(witness: Int64DenseCycleWitness, row: usize) -> Option<i64> {
    let offset = i64::try_from(row % witness.period).ok()?;
    witness.start.checked_add(offset)
}

fn dense_cycle_left_join_shape(
    left_witness: Int64DenseCycleWitness,
    right_witness: Int64DenseCycleWitness,
) -> Option<(usize, ValidityMask)> {
    let mut output_len = 0usize;
    let mut invalid_ranges = Vec::<(usize, usize)>::new();
    for left_pos in 0..left_witness.len {
        let key = dense_cycle_key_at(left_witness, left_pos)?;
        if let Some((_, right_count)) = right_witness.offset_count_for_key(key) {
            output_len = output_len.checked_add(right_count)?;
        } else {
            push_join_invalid_range(&mut invalid_ranges, output_len, 1);
            output_len = output_len.checked_add(1)?;
        }
    }
    let right_validity = ValidityMask::from_invalid_ranges(Arc::from(invalid_ranges), output_len);
    Some((output_len, right_validity))
}

/// Dense-cycle LEFT merge builder (br-frankenpandas-yq96z).
///
/// For certified `key[row] = start + (row % period)` Int64 keys, the previous
/// high-fanout left path still built an O(left_rows) plan, right segment tape,
/// and one repeat-run descriptor per left lane. This path keeps the same
/// left-major pandas order but stores only the two key witnesses:
///
/// - output length/right validity are derived by scanning the left witness once;
/// - left lanes read `source[left_pos]` and repeat by the matching right count;
/// - right lanes replay positions `right_offset + k * right_period`;
/// - unmatched left rows emit one right null at the same output slot.
///
/// The route accepts only all-valid Int64 columns. Any other dtype/null shape
/// falls back to the existing materialized-plan builder.
fn build_single_key_dense_cycle_i64_left_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_witness) = left_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == left_key.len())
    else {
        return Ok(None);
    };
    let Some(right_witness) = right_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == right_key.len())
    else {
        return Ok(None);
    };
    let Some((output_len, right_validity)) =
        dense_cycle_left_join_shape(left_witness, right_witness)
    else {
        return Ok(None);
    };
    if !right_validity.all() {
        // The generic gather promotes all-valid Int64 lanes when this join
        // invents a gap. This lazy i64-only representation cannot do so.
        return Ok(None);
    }

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    enum DenseCycleLeftLane {
        Left,
        Right,
    }
    let mut spec_names = Vec::<String>::new();
    let mut spec_kinds = Vec::<DenseCycleLeftLane>::new();
    let mut spec_sources = Vec::<Arc<[i64]>>::new();

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let Some(source) = col.as_i64_arc() else {
            return Ok(None);
        };
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        spec_names.push(out_name);
        spec_kinds.push(DenseCycleLeftLane::Left);
        spec_sources.push(source);
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let Some(source) = col.as_i64_arc() else {
            return Ok(None);
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        spec_names.push(out_name);
        spec_kinds.push(DenseCycleLeftLane::Right);
        spec_sources.push(source);
    }
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(spec_names.len());
    for ((name, kind), source) in spec_names.into_iter().zip(spec_kinds).zip(spec_sources) {
        let column = match kind {
            DenseCycleLeftLane::Left => Column::from_i64_left_join_dense_cycle_left(
                source,
                left_witness,
                right_witness,
                output_len,
            ),
            DenseCycleLeftLane::Right => Column::from_i64_left_join_dense_cycle_right_nullable(
                source,
                left_witness,
                right_witness,
                right_validity.clone(),
                output_len,
            ),
        };
        debug_assert_eq!(column.len(), output_len);
        insert_merged_output_column(&mut columns, &mut column_order, name, column)?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

/// Fused dense-i64 LEFT merge builder (br-frankenpandas-7wxoc).
///
/// The partial-match left join previously materialized TWO
/// `Vec<Option<usize>>` of output length (16 B/slot each — ~627 MB of
/// intermediate on a 19.6M-row join) in `dense_int64_left_positions`, then
/// re-walked them per column through `reindex_by_positions`. Here the probe
/// emits a compact matched plan (`(left_pos, bucket_start, run_len)`, with
/// `usize::MAX` as the bucket sentinel for unmatched left rows that emit one
/// null-right row), and the output lanes are built with the proven inner-
/// builder machinery: muis1 right value tapes, 6bsw3 row-chunked disjoint
/// `split_at_mut` fills, 3ad4n lazy repeat-run left lanes, plus ONE shared
/// validity mask for every right lane (the null pattern is identical across
/// them — word-wise run fills, cloned per lane).
///
/// Bit-identical to the position-vector path: the plan is the same left
/// probe order; matched runs replay the same CSR bucket ranges; right lanes
/// keep dtype Int64 with `Null(NullKind::Null)` at unmatched rows (exactly
/// `reindex_by_positions`' missing semantics); left lanes repeat the left
/// value `run_len` times as `take_positions` would.
fn build_single_key_dense_i64_left_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };
    // Empty sides are rare and the position-vector path handles their edge
    // semantics; the dense-span gate below also needs a non-empty right.
    if left_keys.is_empty() || right_keys.is_empty() {
        return Ok(None);
    }

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    let mut specs = Vec::<FusedInt64OutputColumn<'_>>::new();
    let mut sources = Vec::<Arc<[i64]>>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Left,
            values,
        });
        sources.push(source);
    }
    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Right,
            values,
        });
        sources.push(source);
    }
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let row_count = left_keys.len().saturating_add(right_keys.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    let left_witness = left_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == left_keys.len());
    let right_witness = right_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == right_keys.len());
    if let (Some(left_witness), Some(right_witness), Some((right_min, right_max))) = (
        left_witness,
        right_witness,
        right_witness.and_then(dense_cycle_domain),
    ) {
        let right_span = i128::from(right_max) - i128::from(right_min) + 1;
        if right_span <= max_dense_span as i128
            && let Some((output_len, right_validity)) =
                dense_cycle_probe_output_len_and_validity(left_witness, right_witness)
        {
            if !right_validity.all() {
                // Fall through to the typed gather below, which widens the
                // gap-bearing Int64 lanes to Float64 like pandas.
            } else {
                let index = Index::new_known_unique_int64_unit_range(0, output_len);
                let mut columns = ColumnStore::new();
                let mut column_order = Vec::with_capacity(specs.len());
                for (spec, source) in specs.into_iter().zip(sources) {
                    let column = match spec.side {
                        FusedInt64Side::Left => Column::from_i64_dense_cycle_probe_repeat(
                            source,
                            left_witness,
                            right_witness,
                            output_len,
                        ),
                        FusedInt64Side::Right => {
                            Column::from_i64_nullable_dense_cycle_probe_build_with_sparse_validity(
                                source,
                                left_witness,
                                right_witness,
                                right_validity.clone(),
                                output_len,
                            )
                        }
                    };
                    debug_assert_eq!(column.len(), output_len);
                    insert_merged_output_column(
                        &mut columns,
                        &mut column_order,
                        spec.name,
                        column,
                    )?;
                }
                return Ok(Some(MergedDataFrame {
                    index,
                    columns,
                    column_order,
                }));
            }
        }
    }

    // Dense CSR over the RIGHT key range — same gate as the position path
    // (span <= 4*(rows)+1024) so routing between fused/fallback matches
    // dense_int64_left_positions' accept set.
    let mut min_key = right_keys[0];
    let mut max_key = right_keys[0];
    for &key in right_keys {
        min_key = min_key.min(key);
        max_key = max_key.max(key);
    }
    let span = (i128::from(max_key)) - (i128::from(min_key)) + 1;
    if span > max_dense_span as i128 {
        return Ok(None);
    }
    let span = usize::try_from(span).expect("span bounded by max_dense_span");

    let mut offsets = vec![0usize; span + 1];
    for &key in right_keys {
        offsets[(key - min_key) as usize + 1] += 1;
    }
    for i in 0..span {
        offsets[i + 1] += offsets[i];
    }
    let mut positions = vec![0usize; right_keys.len()];
    let mut cursor = offsets[..span].to_vec();
    for (pos, &key) in right_keys.iter().enumerate() {
        let bucket = (key - min_key) as usize;
        positions[cursor[bucket]] = pos;
        cursor[bucket] += 1;
    }

    // Matched plan: (left_pos, bucket_start, run_len); bucket_start ==
    // usize::MAX marks an unmatched left row (one output row, null right).
    const UNMATCHED: usize = usize::MAX;
    let mut plan = Vec::<(usize, usize, usize)>::with_capacity(left_keys.len());
    let mut output_len = 0usize;
    for (left_pos, &key) in left_keys.iter().enumerate() {
        let offset = i128::from(key) - i128::from(min_key);
        let run = if offset >= 0 && offset < span as i128 {
            let bucket = offset as usize;
            let start = offsets[bucket];
            let len = offsets[bucket + 1] - start;
            if len == 0 {
                (left_pos, UNMATCHED, 1)
            } else {
                (left_pos, start, len)
            }
        } else {
            (left_pos, UNMATCHED, 1)
        };
        let Some(new_len) = output_len.checked_add(run.2) else {
            return Ok(None);
        };
        output_len = new_len;
        plan.push(run);
    }
    if plan.iter().any(|&(_, start, _)| start == UNMATCHED) {
        return Ok(None);
    }

    // Shared right-lane segment descriptor (br-frankenpandas-yiqv5): the plan's
    // `(bucket_start, run_len)` pairs are exactly the nullable repeated-slices
    // segment format (`bucket_start == usize::MAX` == UNMATCHED ⇒ a null run), so
    // every right lane is emitted as a LAZY `LazyNullableRepeatedSlicesInt64`
    // over its bucket-order value tape instead of a materialized O(output_len)
    // buffer. The validity mask is rebuilt from these segments inside the column
    // ctor (matched runs valid, unmatched rows null) — identical to the prior
    // word-wise fill.
    let right_segments: Arc<[(usize, usize)]> = plan
        .iter()
        .map(|&(_, start, run_len)| (start, run_len))
        .collect();

    // Left lanes as lazy repeat runs when the average fanout pays (3ad4n
    // gate); unmatched rows are singleton runs so the representation is
    // uniform.
    let use_repeat_runs = output_len >= plan.len().saturating_mul(2);

    // Only LOW-FANOUT LEFT lanes still materialize into O(output_len) buffers;
    // right lanes are always lazy (nullable repeated-slices) and high-fanout
    // left lanes are lazy repeat runs.
    let full_specs: Vec<usize> = specs
        .iter()
        .enumerate()
        .filter(|(_, spec)| matches!(spec.side, FusedInt64Side::Left) && !use_repeat_runs)
        .map(|(idx, _)| idx)
        .collect();

    let mut full_data: Vec<Vec<i64>> = Vec::new();
    let thread_count = join_parallel_thread_count();
    if !full_specs.is_empty() {
        // Right value tapes in bucket order (muis1), shared read-only.
        let tapes: Vec<Option<Vec<i64>>> = full_specs
            .iter()
            .map(|&spec_idx| match specs[spec_idx].side {
                FusedInt64Side::Left => None,
                FusedInt64Side::Right => Some(
                    positions
                        .iter()
                        .map(|&right_pos| specs[spec_idx].values[right_pos])
                        .collect(),
                ),
            })
            .collect();

        if output_len >= DENSE_I64_INNER_PARALLEL_MIN_VALUES && thread_count > 1 {
            // Output-balanced chunk boundaries over the plan (6bsw3).
            let target = output_len.div_ceil(thread_count).max(1);
            let mut boundaries = vec![(0usize, 0usize)];
            let mut cumulative = 0usize;
            let mut next_target = target;
            for (plan_idx, &(_, _, run_len)) in plan.iter().enumerate() {
                cumulative += run_len;
                if cumulative >= next_target && plan_idx + 1 < plan.len() {
                    boundaries.push((plan_idx + 1, cumulative));
                    next_target = cumulative.saturating_add(target);
                }
            }
            boundaries.push((plan.len(), output_len));
            let chunk_count = boundaries.len() - 1;

            let mut column_bufs: Vec<Vec<i64>> =
                full_specs.iter().map(|_| vec![0i64; output_len]).collect();
            let mut bundles: Vec<Vec<&mut [i64]>> = (0..chunk_count)
                .map(|_| Vec::with_capacity(full_specs.len()))
                .collect();
            for buf in &mut column_bufs {
                let mut rest: &mut [i64] = buf.as_mut_slice();
                let mut prev = 0usize;
                for (chunk_idx, window) in boundaries.windows(2).enumerate() {
                    let (chunk_slice, tail) = rest.split_at_mut(window[1].1 - prev);
                    prev = window[1].1;
                    rest = tail;
                    bundles[chunk_idx].push(chunk_slice);
                }
            }

            let plan = &plan;
            let specs_ref = &specs;
            let full_specs_ref = &full_specs;
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(chunk_count);
                for (chunk_idx, mut bundle) in bundles.into_iter().enumerate() {
                    let (plan_start, out_start) = boundaries[chunk_idx];
                    let (plan_end, out_end) = boundaries[chunk_idx + 1];
                    let tapes = &tapes;
                    handles.push(scope.spawn(move || {
                        let mut cursor = 0usize;
                        for &(left_pos, start, run_len) in &plan[plan_start..plan_end] {
                            for (slice, (&spec_idx, tape)) in bundle
                                .iter_mut()
                                .zip(full_specs_ref.iter().zip(tapes.iter()))
                            {
                                match specs_ref[spec_idx].side {
                                    FusedInt64Side::Left => {
                                        slice[cursor..cursor + run_len]
                                            .fill(specs_ref[spec_idx].values[left_pos]);
                                    }
                                    FusedInt64Side::Right => {
                                        if start != UNMATCHED {
                                            slice[cursor..cursor + run_len].copy_from_slice(
                                                &tape
                                                    .as_ref()
                                                    .expect("right spec must have a bucket tape")
                                                    [start..start + run_len],
                                            );
                                        }
                                        // Unmatched rows keep the zeroed
                                        // datum; the shared validity mask
                                        // marks them null.
                                    }
                                }
                            }
                            cursor += run_len;
                        }
                        debug_assert_eq!(cursor, out_end - out_start);
                    }));
                }
                for handle in handles {
                    handle
                        .join()
                        .expect("dense i64 left output worker must not panic");
                }
            });
            full_data = column_bufs;
        } else {
            full_data = full_specs.iter().map(|_| vec![0i64; output_len]).collect();
            let mut cursor = 0usize;
            for &(left_pos, start, run_len) in &plan {
                for (buf, (&spec_idx, tape)) in full_data
                    .iter_mut()
                    .zip(full_specs.iter().zip(tapes.iter()))
                {
                    match specs[spec_idx].side {
                        FusedInt64Side::Left => {
                            buf[cursor..cursor + run_len].fill(specs[spec_idx].values[left_pos]);
                        }
                        FusedInt64Side::Right => {
                            if start != UNMATCHED {
                                buf[cursor..cursor + run_len].copy_from_slice(
                                    &tape.as_ref().expect("right spec must have a bucket tape")
                                        [start..start + run_len],
                                );
                            }
                        }
                    }
                }
                cursor += run_len;
            }
            debug_assert_eq!(cursor, output_len);
        }
    }

    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    let mut full_iter = full_data.into_iter();
    for spec in specs {
        let column = match spec.side {
            FusedInt64Side::Right => {
                // Lazy nullable repeated-slices over the bucket-order tape
                // (br-frankenpandas-yiqv5): O(matched) descriptor, no O(output)
                // materialization.
                let tape: Vec<i64> = positions
                    .iter()
                    .map(|&right_pos| spec.values[right_pos])
                    .collect();
                Column::from_i64_nullable_repeated_slices_shared(
                    tape,
                    Arc::clone(&right_segments),
                    output_len,
                )
            }
            FusedInt64Side::Left if use_repeat_runs => Column::from_i64_repeat_runs(
                plan.iter()
                    .map(|&(left_pos, _, run_len)| (spec.values[left_pos], run_len))
                    .collect(),
            ),
            FusedInt64Side::Left => {
                let data = full_iter
                    .next()
                    .expect("full lane buffer must exist for every non-run left spec");
                Column::from_i64_values(data)
            }
        };
        debug_assert_eq!(column.len(), output_len);
        insert_merged_output_column(&mut columns, &mut column_order, spec.name, column)?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

/// Fused dense-i64 RIGHT merge builder (br-frankenpandas-4p3ie) — the
/// side-swapped mirror of [`build_single_key_dense_i64_left_merge_output`]:
/// the probe walks RIGHT keys in probe order against a dense CSR over the
/// LEFT key range, emitting `(right_pos, left_bucket_start, run_len)` plan
/// rows (`usize::MAX` sentinel = unmatched right row, one null-left output
/// row). Right lanes (including the shared key column, which pandas fills
/// from the RIGHT side under the LEFT name) are all-valid repeat runs; left
/// lanes fill from muis1-style left value tapes with ONE shared validity
/// mask and keep dtype Int64 with `Null(NullKind::Null)` at unmatched rows
/// (`reindex_by_positions` missing semantics — NOT Float64-promoted).
fn build_single_key_dense_i64_right_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };
    if left_keys.is_empty() || right_keys.is_empty() {
        return Ok(None);
    }

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    // Lane specs in output order. The shared key slot keeps the LEFT name
    // but carries RIGHT key values (all output rows have a right row), so it
    // is a Right-side lane on right_keys.
    let mut specs = Vec::<FusedInt64OutputColumn<'_>>::new();
    let mut sources = Vec::<Arc<[i64]>>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        if left_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            let right_key_col = right
                .columns()
                .get(right_on[0])
                .expect("right key column must exist");
            let source = right_key_col
                .as_i64_arc()
                .unwrap_or_else(|| Arc::from(right_keys));
            specs.push(FusedInt64OutputColumn {
                name: name.clone(),
                side: FusedInt64Side::Right,
                values: right_keys,
            });
            sources.push(source);
            continue;
        }
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Left,
            values,
        });
        sources.push(source);
    }
    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Right,
            values,
        });
        sources.push(source);
    }
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let row_count = left_keys.len().saturating_add(right_keys.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    let left_witness = left_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == left_keys.len());
    let right_witness = right_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == right_keys.len());
    if let (Some(left_witness), Some(right_witness), Some((left_min, left_max))) = (
        left_witness,
        right_witness,
        left_witness.and_then(dense_cycle_domain),
    ) {
        let left_span = i128::from(left_max) - i128::from(left_min) + 1;
        if left_span <= max_dense_span as i128
            && let Some((output_len, left_validity)) =
                dense_cycle_probe_output_len_and_validity(right_witness, left_witness)
        {
            if !left_validity.all() {
                // See the LEFT merge mirror: only the typed gather can
                // preserve pandas' Int64-to-Float64 widening for a new gap.
            } else {
                let index = Index::new_known_unique_int64_unit_range(0, output_len);
                let mut columns = ColumnStore::new();
                let mut column_order = Vec::with_capacity(specs.len());
                for (spec, source) in specs.into_iter().zip(sources) {
                    let column = match spec.side {
                        FusedInt64Side::Left => {
                            Column::from_i64_nullable_dense_cycle_probe_build_with_sparse_validity(
                                source,
                                right_witness,
                                left_witness,
                                left_validity.clone(),
                                output_len,
                            )
                        }
                        FusedInt64Side::Right => Column::from_i64_dense_cycle_probe_repeat(
                            source,
                            right_witness,
                            left_witness,
                            output_len,
                        ),
                    };
                    debug_assert_eq!(column.len(), output_len);
                    insert_merged_output_column(
                        &mut columns,
                        &mut column_order,
                        spec.name,
                        column,
                    )?;
                }
                return Ok(Some(MergedDataFrame {
                    index,
                    columns,
                    column_order,
                }));
            }
        }
    }

    // Dense CSR over the LEFT key range — same gate as
    // dense_int64_right_positions (span <= 4*rows+1024).
    let mut min_key = left_keys[0];
    let mut max_key = left_keys[0];
    for &key in left_keys {
        min_key = min_key.min(key);
        max_key = max_key.max(key);
    }
    let span = (i128::from(max_key)) - (i128::from(min_key)) + 1;
    if span > max_dense_span as i128 {
        return Ok(None);
    }
    let span = usize::try_from(span).expect("span bounded by max_dense_span");

    let mut offsets = vec![0usize; span + 1];
    for &key in left_keys {
        offsets[(key - min_key) as usize + 1] += 1;
    }
    for i in 0..span {
        offsets[i + 1] += offsets[i];
    }
    let mut positions = vec![0usize; left_keys.len()];
    let mut cursor = offsets[..span].to_vec();
    for (pos, &key) in left_keys.iter().enumerate() {
        let bucket = (key - min_key) as usize;
        positions[cursor[bucket]] = pos;
        cursor[bucket] += 1;
    }

    // Plan over RIGHT probe order: (right_pos, left_bucket_start, run_len);
    // usize::MAX = unmatched right row (one null-left output row).
    const UNMATCHED: usize = usize::MAX;
    let mut plan = Vec::<(usize, usize, usize)>::with_capacity(right_keys.len());
    let mut output_len = 0usize;
    for (right_pos, &key) in right_keys.iter().enumerate() {
        let offset = i128::from(key) - i128::from(min_key);
        let run = if offset >= 0 && offset < span as i128 {
            let bucket = offset as usize;
            let start = offsets[bucket];
            let len = offsets[bucket + 1] - start;
            if len == 0 {
                (right_pos, UNMATCHED, 1)
            } else {
                (right_pos, start, len)
            }
        } else {
            (right_pos, UNMATCHED, 1)
        };
        let Some(new_len) = output_len.checked_add(run.2) else {
            return Ok(None);
        };
        output_len = new_len;
        plan.push(run);
    }
    if plan.iter().any(|&(_, start, _)| start == UNMATCHED) {
        return Ok(None);
    }

    // One shared validity mask for every left lane.
    // Shared left-lane segment descriptor (br-frankenpandas-yiqv5): mirror of
    // the left builder — every null-introduced LEFT lane is a LAZY
    // `LazyNullableRepeatedSlicesInt64` over its bucket-order tape (plan's
    // `(bucket_start, run_len)`, `usize::MAX` ⇒ null run) instead of a
    // materialized O(output_len) buffer; validity rebuilt in the ctor.
    let left_segments: Arc<[(usize, usize)]> = plan
        .iter()
        .map(|&(_, start, run_len)| (start, run_len))
        .collect();

    // Right lanes (all-valid) as lazy repeat runs when the fanout pays.
    let use_repeat_runs = output_len >= plan.len().saturating_mul(2);

    // Only LOW-FANOUT RIGHT lanes still materialize; left lanes are always lazy
    // (nullable repeated-slices) and high-fanout right lanes are lazy repeat runs.
    let full_specs: Vec<usize> = specs
        .iter()
        .enumerate()
        .filter(|(_, spec)| matches!(spec.side, FusedInt64Side::Right) && !use_repeat_runs)
        .map(|(idx, _)| idx)
        .collect();

    let mut full_data: Vec<Vec<i64>> = Vec::new();
    let thread_count = join_parallel_thread_count();
    if !full_specs.is_empty() {
        // LEFT value tapes in bucket order, shared read-only.
        let tapes: Vec<Option<Vec<i64>>> = full_specs
            .iter()
            .map(|&spec_idx| match specs[spec_idx].side {
                FusedInt64Side::Right => None,
                FusedInt64Side::Left => Some(
                    positions
                        .iter()
                        .map(|&left_pos| specs[spec_idx].values[left_pos])
                        .collect(),
                ),
            })
            .collect();

        if output_len >= DENSE_I64_INNER_PARALLEL_MIN_VALUES && thread_count > 1 {
            let target = output_len.div_ceil(thread_count).max(1);
            let mut boundaries = vec![(0usize, 0usize)];
            let mut cumulative = 0usize;
            let mut next_target = target;
            for (plan_idx, &(_, _, run_len)) in plan.iter().enumerate() {
                cumulative += run_len;
                if cumulative >= next_target && plan_idx + 1 < plan.len() {
                    boundaries.push((plan_idx + 1, cumulative));
                    next_target = cumulative.saturating_add(target);
                }
            }
            boundaries.push((plan.len(), output_len));
            let chunk_count = boundaries.len() - 1;

            let mut column_bufs: Vec<Vec<i64>> =
                full_specs.iter().map(|_| vec![0i64; output_len]).collect();
            let mut bundles: Vec<Vec<&mut [i64]>> = (0..chunk_count)
                .map(|_| Vec::with_capacity(full_specs.len()))
                .collect();
            for buf in &mut column_bufs {
                let mut rest: &mut [i64] = buf.as_mut_slice();
                let mut prev = 0usize;
                for (chunk_idx, window) in boundaries.windows(2).enumerate() {
                    let (chunk_slice, tail) = rest.split_at_mut(window[1].1 - prev);
                    prev = window[1].1;
                    rest = tail;
                    bundles[chunk_idx].push(chunk_slice);
                }
            }

            let plan = &plan;
            let specs_ref = &specs;
            let full_specs_ref = &full_specs;
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(chunk_count);
                for (chunk_idx, mut bundle) in bundles.into_iter().enumerate() {
                    let (plan_start, out_start) = boundaries[chunk_idx];
                    let (plan_end, out_end) = boundaries[chunk_idx + 1];
                    let tapes = &tapes;
                    handles.push(scope.spawn(move || {
                        let mut cursor = 0usize;
                        for &(right_pos, start, run_len) in &plan[plan_start..plan_end] {
                            for (slice, (&spec_idx, tape)) in bundle
                                .iter_mut()
                                .zip(full_specs_ref.iter().zip(tapes.iter()))
                            {
                                match specs_ref[spec_idx].side {
                                    FusedInt64Side::Right => {
                                        slice[cursor..cursor + run_len]
                                            .fill(specs_ref[spec_idx].values[right_pos]);
                                    }
                                    FusedInt64Side::Left => {
                                        if start != UNMATCHED {
                                            slice[cursor..cursor + run_len].copy_from_slice(
                                                &tape
                                                    .as_ref()
                                                    .expect("left spec must have a bucket tape")
                                                    [start..start + run_len],
                                            );
                                        }
                                    }
                                }
                            }
                            cursor += run_len;
                        }
                        debug_assert_eq!(cursor, out_end - out_start);
                    }));
                }
                for handle in handles {
                    handle
                        .join()
                        .expect("dense i64 right output worker must not panic");
                }
            });
            full_data = column_bufs;
        } else {
            full_data = full_specs.iter().map(|_| vec![0i64; output_len]).collect();
            let mut cursor = 0usize;
            for &(right_pos, start, run_len) in &plan {
                for (buf, (&spec_idx, tape)) in full_data
                    .iter_mut()
                    .zip(full_specs.iter().zip(tapes.iter()))
                {
                    match specs[spec_idx].side {
                        FusedInt64Side::Right => {
                            buf[cursor..cursor + run_len].fill(specs[spec_idx].values[right_pos]);
                        }
                        FusedInt64Side::Left => {
                            if start != UNMATCHED {
                                buf[cursor..cursor + run_len].copy_from_slice(
                                    &tape.as_ref().expect("left spec must have a bucket tape")
                                        [start..start + run_len],
                                );
                            }
                        }
                    }
                }
                cursor += run_len;
            }
            debug_assert_eq!(cursor, output_len);
        }
    }

    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    let mut full_iter = full_data.into_iter();
    for spec in specs {
        let column = match spec.side {
            FusedInt64Side::Left => {
                // Lazy nullable repeated-slices over the left bucket-order tape
                // (br-frankenpandas-yiqv5). When no left row is missing the
                // segments carry no `usize::MAX` sentinel, so the ctor yields an
                // all-valid mask — identical to the prior `from_i64_values`.
                let tape: Vec<i64> = positions
                    .iter()
                    .map(|&left_pos| spec.values[left_pos])
                    .collect();
                Column::from_i64_nullable_repeated_slices_shared(
                    tape,
                    Arc::clone(&left_segments),
                    output_len,
                )
            }
            FusedInt64Side::Right if use_repeat_runs => Column::from_i64_repeat_runs(
                plan.iter()
                    .map(|&(right_pos, _, run_len)| (spec.values[right_pos], run_len))
                    .collect(),
            ),
            FusedInt64Side::Right => {
                let data = full_iter
                    .next()
                    .expect("full lane buffer must exist for every non-run right spec");
                Column::from_i64_values(data)
            }
        };
        debug_assert_eq!(column.len(), output_len);
        insert_merged_output_column(&mut columns, &mut column_order, spec.name, column)?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn dense_cycle_domain(witness: Int64DenseCycleWitness) -> Option<(i64, i64)> {
    let last_offset = i64::try_from(witness.period.checked_sub(1)?).ok()?;
    Some((witness.start, witness.start.checked_add(last_offset)?))
}

fn dense_cycle_probe_output_len_and_validity(
    probe_witness: Int64DenseCycleWitness,
    build_witness: Int64DenseCycleWitness,
) -> Option<(usize, ValidityMask)> {
    let mut output_len = 0usize;
    let mut invalid_ranges = Vec::<(usize, usize)>::new();
    for probe_pos in 0..probe_witness.len {
        let offset = i64::try_from(probe_pos % probe_witness.period).ok()?;
        let key = probe_witness.start.checked_add(offset)?;
        let run_len = build_witness
            .offset_count_for_key(key)
            .map_or(1, |(_, count)| count);
        if build_witness.offset_count_for_key(key).is_none() {
            push_dense_outer_invalid_range(&mut invalid_ranges, output_len, 1);
        }
        output_len = output_len.checked_add(run_len)?;
    }
    Some((
        output_len,
        ValidityMask::from_invalid_ranges(Arc::from(invalid_ranges), output_len),
    ))
}

struct DenseOuterRunTape {
    run_lens: Option<Arc<[usize]>>,
    left_run_valid: Option<Arc<[bool]>>,
    left_run_positions: Option<Arc<[usize]>>,
    right_positions_csr: Option<Arc<[usize]>>,
    right_segments: Option<Arc<[(usize, usize)]>>,
    key_runs: Vec<(i64, usize)>,
    left_sparse_validity: ValidityMask,
    right_sparse_validity: ValidityMask,
    output_len: usize,
    has_left_missing: bool,
    has_right_missing: bool,
}

fn push_dense_outer_invalid_range(ranges: &mut Vec<(usize, usize)>, start: usize, len: usize) {
    if len == 0 {
        return;
    }
    if let Some((last_start, last_len)) = ranges.last_mut()
        && last_start.checked_add(*last_len) == Some(start)
    {
        *last_len += len;
        return;
    }
    ranges.push((start, len));
}

fn append_dense_cycle_positions(
    positions: &mut Vec<usize>,
    witness: Int64DenseCycleWitness,
    key: i64,
) -> Option<usize> {
    let (mut pos, count) = witness.offset_count_for_key(key)?;
    for _ in 0..count {
        positions.push(pos);
        pos = pos.checked_add(witness.period)?;
    }
    Some(count)
}

fn build_dense_cycle_outer_run_tape(
    left_witness: Int64DenseCycleWitness,
    right_witness: Int64DenseCycleWitness,
    min_key: i64,
    span: usize,
) -> Option<DenseOuterRunTape> {
    let mut run_count = 0usize;
    let mut active_key_count = 0usize;
    let mut output_len = 0usize;
    let mut has_left_missing = false;
    let mut has_right_missing = false;
    for bucket in 0..span {
        let key = min_key.checked_add(i64::try_from(bucket).ok()?)?;
        let ll = left_witness
            .offset_count_for_key(key)
            .map_or(0, |(_, count)| count);
        let rl = right_witness
            .offset_count_for_key(key)
            .map_or(0, |(_, count)| count);
        let rows = match (ll > 0, rl > 0) {
            (true, true) => {
                run_count = run_count.checked_add(ll)?;
                ll.checked_mul(rl)?
            }
            (true, false) => {
                has_right_missing = true;
                run_count = run_count.checked_add(ll)?;
                ll
            }
            (false, true) => {
                has_left_missing = true;
                run_count = run_count.checked_add(1)?;
                rl
            }
            (false, false) => continue,
        };
        active_key_count = active_key_count.checked_add(1)?;
        output_len = output_len.checked_add(rows)?;
    }

    let build_left_tape = !has_left_missing;
    let mut run_lens = Vec::with_capacity(if build_left_tape { run_count } else { 0 });
    let mut left_run_valid = Vec::with_capacity(if build_left_tape { run_count } else { 0 });
    let mut left_run_positions = Vec::with_capacity(if build_left_tape { run_count } else { 0 });
    let mut right_positions_csr = Vec::with_capacity(right_witness.len);
    let mut right_segments = Vec::with_capacity(run_count);
    let mut key_runs = Vec::with_capacity(active_key_count);
    let mut left_invalid_ranges = Vec::<(usize, usize)>::new();
    let mut right_invalid_ranges = Vec::<(usize, usize)>::new();
    let mut out_pos = 0usize;
    let build_right_tape = !has_right_missing;
    for bucket in 0..span {
        let key = min_key.checked_add(i64::try_from(bucket).ok()?)?;
        let left_span = left_witness.offset_count_for_key(key);
        let right_span = right_witness.offset_count_for_key(key);
        let ll = left_span.map_or(0, |(_, count)| count);
        let rl = right_span.map_or(0, |(_, count)| count);
        if ll == 0 && rl == 0 {
            continue;
        }

        let right_start = if rl > 0 {
            if build_right_tape {
                let start = right_positions_csr.len();
                let appended =
                    append_dense_cycle_positions(&mut right_positions_csr, right_witness, key)?;
                debug_assert_eq!(appended, rl);
                start
            } else {
                0
            }
        } else {
            usize::MAX
        };

        let rows = match (left_span, right_span) {
            (Some((mut left_pos, left_count)), Some((_, right_count))) => {
                let rows = left_count.checked_mul(right_count)?;
                if build_left_tape {
                    run_lens.extend(std::iter::repeat_n(right_count, left_count));
                    left_run_valid.extend(std::iter::repeat_n(true, left_count));
                }
                if build_right_tape {
                    right_segments
                        .extend(std::iter::repeat_n((right_start, right_count), left_count));
                }
                if build_left_tape {
                    for _ in 0..left_count {
                        left_run_positions.push(left_pos);
                        left_pos = left_pos.checked_add(left_witness.period)?;
                    }
                }
                rows
            }
            (Some((mut left_pos, left_count)), None) => {
                push_dense_outer_invalid_range(&mut right_invalid_ranges, out_pos, left_count);
                if build_left_tape {
                    run_lens.extend(std::iter::repeat_n(1, left_count));
                    left_run_valid.extend(std::iter::repeat_n(true, left_count));
                }
                if build_right_tape {
                    right_segments.extend(std::iter::repeat_n((usize::MAX, 1), left_count));
                }
                if build_left_tape {
                    for _ in 0..left_count {
                        left_run_positions.push(left_pos);
                        left_pos = left_pos.checked_add(left_witness.period)?;
                    }
                }
                left_count
            }
            (None, Some((_, right_count))) => {
                push_dense_outer_invalid_range(&mut left_invalid_ranges, out_pos, right_count);
                if build_left_tape {
                    run_lens.push(right_count);
                    left_run_valid.push(false);
                    left_run_positions.push(0);
                }
                if build_right_tape {
                    right_segments.push((right_start, right_count));
                }
                right_count
            }
            (None, None) => unreachable!("empty buckets are skipped above"),
        };
        key_runs.push((key, rows));
        out_pos = out_pos.checked_add(rows)?;
    }
    if out_pos != output_len
        || (build_left_tape
            && (run_lens.len() != run_count
                || left_run_valid.len() != run_count
                || left_run_positions.len() != run_count))
        || (!build_left_tape
            && (!run_lens.is_empty()
                || !left_run_valid.is_empty()
                || !left_run_positions.is_empty()))
        || (build_right_tape
            && (right_segments.len() != run_count
                || right_positions_csr.len() != right_witness.len))
        || (!build_right_tape && (!right_segments.is_empty() || !right_positions_csr.is_empty()))
    {
        return None;
    }

    Some(DenseOuterRunTape {
        run_lens: build_left_tape.then(|| Arc::from(run_lens)),
        left_run_valid: build_left_tape.then(|| Arc::from(left_run_valid)),
        left_run_positions: build_left_tape.then(|| Arc::from(left_run_positions)),
        right_positions_csr: build_right_tape.then(|| Arc::from(right_positions_csr)),
        right_segments: build_right_tape.then(|| Arc::from(right_segments)),
        key_runs,
        left_sparse_validity: ValidityMask::from_invalid_ranges(
            Arc::from(left_invalid_ranges),
            output_len,
        ),
        right_sparse_validity: ValidityMask::from_invalid_ranges(
            Arc::from(right_invalid_ranges),
            output_len,
        ),
        output_len,
        has_left_missing,
        has_right_missing,
    })
}

/// Fused dense-i64 OUTER merge builder (br-frankenpandas-343ho).
///
/// `dense_int64_outer_positions` + the position-vector outer builder cost:
/// per-bucket `Vec<Vec<usize>>` heap allocs, two `Vec<Option<usize>>` of
/// output length, a per-row Scalar coalesce for the shared key column, and
/// per-column reindex walks. Here the bucket walk (ascending key order —
/// the dense outer output IS bucket order) emits a compact plan
/// (`(left_pos | MAX, right_bucket_start | MAX, run_len)`), and:
///
/// - the SHARED KEY lane is synthesized as `(min_key + bucket, bucket_rows)`
///   repeat runs — every row in a bucket has the bucket's key, whichever
///   side it came from, so the coalesce is a closed form (all-valid Int64);
/// - left lanes promote to nullable Float64 ONLY when right-only buckets
///   exist, right lanes ONLY when left-only rows exist — matching
///   `reindex_join_column_with_invented_gap`'s per-positions `has_missing` check (a
///   side with no missing rows keeps dtype Int64 via the all-present
///   take_positions path);
/// - per-side shared validity masks are word-filled once from the plan and
///   cloned per lane;
/// - lanes fill via the 6bsw3 row-chunked disjoint `split_at_mut` scheme
///   (an i64 group and an f64 group, sharing plan/boundaries), with muis1
///   right value tapes (i64, plus a once-cast f64 tape for promoted lanes).
///
/// Bit-identical: bucket walk order == `dense_int64_outer_positions`
/// (cross products left-major, then left-only rows, then right-only rows,
/// per ascending bucket); promoted slots use `v as f64` + the 0.0-datum
/// gap (`Null(NaN)`), preserved slots `Null(NullKind::Null)` — the exact
/// eager semantics per br-frankenpandas-1bvcl/lt5qx.
fn build_single_key_dense_i64_outer_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    // The closed-form key lane needs the coalesced shared-key shape; the
    // non-shared-name variant keeps the position-vector path.
    if left_on[0] != right_on[0] {
        return Ok(None);
    }
    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };
    if left_keys.is_empty() || right_keys.is_empty() {
        return Ok(None);
    }

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let key_name = left_on[0];
    let shared_key_names = [key_name].into_iter().collect::<HashSet<&str>>();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    // Lane specs in output order: left columns (the key slot handled as the
    // synthetic coalesced lane), then right non-key columns.
    enum OuterLaneKind {
        SharedKey,
        Lane(FusedInt64Side),
    }
    let mut spec_names = Vec::<String>::new();
    let mut spec_kinds = Vec::<OuterLaneKind>::new();
    let mut spec_values = Vec::<&[i64]>::new();
    let mut spec_sources = Vec::<Arc<[i64]>>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        if name.as_str() == key_name {
            spec_names.push(name.clone());
            spec_kinds.push(OuterLaneKind::SharedKey);
            spec_values.push(values);
            spec_sources.push(Arc::clone(&source));
            continue;
        }
        let out_name = if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        spec_names.push(out_name);
        spec_kinds.push(OuterLaneKind::Lane(FusedInt64Side::Left));
        spec_values.push(values);
        spec_sources.push(source);
    }
    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let source = col.as_i64_arc().unwrap_or_else(|| Arc::from(values));
        if name.as_str() == key_name {
            continue;
        }
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        spec_names.push(out_name);
        spec_kinds.push(OuterLaneKind::Lane(FusedInt64Side::Right));
        spec_values.push(values);
        spec_sources.push(source);
    }
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    // Dense span over BOTH key sets (same gate as dense_int64_outer_positions
    // so fused/fallback routing matches).
    let left_witness = left_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == left_keys.len());
    let right_witness = right_key
        .int64_dense_cycle_witness()
        .filter(|witness| witness.len == right_keys.len());
    let (min_key, max_key) = match (
        left_witness.and_then(dense_cycle_domain),
        right_witness.and_then(dense_cycle_domain),
    ) {
        (Some((left_min, left_max)), Some((right_min, right_max))) => {
            (left_min.min(right_min), left_max.max(right_max))
        }
        _ => {
            let mut min_key = left_keys[0];
            let mut max_key = left_keys[0];
            for &key in left_keys.iter().chain(right_keys.iter()) {
                min_key = min_key.min(key);
                max_key = max_key.max(key);
            }
            (min_key, max_key)
        }
    };
    let span = (i128::from(max_key)) - (i128::from(min_key)) + 1;
    let row_count = left_keys.len().saturating_add(right_keys.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return Ok(None);
    }
    let span = usize::try_from(span).expect("span bounded by max_dense_span");

    const NONE_POS: usize = usize::MAX;
    let Some(DenseOuterRunTape {
        run_lens,
        left_run_valid,
        left_run_positions,
        right_positions_csr,
        right_segments,
        key_runs,
        left_sparse_validity,
        right_sparse_validity,
        output_len,
        has_left_missing,
        has_right_missing,
    }) = (match (left_witness, right_witness) {
        (Some(left_witness), Some(right_witness)) => {
            build_dense_cycle_outer_run_tape(left_witness, right_witness, min_key, span)
        }
        _ => None,
    })
    .or_else(|| {
        // CSR layouts for both sides (replaces the per-bucket Vec<Vec<usize>>).
        let build_dense_cycle_csr =
            |witness: Int64DenseCycleWitness| -> Option<(Vec<usize>, Vec<usize>)> {
                let mut offsets = Vec::with_capacity(span + 1);
                offsets.push(0);
                let mut total = 0usize;
                for bucket in 0..span {
                    let key = min_key.checked_add(i64::try_from(bucket).ok()?)?;
                    let count = witness
                        .offset_count_for_key(key)
                        .map_or(0, |(_, count)| count);
                    total = total.checked_add(count)?;
                    offsets.push(total);
                }
                if total != witness.len {
                    return None;
                }
                let mut positions = Vec::with_capacity(witness.len);
                for bucket in 0..span {
                    let key = min_key.checked_add(i64::try_from(bucket).ok()?)?;
                    let appended =
                        append_dense_cycle_positions(&mut positions, witness, key).unwrap_or(0);
                    debug_assert_eq!(
                        appended,
                        witness
                            .offset_count_for_key(key)
                            .map_or(0, |(_, count)| count)
                    );
                }
                (positions.len() == witness.len).then_some((offsets, positions))
            };
        let build_csr = |keys: &[i64], witness: Option<Int64DenseCycleWitness>| {
            if let Some(csr) = witness
                .filter(|witness| witness.len == keys.len())
                .and_then(&build_dense_cycle_csr)
            {
                return csr;
            }
            let mut offsets = vec![0usize; span + 1];
            for &key in keys {
                offsets[(key - min_key) as usize + 1] += 1;
            }
            for i in 0..span {
                offsets[i + 1] += offsets[i];
            }
            let mut positions = vec![0usize; keys.len()];
            let mut cursor = offsets[..span].to_vec();
            for (pos, &key) in keys.iter().enumerate() {
                let bucket = (key - min_key) as usize;
                positions[cursor[bucket]] = pos;
                cursor[bucket] += 1;
            }
            (offsets, positions)
        };
        let (left_offsets, left_positions_csr) = build_csr(left_keys, left_witness);
        let (right_offsets, right_positions_csr) = build_csr(right_keys, right_witness);

        // Bucket walk -> compact plan + closed-form key runs + output length.
        let mut plan = Vec::<(usize, usize, usize)>::new();
        let mut key_runs = Vec::<(i64, usize)>::new();
        let mut left_invalid_ranges = Vec::<(usize, usize)>::new();
        let mut right_invalid_ranges = Vec::<(usize, usize)>::new();
        let mut output_len = 0usize;
        let mut has_left_missing = false; // right-only buckets exist
        let mut has_right_missing = false; // left-only rows exist
        for bucket in 0..span {
            let ll = left_offsets[bucket + 1] - left_offsets[bucket];
            let rl = right_offsets[bucket + 1] - right_offsets[bucket];
            let bucket_rows = match (ll > 0, rl > 0) {
                (true, true) => {
                    let rows = ll.checked_mul(rl)?;
                    let rs = right_offsets[bucket];
                    for &lp in &left_positions_csr[left_offsets[bucket]..left_offsets[bucket + 1]] {
                        plan.push((lp, rs, rl));
                    }
                    rows
                }
                (true, false) => {
                    has_right_missing = true;
                    push_dense_outer_invalid_range(&mut right_invalid_ranges, output_len, ll);
                    for &lp in &left_positions_csr[left_offsets[bucket]..left_offsets[bucket + 1]] {
                        plan.push((lp, NONE_POS, 1));
                    }
                    ll
                }
                (false, true) => {
                    has_left_missing = true;
                    push_dense_outer_invalid_range(&mut left_invalid_ranges, output_len, rl);
                    plan.push((NONE_POS, right_offsets[bucket], rl));
                    rl
                }
                (false, false) => continue,
            };
            output_len = output_len.checked_add(bucket_rows)?;
            key_runs.push((min_key + bucket as i64, bucket_rows));
        }

        // Shared lazy-lane descriptors (br-frankenpandas-yiqv5): the plan drives
        // every value lane as a LAZY column rather than an O(output_len)
        // materialized buffer. The kept side stays all-valid; the promoted
        // side becomes the matching nullable lazy lane.
        let run_lens: Arc<[usize]> = plan.iter().map(|&(_, _, run_len)| run_len).collect();
        let left_run_valid: Arc<[bool]> = plan.iter().map(|&(lp, _, _)| lp < NONE_POS).collect();
        let left_run_positions: Arc<[usize]> = plan
            .iter()
            .map(|&(lp, _, _)| if lp == NONE_POS { 0 } else { lp })
            .collect();
        let right_segments: Arc<[(usize, usize)]> =
            plan.iter().map(|&(_, rs, run_len)| (rs, run_len)).collect();
        Some(DenseOuterRunTape {
            run_lens: Some(run_lens),
            left_run_valid: Some(left_run_valid),
            left_run_positions: Some(left_run_positions),
            right_positions_csr: Some(Arc::from(right_positions_csr)),
            right_segments: Some(right_segments),
            key_runs,
            left_sparse_validity: ValidityMask::from_invalid_ranges(
                Arc::from(left_invalid_ranges),
                output_len,
            ),
            right_sparse_validity: ValidityMask::from_invalid_ranges(
                Arc::from(right_invalid_ranges),
                output_len,
            ),
            output_len,
            has_left_missing,
            has_right_missing,
        })
    })
    else {
        return Ok(None);
    };

    // Promoted (nullable Float64) when that side has missing rows, preserved
    // (all-valid Int64) otherwise.
    let promoted = |side: FusedInt64Side| match side {
        FusedInt64Side::Left => has_left_missing,
        FusedInt64Side::Right => has_right_missing,
    };

    // Left broadcast run values (one per run): i64 (preserved) or f64 (promoted).
    let left_run_values_i64 = |idx: usize| -> Option<Vec<i64>> {
        Some(
            left_run_positions
                .as_ref()?
                .iter()
                .zip(left_run_valid.as_ref()?.iter())
                .map(|(&lp, &valid)| if valid { spec_values[idx][lp] } else { 0 })
                .collect(),
        )
    };
    // Assemble columns in spec order, each a lazy lane.
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(spec_names.len());
    for (idx, (name, kind)) in spec_names.into_iter().zip(spec_kinds.iter()).enumerate() {
        let column = match kind {
            OuterLaneKind::SharedKey => {
                // Closed-form coalesced key: all-valid, bucket key repeated in
                // ascending bucket order. Lazy repeat-runs when the fanout pays.
                if output_len >= key_runs.len().saturating_mul(2) {
                    Column::from_i64_repeat_runs(key_runs.clone())
                } else {
                    let mut data = Vec::with_capacity(output_len);
                    for &(key, run_len) in &key_runs {
                        data.resize(data.len() + run_len, key);
                    }
                    Column::from_i64_values(data)
                }
            }
            OuterLaneKind::Lane(side) => match (side, promoted(*side)) {
                (FusedInt64Side::Left, false) => {
                    let Some(run_lens) = run_lens.as_ref() else {
                        return Ok(None);
                    };
                    let Some(run_values) = left_run_values_i64(idx) else {
                        return Ok(None);
                    };
                    Column::from_i64_repeat_values_run_lengths(run_values, Arc::clone(run_lens))
                }
                (FusedInt64Side::Left, true) => {
                    if left_run_positions.is_none()
                        && let (Some(left_witness), Some(right_witness)) =
                            (left_witness, right_witness)
                    {
                        Column::from_i64_nullable_dense_cycle_left_as_f64_with_sparse_validity(
                            Arc::clone(&spec_sources[idx]),
                            left_witness,
                            right_witness,
                            min_key,
                            span,
                            left_sparse_validity.clone(),
                            output_len,
                        )
                    } else {
                        let Some(run_lens) = run_lens.as_ref() else {
                            return Ok(None);
                        };
                        let Some(left_run_positions) = left_run_positions.as_ref() else {
                            return Ok(None);
                        };
                        let Some(left_run_valid) = left_run_valid.as_ref() else {
                            return Ok(None);
                        };
                        Column::from_i64_nullable_repeat_positions_as_f64_with_sparse_validity(
                            Arc::clone(&spec_sources[idx]),
                            Arc::clone(left_run_positions),
                            Arc::clone(left_run_valid),
                            Arc::clone(run_lens),
                            left_sparse_validity.clone(),
                            output_len,
                        )
                    }
                }
                (FusedInt64Side::Right, false) => {
                    let Some(right_positions_csr) = right_positions_csr.as_ref() else {
                        return Ok(None);
                    };
                    let Some(right_segments) = right_segments.as_ref() else {
                        return Ok(None);
                    };
                    let tape_i64 = right_positions_csr
                        .iter()
                        .map(|&pos| spec_values[idx][pos])
                        .collect();
                    Column::from_i64_repeated_slices_shared(
                        tape_i64,
                        Arc::clone(right_segments),
                        output_len,
                    )
                }
                (FusedInt64Side::Right, true) => {
                    if right_positions_csr.is_none()
                        && let (Some(left_witness), Some(right_witness)) =
                            (left_witness, right_witness)
                    {
                        Column::from_i64_nullable_dense_cycle_right_as_f64_with_sparse_validity(
                            Arc::clone(&spec_sources[idx]),
                            left_witness,
                            right_witness,
                            min_key,
                            span,
                            right_sparse_validity.clone(),
                            output_len,
                        )
                    } else {
                        let Some(right_positions_csr) = right_positions_csr.as_ref() else {
                            return Ok(None);
                        };
                        let Some(right_segments) = right_segments.as_ref() else {
                            return Ok(None);
                        };
                        Column::from_i64_nullable_repeated_positions_as_f64_with_sparse_validity(
                            Arc::clone(&spec_sources[idx]),
                            Arc::clone(right_positions_csr),
                            Arc::clone(right_segments),
                            right_sparse_validity.clone(),
                            output_len,
                        )
                    }
                }
            },
        };
        debug_assert_eq!(column.len(), output_len);
        insert_merged_output_column(&mut columns, &mut column_order, name, column)?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn build_single_key_dense_i64_right_all_matched_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    let mut specs = Vec::<FusedInt64OutputColumn<'_>>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let (values, side) = if left_key_name_set.contains(name.as_str())
            && shared_key_names.contains(name.as_str())
        {
            let right_key_col = right
                .columns()
                .get(right_on[0])
                .expect("right key column must exist");
            let Some(values) = right_key_col.as_i64_slice() else {
                return Ok(None);
            };
            (values, FusedInt64Side::Right)
        } else {
            let Some(values) = col.as_i64_slice() else {
                return Ok(None);
            };
            (values, FusedInt64Side::Left)
        };
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side,
            values,
        });
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Right,
            values,
        });
    }

    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    if right_keys.is_empty() {
        let mut columns = ColumnStore::new();
        let mut column_order = Vec::with_capacity(specs.len());
        for spec in specs {
            insert_merged_output_column(
                &mut columns,
                &mut column_order,
                spec.name,
                Column::from_i64_values(Vec::new()),
            )?;
        }
        return Ok(Some(MergedDataFrame {
            index: Index::new(Vec::new()),
            columns,
            column_order,
        }));
    }
    if left_keys.is_empty() {
        return Ok(None);
    }

    let mut min = left_keys[0];
    let mut max = left_keys[0];
    for &v in left_keys {
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
    }
    let span = (max as i128) - (min as i128) + 1;
    if span > (1i128 << 24) || span > 16 * (left_keys.len() as i128) {
        return Ok(None);
    }
    let range = span as usize;

    let mut offsets = vec![0usize; range + 1];
    for &v in left_keys {
        offsets[(v - min) as usize + 1] += 1;
    }
    for i in 0..range {
        offsets[i + 1] += offsets[i];
    }
    let mut positions = vec![0usize; left_keys.len()];
    let mut cursor = offsets.clone();
    for (pos, &v) in left_keys.iter().enumerate() {
        let bucket = (v - min) as usize;
        positions[cursor[bucket]] = pos;
        cursor[bucket] += 1;
    }

    let mut output_len = 0usize;
    for &v in right_keys {
        if v < min || v > max {
            return Ok(None);
        }
        let bucket = (v - min) as usize;
        let bucket_len = offsets[bucket + 1] - offsets[bucket];
        if bucket_len == 0 {
            return Ok(None);
        }
        let Some(new_output_len) = output_len.checked_add(bucket_len) else {
            return Ok(None);
        };
        output_len = new_output_len;
    }

    let mut output_data = specs
        .iter()
        .map(|_| Vec::<i64>::with_capacity(output_len))
        .collect::<Vec<_>>();
    for (right_pos, &v) in right_keys.iter().enumerate() {
        let bucket = (v - min) as usize;
        for &left_pos in &positions[offsets[bucket]..offsets[bucket + 1]] {
            for (out, spec) in output_data.iter_mut().zip(specs.iter()) {
                match spec.side {
                    FusedInt64Side::Left => out.push(spec.values[left_pos]),
                    FusedInt64Side::Right => out.push(spec.values[right_pos]),
                }
            }
        }
    }

    // Lazy unit-range output index: identical labels (0..output_len as
    // IndexLabel::Int64, materialized on demand), pre-proven unique and
    // ascending — skips the eager Vec<IndexLabel> build for huge join outputs.
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    for (spec, data) in specs.into_iter().zip(output_data) {
        debug_assert_eq!(data.len(), output_len);
        insert_merged_output_column(
            &mut columns,
            &mut column_order,
            spec.name,
            Column::from_i64_values(data),
        )?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn build_single_key_dense_i64_outer_all_matched_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    let Some(left_keys) = left_key.as_i64_slice() else {
        return Ok(None);
    };
    let Some(right_keys) = right_key.as_i64_slice() else {
        return Ok(None);
    };

    if left_keys.is_empty() != right_keys.is_empty() {
        return Ok(None);
    }
    let dense_domain = if left_keys.is_empty() {
        None
    } else {
        let left_witness = left_key
            .int64_dense_cycle_witness()
            .filter(|witness| witness.len == left_keys.len());
        let right_witness = right_key
            .int64_dense_cycle_witness()
            .filter(|witness| witness.len == right_keys.len());
        match (
            left_witness.and_then(dense_cycle_domain),
            right_witness.and_then(dense_cycle_domain),
        ) {
            (Some(left_domain), Some(right_domain)) => {
                if left_domain != right_domain {
                    return Ok(None);
                }
                Some(left_domain)
            }
            _ => {
                let min_max = |keys: &[i64]| {
                    let mut min_key = keys[0];
                    let mut max_key = keys[0];
                    for &key in &keys[1..] {
                        min_key = min_key.min(key);
                        max_key = max_key.max(key);
                    }
                    (min_key, max_key)
                };
                let (left_min_key, left_max_key) = min_max(left_keys);
                let (right_min_key, right_max_key) = min_max(right_keys);
                if left_min_key != right_min_key || left_max_key != right_max_key {
                    return Ok(None);
                }
                Some((left_min_key, left_max_key))
            }
        }
    };

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);

    let mut specs = Vec::<FusedInt64OutputColumn<'_>>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Left,
            values,
        });
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }
        let Some(values) = col.as_i64_slice() else {
            return Ok(None);
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push(FusedInt64OutputColumn {
            name: out_name,
            side: FusedInt64Side::Right,
            values,
        });
    }

    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    if left_keys.is_empty() || right_keys.is_empty() {
        if !left_keys.is_empty() || !right_keys.is_empty() {
            return Ok(None);
        }
        let mut columns = ColumnStore::new();
        let mut column_order = Vec::with_capacity(specs.len());
        for spec in specs {
            insert_merged_output_column(
                &mut columns,
                &mut column_order,
                spec.name,
                Column::from_i64_values(Vec::new()),
            )?;
        }
        return Ok(Some(MergedDataFrame {
            index: Index::new(Vec::new()),
            columns,
            column_order,
        }));
    }

    let (min_key, max_key) = dense_domain.expect("empty dense outer case returned above");

    let span = i128::from(max_key)
        .checked_sub(i128::from(min_key))
        .and_then(|span| span.checked_add(1));
    let Some(span) = span else {
        return Ok(None);
    };
    let row_count = left_keys.len().saturating_add(right_keys.len());
    let max_dense_span = row_count.saturating_mul(4).max(1024);
    if span > max_dense_span as i128 {
        return Ok(None);
    }
    let Ok(span) = usize::try_from(span) else {
        return Ok(None);
    };

    let mut left_buckets = (0..span).map(|_| Vec::<usize>::new()).collect::<Vec<_>>();
    let mut right_buckets = (0..span).map(|_| Vec::<usize>::new()).collect::<Vec<_>>();
    for (pos, &key) in left_keys.iter().enumerate() {
        let Ok(bucket) = usize::try_from(i128::from(key) - i128::from(min_key)) else {
            return Ok(None);
        };
        left_buckets[bucket].push(pos);
    }
    for (pos, &key) in right_keys.iter().enumerate() {
        let Ok(bucket) = usize::try_from(i128::from(key) - i128::from(min_key)) else {
            return Ok(None);
        };
        right_buckets[bucket].push(pos);
    }

    let mut output_len = 0usize;
    for (left_bucket, right_bucket) in left_buckets.iter().zip(right_buckets.iter()) {
        match (left_bucket.is_empty(), right_bucket.is_empty()) {
            (false, false) => {
                let Some(bucket_rows) = left_bucket.len().checked_mul(right_bucket.len()) else {
                    return Ok(None);
                };
                let Some(new_output_len) = output_len.checked_add(bucket_rows) else {
                    return Ok(None);
                };
                output_len = new_output_len;
            }
            (false, true) | (true, false) => return Ok(None),
            (true, true) => {}
        }
    }

    // Lazy unit-range output index: identical labels (0..output_len as
    // IndexLabel::Int64, materialized on demand), pre-proven unique and
    // ascending — skips the eager Vec<IndexLabel> build for huge join outputs.
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    for spec in specs {
        let FusedInt64OutputColumn { name, side, values } = spec;
        let mut data = Vec::<i64>::with_capacity(output_len);
        match side {
            FusedInt64Side::Left => {
                for (left_bucket, right_bucket) in left_buckets.iter().zip(right_buckets.iter()) {
                    if left_bucket.is_empty() {
                        continue;
                    }
                    let repeat_count = right_bucket.len();
                    for &left_pos in left_bucket {
                        let value = values[left_pos];
                        for _ in 0..repeat_count {
                            data.push(value);
                        }
                    }
                }
            }
            FusedInt64Side::Right => {
                for (left_bucket, right_bucket) in left_buckets.iter().zip(right_buckets.iter()) {
                    if left_bucket.is_empty() {
                        continue;
                    }
                    for _ in left_bucket {
                        for &right_pos in right_bucket {
                            data.push(values[right_pos]);
                        }
                    }
                }
            }
        }
        debug_assert_eq!(data.len(), output_len);
        insert_merged_output_column(
            &mut columns,
            &mut column_order,
            name,
            Column::from_i64_values(data),
        )?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

struct FixedDecimalUtf8Domain {
    prefix: Vec<u8>,
    decimal_width: usize,
    start: u64,
    len: usize,
}

impl FixedDecimalUtf8Domain {
    fn row_width(&self) -> usize {
        self.prefix.len() + self.decimal_width
    }
}

fn trailing_decimal_width(bytes: &[u8]) -> Option<usize> {
    let width = bytes
        .iter()
        .rev()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    (width > 0).then_some(width)
}

fn parse_decimal_u64(bytes: &[u8]) -> Option<u64> {
    let mut out = 0u64;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        out = out.checked_mul(10)?.checked_add(u64::from(byte - b'0'))?;
    }
    Some(out)
}

fn fixed_decimal_utf8_domain(bytes: &[u8], offsets: &[usize]) -> Option<FixedDecimalUtf8Domain> {
    let len = offsets.len().checked_sub(1)?;
    if len == 0 {
        return None;
    }

    let first = utf8_span(bytes, offsets, 0);
    let decimal_width = trailing_decimal_width(first)?;
    let prefix_len = first.len().checked_sub(decimal_width)?;
    let prefix = first[..prefix_len].to_vec();
    let start = parse_decimal_u64(&first[prefix_len..])?;
    let row_width = first.len();

    for row in 0..len {
        let span = utf8_span(bytes, offsets, row);
        if span.len() != row_width || !span.starts_with(&prefix) {
            return None;
        }
        let value = parse_decimal_u64(&span[prefix_len..])?;
        if value != start.checked_add(row as u64)? {
            return None;
        }
    }

    Some(FixedDecimalUtf8Domain {
        prefix,
        decimal_width,
        start,
        len,
    })
}

fn fixed_decimal_utf8_bucket(span: &[u8], domain: &FixedDecimalUtf8Domain) -> Option<usize> {
    if span.len() != domain.row_width() || !span.starts_with(&domain.prefix) {
        return None;
    }
    let value = parse_decimal_u64(&span[domain.prefix.len()..])?;
    let relative = value.checked_sub(domain.start)?;
    let bucket = usize::try_from(relative).ok()?;
    (bucket < domain.len).then_some(bucket)
}

enum FixedDecimalUtf8OuterLane<'a> {
    SharedKey,
    LeftF64(&'a [f64]),
    RightF64(&'a [f64]),
    LeftI64(&'a [i64]),
    RightI64(&'a [i64]),
}

fn build_single_key_fixed_decimal_utf8_outer_all_matched_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key: &Column,
    right_key: &Column,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<Option<MergedDataFrame>, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);

    if left_on[0] != right_on[0] {
        return Ok(None);
    }

    let Some((left_bytes, left_offsets)) = left_key.as_utf8_contiguous() else {
        return Ok(None);
    };
    let Some((right_bytes, right_offsets)) = right_key.as_utf8_contiguous() else {
        return Ok(None);
    };
    let left_len = left_offsets.len().saturating_sub(1);
    let right_len = right_offsets.len().saturating_sub(1);
    if left_len == 0 || right_len == 0 {
        return Ok(None);
    }

    let Some(domain) = fixed_decimal_utf8_domain(right_bytes, right_offsets) else {
        return Ok(None);
    };

    let mut counts = vec![0usize; right_len];
    let mut left_buckets = Vec::<usize>::with_capacity(left_len);
    for left_pos in 0..left_len {
        let span = utf8_span(left_bytes, left_offsets, left_pos);
        let Some(bucket) = fixed_decimal_utf8_bucket(span, &domain) else {
            return Ok(None);
        };
        counts[bucket] = counts[bucket].checked_add(1).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(
                "merge output row count overflowed".to_owned(),
            ))
        })?;
        left_buckets.push(bucket);
    }
    if counts.contains(&0) {
        return Ok(None);
    }

    let mut offsets = Vec::with_capacity(right_len + 1);
    offsets.push(0usize);
    for &count in &counts {
        offsets.push(offsets.last().copied().unwrap_or(0) + count);
    }
    let output_len = offsets[right_len];
    let mut left_positions = vec![0usize; output_len];
    let mut cursor = offsets[..right_len].to_vec();
    for (left_pos, &bucket) in left_buckets.iter().enumerate() {
        let out = cursor[bucket];
        left_positions[out] = left_pos;
        cursor[bucket] += 1;
    }

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let shared_key_names = [left_on[0]].into_iter().collect::<HashSet<&str>>();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let mut specs = Vec::<(String, FixedDecimalUtf8OuterLane<'_>)>::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let lane = if name.as_str() == left_on[0] {
            FixedDecimalUtf8OuterLane::SharedKey
        } else if let Some(values) = col.as_f64_slice() {
            FixedDecimalUtf8OuterLane::LeftF64(values)
        } else if let Some(values) = col.as_i64_slice() {
            FixedDecimalUtf8OuterLane::LeftI64(values)
        } else {
            return Ok(None);
        };
        let out_name = if name.as_str() == left_on[0] {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push((out_name, lane));
    }
    for name in right.column_names() {
        if name.as_str() == right_on[0] {
            continue;
        }
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        let lane = if let Some(values) = col.as_f64_slice() {
            FixedDecimalUtf8OuterLane::RightF64(values)
        } else if let Some(values) = col.as_i64_slice() {
            FixedDecimalUtf8OuterLane::RightI64(values)
        } else {
            return Ok(None);
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push((out_name, lane));
    }

    let run_lens: Arc<[usize]> = Arc::from(counts.clone());
    let index = Index::new_known_unique_int64_unit_range(0, output_len);
    let mut columns = ColumnStore::new();
    let mut column_order = Vec::with_capacity(specs.len());
    for (name, lane) in specs {
        let column = match lane {
            FixedDecimalUtf8OuterLane::SharedKey => {
                let row_width = domain.row_width();
                let mut bytes = Vec::with_capacity(output_len.saturating_mul(row_width));
                let mut out_offsets = Vec::with_capacity(output_len + 1);
                out_offsets.push(0);
                for (bucket, &count) in counts.iter().enumerate() {
                    let span = utf8_span(right_bytes, right_offsets, bucket);
                    for _ in 0..count {
                        bytes.extend_from_slice(span);
                        out_offsets.push(bytes.len());
                    }
                }
                Column::from_utf8_contiguous(bytes, out_offsets)
            }
            FixedDecimalUtf8OuterLane::LeftF64(values) => {
                let data = left_positions.iter().map(|&pos| values[pos]).collect();
                Column::from_f64_values_all_valid_unchecked(data)
            }
            FixedDecimalUtf8OuterLane::RightF64(values) => {
                let run_values = (0..right_len).map(|bucket| values[bucket]).collect();
                Column::from_f64_repeat_values_run_lengths(run_values, Arc::clone(&run_lens))
            }
            FixedDecimalUtf8OuterLane::LeftI64(values) => {
                let data = left_positions.iter().map(|&pos| values[pos]).collect();
                Column::from_i64_values(data)
            }
            FixedDecimalUtf8OuterLane::RightI64(values) => {
                let run_values = (0..right_len).map(|bucket| values[bucket]).collect();
                Column::from_i64_repeat_values_run_lengths(run_values, Arc::clone(&run_lens))
            }
        };
        debug_assert_eq!(column.len(), output_len);
        insert_merged_output_column(&mut columns, &mut column_order, name, column)?;
    }

    Ok(Some(MergedDataFrame {
        index,
        columns,
        column_order,
    }))
}

fn build_single_key_inner_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: &[usize],
    right_positions: &[usize],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    if left_on.len() == 1
        && left_positions.len() == left.len()
        && left.len() >= 2
        && left_positions.iter().enumerate().any(|(i, &l)| l != i)
        && let Some(left_key_col) = left.column(left_on[0])
    {
        let mut left_perm = left_positions.to_vec();
        let mut right_perm = right_positions.to_vec();
        permute_inner_merge_equal_left_len_positions(
            &[left_key_col],
            &mut left_perm,
            &mut right_perm,
        );
        return build_single_key_inner_merge_output_with_selections(
            left,
            right,
            left_on,
            right_on,
            PositionSelection::Positions(&left_perm),
            PositionSelection::Positions(&right_perm),
            suffixes,
        );
    }
    build_single_key_inner_merge_output_with_selections(
        left,
        right,
        left_on,
        right_on,
        PositionSelection::Positions(left_positions),
        PositionSelection::Positions(right_positions),
        suffixes,
    )
}

fn build_single_key_inner_contiguous_no_overlap_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: PositionSelection<'_>,
    right_positions: PositionSelection<'_>,
) -> Option<MergedDataFrame> {
    let (
        PositionSelection::ContiguousRange {
            start: left_start,
            len,
        },
        PositionSelection::ContiguousRange {
            start: right_start,
            len: right_len,
        },
    ) = (left_positions, right_positions)
    else {
        return None;
    };
    if left_on[0] != right_on[0] || len != right_len {
        return None;
    }

    let left_col_names = left.column_names();
    let right_col_names = right.column_names();
    if left_col_names.iter().any(|left_name| {
        left_name.as_str() != left_on[0]
            && right_col_names
                .iter()
                .any(|right_name| right_name.as_str() == left_name.as_str())
    }) {
        return None;
    }

    let mut columns = ColumnStore::new();
    let mut column_order =
        Vec::with_capacity(left_col_names.len() + right_col_names.len().saturating_sub(1));
    let left_selection = PositionSelection::ContiguousRange {
        start: left_start,
        len,
    };
    let right_selection = PositionSelection::ContiguousRange {
        start: right_start,
        len,
    };

    for name in left_col_names.iter().copied() {
        let column = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let output_column = if name.as_str() == left_on[0] {
            take_lower_hex_sequence_range(column, left_start, len)
                .unwrap_or_else(|| take_position_selection_typed(column, left_selection))
        } else {
            take_position_selection_typed(column, left_selection)
        };
        column_order.push(name.clone());
        let previous = columns.insert(name.clone(), output_column);
        debug_assert!(previous.is_none());
    }
    for name in right_col_names.iter().copied() {
        if name.as_str() == right_on[0] {
            continue;
        }
        let column = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        column_order.push(name.clone());
        let previous = columns.insert(
            name.clone(),
            take_position_selection_typed(column, right_selection),
        );
        debug_assert!(previous.is_none());
    }

    Some(MergedDataFrame {
        index: Index::new_known_unique_int64_unit_range(0, len),
        columns,
        column_order,
    })
}

fn build_single_key_inner_merge_output_with_selections(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: PositionSelection<'_>,
    right_positions: PositionSelection<'_>,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left_positions.len(), right_positions.len());

    if let Some(merged) = build_single_key_inner_contiguous_no_overlap_output(
        left,
        right,
        left_on,
        right_on,
        left_positions,
        right_positions,
    ) {
        return Ok(merged);
    }

    let n = left_positions.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);

    let left_col_names = left.column_names();
    let right_col_names = right.column_names();
    let use_linear_name_lookup =
        left_col_names.len() + right_col_names.len() <= SMALL_SCHEMA_LINEAR_COLUMN_LOOKUP_LIMIT;
    let left_hashed_col_names = (!use_linear_name_lookup).then(|| {
        left_col_names
            .iter()
            .map(|name| name.as_str())
            .collect::<HashSet<_>>()
    });
    let right_hashed_col_names = (!use_linear_name_lookup).then(|| {
        right_col_names
            .iter()
            .map(|name| name.as_str())
            .collect::<HashSet<_>>()
    });
    let shared_key_name = (left_on[0] == right_on[0]).then_some(left_on[0]);
    let mut overlapping_names = left_col_names
        .iter()
        .filter_map(|name| {
            let name = name.as_str();
            (Some(name) != shared_key_name
                && column_name_lookup_contains(
                    &right_col_names,
                    right_hashed_col_names.as_ref(),
                    name,
                ))
            .then(|| name.to_owned())
        })
        .collect::<Vec<_>>();
    overlapping_names.sort();
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    // Resolve output column specs in order (name/suffix resolution is cheap),
    // then gather them. Each output column is an independent typed gather over
    // the position vector, so wide/large outputs build every column in parallel
    // (one column per worker) — the same disjoint-fill pattern as the dense-i64
    // fused builder (br-frankenpandas-j3jnd). Bit-identical to the serial loop:
    // identical per-column take_positions_typed result, inserted in spec order.
    let mut specs: Vec<(String, &Column, PositionSelection<'_>)> = Vec::new();
    for name in left_col_names.iter().copied() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if name.as_str() == left_on[0] {
            name.clone()
        } else if column_name_lookup_contains(
            &right_col_names,
            right_hashed_col_names.as_ref(),
            name.as_str(),
        ) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        specs.push((out_name, col, left_positions));
    }
    for name in right_col_names.iter().copied() {
        if name.as_str() == right_on[0] && shared_key_name == Some(name.as_str()) {
            continue;
        }
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        let out_name = if column_name_lookup_contains(
            &left_col_names,
            left_hashed_col_names.as_ref(),
            name.as_str(),
        ) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        specs.push((out_name, col, right_positions));
    }

    let built: Vec<Column> = {
        let thread_count = join_parallel_thread_count();
        if specs.len() > 1 && n >= DENSE_I64_INNER_PARALLEL_MIN_VALUES && thread_count > 1 {
            let mut slots: Vec<Option<Column>> = (0..specs.len()).map(|_| None).collect();
            let chunk = specs.len().div_ceil(thread_count).max(1);
            std::thread::scope(|scope| {
                for (spec_chunk, slot_chunk) in specs.chunks(chunk).zip(slots.chunks_mut(chunk)) {
                    scope.spawn(move || {
                        for ((_, col, positions), slot) in spec_chunk.iter().zip(slot_chunk) {
                            *slot = Some(take_position_selection_typed(col, *positions));
                        }
                    });
                }
            });
            slots
                .into_iter()
                .map(|c| c.expect("every spec column must be built"))
                .collect()
        } else {
            specs
                .iter()
                .map(|(_, col, positions)| take_position_selection_typed(col, *positions))
                .collect()
        }
    };

    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::with_capacity(specs.len());
    for ((out_name, _, _), column) in specs.into_iter().zip(built) {
        insert_merged_output_column(&mut columns, &mut column_order, out_name, column)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_dense_left_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left_positions.len(), right_positions.len());

    let n = left_positions.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let output = col.reindex_by_positions(left_positions)?;
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }

        let reindexed = reindex_join_column_with_invented_gap(col, right_positions)?;
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_ordered_unique_left_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    right_positions: &[Option<usize>],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left.len(), right_positions.len());

    let n = left.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();
    let mut identity_positions = None;

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;
    // Building the shared Utf8 gather plan is O(output_rows): it scans every
    // optional position and, for a non-contiguous match pattern, allocates an
    // additional position tape plus validity bitmap. Most ordered Int64 joins
    // have only numeric payloads, where every column ignores that plan and uses
    // its typed reindexer. Defer the work until the first Utf8 payload actually
    // asks for it; subsequent Utf8 columns still share the single immutable
    // plan exactly as before.
    let right_utf8_plan: OnceLock<Option<SharedOptionalUtf8GatherPlan>> = OnceLock::new();

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let output = identity_merge_column(col, n, &mut identity_positions);
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }

        let reindexed = if col.dtype() == DType::Utf8 {
            let utf8_plan = right_utf8_plan
                .get_or_init(|| shared_optional_utf8_gather_plan(right_positions, right.len()))
                .as_ref();
            reindex_with_shared_utf8_plan(col, right_positions, utf8_plan)?
        } else {
            reindex_join_column_with_invented_gap(col, right_positions)?
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_ordered_unique_right_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: &[Option<usize>],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(right.len(), left_positions.len());

    let n = right.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();
    let mut identity_positions = None;

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let output = if left_key_name_set.contains(name.as_str())
            && shared_key_names.contains(name.as_str())
        {
            let right_key_col = right
                .columns()
                .get(right_on[0])
                .expect("right key column must exist");
            identity_merge_column(right_key_col, n, &mut identity_positions)
        } else {
            reindex_join_column_with_invented_gap(col, left_positions)?
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }

        let reindexed = identity_merge_column(col, n, &mut identity_positions);
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_dense_right_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left_positions.len(), right_positions.len());

    let n = left_positions.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = if left_on[0] == right_on[0] {
        [left_on[0]].into_iter().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let output = if left_key_name_set.contains(name.as_str())
            && shared_key_names.contains(name.as_str())
        {
            let right_key_col = right
                .columns()
                .get(right_on[0])
                .expect("right key column must exist");
            right_key_col.reindex_by_positions(right_positions)?
        } else {
            reindex_join_column_with_invented_gap(col, left_positions)?
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str()) && shared_key_names.contains(name.as_str()) {
            continue;
        }

        let reindexed = col.reindex_by_positions(right_positions)?;
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_ordered_unique_outer_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_positions: &[Option<usize>],
    right_positions: &[Option<usize>],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left_positions.len(), right_positions.len());

    let n = left_positions.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();

    let mut shared_name_positions = HashMap::<&str, (usize, usize)>::new();
    if left_on[0] == right_on[0] {
        shared_name_positions.insert(left_on[0], (0, 0));
    }
    let shared_key_names = shared_name_positions
        .keys()
        .copied()
        .collect::<HashSet<&str>>();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    let mut left_take_positions = Vec::with_capacity(n);
    let mut right_take_positions = Vec::with_capacity(n);
    let mut all_positions_present = true;
    for (left_pos, right_pos) in left_positions.iter().zip(right_positions.iter()) {
        let (Some(left_pos), Some(right_pos)) = (*left_pos, *right_pos) else {
            all_positions_present = false;
            break;
        };
        left_take_positions.push(left_pos);
        right_take_positions.push(right_pos);
    }
    let all_present_take_positions =
        all_positions_present.then_some((left_take_positions, right_take_positions));
    let all_present_left_positions = all_present_take_positions
        .as_ref()
        .map(|(positions, _)| positions.as_slice());
    let all_present_right_positions = all_present_take_positions
        .as_ref()
        .map(|(_, positions)| positions.as_slice());
    let left_has_utf8 = left
        .columns()
        .values()
        .any(|column| column.dtype() == DType::Utf8);
    let right_has_utf8 = right
        .columns()
        .values()
        .any(|column| column.dtype() == DType::Utf8);
    let left_utf8_plan = (left_has_utf8 && all_present_left_positions.is_none())
        .then(|| shared_optional_utf8_gather_plan(left_positions, left.len()))
        .flatten();
    let right_utf8_plan = (right_has_utf8 && all_present_right_positions.is_none())
        .then(|| shared_optional_utf8_gather_plan(right_positions, right.len()))
        .flatten();

    // Per-column output build is INDEPENDENT across columns and was the serial
    // hot phase of the join (~10.5ms of str_outer_join's reindex assembly at
    // n=150000, 12 Utf8 value columns). Build an ordered list of column specs
    // (cheap), compute each column — the O(output) `reindex_join_column_with_invented_gap`
    // gather / take / key-coalesce — across workers, then insert in the SAME
    // first-seen order (br-frankenpandas-uza04.102). Byte-identical: each output
    // column is the same values in the same row order, inserted in the same
    // left-then-right column order, so `columns`/`column_order` are unchanged.
    enum ColBuild<'a> {
        KeyCoalesce {
            left_key_col: &'a Column,
            right_key_col: &'a Column,
        },
        Reindex {
            col: &'a Column,
            positions: &'a [Option<usize>],
            utf8_plan: Option<&'a SharedOptionalUtf8GatherPlan>,
        },
        Take {
            col: &'a Column,
            present: &'a [usize],
        },
    }
    let mut jobs: Vec<(String, ColBuild<'_>)> = Vec::new();
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        if left_key_name_set.contains(name.as_str()) {
            if let Some((left_key_idx, right_key_idx)) = shared_name_positions.get(name.as_str()) {
                let left_key_col = left
                    .columns()
                    .get(left_on[*left_key_idx])
                    .expect("left key column must exist");
                let spec = if let Some(positions) = all_present_left_positions {
                    ColBuild::Take {
                        col: left_key_col,
                        present: positions,
                    }
                } else {
                    let right_key_col = right
                        .columns()
                        .get(right_on[*right_key_idx])
                        .expect("right key column must exist");
                    ColBuild::KeyCoalesce {
                        left_key_col,
                        right_key_col,
                    }
                };
                jobs.push((name.clone(), spec));
            } else {
                let spec = if let Some(positions) = all_present_left_positions {
                    ColBuild::Take {
                        col,
                        present: positions,
                    }
                } else {
                    ColBuild::Reindex {
                        col,
                        positions: left_positions,
                        utf8_plan: left_utf8_plan.as_ref(),
                    }
                };
                jobs.push((name.clone(), spec));
            }
            continue;
        }
        let spec = if let Some(positions) = all_present_left_positions {
            ColBuild::Take {
                col,
                present: positions,
            }
        } else {
            ColBuild::Reindex {
                col,
                positions: left_positions,
                utf8_plan: left_utf8_plan.as_ref(),
            }
        };
        let out_name = if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        jobs.push((out_name, spec));
    }
    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str())
            && shared_name_positions.contains_key(name.as_str())
        {
            continue;
        }
        let spec = if let Some(positions) = all_present_right_positions {
            ColBuild::Take {
                col,
                present: positions,
            }
        } else {
            ColBuild::Reindex {
                col,
                positions: right_positions,
                utf8_plan: right_utf8_plan.as_ref(),
            }
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        jobs.push((out_name, spec));
    }

    let compute = |spec: &ColBuild<'_>| -> Result<Column, JoinError> {
        match spec {
            ColBuild::KeyCoalesce {
                left_key_col,
                right_key_col,
            } => {
                if let Some(column) = coalesce_temporal_i64_key_column(
                    left_key_col,
                    right_key_col,
                    left_positions,
                    right_positions,
                ) {
                    return Ok(column);
                }
                if let (Some(left_keys), Some(right_keys)) =
                    (left_key_col.as_i64_slice(), right_key_col.as_i64_slice())
                {
                    let mut data = Vec::with_capacity(left_positions.len());
                    let mut all_positions_valid = true;
                    for (left_pos, right_pos) in left_positions.iter().zip(right_positions.iter()) {
                        match (*left_pos, *right_pos) {
                            (Some(pos), _) if pos < left_keys.len() => data.push(left_keys[pos]),
                            (None, Some(pos)) if pos < right_keys.len() => {
                                data.push(right_keys[pos])
                            }
                            _ => {
                                all_positions_valid = false;
                                break;
                            }
                        }
                    }
                    if all_positions_valid {
                        return Ok(Column::from_i64_values(data));
                    }
                }

                let values = left_positions
                    .iter()
                    .zip(right_positions.iter())
                    .map(|(left_pos, right_pos)| match (left_pos, right_pos) {
                        (Some(pos), _) => left_key_col.values()[*pos].clone(),
                        (None, Some(pos)) => right_key_col.values()[*pos].clone(),
                        (None, None) => fp_types::Scalar::Null(fp_types::NullKind::Null),
                    })
                    .collect::<Vec<_>>();
                Ok(Column::from_values(values)?)
            }
            ColBuild::Reindex {
                col,
                positions,
                utf8_plan,
            } => reindex_outer_with_shared_utf8_plan(col, positions, *utf8_plan),
            ColBuild::Take { col, present } => Ok(take_positions_typed(col, present)),
        }
    };

    let worker_count = fp_columnar::cached_available_parallelism()
        .min(64)
        .min(jobs.len().max(1));
    let computed: Vec<Result<Column, JoinError>> = if worker_count >= 2 && jobs.len() >= 2 {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let jobs_ref = &jobs;
        let compute_ref = &compute;
        let mut slots: Vec<Option<Result<Column, JoinError>>> =
            (0..jobs.len()).map(|_| None).collect();
        let parts = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(worker_count);
            for _ in 0..worker_count {
                let next = &next;
                handles.push(scope.spawn(move || {
                    let mut out: Vec<(usize, Result<Column, JoinError>)> = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= jobs_ref.len() {
                            break;
                        }
                        out.push((i, compute_ref(&jobs_ref[i].1)));
                    }
                    out
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().expect("join assembly worker panicked"))
                .collect::<Vec<_>>()
        });
        for part in parts {
            for (i, r) in part {
                slots[i] = Some(r);
            }
        }
        slots
            .into_iter()
            .map(|s| s.expect("every output column computed"))
            .collect()
    } else {
        jobs.iter().map(|(_, spec)| compute(spec)).collect()
    };

    for ((out_name, _), col_res) in jobs.into_iter().zip(computed) {
        insert_merged_output_column(&mut columns, &mut column_order, out_name, col_res?)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

fn build_single_key_ordered_identity_inner_merge_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_on.len(), 1);
    debug_assert_eq!(right_on.len(), 1);
    debug_assert_eq!(left_on[0], right_on[0]);

    let n = left.len();
    debug_assert_eq!(n, right.len());
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();
    let mut identity_positions = None;

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();
    let shared_key_names = left_on.iter().copied().collect::<HashSet<&str>>();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        let out_name = if left_key_name_set.contains(name.as_str()) {
            name.clone()
        } else if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        let output = identity_merge_column(col, n, &mut identity_positions);
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    for name in right.column_names() {
        if right_key_name_set.contains(name.as_str()) {
            continue;
        }

        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        let output = identity_merge_column(col, n, &mut identity_positions);
        insert_merged_output_column(&mut columns, &mut column_order, out_name, output)?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

/// Hash-free inner-join position build for two all-valid, bounded-range Int64
/// key columns. Replaces the `FxHashMap<&JoinKeyComponent, _>` build+probe with
/// a counting-sort / CSR direct-address table indexed by `key - min`.
///
/// Bit-identical to the hash path's emitted `(left_pos, right_pos)` pairs: the
/// hash path buckets right positions in *insertion* order (ascending position),
/// and this CSR fill also writes right positions in ascending-position order,
/// so for every left row the matched right rows are emitted in the same order;
/// left rows are still probed in ascending order. All-valid Int64 keys map to
/// `Present(IndexLabel::Int64(v))` in the hash path, whose equality is plain
/// `i64 ==`, so membership/equality semantics are identical. A left key outside
/// the right key span matches nothing in either path. Returns `None` (caller
/// falls back to the hash path) for non-Int64, any-missing, or wide-span keys.
fn dense_int64_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let left = left_key.as_i64_slice()?;
    let right = right_key.as_i64_slice()?;
    dense_i64_inner_positions_slices(left, right)
}

/// Typed single-key INNER positions for all-valid temporal columns. Datetime64
/// and Timedelta64 both store exact nanoseconds in `i64`; matching those raw
/// values is identical to matching their same-variant `IndexLabel` wrappers.
///
/// The fast path requires equal temporal dtypes and rejects NaT explicitly.
/// Ordered inputs validate each newly reached value while intersecting, instead
/// of pre-scanning both slices for NaT and strict ordering. Nullable keys
/// therefore fall through to the Scalar oracle, preserving its Missing-to-
/// Missing join behavior. Output construction still gathers the original
/// temporal key column, so dtype and value representation are kept.
fn temporal_i64_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    if !left_key.validity().all() || !right_key.validity().all() {
        return None;
    }

    let (left, right, nat) = match (left_key.dtype(), right_key.dtype()) {
        (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
            if left_tz == right_tz =>
        {
            (
                left_key.as_datetime64_slice()?,
                right_key.as_datetime64_slice()?,
                fp_types::Timestamp::NAT,
            )
        }
        (DType::Timedelta64, DType::Timedelta64) => (
            left_key.as_timedelta64_slice()?,
            right_key.as_timedelta64_slice()?,
            fp_types::Timedelta::NAT,
        ),
        _ => return None,
    };
    let mut left_positions = Vec::with_capacity(left.len().min(right.len()));
    let mut right_positions = Vec::with_capacity(left_positions.capacity());
    let (mut left_idx, mut right_idx) = (0usize, 0usize);
    let mut ordered = newly_reached_temporal_i64_value_is_strict(left, 0, nat)
        && newly_reached_temporal_i64_value_is_strict(right, 0, nat);
    while ordered && left_idx < left.len() && right_idx < right.len() {
        match left[left_idx].cmp(&right[right_idx]) {
            Ordering::Equal => {
                left_positions.push(left_idx);
                right_positions.push(right_idx);
                left_idx += 1;
                right_idx += 1;
                ordered = newly_reached_temporal_i64_value_is_strict(left, left_idx, nat)
                    && newly_reached_temporal_i64_value_is_strict(right, right_idx, nat);
            }
            Ordering::Less => {
                left_idx += 1;
                ordered = newly_reached_temporal_i64_value_is_strict(left, left_idx, nat);
            }
            Ordering::Greater => {
                right_idx += 1;
                ordered = newly_reached_temporal_i64_value_is_strict(right, right_idx, nat);
            }
        }
    }
    while ordered && left_idx < left.len() {
        left_idx += 1;
        ordered = newly_reached_temporal_i64_value_is_strict(left, left_idx, nat);
    }
    while ordered && right_idx < right.len() {
        right_idx += 1;
        ordered = newly_reached_temporal_i64_value_is_strict(right, right_idx, nat);
    }
    if ordered {
        return Some((left_positions, right_positions));
    }

    if left.contains(&nat) || right.contains(&nat) {
        return None;
    }

    dense_i64_inner_positions_slices(left, right)
        .or_else(|| Some(hash_i64_inner_positions_slices(left, right)))
}

/// Typed single-key LEFT positions for all-valid temporal columns. The ordered
/// unique case uses a two-pointer match scan; remaining shapes hash the raw
/// nanoseconds. Both emit left-major rows and ascending right positions per
/// key, exactly matching the generic Scalar planner. Nullable keys and NaT
/// retain that planner's Missing-key behavior by declining this path.
fn temporal_i64_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    if !left_key.validity().all() || !right_key.validity().all() {
        return None;
    }

    let (left, right, nat) = match (left_key.dtype(), right_key.dtype()) {
        (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
            if left_tz == right_tz =>
        {
            (
                left_key.as_datetime64_slice()?,
                right_key.as_datetime64_slice()?,
                fp_types::Timestamp::NAT,
            )
        }
        (DType::Timedelta64, DType::Timedelta64) => (
            left_key.as_timedelta64_slice()?,
            right_key.as_timedelta64_slice()?,
            fp_types::Timedelta::NAT,
        ),
        _ => return None,
    };
    if left.contains(&nat) || right.contains(&nat) {
        return None;
    }

    if left.windows(2).all(|pair| pair[0] < pair[1])
        && right.windows(2).all(|pair| pair[0] < pair[1])
    {
        let left_positions = (0..left.len()).map(Some).collect::<Vec<_>>();
        let mut right_positions = Vec::with_capacity(left.len());
        let mut right_idx = 0usize;
        for &left_value in left {
            while right_idx < right.len() && right[right_idx] < left_value {
                right_idx += 1;
            }
            right_positions.push(
                (right_idx < right.len()
                    && matches!(right[right_idx].cmp(&left_value), Ordering::Equal))
                .then_some(right_idx),
            );
        }
        return Some((left_positions, right_positions));
    }

    if right.is_empty() {
        return Some(((0..left.len()).map(Some).collect(), vec![None; left.len()]));
    }
    let mut right_map = FxHashMap::<i64, JoinPositionBucket>::with_capacity_and_hasher(
        right.len(),
        Default::default(),
    );
    for (pos, &key) in right.iter().enumerate() {
        right_map.entry(key).or_default().push(pos);
    }
    let mut left_positions = Vec::<Option<usize>>::with_capacity(left.len());
    let mut right_positions = Vec::<Option<usize>>::with_capacity(left.len());
    for (left_pos, &key) in left.iter().enumerate() {
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions))
}

#[inline]
fn newly_reached_temporal_i64_value_is_strict(values: &[i64], idx: usize, nat: i64) -> bool {
    let Some(&value) = values.get(idx) else {
        return true;
    };
    value != nat && (idx == 0 || values[idx - 1] < value)
}

/// Ordered-unique single-key RIGHT matches for all-valid temporal columns.
/// Datetime64 and Timedelta64 both store exact nanoseconds in `i64`, so a
/// monotone two-pointer scan produces the same optional left position per
/// right row as the generic Scalar planner without materializing either key.
/// Each newly reached value is validated for NaT and strict ordering during
/// that scan, avoiding separate input pre-scans. Nullable, NaT-bearing,
/// duplicate, unsorted, or mixed-dtype keys decline.
fn ordered_unique_temporal_i64_right_match_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<Vec<Option<usize>>> {
    if !left_key.validity().all() || !right_key.validity().all() {
        return None;
    }

    let (left, right, nat) = match (left_key.dtype(), right_key.dtype()) {
        (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
            if left_tz == right_tz =>
        {
            (
                left_key.as_datetime64_slice()?,
                right_key.as_datetime64_slice()?,
                fp_types::Timestamp::NAT,
            )
        }
        (DType::Timedelta64, DType::Timedelta64) => (
            left_key.as_timedelta64_slice()?,
            right_key.as_timedelta64_slice()?,
            fp_types::Timedelta::NAT,
        ),
        _ => return None,
    };
    if !newly_reached_temporal_i64_value_is_strict(left, 0, nat) {
        return None;
    }

    let mut left_positions = Vec::with_capacity(right.len());
    let mut left_idx = 0usize;
    for (right_idx, &right_value) in right.iter().enumerate() {
        if !newly_reached_temporal_i64_value_is_strict(right, right_idx, nat) {
            return None;
        }
        while left_idx < left.len() && left[left_idx] < right_value {
            left_idx += 1;
            if !newly_reached_temporal_i64_value_is_strict(left, left_idx, nat) {
                return None;
            }
        }
        left_positions.push(
            (left_idx < left.len() && matches!(left[left_idx].cmp(&right_value), Ordering::Equal))
                .then_some(left_idx),
        );
    }
    while left_idx < left.len() {
        left_idx += 1;
        if !newly_reached_temporal_i64_value_is_strict(left, left_idx, nat) {
            return None;
        }
    }
    Some(left_positions)
}

/// Ordered-unique single-key OUTER union for all-valid temporal columns.
/// Datetime64 and Timedelta64 ordering is their raw nanosecond ordering, so a
/// three-way merge produces the same key-sorted optional position tapes as the
/// generic Scalar planner without materializing either input key for position
/// planning. Each newly reached value is validated for NaT and strict ordering
/// inside that merge, avoiding separate input pre-scans. Nullable, NaT-bearing,
/// duplicate, unsorted, or mixed-dtype keys decline.
fn ordered_unique_temporal_i64_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    if !left_key.validity().all() || !right_key.validity().all() {
        return None;
    }

    let (left, right, nat) = match (left_key.dtype(), right_key.dtype()) {
        (DType::Datetime64 { tz: left_tz }, DType::Datetime64 { tz: right_tz })
            if left_tz == right_tz =>
        {
            (
                left_key.as_datetime64_slice()?,
                right_key.as_datetime64_slice()?,
                fp_types::Timestamp::NAT,
            )
        }
        (DType::Timedelta64, DType::Timedelta64) => (
            left_key.as_timedelta64_slice()?,
            right_key.as_timedelta64_slice()?,
            fp_types::Timedelta::NAT,
        ),
        _ => return None,
    };
    if !newly_reached_temporal_i64_value_is_strict(left, 0, nat)
        || !newly_reached_temporal_i64_value_is_strict(right, 0, nat)
    {
        return None;
    }

    let capacity = left.len().saturating_add(right.len());
    let mut left_positions = Vec::<Option<usize>>::with_capacity(capacity);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(capacity);
    let (mut left_idx, mut right_idx) = (0usize, 0usize);
    while left_idx < left.len() && right_idx < right.len() {
        match left[left_idx].cmp(&right[right_idx]) {
            Ordering::Equal => {
                left_positions.push(Some(left_idx));
                right_positions.push(Some(right_idx));
                left_idx += 1;
                right_idx += 1;
                if !newly_reached_temporal_i64_value_is_strict(left, left_idx, nat)
                    || !newly_reached_temporal_i64_value_is_strict(right, right_idx, nat)
                {
                    return None;
                }
            }
            Ordering::Less => {
                left_positions.push(Some(left_idx));
                right_positions.push(None);
                left_idx += 1;
                if !newly_reached_temporal_i64_value_is_strict(left, left_idx, nat) {
                    return None;
                }
            }
            Ordering::Greater => {
                left_positions.push(None);
                right_positions.push(Some(right_idx));
                right_idx += 1;
                if !newly_reached_temporal_i64_value_is_strict(right, right_idx, nat) {
                    return None;
                }
            }
        }
    }
    while left_idx < left.len() {
        left_positions.push(Some(left_idx));
        right_positions.push(None);
        left_idx += 1;
        if !newly_reached_temporal_i64_value_is_strict(left, left_idx, nat) {
            return None;
        }
    }
    while right_idx < right.len() {
        left_positions.push(None);
        right_positions.push(Some(right_idx));
        right_idx += 1;
        if !newly_reached_temporal_i64_value_is_strict(right, right_idx, nat) {
            return None;
        }
    }
    Some((left_positions, right_positions))
}

/// Core counting-sort/CSR inner-join over two `i64` key slices (see
/// [`dense_int64_inner_positions`]). Emits `(left_pos, right_pos)` pairs with
/// right positions ascending per left key, left probed ascending — matching the
/// hash path's bucket-insertion order. Returns `None` for a span wider than the
/// bounded direct-address gate so the caller falls back to hashing.
fn dense_i64_inner_positions_slices(
    left: &[i64],
    right: &[i64],
) -> Option<(Vec<usize>, Vec<usize>)> {
    if right.is_empty() || left.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }

    let mut min = right[0];
    let mut max = right[0];
    for &v in right {
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
    }
    // Bounded-span gate (mirrors the fp-columnar direct-address tally gates):
    // the dense table costs O(span) memory, so only take it when the span is
    // small in absolute terms AND relative to the build (right) side.
    let span = (max as i128) - (min as i128) + 1;
    if span > (1i128 << 24) || span > 16 * (right.len() as i128) {
        return None;
    }
    let range = span as usize;

    // CSR build over the right side: counts -> exclusive-prefix offsets ->
    // positions filled in ascending right-position order.
    let mut offsets = vec![0usize; range + 1];
    for &v in right {
        offsets[(v - min) as usize + 1] += 1;
    }
    for i in 0..range {
        offsets[i + 1] += offsets[i];
    }
    let mut positions = vec![0usize; right.len()];
    let mut cursor = offsets.clone();
    for (pos, &v) in right.iter().enumerate() {
        let bucket = (v - min) as usize;
        positions[cursor[bucket]] = pos;
        cursor[bucket] += 1;
    }

    let mut left_positions = Vec::<usize>::with_capacity(left.len().min(right.len()));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    for (left_pos, &v) in left.iter().enumerate() {
        if v < min || v > max {
            continue;
        }
        let bucket = (v - min) as usize;
        for &right_pos in &positions[offsets[bucket]..offsets[bucket + 1]] {
            left_positions.push(left_pos);
            right_positions.push(right_pos);
        }
    }
    Some((left_positions, right_positions))
}

/// Hash inner-join position build for the remaining all-valid Int64 single-key
/// shape after ordered/dense witnesses reject. This keeps the generic hash
/// path's left-major probe order and right-bucket insertion order, but hashes
/// raw `i64` keys instead of materializing `JoinKeyComponent::Present` wrappers.
fn hash_int64_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let left = left_key.as_i64_slice()?;
    let right = right_key.as_i64_slice()?;
    Some(hash_i64_inner_positions_slices(left, right))
}

/// LEFT-join positions via a typed `FxHashMap<i64>` build+probe for all-valid
/// Int64 keys — the wide/sparse sibling of `dense_int64_left_positions` (whose
/// direct-address table bails on a wide key span, dropping the join to the
/// generic `JoinKeyComponent` Scalar-materialization path: left merge on a
/// wide-i64 key was 0.65x pandas). Build the right key -> ascending-position
/// buckets, then emit one output row per (left row, matching right row) in left
/// order, or a single (left, None) for an unmatched left row (null-fill).
/// Bit-identical to the dense/generic left path: same left iteration order, same
/// ascending right positions per key bucket. `None` (falls back) unless BOTH keys
/// are all-valid Int64 (a null-bearing key keeps the generic null-matching path).
fn hash_int64_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left = left_key.as_i64_slice()?;
    let right = right_key.as_i64_slice()?;
    if right.is_empty() {
        let left_positions = (0..left.len()).map(Some).collect::<Vec<_>>();
        let right_positions = vec![None; left.len()];
        return Some((left_positions, right_positions));
    }
    let mut right_map = FxHashMap::<i64, JoinPositionBucket>::with_capacity_and_hasher(
        right.len(),
        Default::default(),
    );
    for (pos, &key) in right.iter().enumerate() {
        right_map.entry(key).or_default().push(pos);
    }
    let mut left_positions = Vec::<Option<usize>>::with_capacity(left.len());
    let mut right_positions = Vec::<Option<usize>>::with_capacity(left.len());
    for (left_pos, &key) in left.iter().enumerate() {
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions))
}

/// OUTER positions for wide/sparse Int64 keys. Uses a LIGHT `FxHashMap<i64,u32>`
/// key -> gid (first-seen) plus CSR position lists per gid — far cheaper than a
/// `FxHashMap<i64,(SmallVec,SmallVec)>` (whose 40-byte value dominated the build
/// at ~270ms). Emits per key ASCENDING (gids argsorted by key), left×right cross
/// product per key, else unmatched-left/right — bit-identical to
/// `dense_int64_outer_positions` (its key-min buckets walk keys ascending with
/// the same per-bucket order; the CSR scatter preserves ascending row order per
/// key, matching the dense per-bucket push order).
fn hash_int64_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left = left_key.as_i64_slice()?;
    let right = right_key.as_i64_slice()?;
    let mut gid_of: FxHashMap<i64, u32> = FxHashMap::with_capacity_and_hasher(
        left.len().saturating_add(right.len()),
        Default::default(),
    );
    let mut gid_keys: Vec<i64> = Vec::new();
    let mut left_gid: Vec<u32> = Vec::with_capacity(left.len());
    for &key in left {
        let g = *gid_of.entry(key).or_insert_with(|| {
            let x = gid_keys.len() as u32;
            gid_keys.push(key);
            x
        });
        left_gid.push(g);
    }
    let mut right_gid: Vec<u32> = Vec::with_capacity(right.len());
    for &key in right {
        let g = *gid_of.entry(key).or_insert_with(|| {
            let x = gid_keys.len() as u32;
            gid_keys.push(key);
            x
        });
        right_gid.push(g);
    }
    let ng = gid_keys.len();
    // CSR offsets from per-gid counts.
    let mut loff = vec![0u32; ng + 1];
    for &g in &left_gid {
        loff[g as usize + 1] += 1;
    }
    let mut roff = vec![0u32; ng + 1];
    for &g in &right_gid {
        roff[g as usize + 1] += 1;
    }
    for g in 0..ng {
        loff[g + 1] += loff[g];
        roff[g + 1] += roff[g];
    }
    let mut lpos = vec![0u32; left.len()];
    let mut lw = loff[..ng].to_vec();
    for (i, &g) in left_gid.iter().enumerate() {
        let g = g as usize;
        lpos[lw[g] as usize] = i as u32;
        lw[g] += 1;
    }
    let mut rpos = vec![0u32; right.len()];
    let mut rw = roff[..ng].to_vec();
    for (i, &g) in right_gid.iter().enumerate() {
        let g = g as usize;
        rpos[rw[g] as usize] = i as u32;
        rw[g] += 1;
    }
    let mut order: Vec<u32> = (0..ng as u32).collect();
    order.sort_unstable_by_key(|&g| gid_keys[g as usize]);
    let mut left_positions = Vec::<Option<usize>>::new();
    let mut right_positions = Vec::<Option<usize>>::new();
    for &g in &order {
        let g = g as usize;
        let ls = &lpos[loff[g] as usize..loff[g + 1] as usize];
        let rs = &rpos[roff[g] as usize..roff[g + 1] as usize];
        match (ls.is_empty(), rs.is_empty()) {
            (false, false) => {
                for &l in ls {
                    for &r in rs {
                        left_positions.push(Some(l as usize));
                        right_positions.push(Some(r as usize));
                    }
                }
            }
            (false, true) => {
                for &l in ls {
                    left_positions.push(Some(l as usize));
                    right_positions.push(None);
                }
            }
            (true, false) => {
                for &r in rs {
                    left_positions.push(None);
                    right_positions.push(Some(r as usize));
                }
            }
            (true, true) => {}
        }
    }
    Some((left_positions, right_positions))
}

/// Hash build+probe over raw UTF-8 byte spans for all-valid contiguous-Utf8
/// keys (br-frankenpandas-i388q). Mirrors the generic `JoinKeyComponent` inner
/// path exactly — right positions pushed ascending per key bucket, left probed
/// in order — but hashes `&[u8]` spans directly instead of materializing each
/// key column to `Vec<Scalar>` and cloning every string into a
/// `JoinKeyComponent::Present(IndexLabel::Utf8)` wrapper. Returns `None` unless
/// BOTH keys are all-valid contiguous Utf8; null-bearing keys keep the generic
/// path (which matches null-to-null — a case `as_utf8_contiguous` excludes).
fn contiguous_utf8_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let (left_bytes, left_offsets) = left_key.as_utf8_contiguous()?;
    let (right_bytes, right_offsets) = right_key.as_utf8_contiguous()?;
    let left_n = left_offsets.len() - 1;
    let right_n = right_offsets.len() - 1;
    if left_n == 0 || right_n == 0 {
        return Some((Vec::new(), Vec::new()));
    }

    if let Some(positions) =
        sorted_contiguous_utf8_inner_positions(left_bytes, left_offsets, right_bytes, right_offsets)
    {
        return Some(positions);
    }

    let mut right_map = FxHashMap::<&[u8], JoinPositionBucket>::with_capacity_and_hasher(
        right_n,
        Default::default(),
    );
    for pos in 0..right_n {
        let span = &right_bytes[right_offsets[pos]..right_offsets[pos + 1]];
        right_map.entry(span).or_default().push(pos);
    }

    let mut left_positions = Vec::<usize>::with_capacity(left_n.min(right_n));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    for left_pos in 0..left_n {
        let span = &left_bytes[left_offsets[left_pos]..left_offsets[left_pos + 1]];
        if let Some(matches) = right_map.get(span) {
            for &right_pos in matches {
                left_positions.push(left_pos);
                right_positions.push(right_pos);
            }
        }
    }
    Some((left_positions, right_positions))
}

fn collect_contiguous_utf8_position_map<'a>(
    bytes: &'a [u8],
    offsets: &[usize],
) -> FxHashMap<&'a [u8], JoinPositionBucket> {
    let n = offsets.len() - 1;
    let mut map =
        FxHashMap::<&[u8], JoinPositionBucket>::with_capacity_and_hasher(n, Default::default());
    for pos in 0..n {
        let span = &bytes[offsets[pos]..offsets[pos + 1]];
        map.entry(span).or_default().push(pos);
    }
    map
}

fn contiguous_utf8_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let (left_bytes, left_offsets) = left_key.as_utf8_contiguous()?;
    let (right_bytes, right_offsets) = right_key.as_utf8_contiguous()?;
    let left_n = left_offsets.len() - 1;
    let right_map = collect_contiguous_utf8_position_map(right_bytes, right_offsets);

    let mut out_len = 0usize;
    for left_pos in 0..left_n {
        let span = &left_bytes[left_offsets[left_pos]..left_offsets[left_pos + 1]];
        out_len += right_map.get(span).map_or(1, JoinPositionBucket::len);
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(out_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(out_len);
    for left_pos in 0..left_n {
        let span = &left_bytes[left_offsets[left_pos]..left_offsets[left_pos + 1]];
        if let Some(matches) = right_map.get(span) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions))
}

fn contiguous_utf8_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let (left_bytes, left_offsets) = left_key.as_utf8_contiguous()?;
    let (right_bytes, right_offsets) = right_key.as_utf8_contiguous()?;
    let left_n = left_offsets.len() - 1;
    let right_n = right_offsets.len() - 1;

    let left_map = collect_contiguous_utf8_position_map(left_bytes, left_offsets);
    let right_map = collect_contiguous_utf8_position_map(right_bytes, right_offsets);
    let mut seen = FxHashSet::<&[u8]>::with_capacity_and_hasher(
        left_map.len() + right_map.len(),
        Default::default(),
    );
    let mut keys = Vec::<&[u8]>::with_capacity(left_map.len() + right_map.len());
    for pos in 0..left_n {
        let span = &left_bytes[left_offsets[pos]..left_offsets[pos + 1]];
        if seen.insert(span) {
            keys.push(span);
        }
    }
    for pos in 0..right_n {
        let span = &right_bytes[right_offsets[pos]..right_offsets[pos + 1]];
        if seen.insert(span) {
            keys.push(span);
        }
    }
    keys.sort_unstable();

    let mut out_len = 0usize;
    for &key in &keys {
        out_len += match (left_map.get(key), right_map.get(key)) {
            (Some(lefts), Some(rights)) => lefts.len() * rights.len(),
            (Some(lefts), None) => lefts.len(),
            (None, Some(rights)) => rights.len(),
            (None, None) => 0,
        };
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(out_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(out_len);
    for key in keys {
        match (left_map.get(key), right_map.get(key)) {
            (Some(lefts), Some(rights)) => {
                for &left_pos in lefts {
                    for &right_pos in rights {
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(right_pos));
                    }
                }
            }
            (Some(lefts), None) => {
                for &left_pos in lefts {
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }
            (None, Some(rights)) => {
                for &right_pos in rights {
                    left_positions.push(None);
                    right_positions.push(Some(right_pos));
                }
            }
            (None, None) => {}
        }
    }
    Some((left_positions, right_positions))
}

fn scalar_utf8_values(column: &Column) -> Option<&[Scalar]> {
    if column.dtype() != DType::Utf8 || !column.validity().all() {
        return None;
    }
    let values = column.values();
    values
        .iter()
        .all(|value| matches!(value, Scalar::Utf8(_)))
        .then_some(values)
}

fn scalar_utf8_span(value: &Scalar) -> Option<&[u8]> {
    match value {
        Scalar::Utf8(value) => Some(value.as_bytes()),
        _ => None,
    }
}

fn collect_scalar_utf8_position_map(
    values: &[Scalar],
) -> Option<FxHashMap<&[u8], JoinPositionBucket>> {
    let mut map = FxHashMap::<&[u8], JoinPositionBucket>::with_capacity_and_hasher(
        values.len(),
        Default::default(),
    );
    for (pos, value) in values.iter().enumerate() {
        map.entry(scalar_utf8_span(value)?).or_default().push(pos);
    }
    Some(map)
}

fn scalar_utf8_inner_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<(Vec<usize>, Vec<usize>)> {
    let left = scalar_utf8_values(left_key)?;
    let right = scalar_utf8_values(right_key)?;
    if left.is_empty() || right.is_empty() {
        return Some((Vec::new(), Vec::new()));
    }

    let right_map = collect_scalar_utf8_position_map(right)?;
    let mut left_positions = Vec::<usize>::with_capacity(left.len().min(right.len()));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    for (left_pos, value) in left.iter().enumerate() {
        if let Some(matches) = right_map.get(scalar_utf8_span(value)?) {
            for &right_pos in matches {
                left_positions.push(left_pos);
                right_positions.push(right_pos);
            }
        }
    }
    Some((left_positions, right_positions))
}

fn scalar_utf8_left_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left = scalar_utf8_values(left_key)?;
    let right = scalar_utf8_values(right_key)?;
    let right_map = collect_scalar_utf8_position_map(right)?;

    let mut out_len = 0usize;
    for value in left {
        out_len += right_map
            .get(scalar_utf8_span(value)?)
            .map_or(1, JoinPositionBucket::len);
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(out_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(out_len);
    for (left_pos, value) in left.iter().enumerate() {
        if let Some(matches) = right_map.get(scalar_utf8_span(value)?) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions))
}

fn scalar_utf8_outer_positions(
    left_key: &Column,
    right_key: &Column,
) -> Option<OptionalJoinPositions> {
    let left = scalar_utf8_values(left_key)?;
    let right = scalar_utf8_values(right_key)?;
    let left_map = collect_scalar_utf8_position_map(left)?;
    let right_map = collect_scalar_utf8_position_map(right)?;

    let mut seen = FxHashSet::<&[u8]>::with_capacity_and_hasher(
        left_map.len() + right_map.len(),
        Default::default(),
    );
    let mut keys = Vec::<&[u8]>::with_capacity(left_map.len() + right_map.len());
    for value in left {
        let span = scalar_utf8_span(value)?;
        if seen.insert(span) {
            keys.push(span);
        }
    }
    for value in right {
        let span = scalar_utf8_span(value)?;
        if seen.insert(span) {
            keys.push(span);
        }
    }
    keys.sort_unstable();

    let mut out_len = 0usize;
    for &key in &keys {
        out_len += match (left_map.get(key), right_map.get(key)) {
            (Some(lefts), Some(rights)) => lefts.len() * rights.len(),
            (Some(lefts), None) => lefts.len(),
            (None, Some(rights)) => rights.len(),
            (None, None) => 0,
        };
    }

    let mut left_positions = Vec::<Option<usize>>::with_capacity(out_len);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(out_len);
    for key in keys {
        match (left_map.get(key), right_map.get(key)) {
            (Some(lefts), Some(rights)) => {
                for &left_pos in lefts {
                    for &right_pos in rights {
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(right_pos));
                    }
                }
            }
            (Some(lefts), None) => {
                for &left_pos in lefts {
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }
            (None, Some(rights)) => {
                for &right_pos in rights {
                    left_positions.push(None);
                    right_positions.push(Some(right_pos));
                }
            }
            (None, None) => {}
        }
    }
    Some((left_positions, right_positions))
}

fn hash_i64_inner_positions_slices(left: &[i64], right: &[i64]) -> (Vec<usize>, Vec<usize>) {
    if right.is_empty() || left.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut right_map = FxHashMap::<i64, JoinPositionBucket>::with_capacity_and_hasher(
        right.len(),
        Default::default(),
    );
    for (pos, &key) in right.iter().enumerate() {
        right_map.entry(key).or_default().push(pos);
    }

    let mut left_positions = Vec::<usize>::with_capacity(left.len().min(right.len()));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    for (left_pos, &key) in left.iter().enumerate() {
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(left_pos);
                right_positions.push(right_pos);
            }
        }
    }
    (left_positions, right_positions)
}

/// Hash-free inner-join positions for a MULTI-column key whose every component
/// is an all-valid, bounded-range Int64 column. Packs each row's composite key
/// into a single `i64` via a mixed-radix code over the per-column spans
/// (`packed = Σ_c (val_c - min_c) · stride_c`, `stride_0 = 1`, `stride_c =
/// stride_{c-1}·range_{c-1}`), then runs the dense CSR core on the packed keys.
///
/// The packing is a bijection on the joint key box (mins/ranges computed over
/// BOTH sides so left- and right-side codes are comparable), so two composite
/// keys collide under packing IFF every component is equal — identical to the
/// `CompositeJoinKey` equality the FxHashMap path uses. Pair order is therefore
/// byte-for-byte the same as the hash path. Returns `None` (caller falls back to
/// the composite-hash path) for any non-Int64 / any-missing component or when
/// the packed span exceeds the bounded direct-address gate.
/// Typed INNER/LEFT positions for a 2-column all-valid Int64 composite key that's
/// too WIDE for `dense_packed_int64_inner_positions` (its packed mixed-radix span
/// exceeds the bounded gate on a high-cardinality component), which otherwise
/// dropped multi-key merge to the generic `collect_composite_keys` Scalar path
/// (2-i64-key merge was 0.65x inner / 0.69x left pandas). Packs each row's
/// `(k0, k1)` into a `u128` — a bijection, so key equality is exact — builds the
/// right key -> ascending-position map, and probes left in order: one row per
/// (left, matching right), or (for Left) a single `(Some, None)` null-fill for an
/// unmatched left row. Bit-identical to the generic `CompositeJoinKey` path (same
/// left iteration + ascending-right-per-key emit). Returns `None` for non-Inner/
/// Left, non-2-key, or any non-all-valid-Int64 component.
/// Each string of an all-valid text key column (a contiguous buffer or
/// `Scalar::Utf8` cells) in row order; `None` for any other column.
fn for_each_utf8_key<'a>(column: &'a Column, mut visit: impl FnMut(&'a [u8])) -> Option<()> {
    if let Some((bytes, offsets)) = column.as_utf8_contiguous() {
        for bounds in offsets.windows(2) {
            visit(&bytes[bounds[0]..bounds[1]]);
        }
        return Some(());
    }
    for value in scalar_utf8_values(column)? {
        visit(scalar_utf8_span(value)?);
    }
    Some(())
}

/// A text key pair of a merge as int64 codes over one dictionary of both
/// sides' strings, a string numbered as its first row is met (the left's
/// rows first): two rows' strings are equal exactly when their codes are.
/// `None` unless both sides are all-valid text.
fn utf8_key_pair_codes<'a>(left: &'a Column, right: &'a Column) -> Option<(Column, Column)> {
    if left.dtype() != DType::Utf8 || right.dtype() != DType::Utf8 {
        return None;
    }
    let mut codes: FxHashMap<&'a [u8], i64> = FxHashMap::default();
    let mut code = |span: &'a [u8]| {
        let next = codes.len() as i64;
        *codes.entry(span).or_insert(next)
    };
    let mut left_codes = Vec::with_capacity(left.len());
    for_each_utf8_key(left, |span| left_codes.push(code(span)))?;
    let mut right_codes = Vec::with_capacity(right.len());
    for_each_utf8_key(right, |span| right_codes.push(code(span)))?;
    Some((
        Column::from_i64_values_owned(left_codes),
        Column::from_i64_values_owned(right_codes),
    ))
}

fn typed_wide_two_i64_key_positions(
    join_type: JoinType,
    left_cols: &[&Column],
    right_cols: &[&Column],
) -> Option<MergeRowPositions> {
    if !matches!(
        join_type,
        JoinType::Inner | JoinType::Left | JoinType::Outer
    ) {
        return None;
    }
    if left_cols.len() != 2 || right_cols.len() != 2 {
        return None;
    }
    let l0 = left_cols[0].as_i64_slice()?;
    let l1 = left_cols[1].as_i64_slice()?;
    let r0 = right_cols[0].as_i64_slice()?;
    let r1 = right_cols[1].as_i64_slice()?;
    let pack = |a: i64, b: i64| -> u128 { (u128::from(a as u64) << 64) | u128::from(b as u64) };

    if matches!(join_type, JoinType::Outer) {
        // OUTER: gid-factorize the u128 composite, CSR the per-gid positions, then
        // emit key-ASCENDING by the SEMANTIC (i64, i64) tuple (decoded from the
        // packed key — u128 order would mis-sort negatives). The typed branch
        // returns positions directly (the generic in-block sort is bypassed), so
        // they must arrive pre-sorted, matching sort_merge_rows_by_join_keys.
        let mut gid_of: FxHashMap<u128, u32> = FxHashMap::with_capacity_and_hasher(
            l0.len().saturating_add(r0.len()),
            Default::default(),
        );
        let mut gid_keys: Vec<u128> = Vec::new();
        let mut left_gid: Vec<u32> = Vec::with_capacity(l0.len());
        for pos in 0..l0.len() {
            let key = pack(l0[pos], l1[pos]);
            let g = *gid_of.entry(key).or_insert_with(|| {
                let x = gid_keys.len() as u32;
                gid_keys.push(key);
                x
            });
            left_gid.push(g);
        }
        let mut right_gid: Vec<u32> = Vec::with_capacity(r0.len());
        for pos in 0..r0.len() {
            let key = pack(r0[pos], r1[pos]);
            let g = *gid_of.entry(key).or_insert_with(|| {
                let x = gid_keys.len() as u32;
                gid_keys.push(key);
                x
            });
            right_gid.push(g);
        }
        let ng = gid_keys.len();
        let mut loff = vec![0u32; ng + 1];
        for &g in &left_gid {
            loff[g as usize + 1] += 1;
        }
        let mut roff = vec![0u32; ng + 1];
        for &g in &right_gid {
            roff[g as usize + 1] += 1;
        }
        for g in 0..ng {
            loff[g + 1] += loff[g];
            roff[g + 1] += roff[g];
        }
        let mut lpos = vec![0u32; l0.len()];
        let mut lw = loff[..ng].to_vec();
        for (i, &g) in left_gid.iter().enumerate() {
            let g = g as usize;
            lpos[lw[g] as usize] = i as u32;
            lw[g] += 1;
        }
        let mut rpos = vec![0u32; r0.len()];
        let mut rw = roff[..ng].to_vec();
        for (i, &g) in right_gid.iter().enumerate() {
            let g = g as usize;
            rpos[rw[g] as usize] = i as u32;
            rw[g] += 1;
        }
        // Argsort gids by the SEMANTIC (i64, i64) key (hi = k0, lo = k1).
        let decode = |packed: u128| -> (i64, i64) {
            (((packed >> 64) as u64) as i64, (packed as u64) as i64)
        };
        let mut order: Vec<u32> = (0..ng as u32).collect();
        order.sort_unstable_by_key(|&g| decode(gid_keys[g as usize]));
        let mut left_positions = Vec::<Option<usize>>::new();
        let mut right_positions = Vec::<Option<usize>>::new();
        for &g in &order {
            let g = g as usize;
            let ls = &lpos[loff[g] as usize..loff[g + 1] as usize];
            let rs = &rpos[roff[g] as usize..roff[g + 1] as usize];
            match (ls.is_empty(), rs.is_empty()) {
                (false, false) => {
                    for &l in ls {
                        for &r in rs {
                            left_positions.push(Some(l as usize));
                            right_positions.push(Some(r as usize));
                        }
                    }
                }
                (false, true) => {
                    for &l in ls {
                        left_positions.push(Some(l as usize));
                        right_positions.push(None);
                    }
                }
                (true, false) => {
                    for &r in rs {
                        left_positions.push(None);
                        right_positions.push(Some(r as usize));
                    }
                }
                (true, true) => {}
            }
        }
        return Some((left_positions, right_positions, None));
    }

    // Inner / Left: right key -> ascending-position map, probe left in order.
    let mut right_map = FxHashMap::<u128, JoinPositionBucket>::with_capacity_and_hasher(
        r0.len(),
        Default::default(),
    );
    for pos in 0..r0.len() {
        right_map
            .entry(pack(r0[pos], r1[pos]))
            .or_default()
            .push(pos);
    }
    let is_left = matches!(join_type, JoinType::Left);
    let mut left_positions = Vec::<Option<usize>>::new();
    let mut right_positions = Vec::<Option<usize>>::new();
    for left_pos in 0..l0.len() {
        let key = pack(l0[left_pos], l1[left_pos]);
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else if is_left {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions, None))
}

/// General K-key (K >= 3) sibling of `typed_wide_two_i64_key_positions` for wide
/// Int64 key columns that overflow `dense_packed_int64_inner_positions` and exceed
/// the 2-key u128 packer. Factorizes each key column over left ∪ right into dense
/// gids (first-seen), then packs each row's per-column gids into a single u128
/// (column 0 most-significant) — a bijection whenever the summed gid bit-widths
/// fit 127 bits (else `None` → generic Scalar composite path). With the composite
/// as one integer, this reuses the exact same inner/left/outer emit as the 2-key
/// path. OUTER argsorts groups by the SEMANTIC original (i64,..,i64) tuple captured
/// at gid creation (packed-gid order is first-seen, not sorted). Bit-identical to
/// the `CompositeJoinKey` path (same left-order probe + ascending-right-per-key emit
/// for inner/left; same key-ascending group emit for outer). Returns `None` for
/// non-Inner/Left/Outer, K < 3, unequal K, any non-all-valid-Int64 component, or a
/// composite too wide for u128.
fn typed_wide_multi_i64_key_positions(
    join_type: JoinType,
    left_cols: &[&Column],
    right_cols: &[&Column],
) -> Option<MergeRowPositions> {
    if !matches!(
        join_type,
        JoinType::Inner | JoinType::Left | JoinType::Outer
    ) {
        return None;
    }
    let k = left_cols.len();
    if k < 3 || right_cols.len() != k {
        return None;
    }
    let mut ls: Vec<&[i64]> = Vec::with_capacity(k);
    let mut rs: Vec<&[i64]> = Vec::with_capacity(k);
    for c in 0..k {
        ls.push(left_cols[c].as_i64_slice()?);
        rs.push(right_cols[c].as_i64_slice()?);
    }
    let nl = ls[0].len();
    let nr = rs[0].len();
    if ls.iter().any(|s| s.len() != nl) || rs.iter().any(|s| s.len() != nr) {
        return None;
    }

    // Factorize each key column over left ∪ right into dense first-seen gids.
    let mut lgid: Vec<Vec<u32>> = Vec::with_capacity(k);
    let mut rgid: Vec<Vec<u32>> = Vec::with_capacity(k);
    let mut cards: Vec<u64> = Vec::with_capacity(k);
    for c in 0..k {
        let mut m: FxHashMap<i64, u32> =
            FxHashMap::with_capacity_and_hasher(nl + nr, Default::default());
        let mut next: u32 = 0;
        let mut lg = Vec::with_capacity(nl);
        for &v in ls[c] {
            let g = *m.entry(v).or_insert_with(|| {
                let x = next;
                next += 1;
                x
            });
            lg.push(g);
        }
        let mut rg = Vec::with_capacity(nr);
        for &v in rs[c] {
            let g = *m.entry(v).or_insert_with(|| {
                let x = next;
                next += 1;
                x
            });
            rg.push(g);
        }
        cards.push(next as u64);
        lgid.push(lg);
        rgid.push(rg);
    }

    // Per-column bit widths; bail if the packed composite exceeds u128.
    let mut bits: Vec<u32> = Vec::with_capacity(k);
    let mut total: u32 = 0;
    for &card in &cards {
        let b = if card <= 1 {
            0
        } else {
            64 - (card - 1).leading_zeros()
        };
        bits.push(b);
        total += b;
    }
    if total > 127 {
        return None;
    }

    let pack = |gids: &[Vec<u32>], row: usize| -> u128 {
        let mut p: u128 = 0;
        for c in 0..k {
            p = (p << bits[c]) | u128::from(gids[c][row]);
        }
        p
    };

    if matches!(join_type, JoinType::Outer) {
        let mut gid_of: FxHashMap<u128, u32> =
            FxHashMap::with_capacity_and_hasher(nl.saturating_add(nr), Default::default());
        // Semantic original tuple per composite gid (for the key-ascending sort).
        let mut gid_tuple: Vec<Vec<i64>> = Vec::new();
        let mut left_g: Vec<u32> = Vec::with_capacity(nl);
        for (row, _) in ls[0].iter().enumerate().take(nl) {
            let key = pack(&lgid, row);
            let g = *gid_of.entry(key).or_insert_with(|| {
                let x = gid_tuple.len() as u32;
                gid_tuple.push((0..k).map(|c| ls[c][row]).collect());
                x
            });
            left_g.push(g);
        }
        let mut right_g: Vec<u32> = Vec::with_capacity(nr);
        for (row, _) in rs[0].iter().enumerate().take(nr) {
            let key = pack(&rgid, row);
            let g = *gid_of.entry(key).or_insert_with(|| {
                let x = gid_tuple.len() as u32;
                gid_tuple.push((0..k).map(|c| rs[c][row]).collect());
                x
            });
            right_g.push(g);
        }
        let ng = gid_tuple.len();
        let mut loff = vec![0u32; ng + 1];
        for &g in &left_g {
            loff[g as usize + 1] += 1;
        }
        let mut roff = vec![0u32; ng + 1];
        for &g in &right_g {
            roff[g as usize + 1] += 1;
        }
        for g in 0..ng {
            loff[g + 1] += loff[g];
            roff[g + 1] += roff[g];
        }
        let mut lpos = vec![0u32; nl];
        let mut lw = loff[..ng].to_vec();
        for (i, &g) in left_g.iter().enumerate() {
            let g = g as usize;
            lpos[lw[g] as usize] = i as u32;
            lw[g] += 1;
        }
        let mut rpos = vec![0u32; nr];
        let mut rw = roff[..ng].to_vec();
        for (i, &g) in right_g.iter().enumerate() {
            let g = g as usize;
            rpos[rw[g] as usize] = i as u32;
            rw[g] += 1;
        }
        let mut order: Vec<u32> = (0..ng as u32).collect();
        order.sort_unstable_by(|&a, &b| gid_tuple[a as usize].cmp(&gid_tuple[b as usize]));
        let mut left_positions = Vec::<Option<usize>>::new();
        let mut right_positions = Vec::<Option<usize>>::new();
        for &g in &order {
            let g = g as usize;
            let lsl = &lpos[loff[g] as usize..loff[g + 1] as usize];
            let rsl = &rpos[roff[g] as usize..roff[g + 1] as usize];
            match (lsl.is_empty(), rsl.is_empty()) {
                (false, false) => {
                    for &l in lsl {
                        for &r in rsl {
                            left_positions.push(Some(l as usize));
                            right_positions.push(Some(r as usize));
                        }
                    }
                }
                (false, true) => {
                    for &l in lsl {
                        left_positions.push(Some(l as usize));
                        right_positions.push(None);
                    }
                }
                (true, false) => {
                    for &r in rsl {
                        left_positions.push(None);
                        right_positions.push(Some(r as usize));
                    }
                }
                (true, true) => {}
            }
        }
        return Some((left_positions, right_positions, None));
    }

    // Inner / Left: right composite -> ascending-position map, probe left in order.
    let mut right_map =
        FxHashMap::<u128, JoinPositionBucket>::with_capacity_and_hasher(nr, Default::default());
    for pos in 0..nr {
        right_map.entry(pack(&rgid, pos)).or_default().push(pos);
    }
    let is_left = matches!(join_type, JoinType::Left);
    let mut left_positions = Vec::<Option<usize>>::new();
    let mut right_positions = Vec::<Option<usize>>::new();
    for left_pos in 0..nl {
        let key = pack(&lgid, left_pos);
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else if is_left {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions, None))
}

/// K-key (K >= 3) INNER/LEFT positions for all-valid BOUNDED-range Int64 keys
/// whose joint mixed-radix span fits an `i64` — even when that span exceeds the
/// direct-address gate of `dense_packed_int64_inner_positions` (2^24). Packs each
/// row's composite into one `i64` (`Σ_c (val_c - min_c)·stride_c`, `stride_0 = 1`,
/// `stride_c = stride_{c-1}·range_{c-1}`; a bijection on the joint key box, so
/// composite equality IFF every component equal) and runs the SINGLE-key i64 hash
/// merge on it — skipping the K per-column factorization `FxHashMap`s that
/// `typed_wide_multi_i64_key_positions` builds (the khash-floor cost that left
/// 3-key merge at 0.43-0.57x pandas). Bit-identical to that path / the generic
/// Scalar composite path: same left iteration order, same ascending right position
/// per composite bucket, same unmatched-left null-fill. Returns `None` (caller
/// falls back to the factorize path) unless every key is an all-valid Int64 slice
/// and the joint span fits `i64` — Outer bails (its key-ascending emit is handled
/// by the factorize path's semantic gid sort).
fn bounded_composite_multi_i64_key_positions(
    join_type: JoinType,
    left_cols: &[&Column],
    right_cols: &[&Column],
) -> Option<MergeRowPositions> {
    if !matches!(join_type, JoinType::Inner | JoinType::Left) {
        return None;
    }
    let k = left_cols.len();
    if k < 3 || right_cols.len() != k {
        return None;
    }
    let mut ls: Vec<&[i64]> = Vec::with_capacity(k);
    let mut rs: Vec<&[i64]> = Vec::with_capacity(k);
    for c in 0..k {
        ls.push(left_cols[c].as_i64_slice()?);
        rs.push(right_cols[c].as_i64_slice()?);
    }
    let nl = ls[0].len();
    let nr = rs[0].len();
    if ls.iter().any(|s| s.len() != nl) || rs.iter().any(|s| s.len() != nr) {
        return None;
    }
    if nl == 0 || nr == 0 {
        // Let the generic/factorize path handle degenerate empties (its
        // left-null-fill / empty-output shape is already validated there).
        return None;
    }

    // Per-column min + span over left ∪ right; bail if the joint mixed-radix
    // product overflows i64 (a truly wide key keeps the factorize path).
    let mut mins = vec![0i64; k];
    let mut ranges = vec![0u128; k];
    for c in 0..k {
        let mut mn = i64::MAX;
        let mut mx = i64::MIN;
        for &v in ls[c] {
            if v < mn {
                mn = v;
            }
            if v > mx {
                mx = v;
            }
        }
        for &v in rs[c] {
            if v < mn {
                mn = v;
            }
            if v > mx {
                mx = v;
            }
        }
        mins[c] = mn;
        ranges[c] = (mx as i128 - mn as i128 + 1) as u128;
    }
    // strides[0] = 1, strides[c] = strides[c-1] * ranges[c-1]; bail on overflow.
    let mut strides = vec![1i64; k];
    let mut acc: u128 = 1;
    for c in 0..k {
        strides[c] = acc as i64;
        acc = acc.checked_mul(ranges[c])?;
        if acc > i64::MAX as u128 {
            return None;
        }
    }
    let comp = |s: &[&[i64]], row: usize| -> i64 {
        let mut p: i64 = 0;
        for c in 0..k {
            // (val - min) < range_c and range product fits i64 ⇒ no overflow.
            p += (s[c][row] - mins[c]) * strides[c];
        }
        p
    };
    let lcomp: Vec<i64> = (0..nl).map(|r| comp(&ls, r)).collect();
    let rcomp: Vec<i64> = (0..nr).map(|r| comp(&rs, r)).collect();

    if matches!(join_type, JoinType::Inner) {
        let (lp, rp) = hash_i64_inner_positions_slices(&lcomp, &rcomp);
        return Some((
            lp.into_iter().map(Some).collect(),
            rp.into_iter().map(Some).collect(),
            None,
        ));
    }

    // LEFT: right composite -> ascending-position buckets, probe left in order
    // (mirror of hash_int64_left_positions on the composite slices).
    let mut right_map =
        FxHashMap::<i64, JoinPositionBucket>::with_capacity_and_hasher(nr, Default::default());
    for (pos, &key) in rcomp.iter().enumerate() {
        right_map.entry(key).or_default().push(pos);
    }
    let mut left_positions = Vec::<Option<usize>>::with_capacity(nl);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(nl);
    for (left_pos, &key) in lcomp.iter().enumerate() {
        if let Some(matches) = right_map.get(&key) {
            for &right_pos in matches {
                left_positions.push(Some(left_pos));
                right_positions.push(Some(right_pos));
            }
        } else {
            left_positions.push(Some(left_pos));
            right_positions.push(None);
        }
    }
    Some((left_positions, right_positions, None))
}

fn dense_packed_int64_inner_positions(
    left_cols: &[&Column],
    right_cols: &[&Column],
) -> Option<(Vec<usize>, Vec<usize>)> {
    let k = left_cols.len();
    if k == 0 || k != right_cols.len() {
        return None;
    }

    let left_slices: Vec<&[i64]> = left_cols
        .iter()
        .map(|c| c.as_i64_slice())
        .collect::<Option<Vec<_>>>()?;
    let right_slices: Vec<&[i64]> = right_cols
        .iter()
        .map(|c| c.as_i64_slice())
        .collect::<Option<Vec<_>>>()?;

    let n_left = left_slices[0].len();
    let n_right = right_slices[0].len();
    if n_left == 0 || n_right == 0 {
        return Some((Vec::new(), Vec::new()));
    }

    // Per-column min and span over BOTH sides; product = joint packed span.
    let mut mins = vec![0i64; k];
    let mut strides = vec![1i128; k];
    let mut total: i128 = 1;
    for c in 0..k {
        let mut mn = right_slices[c][0];
        let mut mx = right_slices[c][0];
        for &v in left_slices[c].iter().chain(right_slices[c].iter()) {
            if v < mn {
                mn = v;
            }
            if v > mx {
                mx = v;
            }
        }
        mins[c] = mn;
        let range = (mx as i128) - (mn as i128) + 1;
        strides[c] = total;
        total = total.checked_mul(range)?;
        // Gate the packed span the same way the single-key core does, up front
        // (the product can overflow the bounded table for wide multi-keys).
        if total > (1i128 << 24) {
            return None;
        }
    }
    if total > 16 * ((n_left + n_right) as i128) {
        return None;
    }

    let pack = |slices: &[&[i64]], n: usize| -> Vec<i64> {
        (0..n)
            .map(|row| {
                let mut acc: i128 = 0;
                for c in 0..k {
                    acc += ((slices[c][row] as i128) - (mins[c] as i128)) * strides[c];
                }
                acc as i64
            })
            .collect()
    };
    let packed_left = pack(&left_slices, n_left);
    let packed_right = pack(&right_slices, n_right);

    dense_i64_inner_positions_slices(&packed_left, &packed_right)
}

fn merge_single_key_inner_unsorted(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    left_key_columns: &[&Column],
    right_key_columns: &[&Column],
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    debug_assert_eq!(left_key_columns.len(), 1);
    debug_assert_eq!(right_key_columns.len(), 1);

    if left_on[0] == right_on[0]
        && ordered_identity_int64_keys_match(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_identity_inner_merge_output(
            left, right, left_on, right_on, suffixes,
        );
    }
    if let Some(merged) = build_single_key_affine_i64_inner_merge_output(
        left,
        right,
        left_on,
        right_on,
        left_key_columns[0],
        right_key_columns[0],
        suffixes,
    )? {
        return Ok(merged);
    }
    if let Some((left_positions, right_positions)) =
        ordered_unique_int64_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }

    if let Some(merged) = build_single_key_dense_i64_inner_merge_output(
        left,
        right,
        left_on,
        right_on,
        left_key_columns[0],
        right_key_columns[0],
        FusedInt64MergeOptions {
            suffixes,
            require_all_left_keys_matched: false,
        },
    )? {
        return Ok(merged);
    }

    // Datetime64/Timedelta64 keys are physically i64 nanoseconds. For the
    // all-valid, same-dtype case, plan positions directly over that backing
    // instead of materializing one Scalar + JoinKeyComponent per row. Nullable
    // temporal keys deliberately keep the generic path below, where NaT joins
    // use the existing Missing-key semantics.
    if let Some((left_positions, right_positions)) =
        temporal_i64_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }

    // Hash-free dense direct-address build+probe for bounded all-valid Int64
    // keys (the common low-cardinality join-key shape). Bit-identical pairs.
    if let Some((left_positions, right_positions)) =
        dense_int64_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }
    if let Some((left_positions, right_positions)) =
        hash_int64_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }

    if let Some(position_plan) =
        ordered_unique_utf8_inner_position_plan(left_key_columns[0], right_key_columns[0])
    {
        return match position_plan {
            InnerPositionPlan::Gather {
                left_positions,
                right_positions,
            } => build_single_key_inner_merge_output(
                left,
                right,
                left_on,
                right_on,
                &left_positions,
                &right_positions,
                suffixes,
            ),
            InnerPositionPlan::ContiguousRanges {
                left_start,
                right_start,
                len,
            } => build_single_key_inner_merge_output_with_selections(
                left,
                right,
                left_on,
                right_on,
                PositionSelection::ContiguousRange {
                    start: left_start,
                    len,
                },
                PositionSelection::ContiguousRange {
                    start: right_start,
                    len,
                },
                suffixes,
            ),
        };
    }

    // Byte-span build+probe for all-valid contiguous-Utf8 string keys
    // (br-frankenpandas-i388q): skips the per-row String clone + Scalar
    // materialization of the JoinKeyComponent path. Same pairing -> same output.
    if let Some((left_positions, right_positions)) =
        contiguous_utf8_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }
    if let Some((left_positions, right_positions)) =
        scalar_utf8_inner_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            suffixes,
        );
    }

    let left_keys = collect_single_join_keys(left_key_columns[0]);
    let right_keys = collect_single_join_keys(right_key_columns[0]);
    let mut right_map =
        FxHashMap::<&JoinKeyComponent, JoinPositionBucket>::with_capacity_and_hasher(
            right_keys.len(),
            Default::default(),
        );
    for (pos, key) in right_keys.iter().enumerate() {
        right_map.entry(key).or_default().push(pos);
    }

    let mut left_positions = Vec::<usize>::with_capacity(left_keys.len().min(right_keys.len()));
    let mut right_positions = Vec::<usize>::with_capacity(left_positions.capacity());
    for (left_pos, key) in left_keys.iter().enumerate() {
        if let Some(matches) = right_map.get(key) {
            for &right_pos in matches {
                left_positions.push(left_pos);
                right_positions.push(right_pos);
            }
        }
    }

    build_single_key_inner_merge_output(
        left,
        right,
        left_on,
        right_on,
        &left_positions,
        &right_positions,
        suffixes,
    )
}

/// Merge two DataFrames on one or more key columns.
///
/// Matches `pd.merge(left, right, left_on=left_keys, right_on=right_keys, how=join_type)`.
/// - Key columns are used for matching rows (hash join).
/// - Non-key columns are carried through and reindexed.
/// - Column name conflicts use configurable suffixes (default `_x`/`_y`).
/// - The output index is auto-generated (0..n RangeIndex-style).
pub fn merge_dataframes_on_with(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    join_type: JoinType,
) -> Result<MergedDataFrame, JoinError> {
    merge_dataframes_on_with_options(
        left,
        right,
        left_on,
        right_on,
        join_type,
        MergeExecutionOptions::default(),
    )
}

/// Merge two DataFrames on one or more key columns with execution options.
pub fn merge_dataframes_on_with_options(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    join_type: JoinType,
    options: MergeExecutionOptions,
) -> Result<MergedDataFrame, JoinError> {
    merge_dataframes_on_with_fill(left, right, left_on, right_on, join_type, options, false)
}

fn merge_dataframes_on_with_fill(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    join_type: JoinType,
    options: MergeExecutionOptions,
    forward_fill: bool,
) -> Result<MergedDataFrame, JoinError> {
    let suffixes = resolve_merge_suffixes(options.suffixes.clone());
    let indicator_name = resolve_merge_indicator_name(options.indicator_name.as_deref())?;
    // A column key a side repeats (['a', 'a']; not a join key) rides through
    // the merge under stand-in keys and comes back under its own name, each
    // column its own - by name every copy read the first column (i17d4). A
    // name the other side also has takes each side's suffix, as pandas'
    // (a_x, a_x beside a_y).
    let left_stand_in = stand_in_repeated_keys(left, left_on, 'l')?;
    let right_stand_in = stand_in_repeated_keys(right, right_on, 'r')?;
    let merged = merge_dataframes_on_with_options_storage(
        left_stand_in.as_ref().map_or(left, |(frame, _)| frame),
        right_stand_in.as_ref().map_or(right, |(frame, _)| frame),
        left_on,
        right_on,
        join_type,
        options,
        forward_fill,
    )?;
    let merged = keeping_source_widths(
        merged,
        left,
        right,
        left_on,
        right_on,
        join_type,
        indicator_name.as_deref(),
    )?;
    let suffixed = |name: &str, suffix: Option<&String>| {
        format!("{name}{}", suffix.map_or("", String::as_str))
    };
    let mut restored: FxHashMap<String, String> = FxHashMap::default();
    for (stand_in, own_suffix, other, other_on, other_suffix) in [
        (
            &left_stand_in,
            suffixes.left.as_ref(),
            right,
            right_on,
            suffixes.right.as_ref(),
        ),
        (
            &right_stand_in,
            suffixes.right.as_ref(),
            left,
            left_on,
            suffixes.left.as_ref(),
        ),
    ] {
        for (key, name) in stand_in.iter().flat_map(|(_, names)| names) {
            if other.column_occurrences(name) == 0 || other_on.contains(&name.as_str()) {
                restored.insert(key.clone(), name.clone());
                continue;
            }
            restored.insert(key.clone(), suffixed(name, own_suffix));
            // The other side's own (not stood-in) copy keeps its name in the
            // merge: it takes that side's suffix.
            restored
                .entry(name.clone())
                .or_insert_with(|| suffixed(name, other_suffix));
        }
    }
    let merged = if restored.is_empty() {
        merged
    } else {
        let restore = |name: &str| {
            restored
                .get(name)
                .map_or_else(|| name.to_owned(), Clone::clone)
        };
        MergedDataFrame {
            index: merged.index,
            columns: ColumnStore::from_pairs(
                merged
                    .columns
                    .iter_positional()
                    .map(|(name, column)| (restore(name), column.clone())),
            ),
            column_order: merged
                .column_order
                .iter()
                .map(|name| restore(name))
                .collect(),
        }
    };
    Ok(merged)
}

/// A frame keyed by stand-ins and each stand-in with the name it stands for.
type StoodIn = (fp_frame::DataFrame, Vec<(String, String)>);

/// `frame` with each column under a repeated key (not one of `on`) keyed by
/// a stand-in, and the stand-ins with their names; None when no key repeats
/// so.
fn stand_in_repeated_keys(
    frame: &fp_frame::DataFrame,
    on: &[&str],
    side: char,
) -> Result<Option<StoodIn>, JoinError> {
    let names = frame.column_names();
    let repeated = |name: &str| frame.column_occurrences(name) > 1 && !on.contains(&name);
    if !names.iter().any(|name| repeated(name)) {
        return Ok(None);
    }
    let mut stand_ins = Vec::new();
    let keys = names
        .iter()
        .enumerate()
        .map(|(position, name)| {
            if repeated(name) {
                let key = format!("\u{1}i17d4-{side}{position}");
                stand_ins.push((key.clone(), (*name).clone()));
                key
            } else {
                (*name).clone()
            }
        })
        .collect();
    Ok(Some((frame.with_column_keys(keys)?, stand_ins)))
}

/// Restore widths by the output projection: all left positions followed by
/// right positions, excluding shared keys. Display names can repeat or
/// collide across suffixes and therefore cannot identify a source column.
/// Shared numeric keys retain the width of the rows supplying their values.
/// Only mixed-width right/outer keys need a complete-tuple origin scan.
fn keeping_source_widths(
    mut merged: MergedDataFrame,
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    join_type: JoinType,
    indicator_name: Option<&str>,
) -> Result<MergedDataFrame, JoinError> {
    let shared = |name: &str| {
        !matches!(join_type, JoinType::Cross)
            && left_on
                .iter()
                .zip(right_on)
                .any(|(l, r)| l == r && *l == name)
    };
    let mut sources = Vec::with_capacity(left.num_columns() + right.num_columns());
    let fail = || {
        JoinError::Frame(FrameError::CompatibilityRejected(
            "merge output projection does not match source positions".to_owned(),
        ))
    };
    for position in 0..left.num_columns() {
        let name = left.column_name_at(position).ok_or_else(fail)?;
        let source = left.column_at(position).ok_or_else(fail)?;
        let partner = if shared(&name) {
            Some(right.column(&name).ok_or_else(fail)?)
        } else {
            None
        };
        sources.push((source, partner));
    }
    for position in 0..right.num_columns() {
        let name = right.column_name_at(position).ok_or_else(fail)?;
        if !shared(&name) {
            sources.push((right.column_at(position).ok_or_else(fail)?, None));
        }
    }
    if merged.columns.len() != sources.len() + usize::from(indicator_name.is_some()) {
        return Err(fail());
    }
    if let Some(indicator) = indicator_name
        && merged.columns.name_at(sources.len()) != Some(indicator)
    {
        return Err(fail());
    }
    let needs_origins = matches!(join_type, JoinType::Right | JoinType::Outer)
        && sources.iter().any(|(source, partner)| {
            partner.is_some_and(|partner| {
                source.width() != partner.width()
                    && fp_types::NumpyNumeric::of(&source.dtype(), source.width()).is_some()
                    && fp_types::NumpyNumeric::of(&partner.dtype(), partner.width()).is_some()
            })
        });
    let origins = if needs_origins {
        let left_keys = collect_composite_keys(&collect_join_key_columns(left, left_on, "left")?);
        let left_keys: FxHashSet<_> = left_keys.into_iter().collect();
        let right_keys =
            collect_composite_keys(&collect_join_key_columns(right, right_on, "right")?);
        let mut has_match = false;
        let mut has_right_only = false;
        for key in right_keys {
            if left_keys.contains(&key) {
                has_match = true;
            } else {
                has_right_only = true;
            }
        }
        let has_left = if matches!(join_type, JoinType::Outer) {
            !left.is_empty()
        } else {
            has_match
        };
        Some((has_left, has_right_only))
    } else {
        None
    };
    for (position, (source, partner)) in sources.into_iter().enumerate() {
        let column = merged.columns.column_at_mut(position).ok_or_else(fail)?;
        if let Some(partner) = partner {
            let numeric = fp_types::NumpyNumeric::of(&source.dtype(), source.width()).zip(
                fp_types::NumpyNumeric::of(&partner.dtype(), partner.width()),
            );
            let Some((left_numeric, right_numeric)) = numeric else {
                continue;
            };
            // Every inner/left shared key comes from a present left row.
            // Its width must not depend on an unmatched right payload row.
            if matches!(join_type, JoinType::Inner | JoinType::Left) {
                *column = column.clone().keeping_dtype_of(source);
                continue;
            }
            if let Some((has_left, has_right_only)) = origins {
                // No right-only tuples includes empty output: pandas keeps
                // the left dtype. Right-only output keeps the right dtype.
                if !has_right_only {
                    *column = column.clone().keeping_dtype_of(source);
                    continue;
                }
                if !has_left {
                    *column = column.clone().keeping_dtype_of(partner);
                    continue;
                }
            } else if column.width().is_some() {
                continue;
            }
            // Both origins require the common width, including clearing a
            // stale narrow tag on an already typed builder's output.
            if let Some(width) = left_numeric.result_type(right_numeric).width() {
                let nullable = column.dtype().is_nullable();
                if width.fits_storage(&column.dtype())
                    && (width.is_float() || nullable || !column.has_nulls())
                    && column.width() != Some(width)
                {
                    *column = column.cast_to_width(width, nullable)?;
                }
            } else if column.width().is_some() {
                *column = column.astype(column.dtype())?;
            }
        } else if source.width().is_some() {
            *column = column.clone().narrowed_like(source);
        }
    }
    Ok(merged)
}

fn merge_dataframes_on_with_options_storage(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    join_type: JoinType,
    options: MergeExecutionOptions,
    forward_fill: bool,
) -> Result<MergedDataFrame, JoinError> {
    let MergeExecutionOptions {
        indicator_name,
        validate_mode,
        suffixes,
        sort,
    } = options;
    let indicator_name = resolve_merge_indicator_name(indicator_name.as_deref())?;
    let suffixes = resolve_merge_suffixes(suffixes);

    if matches!(join_type, JoinType::Cross) {
        if let Some(validate_mode) = validate_mode
            && !matches!(validate_mode, MergeValidateMode::ManyToMany)
        {
            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                format!(
                    "merge validate='{}' is not supported for cross join",
                    validate_mode.as_str()
                ),
            )));
        }
        validate_merge_suffixes_intra_frame(
            &left.column_names(),
            &right.column_names(),
            &HashSet::new(),
            &suffixes,
        )?;
        return merge_dataframes_cross(left, right, indicator_name.as_deref(), &suffixes);
    }

    if left_on.is_empty() || right_on.is_empty() {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            "merge requires at least one key column".to_owned(),
        )));
    }
    if left_on.len() != right_on.len() {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            "merge requires left_on and right_on key lists with equal length".to_owned(),
        )));
    }

    let mut seen_left_keys = HashSet::new();
    for key_name in left_on {
        if !seen_left_keys.insert(*key_name) {
            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                format!("merge left key column '{key_name}' is duplicated"),
            )));
        }
    }
    let mut seen_right_keys = HashSet::new();
    for key_name in right_on {
        if !seen_right_keys.insert(*key_name) {
            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                format!("merge right key column '{key_name}' is duplicated"),
            )));
        }
    }

    let left_key_columns = collect_join_key_columns(left, left_on, "left")?;
    let right_key_columns = collect_join_key_columns(right, right_on, "right")?;

    let shared_key_names = if left_on == right_on {
        left_on.iter().copied().collect::<HashSet<&str>>()
    } else {
        HashSet::new()
    };
    validate_merge_suffixes_intra_frame(
        &left.column_names(),
        &right.column_names(),
        &shared_key_names,
        &suffixes,
    )?;

    // br-frankenpandas-uza04: settle `validate=` HERE, off the raw typed key
    // buffer, instead of letting it drag the whole merge onto the generic
    // Scalar path.
    //
    // `validate_merge_cardinality` is called in exactly ONE place — the generic
    // `collect_composite_keys` branch at the bottom of this function — so
    // `validate_mode_allows_fast_positions` had to return false for every
    // enforcing mode purely to *route execution there*. The cost of asking for
    // a cardinality guarantee was therefore the entire fast-path family:
    // `dense_packed_int64_inner_positions`, `typed_wide_two_i64_key_positions`,
    // `bounded_composite_multi_i64_key_positions`,
    // `typed_wide_multi_i64_key_positions` and the single-key inner/left
    // shortcuts, all disabled, plus a `Vec<CompositeJoinKey>` built by reading
    // `column.values()[row]` — 32 B/elem of `Scalar` spine and a `SmallVec` per
    // row — on both sides.
    //
    // A single all-valid Int64 key needs none of that: duplicate detection is
    // an `FxHashSet<i64>` over `as_i64_slice`. When that check applies AND
    // passes, the merge is free to take exactly the path it would have taken
    // with no `validate=` at all, because a passing validation adds nothing to
    // the output — it only decides whether the merge is allowed to happen.
    //
    // Semantics preserved exactly: same messages, same left-before-right
    // precedence, same modes checked on the same sides. Moving the check
    // earlier is unobservable because nothing between this point and the old
    // call site can fail — every fast-path helper in between returns `Option`,
    // never `Err`.
    let typed_validation_settled = match validate_mode {
        Some(mode) => {
            typed_validate_merge_cardinality(mode, &left_key_columns, &right_key_columns)?
        }
        None => false,
    };
    let validate_allows_fast_positions =
        validate_mode_allows_fast_positions(validate_mode) || typed_validation_settled;

    if matches!(join_type, JoinType::Inner)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
    {
        return merge_single_key_inner_unsorted(
            left,
            right,
            left_on,
            right_on,
            &left_key_columns,
            &right_key_columns,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(right_positions) =
            ordered_unique_int64_left_match_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            temporal_i64_left_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_cycle_i64_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_inner_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            FusedInt64MergeOptions {
                suffixes: &suffixes,
                require_all_left_keys_matched: true,
            },
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            dense_int64_left_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            hash_int64_left_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            contiguous_utf8_left_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Left)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            scalar_utf8_left_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_left_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Right)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(left_positions) =
            ordered_unique_int64_right_match_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_right_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Right)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(left_positions) = ordered_unique_temporal_i64_right_match_positions(
            left_key_columns[0],
            right_key_columns[0],
        )
    {
        return build_single_key_ordered_unique_right_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Right)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_right_all_matched_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Right)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_right_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Right)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            dense_int64_right_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_dense_right_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            ordered_unique_temporal_i64_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            ordered_unique_int64_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_outer_all_matched_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_dense_i64_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            dense_int64_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            hash_int64_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some(merged) = build_single_key_fixed_decimal_utf8_outer_all_matched_merge_output(
            left,
            right,
            left_on,
            right_on,
            left_key_columns[0],
            right_key_columns[0],
            &suffixes,
        )?
    {
        return Ok(merged);
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            contiguous_utf8_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }
    if matches!(join_type, JoinType::Outer)
        && left_on.len() == 1
        && right_on.len() == 1
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && let Some((left_positions, right_positions)) =
            scalar_utf8_outer_positions(left_key_columns[0], right_key_columns[0])
    {
        return build_single_key_ordered_unique_outer_merge_output(
            left,
            right,
            left_on,
            right_on,
            &left_positions,
            &right_positions,
            &suffixes,
        );
    }

    let needs_key_order = sort || matches!(join_type, JoinType::Outer);

    // A text key of a multi-key INNER / LEFT merge whose other keys are
    // int64 joins as int64 codes over one dictionary of both sides' strings
    // (see [`utf8_key_pair_codes`]), so the typed int-key paths below take
    // it: their pairs follow equality and row order alone, never the keys'
    // order, which codes do not keep (an outer join's or sort's do). A (str,
    // int) key built a SmallVec of cloned labels a row and hashed it (merge
    // on ['g', 'z'] of 200k rows 22.5 ms, pandas 19.0;
    // br-frankenpandas-j4657). The key columns stay the output's.
    let coded_keys: Vec<Option<(Column, Column)>> = if left_key_columns.len() >= 2
        && matches!(join_type, JoinType::Inner | JoinType::Left)
        && !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && left_key_columns
            .iter()
            .any(|column| column.dtype() == DType::Utf8)
        && left_key_columns
            .iter()
            .zip(&right_key_columns)
            .all(|(left, right)| {
                (left.dtype() == DType::Utf8 && right.dtype() == DType::Utf8)
                    || (left.as_i64_slice().is_some() && right.as_i64_slice().is_some())
            }) {
        left_key_columns
            .iter()
            .zip(&right_key_columns)
            .map(|(left, right)| utf8_key_pair_codes(left, right))
            .collect()
    } else {
        Vec::new()
    };
    // Each key's column to match on: its codes, else itself.
    let match_left: Vec<&Column> = left_key_columns
        .iter()
        .enumerate()
        .map(|(key, &column)| {
            coded_keys
                .get(key)
                .and_then(Option::as_ref)
                .map_or(column, |(codes, _)| codes)
        })
        .collect();
    let match_right: Vec<&Column> = right_key_columns
        .iter()
        .enumerate()
        .map(|(key, &column)| {
            coded_keys
                .get(key)
                .and_then(Option::as_ref)
                .map_or(column, |(_, codes)| codes)
        })
        .collect();

    // Hash-free fast path: a plain inner join on all-valid bounded-Int64 key
    // column(s) packs the composite key into one i64 and runs the dense CSR
    // core, skipping CompositeJoinKey materialization + FxHashMap build/probe.
    // Gated to inner joins with no sort/indicator/enforcing validate, where the
    // emitted (left,right) pairs are byte-for-byte identical to the hash path.
    let packed_inner = if matches!(join_type, JoinType::Inner)
        && !sort
        && validate_allows_fast_positions
        && indicator_name.is_none()
    {
        dense_packed_int64_inner_positions(&match_left, &match_right)
    } else {
        None
    };

    // Typed wide 2-i64-key INNER/LEFT positions (bypasses the Scalar composite
    // path when a component is too wide for the packed dense gate). Same fast-path
    // gates as packed_inner (no sort/indicator, validate allows fast positions).
    let typed_two_key = if !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && packed_inner.is_none()
    {
        typed_wide_two_i64_key_positions(join_type, &match_left, &match_right)
    } else {
        None
    };

    // Typed K-key (K >= 3) BOUNDED-Int64 INNER/LEFT positions: pack the composite
    // into one i64 + single-key i64 hash merge, skipping the K per-column
    // factorization maps the factorize path below builds (3-key merge was
    // 0.43-0.57x pandas — the khash floor of those maps). Same fast-path gates.
    let composite_multi_key = if !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && packed_inner.is_none()
        && typed_two_key.is_none()
    {
        bounded_composite_multi_i64_key_positions(join_type, &match_left, &match_right)
    } else {
        None
    };

    // Typed general K-key (K >= 3) wide-Int64 positions: factorize-to-gid + u128
    // pack, bypassing the Scalar collect_composite_keys path. Same fast-path gates.
    let typed_multi_key = if !sort
        && indicator_name.is_none()
        && validate_allows_fast_positions
        && packed_inner.is_none()
        && typed_two_key.is_none()
        && composite_multi_key.is_none()
    {
        typed_wide_multi_i64_key_positions(join_type, &match_left, &match_right)
    } else {
        None
    };

    let (left_positions, right_positions, _out_row_keys): MergeRowPositions =
        if let Some((lp, rp)) = packed_inner {
            (
                lp.into_iter().map(Some).collect(),
                rp.into_iter().map(Some).collect(),
                None,
            )
        } else if let Some(typed) = typed_two_key {
            typed
        } else if let Some(typed) = composite_multi_key {
            typed
        } else if let Some(typed) = typed_multi_key {
            typed
        } else {
            // Convert key columns to hashable composite keys.
            let left_keys = collect_composite_keys(&left_key_columns);
            let right_keys = collect_composite_keys(&right_key_columns);
            // Skip when the typed checker above already enforced this mode
            // (br-frankenpandas-uza04) — re-running it here would be a second
            // full pass over both key sides for an answer already known. A
            // shape the typed checker declined still lands here and is checked
            // exactly as before.
            if let Some(validate_mode) = validate_mode
                && !typed_validation_settled
            {
                validate_merge_cardinality(validate_mode, &left_keys, &right_keys)?;
            }

            // Build only the probe maps required by the selected join direction.
            let right_map = if matches!(
                join_type,
                JoinType::Inner | JoinType::Left | JoinType::Outer | JoinType::Right
            ) {
                let mut m =
                    FxHashMap::<&CompositeJoinKey, JoinPositionBucket>::with_capacity_and_hasher(
                        right_keys.len(),
                        Default::default(),
                    );
                for (pos, key) in right_keys.iter().enumerate() {
                    m.entry(key).or_default().push(pos);
                }
                Some(m)
            } else {
                None
            };

            // Right no longer needs a left_map: its branch below probes the small
            // right_map with a single left pass (O(right) build, not O(left)).
            let left_map = if matches!(join_type, JoinType::Outer) {
                let mut m =
                    FxHashMap::<&CompositeJoinKey, JoinPositionBucket>::with_capacity_and_hasher(
                        left_keys.len(),
                        Default::default(),
                    );
                for (pos, key) in left_keys.iter().enumerate() {
                    m.entry(key).or_default().push(pos);
                }
                Some(m)
            } else {
                None
            };

            // Compute row position mappings.
            let row_capacity = match join_type {
                JoinType::Inner => left_keys.len().min(right_keys.len()),
                JoinType::Left => left_keys.len(),
                JoinType::Right => right_keys.len(),
                JoinType::Outer => left_keys.len().saturating_add(right_keys.len()),
                JoinType::Cross => left_keys.len().saturating_mul(right_keys.len()),
            };
            let mut left_positions = Vec::<Option<usize>>::with_capacity(row_capacity);
            let mut right_positions = Vec::<Option<usize>>::with_capacity(row_capacity);
            // No longer materialized: the post-position sort reads each row's key by
            // reference from left_keys/right_keys via its position, so the per-row
            // push_merge_row_key calls below no-op (no String-owning key clones).
            let mut out_row_keys: Option<Vec<CompositeJoinKey>> = None;

            match join_type {
                JoinType::Inner | JoinType::Left | JoinType::Outer => {
                    let right_map = right_map
                        .as_ref()
                        .expect("right_map required for Inner, Left, and Outer joins");
                    for (left_pos, key) in left_keys.iter().enumerate() {
                        if let Some(matches) = right_map.get(key) {
                            for &right_pos in matches {
                                push_merge_row_key(&mut out_row_keys, key);
                                left_positions.push(Some(left_pos));
                                right_positions.push(Some(right_pos));
                            }
                            continue;
                        }

                        if matches!(join_type, JoinType::Left | JoinType::Outer) {
                            push_merge_row_key(&mut out_row_keys, key);
                            left_positions.push(Some(left_pos));
                            right_positions.push(None);
                        }
                    }

                    if matches!(join_type, JoinType::Outer) {
                        let left_map = left_map.as_ref().expect("left_map required for Outer join");
                        for (right_pos, key) in right_keys.iter().enumerate() {
                            if !left_map.contains_key(key) {
                                push_merge_row_key(&mut out_row_keys, key);
                                left_positions.push(None);
                                right_positions.push(Some(right_pos));
                            }
                        }
                    }
                }
                JoinType::Right => {
                    // Probe the SMALL right_map with a single left pass instead of
                    // building a left_map over every left row (the prior path —
                    // O(left) hash build; for a 1M⋈10k merge that was ~2.4x slower
                    // than the symmetric Left join). Bucket each matching left
                    // position under its right row; `left_by_right[r]` collects in
                    // left-iteration order, and we then emit right rows in order —
                    // byte-for-byte identical (left,right) pairs to the left_map
                    // path (right-row order outer, left-position order inner),
                    // including duplicate right keys and unmatched right rows.
                    let right_map = right_map
                        .as_ref()
                        .expect("right_map required for Right join");
                    let mut left_by_right: Vec<Vec<usize>> = vec![Vec::new(); right_keys.len()];
                    for (left_pos, key) in left_keys.iter().enumerate() {
                        if let Some(right_rows) = right_map.get(key) {
                            for &right_pos in right_rows {
                                left_by_right[right_pos].push(left_pos);
                            }
                        }
                    }
                    for (right_pos, key) in right_keys.iter().enumerate() {
                        let lefts = &left_by_right[right_pos];
                        if lefts.is_empty() {
                            push_merge_row_key(&mut out_row_keys, key);
                            left_positions.push(None);
                            right_positions.push(Some(right_pos));
                        } else {
                            for &left_pos in lefts {
                                push_merge_row_key(&mut out_row_keys, key);
                                left_positions.push(Some(left_pos));
                                right_positions.push(Some(right_pos));
                            }
                        }
                    }
                }
                JoinType::Cross => {
                    return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                        "cross join must be handled by merge_dataframes_cross".to_owned(),
                    )));
                }
            }

            // Sort the output rows by join key in-place while left_keys/right_keys
            // are in scope (read by reference per row — no out_row_keys clone).
            if needs_key_order {
                sort_merge_rows_by_join_keys(
                    &left_keys,
                    &right_keys,
                    &left_key_columns,
                    &right_key_columns,
                    &mut left_positions,
                    &mut right_positions,
                )?;
            }
            (left_positions, right_positions, out_row_keys)
        };

    let all_positions_present = matches!(join_type, JoinType::Inner)
        || (matches!(
            join_type,
            JoinType::Left | JoinType::Right | JoinType::Outer
        ) && left_positions.iter().all(Option::is_some)
            && right_positions.iter().all(Option::is_some));
    let all_present_take_positions = all_positions_present.then(|| {
        let mut left = left_positions
            .iter()
            .map(|position| position.expect("all-present join emits left positions for every row"))
            .collect::<Vec<_>>();
        let mut right = right_positions
            .iter()
            .map(|position| position.expect("all-present join emits right positions for every row"))
            .collect::<Vec<_>>();
        if matches!(join_type, JoinType::Inner) && !sort {
            permute_inner_merge_equal_left_len_positions(&left_key_columns, &mut left, &mut right);
        }
        (left, right)
    });
    let all_present_left_positions = all_present_take_positions
        .as_ref()
        .map(|(positions, _)| positions.as_slice());
    let all_present_right_positions = all_present_take_positions
        .as_ref()
        .map(|(_, positions)| positions.as_slice());

    // Ordered merges carry the last matched SOURCE ROW forward. Filling
    // values would replace genuine nulls in that row and could combine cells
    // from different source rows. Shared join keys still use the unfilled
    // indexers so right-only keys retain their own values.
    let carry_rows = |positions: &[Option<usize>]| {
        let mut last = None;
        positions
            .iter()
            .map(|position| {
                if position.is_some() {
                    last = *position;
                }
                last
            })
            .collect::<Vec<_>>()
    };
    let filled_left = forward_fill.then(|| carry_rows(&left_positions));
    let filled_right = forward_fill.then(|| carry_rows(&right_positions));
    let left_data_positions = filled_left.as_deref().unwrap_or(&left_positions);
    let right_data_positions = filled_right.as_deref().unwrap_or(&right_positions);

    // Build output columns by reindexing.
    let n = left_positions.len();
    // Lazy unit-range output index (see build_single_key_dense_i64 site).
    let index = Index::new_known_unique_int64_unit_range(0, n);
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    // Collect column names to handle conflicts.
    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let left_key_name_set: HashSet<&str> = left_on.iter().copied().collect();
    let right_key_name_set: HashSet<&str> = right_on.iter().copied().collect();

    // Track positional pairs where left_on[i] and right_on[i] share the same key name.
    let mut shared_name_positions = HashMap::<&str, (usize, usize)>::new();
    for (idx, (left_key_name, right_key_name)) in left_on.iter().zip(right_on.iter()).enumerate() {
        if left_key_name == right_key_name {
            shared_name_positions.insert(*left_key_name, (idx, idx));
        }
    }
    let shared_key_names = shared_name_positions
        .keys()
        .copied()
        .collect::<HashSet<&str>>();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &shared_key_names);
    ensure_merge_suffixes_for_overlaps(&overlapping_names, &suffixes)?;

    // Add left columns (including left key columns) in the left frame's own
    // column order (pandas preserves it; the BTreeMap would re-sort) — br-691lh.
    for name in left.column_names() {
        let col = left
            .columns()
            .get(name)
            .expect("left column listed in column_names must exist");
        if left_key_name_set.contains(name.as_str()) {
            if let Some((left_key_idx, right_key_idx)) = shared_name_positions.get(name.as_str()) {
                // Shared key name: for rows emitted from right-only keys, source key values from
                // the right frame instead of leaving them null.
                let left_key_col = left_key_columns[*left_key_idx];
                let key_column = if let Some(positions) = all_present_left_positions {
                    take_positions_typed(left_key_col, positions)
                } else {
                    let right_key_col = right_key_columns[*right_key_idx];
                    coalesce_utf8_contiguous_key_column(
                        left_key_col,
                        right_key_col,
                        &left_positions,
                        &right_positions,
                    )
                    .map(Ok)
                    .unwrap_or_else(|| {
                        let values = left_positions
                            .iter()
                            .zip(right_positions.iter())
                            .map(|(left_pos, right_pos)| match (left_pos, right_pos) {
                                (Some(pos), _) => left_key_col.values()[*pos].clone(),
                                (None, Some(pos)) => right_key_col.values()[*pos].clone(),
                                (None, None) => fp_types::Scalar::Null(fp_types::NullKind::Null),
                            })
                            .collect::<Vec<_>>();
                        Column::from_values(values)
                    })?
                };
                insert_merged_output_column(
                    &mut columns,
                    &mut column_order,
                    name.clone(),
                    key_column,
                )?;
            } else {
                let key_column = if let Some(positions) = all_present_left_positions {
                    take_positions_typed(col, positions)
                } else {
                    reindex_join_column_with_invented_gap(col, left_data_positions)?
                };
                let out_name = if right_col_names.contains(name) {
                    apply_merge_suffix(name, suffixes.left.as_deref())
                } else {
                    name.clone()
                };
                insert_merged_output_column(&mut columns, &mut column_order, out_name, key_column)?;
            }
            continue;
        }
        let reindexed = if let Some(positions) = all_present_left_positions {
            take_positions_typed(col, positions)
        } else {
            reindex_join_column_with_invented_gap(col, left_data_positions)?
        };
        let out_name = if right_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.left.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    // Add right non-key columns in the right frame's own column order — br-691lh.
    for name in right.column_names() {
        let col = right
            .columns()
            .get(name)
            .expect("right column listed in column_names must exist");
        if right_key_name_set.contains(name.as_str())
            && shared_name_positions.contains_key(name.as_str())
        {
            // Shared same-name key already emitted from the left side.
            continue;
        }
        let reindexed = if let Some(positions) = all_present_right_positions {
            take_positions_typed(col, positions)
        } else {
            reindex_join_column_with_invented_gap(col, right_data_positions)?
        };
        let out_name = if left_col_names.contains(name) {
            apply_merge_suffix(name, suffixes.right.as_deref())
        } else {
            name.clone()
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    if let Some(indicator_name) = indicator_name.as_deref() {
        ensure_indicator_name_available(
            indicator_name,
            &left_col_names,
            &right_col_names,
            &columns,
        )?;
        let indicator_col = build_merge_indicator_column(&left_positions, &right_positions);
        insert_merged_output_column(
            &mut columns,
            &mut column_order,
            indicator_name.to_owned(),
            indicator_col,
        )?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

/// Merge two DataFrames on one or more key columns with identical key names.
///
/// Matches `pd.merge(left, right, on=keys, how=join_type)`.
pub fn merge_dataframes_on(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    on: &[&str],
    join_type: JoinType,
) -> Result<MergedDataFrame, JoinError> {
    merge_dataframes_on_with(left, right, on, on, join_type)
}

/// Merge two DataFrames on a single key column.
pub fn merge_dataframes(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    on: &str,
    join_type: JoinType,
) -> Result<MergedDataFrame, JoinError> {
    if matches!(join_type, JoinType::Inner) {
        let left_key = left.column(on).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "left DataFrame missing key column '{on}'"
            )))
        })?;
        let right_key = right.column(on).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "right DataFrame missing key column '{on}'"
            )))
        })?;
        validate_object_join_keys(left_key)?;
        validate_object_join_keys(right_key)?;
        let suffixes = ResolvedMergeSuffixes::default();
        return merge_single_key_inner_unsorted(
            left,
            right,
            &[on],
            &[on],
            &[left_key],
            &[right_key],
            &suffixes,
        );
    }
    merge_dataframes_on(left, right, &[on], join_type)
}

fn merge_dataframes_cross(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    indicator_name: Option<&str>,
    suffixes: &ResolvedMergeSuffixes,
) -> Result<MergedDataFrame, JoinError> {
    let left_rows = left.index().len();
    let right_rows = right.index().len();
    let out_rows = left_rows.saturating_mul(right_rows);

    let mut left_positions = Vec::<Option<usize>>::with_capacity(out_rows);
    let mut right_positions = Vec::<Option<usize>>::with_capacity(out_rows);
    for left_pos in 0..left_rows {
        for right_pos in 0..right_rows {
            left_positions.push(Some(left_pos));
            right_positions.push(Some(right_pos));
        }
    }

    let index = Index::new((0..out_rows as i64).map(IndexLabel::from).collect());
    let mut columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    let left_col_names: std::collections::HashSet<&String> = left.columns().keys().collect();
    let right_col_names: std::collections::HashSet<&String> = right.columns().keys().collect();
    let overlapping_names =
        collect_overlapping_column_names(&left_col_names, &right_col_names, &HashSet::new());
    ensure_merge_suffixes_for_overlaps(&overlapping_names, suffixes)?;

    // Each side's columns in its own order, as pandas (the store iterates
    // them by name, so the right side's came back sorted; buwrx).
    for position in 0..left.num_columns() {
        let (Some(name), Some(col)) = (left.column_name_at(position), left.column_at(position))
        else {
            continue;
        };
        let reindexed = col.reindex_by_positions(&left_positions)?;
        let out_name = if right_col_names.contains(&name) {
            apply_merge_suffix(&name, suffixes.left.as_deref())
        } else {
            name
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    for position in 0..right.num_columns() {
        let (Some(name), Some(col)) = (right.column_name_at(position), right.column_at(position))
        else {
            continue;
        };
        let reindexed = col.reindex_by_positions(&right_positions)?;
        let out_name = if left_col_names.contains(&name) {
            apply_merge_suffix(&name, suffixes.right.as_deref())
        } else {
            name
        };
        insert_merged_output_column(&mut columns, &mut column_order, out_name, reindexed)?;
    }

    if let Some(indicator_name) = indicator_name {
        ensure_indicator_name_available(
            indicator_name,
            &left_col_names,
            &right_col_names,
            &columns,
        )?;
        let indicator_col = build_merge_indicator_column(&left_positions, &right_positions);
        insert_merged_output_column(
            &mut columns,
            &mut column_order,
            indicator_name.to_owned(),
            indicator_col,
        )?;
    }

    Ok(MergedDataFrame {
        index,
        columns,
        column_order,
    })
}

/// Extension trait adding `.merge()` and `.join()` instance methods to `DataFrame`.
///
/// Import this trait to get pandas-style `df.merge(other, ...)` and `df.join(other, ...)`
/// as instance methods.
pub trait DataFrameMergeExt {
    /// Merge this DataFrame with another on shared key columns.
    ///
    /// Matches `pd.DataFrame.merge(other, on=keys, how=join_type)`.
    fn merge(
        &self,
        other: &fp_frame::DataFrame,
        on: &[&str],
        how: JoinType,
    ) -> Result<MergedDataFrame, JoinError>;

    /// Merge with separate left/right key columns and execution options.
    ///
    /// Matches `pd.DataFrame.merge(other, left_on=..., right_on=..., how=...)`.
    fn merge_with_options(
        &self,
        other: &fp_frame::DataFrame,
        left_on: &[&str],
        right_on: &[&str],
        how: JoinType,
        options: MergeExecutionOptions,
    ) -> Result<MergedDataFrame, JoinError>;

    /// Join another DataFrame on the index.
    ///
    /// Matches `pd.DataFrame.join(other, how=join_type)` (index-based join).
    fn join_on_index(
        &self,
        other: &fp_frame::DataFrame,
        how: JoinType,
    ) -> Result<MergedDataFrame, JoinError>;

    /// pandas-named alias for [`Self::join_on_index`]. Matches
    /// `pd.DataFrame.join(other, how=...)` directly. Per br-frankenpandas-nk54a.
    ///
    /// Default impl delegates to `join_on_index`. Implementors that already
    /// have an optimized index-based join can leave this default.
    fn join(
        &self,
        other: &fp_frame::DataFrame,
        how: JoinType,
    ) -> Result<MergedDataFrame, JoinError> {
        self.join_on_index(other, how)
    }

    /// Perform an asof merge (nearest-match join) on a sorted key column.
    ///
    /// Matches `pd.merge_asof(left, right, on=key)`. Both DataFrames must
    /// be sorted by the key column. For each row in `left`, finds the last
    /// row in `right` where `right[on] <= left[on]` (backward direction)
    /// or the nearest row in the specified direction.
    ///
    /// `direction`: "backward" (default), "forward", "nearest".
    fn merge_asof(
        &self,
        other: &fp_frame::DataFrame,
        on: &str,
        direction: &str,
    ) -> Result<MergedDataFrame, JoinError>;

    /// Perform an asof merge with additional options.
    ///
    /// Matches `pd.merge_asof(left, right, on=key, direction=...,
    /// allow_exact_matches=..., tolerance=..., by=...)`.
    ///
    /// # Parameters
    /// - `other`: Right DataFrame to merge with
    /// - `on`: Column name to merge on (must be numeric and sorted)
    /// - `direction`: "backward", "forward", or "nearest"
    /// - `options`: Additional options (allow_exact_matches, tolerance, by)
    fn merge_asof_with_options(
        &self,
        other: &fp_frame::DataFrame,
        on: &str,
        direction: &str,
        options: MergeAsofOptions,
    ) -> Result<MergedDataFrame, JoinError>;

    /// Perform an ordered merge (outer join + sort by keys).
    ///
    /// Matches `pd.merge_ordered(left, right, on=keys, fill_method=...)`.
    fn merge_ordered(
        &self,
        other: &fp_frame::DataFrame,
        on: &[&str],
        fill_method: Option<&str>,
    ) -> Result<MergedDataFrame, JoinError>;
}

/// Perform an ordered merge of two DataFrames.
///
/// Matches `pd.merge_ordered(left, right, on=keys, fill_method=...)`.
/// Performs an outer join and ensures the result is sorted by the join keys.
pub fn merge_ordered(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    on: &[&str],
    fill_method: Option<&str>,
) -> Result<MergedDataFrame, JoinError> {
    merge_ordered_with_options(
        left,
        right,
        on,
        on,
        JoinType::Outer,
        fill_method,
        MergeExecutionOptions::default(),
    )
}

/// Ordered merge with independent key names, join direction and suffixes.
///
/// Sorting is always by the complete join key. `ffill` propagates source
/// row positions before gathering columns, preserving actual missing cells
/// and the dtype of each side whenever no leading gap is introduced.
pub fn merge_ordered_with_options(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    how: JoinType,
    fill_method: Option<&str>,
    mut options: MergeExecutionOptions,
) -> Result<MergedDataFrame, JoinError> {
    validate_ordered_merge_options(how, fill_method)?;
    options.sort = true;
    merge_dataframes_on_with_fill(
        left,
        right,
        left_on,
        right_on,
        how,
        options,
        fill_method.is_some(),
    )
}

fn validate_ordered_merge_options(
    how: JoinType,
    fill_method: Option<&str>,
) -> Result<(), JoinError> {
    if let Some(method) = fill_method
        && method != "ffill"
    {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!("merge_ordered: fill_method must be 'ffill' or None, got '{method}'"),
        )));
    }
    if how == JoinType::Cross {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            "merge_ordered: how must be 'left', 'right', 'inner' or 'outer'".to_owned(),
        )));
    }
    Ok(())
}

/// The side whose groups drive an ordered merge (pandas' left_by or right_by).
///
/// Only one side may drive the operation. If the other frame also holds
/// every grouping column, only its corresponding group participates;
/// otherwise its entire frame participates in each group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOrderedGroupBy {
    Left(Vec<String>),
    Right(Vec<String>),
}

struct OrderedMergeGroup {
    key: CompositeJoinKey,
    labels: Vec<Scalar>,
    rows: Vec<usize>,
}

/// Observed groups in first-appearance order, excluding rows with a missing
/// group key. A single categorical grouper also visits its unused categories
/// after the observed ones, as pandas' groupby(sort=False, observed=False).
fn ordered_merge_groups(
    frame: &fp_frame::DataFrame,
    by: &[String],
) -> Result<Vec<OrderedMergeGroup>, JoinError> {
    if by.is_empty() {
        return Err(FrameError::CompatibilityRejected("No group keys passed!".to_owned()).into());
    }
    let keys = build_group_keys(frame, by)?;
    let columns: Vec<&Column> = by
        .iter()
        .map(|name| frame.column(name).expect("group key was validated"))
        .collect();
    let mut groups: Vec<OrderedMergeGroup> = Vec::new();
    let mut positions: FxHashMap<CompositeJoinKey, usize> = FxHashMap::default();
    for (row, key) in keys.into_iter().enumerate() {
        if key
            .iter()
            .any(|value| matches!(value, JoinKeyComponent::Missing))
        {
            continue;
        }
        if let Some(&position) = positions.get(&key) {
            groups[position].rows.push(row);
        } else {
            positions.insert(key.clone(), groups.len());
            groups.push(OrderedMergeGroup {
                key,
                labels: columns
                    .iter()
                    .map(|column| column.scalar_at(row).expect("group row is in bounds"))
                    .collect(),
                rows: vec![row],
            });
        }
    }
    if let [column] = columns.as_slice()
        && let Some(meta) = column.categorical()
    {
        for value in &meta.categories {
            let key = CompositeJoinKey::from_vec(vec![scalar_to_key_component(value)]);
            if let std::collections::hash_map::Entry::Vacant(entry) = positions.entry(key.clone()) {
                entry.insert(groups.len());
                groups.push(OrderedMergeGroup {
                    key,
                    labels: vec![value.clone()],
                    rows: Vec::new(),
                });
            }
        }
    }
    Ok(groups)
}

/// Merge each group's ordered rows independently, then concatenate the groups.
///
/// Matches pandas merge_ordered(left_by=...) / merge_ordered(right_by=...):
/// group order is first appearance on the selected side; sorting and forward
/// filling happen inside each group. Forward fill uses the same source-row
/// position kernel as an ungrouped ordered merge, so it neither crosses groups
/// nor fills an actual missing input cell. With grouping columns on both sides,
/// a group absent from the other side is kept in its source order (including
/// for how="inner"), following pandas' grouped-merge contract.
#[allow(clippy::too_many_arguments)]
pub fn merge_ordered_grouped_with_options(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &[&str],
    right_on: &[&str],
    how: JoinType,
    fill_method: Option<&str>,
    by: &MergeOrderedGroupBy,
    options: MergeExecutionOptions,
) -> Result<MergedDataFrame, JoinError> {
    validate_ordered_merge_options(how, fill_method)?;
    let (grouped, other, names, on_left) = match by {
        MergeOrderedGroupBy::Left(names) => (left, right, names, true),
        MergeOrderedGroupBy::Right(names) => (right, left, names, false),
    };
    let groups = ordered_merge_groups(grouped, names)?;
    if groups.is_empty() {
        return Err(
            FrameError::CompatibilityRejected("No objects to concatenate".to_owned()).into(),
        );
    }
    let other_groups = if names.iter().all(|name| other.column(name).is_some()) {
        Some(
            ordered_merge_groups(other, names)?
                .into_iter()
                .map(|group| (group.key, group.rows))
                .collect::<FxHashMap<_, _>>(),
        )
    } else {
        None
    };
    let mut pieces = Vec::with_capacity(groups.len());
    for group in groups {
        let piece = grouped.take_rows(&group.rows)?;
        let counterpart = match &other_groups {
            Some(groups) => match groups.get(&group.key) {
                Some(rows) => Some(other.take_rows(rows)?),
                None => {
                    // pandas keeps an unmatched group's original columns,
                    // appending the other side's absent columns as NaN. The
                    // first piece determines the final output column axis.
                    let mut columns = piece.column_names();
                    columns.extend(
                        other
                            .column_names()
                            .into_iter()
                            .filter(|name| piece.column(name).is_none()),
                    );
                    let columns: Vec<&str> = columns.into_iter().map(String::as_str).collect();
                    pieces.push(piece.reindex_columns(&columns)?);
                    continue;
                }
            },
            None => None,
        };
        let counterpart = counterpart.as_ref().unwrap_or(other);
        let (left_piece, right_piece) = if on_left {
            (&piece, counterpart)
        } else {
            (counterpart, &piece)
        };
        let merged = merge_ordered_with_options(
            left_piece,
            right_piece,
            left_on,
            right_on,
            how,
            fill_method,
            options.clone(),
        )?;
        let mut merged = fp_frame::DataFrame::new_with_column_order(
            merged.index,
            merged.columns,
            merged.column_order,
        )?;
        for (name, label) in names.iter().zip(group.labels) {
            // Assigning the group label fills even leading outer-join gaps
            // and adds an unsuffixed column when both inputs carry this name.
            // A categorical / nullable key becomes the scalar's plain dtype;
            // zoned datetimes retain their zone.
            let dtype = label.dtype();
            let values = vec![label; merged.len()];
            let source = grouped.column(name).expect("group key was validated");
            let mut column = if matches!(source.dtype(), DType::Datetime64 { .. }) {
                Column::new(source.dtype(), values)?
            } else {
                Column::new(dtype, values)?
            };
            // Nullable numpy scalars retain their width when assigned as a
            // group label; numpy-backed group labels are ordinary Python
            // scalars and therefore use the default 64-bit width.
            if matches!(
                source.dtype(),
                DType::Int64Nullable | DType::Float64Nullable
            ) {
                column = column.keeping_dtype_of(source);
            }
            merged = merged.with_column(name, column)?;
        }
        pieces.push(merged);
    }
    let frames: Vec<&fp_frame::DataFrame> = pieces.iter().collect();
    let concatenated = fp_frame::concat_dataframes_with_ignore_index(&frames, true)?;
    // pandas fixes the schema to its first piece, including when that piece
    // is an unmatched group whose overlapping columns were not suffixed.
    let names: Vec<&str> = pieces[0]
        .column_names()
        .into_iter()
        .map(String::as_str)
        .collect();
    let result = concatenated.reindex_columns(&names)?;
    Ok(MergedDataFrame {
        index: result.index().clone(),
        columns: result.columns().clone(),
        column_order: result.column_names().into_iter().cloned().collect(),
    })
}

/// Direction for asof merge matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsofDirection {
    Backward,
    Forward,
    Nearest,
}

/// Maximum distance accepted by an as-of join. Integer IDs and nanosecond
/// durations retain all 64 bits when passed through the Python binding.
#[derive(Clone, Copy, Debug)]
pub enum AsofTolerance {
    Integer(i64),
    Float(f64),
}

/// Options for asof merge operations.
///
/// Matches pandas `merge_asof` parameters:
/// - `allow_exact_matches`: If true (default), allow matching with same key value
/// - `tolerance`: Maximum distance between keys for a match
/// - `by`: Columns to match exactly before asof matching
#[derive(Debug, Clone)]
pub struct MergeAsofOptions {
    /// If true (default), allow matching with the same 'on' value.
    /// If false, don't match rows where left key == right key exactly.
    pub allow_exact_matches: bool,
    /// Maximum distance between left and right keys for a valid match.
    /// None means no tolerance limit.
    pub tolerance: Option<f64>,
    /// Columns to match exactly before performing asof merge.
    /// Acts like an equi-join on these columns first.
    pub by: Option<Vec<String>>,
    /// Left grouping columns when the two sides use different names.
    /// Must be paired with `right_by` and cannot be combined with `by`.
    pub left_by: Option<Vec<String>>,
    /// Right grouping columns, matched positionally to `left_by`.
    pub right_by: Option<Vec<String>>,
    /// Suffixes for overlapping non-shared-key columns, as in `merge`.
    /// `None` uses `("_x", "_y")`.
    pub suffixes: Option<[Option<String>; 2]>,
}

impl Default for MergeAsofOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl MergeAsofOptions {
    /// Create options with defaults matching pandas behavior.
    pub fn new() -> Self {
        Self {
            allow_exact_matches: true,
            tolerance: None,
            by: None,
            left_by: None,
            right_by: None,
            suffixes: None,
        }
    }

    /// Set whether exact matches are allowed.
    pub fn allow_exact_matches(mut self, allow: bool) -> Self {
        self.allow_exact_matches = allow;
        self
    }

    /// Set the tolerance for matching.
    pub fn tolerance(mut self, tol: f64) -> Self {
        self.tolerance = Some(tol);
        self
    }

    /// Set the columns to match exactly before asof merge.
    pub fn by(mut self, cols: Vec<String>) -> Self {
        self.by = Some(cols);
        self
    }
}

#[derive(Clone, Copy)]
struct Datetime64AsofKey<'a> {
    data: &'a [i64],
    validity: &'a ValidityMask,
    all_valid: bool,
    nat_is_missing: bool,
}

impl Datetime64AsofKey<'_> {
    #[inline]
    fn is_valid(self, i: usize) -> bool {
        (self.all_valid || self.validity.get(i))
            && (!self.nat_is_missing || self.data[i] != fp_types::Timestamp::NAT)
    }
}

#[cfg(test)]
fn datetime64_key_parts(column: &Column) -> Option<Datetime64AsofKey<'_>> {
    let data = column.as_datetime64_slice()?;
    let validity = column.validity();
    Some(Datetime64AsofKey {
        data,
        validity,
        all_valid: validity.all(),
        nat_is_missing: true,
    })
}

/// Keep integer and temporal ordering keys exact for every physical column
/// representation. Most columns lend their typed buffer. A deferred column
/// without a typed slice supplies its logical rows in order.
struct IntegerAsofColumn<'a> {
    data: std::borrow::Cow<'a, [i64]>,
    validity: &'a ValidityMask,
    temporal: bool,
}

impl<'a> IntegerAsofColumn<'a> {
    fn read(column: &'a Column, side: &str, on: &str) -> Result<Option<Self>, JoinError> {
        let (typed, temporal) = match column.dtype() {
            DType::Int64 => (
                column
                    .as_i64_slice_with_validity()
                    .map(|(data, _)| data)
                    .or_else(|| column.as_i64_slice()),
                false,
            ),
            DType::Int64Nullable => (column.as_masked_i64_slice().map(|(data, _)| data), false),
            DType::Datetime64 { .. } => (column.as_datetime64_slice(), true),
            DType::Timedelta64 => (column.as_timedelta64_slice(), true),
            _ => return Ok(None),
        };
        let data = match typed {
            Some(slice) => std::borrow::Cow::Borrowed(slice),
            None => {
                let mut values = Vec::with_capacity(column.len());
                for row in 0..column.len() {
                    let value = match column.scalar_at(row) {
                        Some(
                            Scalar::Int64(value)
                            | Scalar::Datetime64(value)
                            | Scalar::Timedelta64(value),
                        ) => value,
                        Some(Scalar::Null(_)) => {
                            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                                format!("Merge keys contain null values on {side} side"),
                            )));
                        }
                        _ => {
                            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                                format!("merge_asof: invalid integer key in {side} column '{on}'"),
                            )));
                        }
                    };
                    values.push(value);
                }
                std::borrow::Cow::Owned(values)
            }
        };
        let column = Self {
            data,
            validity: column.validity(),
            temporal,
        };
        ensure_sorted_non_decreasing_datetime64(column.key(), side, on)?;
        Ok(Some(column))
    }

    fn key(&self) -> Datetime64AsofKey<'_> {
        Datetime64AsofKey {
            data: &self.data,
            validity: self.validity,
            all_valid: self.validity.all(),
            nat_is_missing: self.temporal,
        }
    }
}

fn ensure_sorted_non_decreasing_datetime64(
    key: Datetime64AsofKey<'_>,
    side: &str,
    on: &str,
) -> Result<(), JoinError> {
    let mut prev: Option<i64> = None;
    let mut unsorted = false;
    for i in 0..key.data.len() {
        if !key.is_valid(i) {
            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                format!("Merge keys contain null values on {side} side"),
            )));
        }
        let value = key.data[i];
        unsorted |= prev.is_some_and(|previous| value < previous);
        prev = Some(value);
    }
    if unsorted {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!("merge_asof: {side} column '{on}' must be sorted"),
        )));
    }
    Ok(())
}

fn within_datetime64_tolerance(left: i64, right: i64, tolerance: Option<AsofTolerance>) -> bool {
    match tolerance {
        Some(AsofTolerance::Integer(limit)) => limit >= 0 && left.abs_diff(right) <= limit as u64,
        // The distance is integral. Floor the floating bound instead of
        // rounding the distance, which can admit the next ID beyond 2^53.
        Some(AsofTolerance::Float(limit)) => limit >= 0.0 && left.abs_diff(right) <= limit as u64,
        None => true,
    }
}

fn compute_asof_matches_datetime64(
    left: Datetime64AsofKey<'_>,
    right: Datetime64AsofKey<'_>,
    direction: AsofDirection,
    allow_exact_matches: bool,
    tolerance: Option<AsofTolerance>,
) -> Vec<Option<usize>> {
    let mut filtered_values = Vec::new();
    let mut filtered_positions = Vec::new();
    let (right_valid_values, right_valid_positions) = if right.all_valid
        && (!right.nat_is_missing || !right.data.contains(&fp_types::Timestamp::NAT))
    {
        (right.data, None)
    } else {
        for i in 0..right.data.len() {
            if right.is_valid(i) {
                filtered_values.push(right.data[i]);
                filtered_positions.push(i);
            }
        }
        (
            filtered_values.as_slice(),
            Some(filtered_positions.as_slice()),
        )
    };

    compute_asof_matches_datetime64_prepared(
        left,
        right_valid_values,
        right_valid_positions,
        direction,
        allow_exact_matches,
        tolerance,
    )
}

fn compute_asof_matches_datetime64_prepared(
    left: Datetime64AsofKey<'_>,
    right_valid_values: &[i64],
    right_valid_positions: Option<&[usize]>,
    direction: AsofDirection,
    allow_exact_matches: bool,
    tolerance: Option<AsofTolerance>,
) -> Vec<Option<usize>> {
    let right_source_position =
        |position: usize| right_valid_positions.map_or(position, |positions| positions[position]);

    let mut right_matches = Vec::with_capacity(left.data.len());

    match direction {
        AsofDirection::Backward => {
            let mut best: Option<usize> = None;
            let mut best_val: Option<i64> = None;
            let mut j = 0usize;
            for i in 0..left.data.len() {
                if !left.is_valid(i) {
                    right_matches.push(None);
                    continue;
                }
                let lv = left.data[i];
                while j < right_valid_values.len() {
                    let rv = right_valid_values[j];
                    let should_include = if allow_exact_matches {
                        rv <= lv
                    } else {
                        rv < lv
                    };
                    if !should_include {
                        break;
                    }
                    best = Some(right_source_position(j));
                    best_val = Some(rv);
                    j += 1;
                }

                let matched = match (best, best_val) {
                    (Some(idx), Some(rv)) if within_datetime64_tolerance(lv, rv, tolerance) => {
                        Some(idx)
                    }
                    _ => None,
                };
                right_matches.push(matched);
            }
        }
        AsofDirection::Forward => {
            let mut j = 0usize;
            for i in 0..left.data.len() {
                if !left.is_valid(i) {
                    right_matches.push(None);
                    continue;
                }
                let lv = left.data[i];
                while j < right_valid_values.len() {
                    let rv = right_valid_values[j];
                    let should_skip = if allow_exact_matches {
                        rv < lv
                    } else {
                        rv <= lv
                    };
                    if !should_skip {
                        break;
                    }
                    j += 1;
                }

                if j < right_valid_values.len() {
                    let rv = right_valid_values[j];
                    if within_datetime64_tolerance(lv, rv, tolerance) {
                        right_matches.push(Some(right_source_position(j)));
                    } else {
                        right_matches.push(None);
                    }
                } else {
                    right_matches.push(None);
                }
            }
        }
        AsofDirection::Nearest => {
            for i in 0..left.data.len() {
                if !left.is_valid(i) {
                    right_matches.push(None);
                    continue;
                }
                if right_valid_values.is_empty() {
                    right_matches.push(None);
                    continue;
                }

                let lv = left.data[i];
                let (lower, upper) = if allow_exact_matches {
                    let lo = right_valid_values.partition_point(|rv| *rv <= lv);
                    let up = right_valid_values.partition_point(|rv| *rv < lv);
                    (
                        if lo > 0 { Some(lo - 1) } else { None },
                        if up < right_valid_values.len() {
                            Some(up)
                        } else {
                            None
                        },
                    )
                } else {
                    let lo = right_valid_values.partition_point(|rv| *rv < lv);
                    let up = right_valid_values.partition_point(|rv| *rv <= lv);
                    (
                        if lo > 0 { Some(lo - 1) } else { None },
                        if up < right_valid_values.len() {
                            Some(up)
                        } else {
                            None
                        },
                    )
                };

                let chosen = match (lower, upper) {
                    (Some(l), Some(u)) => {
                        let lower_dist = (right_valid_values[l] as i128 - lv as i128).abs();
                        let upper_dist = (right_valid_values[u] as i128 - lv as i128).abs();
                        if upper_dist < lower_dist {
                            Some(u)
                        } else {
                            Some(l)
                        }
                    }
                    (Some(l), None) => Some(l),
                    (None, Some(u)) => Some(u),
                    (None, None) => None,
                };

                let matched = match chosen {
                    Some(idx)
                        if within_datetime64_tolerance(lv, right_valid_values[idx], tolerance) =>
                    {
                        Some(right_source_position(idx))
                    }
                    _ => None,
                };
                right_matches.push(matched);
            }
        }
    }

    right_matches
}

fn asof_numeric_values(column: &Column, side: &str, on: &str) -> Result<Vec<f64>, JoinError> {
    if let Some(data) = column.as_f64_slice() {
        return Ok(data.to_vec());
    }
    let mut out = Vec::with_capacity(column.len());
    for value in column.values() {
        match value.to_f64() {
            Ok(v) => out.push(v),
            Err(TypeError::ValueIsMissing { .. }) => out.push(f64::NAN),
            Err(_) => {
                return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                    format!("merge_asof: {side} column '{on}' must be numeric"),
                )));
            }
        }
    }
    Ok(out)
}

/// `merge_asof` compares ordering keys rather than coercing them to a common
/// numeric representation.  Converting both sides to `f64` before validating
/// their dtypes makes an `int64` key appear compatible with a `float64` key,
/// which pandas rejects even when every finite value is exactly representable.
fn ensure_matching_asof_key_dtypes(
    left_key: &Column,
    right_key: &Column,
    on: &str,
) -> Result<(), JoinError> {
    if left_key.dtype() != right_key.dtype() || left_key.width() != right_key.width() {
        let dtype_name = |column: &Column| {
            let dtype = column.dtype();
            column.width().map_or_else(
                || dtype.display_name(),
                |width| width.name(dtype.is_nullable()).to_owned(),
            )
        };
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!(
                "merge_asof: incompatible merge keys [0] for '{on}': left dtype('{}'), right dtype('{}'), must be the same type",
                dtype_name(left_key),
                dtype_name(right_key),
            ),
        )));
    }
    Ok(())
}

fn ensure_sorted_non_decreasing(values: &[f64], side: &str, on: &str) -> Result<(), JoinError> {
    let mut prev: Option<f64> = None;
    let mut unsorted = false;
    for &value in values {
        if value.is_nan() {
            return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                format!("Merge keys contain null values on {side} side"),
            )));
        }
        unsorted |= prev.is_some_and(|previous| value < previous);
        prev = Some(value);
    }
    if unsorted {
        return Err(JoinError::Frame(FrameError::CompatibilityRejected(
            format!("merge_asof: {side} column '{on}' must be sorted"),
        )));
    }
    Ok(())
}

/// Perform an asof merge between two DataFrames.
pub fn merge_asof(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    on: &str,
    direction: AsofDirection,
) -> Result<MergedDataFrame, JoinError> {
    merge_asof_with_options(left, right, on, direction, MergeAsofOptions::new())
}

/// Perform an asof merge between two DataFrames with additional options.
///
/// # Parameters
/// - `left`: Left DataFrame
/// - `right`: Right DataFrame
/// - `on`: Column name to merge on (must be numeric and sorted)
/// - `direction`: Match direction (Backward, Forward, Nearest)
/// - `options`: Additional merge options (allow_exact_matches, tolerance, by)
pub fn merge_asof_with_options(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    on: &str,
    direction: AsofDirection,
    options: MergeAsofOptions,
) -> Result<MergedDataFrame, JoinError> {
    merge_asof_on_with_options(left, right, on, on, direction, options)
}

/// Perform an asof merge with independently named ordering and grouping keys.
///
/// Unlike a shared `on` key, distinct `left_on` / `right_on` columns both
/// appear in the output. Grouping key pairs follow the same rule: only a
/// pair whose names are equal is emitted once. `options.by` selects common
/// grouping columns; `left_by` and `right_by` select paired side-specific
/// columns instead. Both frames must be globally sorted by their ordering key.
pub fn merge_asof_on_with_options(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &str,
    right_on: &str,
    direction: AsofDirection,
    options: MergeAsofOptions,
) -> Result<MergedDataFrame, JoinError> {
    merge_asof_on_with_indexer(left, right, left_on, right_on, direction, options)
        .map(|(merged, _)| merged)
}

/// An asof merge together with the source right-row position for every result row.
///
/// The indexer is produced by the same matching pass as the merged columns;
/// `None` identifies an unmatched left row. Index/column adapters can use it
/// to preserve the exact source key dtype and fill an unmatched key from the
/// left index, without re-running the join or round-tripping integers through
/// a float-promoted output column.
pub fn merge_asof_on_with_indexer(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &str,
    right_on: &str,
    direction: AsofDirection,
    options: MergeAsofOptions,
) -> Result<(MergedDataFrame, Vec<Option<usize>>), JoinError> {
    let tolerance = options.tolerance.map(AsofTolerance::Float);
    merge_asof_on_with_tolerance(
        left, right, left_on, right_on, direction, options, tolerance,
    )
}

/// Return the merged rows and their matched right positions, using the
/// supplied distance limit in place of `options.tolerance`.
pub fn merge_asof_on_with_tolerance(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    left_on: &str,
    right_on: &str,
    direction: AsofDirection,
    mut options: MergeAsofOptions,
    tolerance: Option<AsofTolerance>,
) -> Result<(MergedDataFrame, Vec<Option<usize>>), JoinError> {
    options.tolerance = tolerance.map(|limit| match limit {
        AsofTolerance::Integer(value) => value as f64,
        AsofTolerance::Float(value) => value,
    });
    let invalid =
        |message: &str| JoinError::Frame(FrameError::CompatibilityRejected(message.to_owned()));
    let (left_by, right_by) = match (&options.by, &options.left_by, &options.right_by) {
        (Some(by), None, None) => (by.as_slice(), by.as_slice()),
        (None, Some(left_by), Some(right_by)) => (left_by.as_slice(), right_by.as_slice()),
        (None, None, None) => (&[][..], &[][..]),
        (Some(_), _, _) => return Err(invalid("Can only pass by OR left_by and right_by")),
        (None, Some(_), None) => return Err(invalid("missing right_by")),
        (None, None, Some(_)) => return Err(invalid("missing left_by")),
    };
    if left_by.len() != right_by.len() {
        return Err(invalid("left_by and right_by must be the same length"));
    }
    let keys = AsofKeys {
        tolerance,
        left_on,
        right_on,
        left_by,
        right_by,
    };
    let right_matches = if left_by.is_empty() {
        asof_simple_matches(left, right, keys, direction, &options)?
    } else {
        asof_grouped_matches(left, right, keys, direction, &options)?
    };
    let merged = build_asof_output(left, right, keys, &right_matches, &options)?;
    Ok((merged, right_matches))
}

#[derive(Clone, Copy)]
struct AsofKeys<'a> {
    tolerance: Option<AsofTolerance>,
    left_on: &'a str,
    right_on: &'a str,
    left_by: &'a [String],
    right_by: &'a [String],
}

/// Simple asof merge without grouping.
fn asof_simple_matches(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    keys: AsofKeys<'_>,
    direction: AsofDirection,
    options: &MergeAsofOptions,
) -> Result<Vec<Option<usize>>, JoinError> {
    let on = keys.left_on;
    let right_on = keys.right_on;
    let left_key = left.columns().get(on).ok_or_else(|| {
        JoinError::Frame(FrameError::CompatibilityRejected(format!(
            "merge_asof: column '{on}' not found in left"
        )))
    })?;
    let right_key = right.columns().get(right_on).ok_or_else(|| {
        JoinError::Frame(FrameError::CompatibilityRejected(format!(
            "merge_asof: column '{right_on}' not found in right"
        )))
    })?;

    ensure_matching_asof_key_dtypes(left_key, right_key, on)?;

    let left_integer = IntegerAsofColumn::read(left_key, "left", on)?;
    let right_integer = IntegerAsofColumn::read(right_key, "right", right_on)?;
    if let (Some(left), Some(right)) = (left_integer, right_integer) {
        return Ok(compute_asof_matches_datetime64(
            left.key(),
            right.key(),
            direction,
            options.allow_exact_matches,
            keys.tolerance,
        ));
    }
    let left_vals = asof_numeric_values(left_key, "left", on)?;
    let right_vals = asof_numeric_values(right_key, "right", right_on)?;

    // Matching dtypes are necessary but not sufficient: pandas rejects
    // missing ordering keys on either side, including NaT. Validation runs
    // before matching so a missing row cannot silently disappear.
    ensure_sorted_non_decreasing(&left_vals, "left", on)?;
    ensure_sorted_non_decreasing(&right_vals, "right", right_on)?;

    let right_matches = compute_asof_matches(
        &left_vals,
        &right_vals,
        direction,
        options.allow_exact_matches,
        options.tolerance,
    );

    Ok(right_matches)
}

/// Grouped asof merge: match on `by` columns first, then asof within groups.
fn asof_grouped_matches(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    keys: AsofKeys<'_>,
    direction: AsofDirection,
    options: &MergeAsofOptions,
) -> Result<Vec<Option<usize>>, JoinError> {
    let on = keys.left_on;
    let right_on = keys.right_on;
    // Validate by columns exist
    for (col, right_col) in keys.left_by.iter().zip(keys.right_by) {
        let left_column = left.columns().get(col).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "merge_asof: 'by' column '{col}' not found in left"
            )))
        })?;
        let right_column = right.columns().get(right_col).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "merge_asof: 'by' column '{right_col}' not found in right"
            )))
        })?;
        ensure_matching_asof_key_dtypes(left_column, right_column, col)?;
        validate_object_join_keys(left_column)?;
        validate_object_join_keys(right_column)?;
    }

    let left_key = left.columns().get(on).ok_or_else(|| {
        JoinError::Frame(FrameError::CompatibilityRejected(format!(
            "merge_asof: column '{on}' not found in left"
        )))
    })?;
    let right_key = right.columns().get(right_on).ok_or_else(|| {
        JoinError::Frame(FrameError::CompatibilityRejected(format!(
            "merge_asof: column '{right_on}' not found in right"
        )))
    })?;

    ensure_matching_asof_key_dtypes(left_key, right_key, on)?;

    let left_integer = IntegerAsofColumn::read(left_key, "left", on)?;
    let right_integer = IntegerAsofColumn::read(right_key, "right", right_on)?;
    let integer_keys = left_integer
        .as_ref()
        .zip(right_integer.as_ref())
        .map(|(left, right)| (left.key(), right.key()));
    let (left_vals, right_vals) = if integer_keys.is_some() {
        (Vec::new(), Vec::new())
    } else {
        let left_vals = asof_numeric_values(left_key, "left", on)?;
        let right_vals = asof_numeric_values(right_key, "right", right_on)?;
        ensure_sorted_non_decreasing(&left_vals, "left", on)?;
        ensure_sorted_non_decreasing(&right_vals, "right", right_on)?;
        (left_vals, right_vals)
    };

    // Factorize both sides in a shared group-id space. The borrowed
    // single-key path avoids string allocation; the generic path uses the
    // same canonical equality as ordinary joins, including signed zero and
    // missing grouping values.
    let (left_ids, right_ids) = build_group_ids(left, right, keys.left_by, keys.right_by)?;

    // Group right rows by their `by` group id for asof matching (looked up by
    // `.get()` per left group below). No per-group sort validation is needed:
    // the global `ensure_sorted_non_decreasing` checks above already require the
    // `on` column to be non-decreasing over the whole frame, and every
    // per-group subsequence of a sorted column is itself sorted — so the old
    // per-group checks were unreachable (the global check fires first on any
    // unsorted input). FxHashMap (vs std SipHash) speeds the build.
    let mut right_groups: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for (idx, &id) in right_ids.iter().enumerate() {
        right_groups.entry(id).or_default().push(idx);
    }

    // Group LEFT rows by their `by` group id (preserving the globally-sorted
    // order within each group), then run the monotonic two-pointer asof sweep
    // ONCE per group over all of the group's left values — instead of rebuilding
    // the group's right-value vector and re-scanning it from scratch for every
    // individual left row (the old O(L·R) per group). compute_asof_matches
    // already drives a single left array with a monotonic cursor and handles
    // NaN left keys (→ None, cursor unchanged); because every per-group left
    // subsequence is sorted (the global `on` column is non-decreasing), the
    // grouped sweep yields the identical match for each left row as the old
    // fresh-per-row scan. Results are scattered by absolute left index, so the
    // output order is independent of group-iteration order.
    let mut left_groups: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for (left_idx, &id) in left_ids.iter().enumerate() {
        left_groups.entry(id).or_default().push(left_idx);
    }

    let mut right_matches: Vec<Option<usize>> = vec![None; left.len()];
    for (group_id, left_positions) in &left_groups {
        let Some(group_indices) = right_groups.get(group_id) else {
            continue; // no right rows for this group -> all matches stay None
        };
        let group_matches = if let Some((left_key, right_key)) = integer_keys {
            let take_group = |key: Datetime64AsofKey<'_>, positions: &[usize]| {
                let mut validity = ValidityMask::all_valid(positions.len());
                let data: Vec<i64> = positions
                    .iter()
                    .enumerate()
                    .map(|(out, &source)| {
                        if !key.is_valid(source) {
                            validity.set(out, false);
                        }
                        key.data[source]
                    })
                    .collect();
                (data, validity)
            };
            let (left_data, left_validity) = take_group(left_key, left_positions);
            let (right_data, right_validity) = take_group(right_key, group_indices);
            compute_asof_matches_datetime64(
                Datetime64AsofKey {
                    data: &left_data,
                    validity: &left_validity,
                    all_valid: left_validity.all(),
                    nat_is_missing: left_key.nat_is_missing,
                },
                Datetime64AsofKey {
                    data: &right_data,
                    validity: &right_validity,
                    all_valid: right_validity.all(),
                    nat_is_missing: right_key.nat_is_missing,
                },
                direction,
                options.allow_exact_matches,
                keys.tolerance,
            )
        } else {
            let group_right_vals: Vec<f64> = group_indices.iter().map(|&i| right_vals[i]).collect();
            let group_left_vals: Vec<f64> = left_positions.iter().map(|&i| left_vals[i]).collect();
            compute_asof_matches(
                &group_left_vals,
                &group_right_vals,
                direction,
                options.allow_exact_matches,
                options.tolerance,
            )
        };

        for (k, &left_idx) in left_positions.iter().enumerate() {
            if let Some(Some(group_idx)) = group_matches.get(k) {
                right_matches[left_idx] = Some(group_indices[*group_idx]);
            }
        }
    }

    Ok(right_matches)
}

/// Borrowed, allocation-free grouping keys for the single-column path.
/// Missing representations share one group, booleans share their integer
/// value, and periods retain their frequency. Nonmissing floats, intervals
/// and object values use the ordinary join engine's canonical key path.
#[derive(PartialEq, Eq, Hash)]
enum ByKey<'a> {
    Missing,
    Int(i64),
    Str(&'a str),
    Timedelta(i64),
    Datetime(i64),
    Period(fp_types::Period),
}

impl<'a> ByKey<'a> {
    fn from_scalar(s: &'a Scalar) -> Option<Self> {
        if s.is_missing() {
            return Some(ByKey::Missing);
        }
        Some(match s {
            Scalar::Null(_) => ByKey::Missing,
            Scalar::Bool(b) => ByKey::Int(i64::from(*b)),
            Scalar::Int64(v) => ByKey::Int(*v),
            Scalar::Utf8(s) => ByKey::Str(s.as_str()),
            Scalar::Timedelta64(v) => ByKey::Timedelta(*v),
            Scalar::Datetime64(v) => ByKey::Datetime(*v),
            Scalar::Period(v) => ByKey::Period(*v),
            Scalar::Float64(_) | Scalar::Interval(_) | Scalar::Object(_) => return None,
        })
    }
}

/// Factorize a single grouping column over both frames into a shared id space.
/// Unsupported borrowed keys fall back to canonical composite join keys.
fn try_factorize_typed<'a>(
    left: &'a [Scalar],
    right: &'a [Scalar],
) -> Option<(Vec<u32>, Vec<u32>)> {
    let mut codes: FxHashMap<ByKey<'a>, u32> = FxHashMap::default();
    let mut next = 0u32;
    let mut left_ids = Vec::with_capacity(left.len());
    for v in left {
        let id = *codes.entry(ByKey::from_scalar(v)?).or_insert_with(|| {
            let i = next;
            next += 1;
            i
        });
        left_ids.push(id);
    }
    let mut right_ids = Vec::with_capacity(right.len());
    for v in right {
        let id = *codes.entry(ByKey::from_scalar(v)?).or_insert_with(|| {
            let i = next;
            next += 1;
            i
        });
        right_ids.push(id);
    }
    Some((left_ids, right_ids))
}

/// Build dense u32 group ids for the left and right frames over the `by`
/// columns, sharing one id space. Returns `(left_ids, right_ids)`.
///
/// The single-key fast path borrows its scalar payloads. Other shapes use
/// canonical composite keys shared with equality joins, so float signed
/// zeros and different missing representations cannot split a group.
fn build_group_ids(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    by_cols: &[String],
    right_by_cols: &[String],
) -> Result<(Vec<u32>, Vec<u32>), JoinError> {
    if by_cols.len() == 1
        && let (Some(lcol), Some(rcol)) = (
            left.columns().get(&by_cols[0]),
            right.columns().get(&right_by_cols[0]),
        )
        && let Some(ids) = try_factorize_typed(lcol.values(), rcol.values())
    {
        return Ok(ids);
    }

    let left_keys = build_group_keys(left, by_cols)?;
    let right_keys = build_group_keys(right, right_by_cols)?;
    let mut codes: FxHashMap<CompositeJoinKey, u32> = FxHashMap::default();
    let mut next = 0u32;
    let mut intern = |k: &CompositeJoinKey, codes: &mut FxHashMap<CompositeJoinKey, u32>| {
        if let Some(&id) = codes.get(k) {
            id
        } else {
            let id = next;
            next += 1;
            codes.insert(k.clone(), id);
            id
        }
    };
    let left_ids = left_keys.iter().map(|k| intern(k, &mut codes)).collect();
    let right_ids = right_keys.iter().map(|k| intern(k, &mut codes)).collect();
    Ok((left_ids, right_ids))
}

/// Build grouping keys with the same equality semantics as an equi-join.
fn build_group_keys(
    df: &fp_frame::DataFrame,
    by_cols: &[String],
) -> Result<Vec<CompositeJoinKey>, JoinError> {
    let names: Vec<&str> = by_cols.iter().map(String::as_str).collect();
    let columns = collect_join_key_columns(df, &names, "grouping")?;
    Ok(collect_composite_keys(&columns))
}

/// Compute asof matches for a single group or the whole dataset.
fn compute_asof_matches(
    left_vals: &[f64],
    right_vals: &[f64],
    direction: AsofDirection,
    allow_exact_matches: bool,
    tolerance: Option<f64>,
) -> Vec<Option<usize>> {
    let mut right_non_nan_values = Vec::new();
    let mut right_non_nan_positions = Vec::new();
    for (pos, &rv) in right_vals.iter().enumerate() {
        if !rv.is_nan() {
            right_non_nan_values.push(rv);
            right_non_nan_positions.push(pos);
        }
    }

    let mut right_matches: Vec<Option<usize>> = Vec::with_capacity(left_vals.len());

    match direction {
        AsofDirection::Backward => {
            let mut best: Option<usize> = None;
            let mut best_val: Option<f64> = None;
            let mut j = 0usize;
            for &lv in left_vals {
                if lv.is_nan() {
                    right_matches.push(None);
                    continue;
                }
                // Advance while right <= left (or right < left if !allow_exact_matches)
                while j < right_non_nan_values.len() {
                    let rv = right_non_nan_values[j];
                    let should_include = if allow_exact_matches {
                        rv <= lv
                    } else {
                        rv < lv
                    };
                    if !should_include {
                        break;
                    }
                    best = Some(right_non_nan_positions[j]);
                    best_val = Some(rv);
                    j += 1;
                }

                // Check tolerance
                let matched = match (best, best_val, tolerance) {
                    (Some(idx), Some(rv), Some(tol)) if (lv - rv).abs() <= tol => Some(idx),
                    (Some(idx), _, None) => Some(idx),
                    _ => None,
                };
                right_matches.push(matched);
            }
        }
        AsofDirection::Forward => {
            let mut j = 0usize;
            for &lv in left_vals {
                if lv.is_nan() {
                    right_matches.push(None);
                    continue;
                }
                // Advance while right < left (or right <= left if !allow_exact_matches)
                while j < right_non_nan_values.len() {
                    let rv = right_non_nan_values[j];
                    let should_skip = if allow_exact_matches {
                        rv < lv
                    } else {
                        rv <= lv
                    };
                    if !should_skip {
                        break;
                    }
                    j += 1;
                }

                if j < right_non_nan_values.len() {
                    let rv = right_non_nan_values[j];
                    // Check tolerance
                    let matched = match tolerance {
                        Some(tol) if (rv - lv).abs() <= tol => Some(right_non_nan_positions[j]),
                        None => Some(right_non_nan_positions[j]),
                        _ => None,
                    };
                    right_matches.push(matched);
                } else {
                    right_matches.push(None);
                }
            }
        }
        AsofDirection::Nearest => {
            for &lv in left_vals {
                if lv.is_nan() {
                    right_matches.push(None);
                    continue;
                }
                if right_non_nan_values.is_empty() {
                    right_matches.push(None);
                    continue;
                }

                // For nearest, pick the closest neighbor on each side. The
                // candidate window depends on whether exact (equal) keys may
                // match:
                //   allow_exact:  lower = last value <= lv, upper = first value >= lv
                //   !allow_exact: lower = last value <  lv, upper = first value >  lv
                // Selecting the window up front (rather than excluding exact
                // matches after the fact) skips over runs of exact-equal keys
                // when they are disallowed, so a nearer non-equal key beyond
                // the run is still found — matching pandas merge_asof.
                let (lower, upper) = if allow_exact_matches {
                    let lo = right_non_nan_values.partition_point(|rv| *rv <= lv);
                    let up = right_non_nan_values.partition_point(|rv| *rv < lv);
                    (
                        if lo > 0 { Some(lo - 1) } else { None },
                        if up < right_non_nan_values.len() {
                            Some(up)
                        } else {
                            None
                        },
                    )
                } else {
                    let lo = right_non_nan_values.partition_point(|rv| *rv < lv);
                    let up = right_non_nan_values.partition_point(|rv| *rv <= lv);
                    (
                        if lo > 0 { Some(lo - 1) } else { None },
                        if up < right_non_nan_values.len() {
                            Some(up)
                        } else {
                            None
                        },
                    )
                };

                let chosen = match (lower, upper) {
                    (Some(l), Some(u)) => {
                        let lower_dist = (right_non_nan_values[l] - lv).abs();
                        let upper_dist = (right_non_nan_values[u] - lv).abs();
                        // Ties go to the lower (backward) neighbor, like pandas.
                        if upper_dist < lower_dist {
                            Some(u)
                        } else {
                            Some(l)
                        }
                    }
                    (Some(l), None) => Some(l),
                    (None, Some(u)) => Some(u),
                    (None, None) => None,
                };

                // Apply tolerance check
                let matched = match chosen {
                    Some(idx) => {
                        let rv = right_non_nan_values[idx];
                        match tolerance {
                            Some(tol) if (lv - rv).abs() <= tol => {
                                Some(right_non_nan_positions[idx])
                            }
                            None => Some(right_non_nan_positions[idx]),
                            _ => None,
                        }
                    }
                    None => None,
                };
                right_matches.push(matched);
            }
        }
    }

    right_matches
}

/// Build the output DataFrame from computed matches.
/// One output column of `build_asof_output`: left columns are present for every
/// row (clone), right columns are gathered by the asof match positions.
enum AsofOutputTask<'a> {
    LeftClone(&'a Column),
    RightGather(&'a Column),
}

fn build_asof_output(
    left: &fp_frame::DataFrame,
    right: &fp_frame::DataFrame,
    keys: AsofKeys<'_>,
    right_matches: &[Option<usize>],
    options: &MergeAsofOptions,
) -> Result<MergedDataFrame, JoinError> {
    let right_n = right.len();

    let left_col_names: Vec<String> = left.column_names().iter().map(|s| s.to_string()).collect();
    let right_col_names_all: Vec<String> =
        right.column_names().iter().map(|s| s.to_string()).collect();

    // Only identically named pairs are shared output keys. Distinct keys
    // remain separate columns, even when a key also names the other side's
    // payload column (which then receives the usual overlap suffix).
    let excluded_cols: HashSet<&str> = {
        let mut s = HashSet::new();
        if keys.left_on == keys.right_on {
            s.insert(keys.left_on);
        }
        for (left_by, right_by) in keys.left_by.iter().zip(keys.right_by) {
            if left_by == right_by {
                s.insert(left_by.as_str());
            }
        }
        s
    };

    let right_col_names: Vec<String> = right_col_names_all
        .iter()
        .filter(|c| !excluded_cols.contains(c.as_str()))
        .cloned()
        .collect();

    let left_name_set: HashSet<&String> = left_col_names.iter().collect();
    let right_name_set: HashSet<&String> = right_col_names_all.iter().collect();
    let overlap_names =
        collect_overlapping_column_names(&left_name_set, &right_name_set, &excluded_cols);
    let overlap_set: HashSet<String> = overlap_names.iter().cloned().collect();
    let suffixes = resolve_merge_suffixes(options.suffixes.clone());
    ensure_merge_suffixes_for_overlaps(&overlap_names, &suffixes)?;

    let n_out = left.len();
    let mut out_columns = ColumnStore::new();
    let mut column_order: Vec<String> = Vec::new();

    // Resolve every output column (name + build task) in order, then build the
    // columns — left columns clone all rows, right columns gather matched-or-null
    // values. Each output column is independent, so wide/large outputs build all
    // columns across a worker pool (br-frankenpandas-fu8f5; same disjoint-fill
    // pattern as the dense-i64/inner-merge builders). Bit-identical to the serial
    // loops: identical per-column result (left clone; right Scalar gather with
    // Null(NullKind::NaN) on unmatched, then Column::new with the source dtype),
    // inserted in the same order.
    let mut specs: Vec<(String, AsofOutputTask<'_>)> = Vec::new();
    for col_name in &left_col_names {
        let col = left.columns().get(col_name).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "merge_asof: left column '{col_name}' not found"
            )))
        })?;
        let output_name = if overlap_set.contains(col_name) {
            apply_merge_suffix(col_name, suffixes.left.as_deref())
        } else {
            col_name.clone()
        };
        specs.push((output_name, AsofOutputTask::LeftClone(col)));
    }
    for col_name in &right_col_names {
        let right_col = right.columns().get(col_name).ok_or_else(|| {
            JoinError::Frame(FrameError::CompatibilityRejected(format!(
                "merge_asof: right column '{col_name}' not found"
            )))
        })?;
        let output_name = if overlap_set.contains(col_name) {
            apply_merge_suffix(col_name, suffixes.right.as_deref())
        } else {
            col_name.clone()
        };
        specs.push((output_name, AsofOutputTask::RightGather(right_col)));
    }

    let build_one = |task: &AsofOutputTask<'_>| -> Result<Column, JoinError> {
        match task {
            AsofOutputTask::LeftClone(col) => Ok((*col).clone()),
            AsofOutputTask::RightGather(right_col) => {
                // Typed all-valid-Float64 gather (br-frankenpandas asof typed
                // output): an `as_f64_slice` source is all-valid, so it carries
                // NO NaN values (Float64 validity marks NaN invalid, and the
                // slice is gated on `validity.all()`). Gather matched data into a
                // contiguous f64 buffer + validity bitset instead of cloning a
                // 32 B Scalar per row and re-validating in Column::new. Bit-
                // identical to the Scalar path: a matched slot is a finite
                // `Float64(src[j])` (valid bit), an unmatched slot is
                // `Null(NullKind::NaN)` (cleared bit) — exactly what the Scalar
                // gather + Column::new produce, with no matched-NaN ambiguity
                // because the source has none.
                if let Some(src) = right_col.as_f64_slice() {
                    let mut data = Vec::with_capacity(n_out);
                    let mut validity = fp_columnar::ValidityMask::all_valid(n_out);
                    for (i, m) in right_matches.iter().enumerate() {
                        match m {
                            Some(j) if *j < right_n => data.push(src[*j]),
                            _ => {
                                // 0.0 datum + cleared bit is the gap convention:
                                // LazyNullableFloat64 materializes Null(NaN) only
                                // when the datum is NOT NaN, so an unmatched slot
                                // must use 0.0 (a NaN datum would materialize a
                                // present Float64(NaN) instead).
                                data.push(0.0);
                                validity.set(i, false);
                            }
                        }
                    }
                    return Ok(Column::from_f64_values_with_validity(data, validity)
                        .keeping_dtype_of(right_col));
                }
                // A right column that gains an UNMATCHED row gains a gap, and an
                // all-valid numpy int64 cannot hold one — pandas widens it to
                // float64, exactly as it does for the join family. This used to
                // be a hand-rolled gather ending in
                // `Column::new(right_col.dtype(), vals)`, which kept Int64 and
                // left the present values pinned as ints beside a NaN.
                //
                // MEASURED, live pandas 2.2.3:
                //   L = DataFrame({'time':[1,5,10], 'left_val':[10,50,100]})
                //   R = DataFrame({'time':[2,6],    'right_val':[20,60]})
                //   pd.merge_asof(L, R, on='time', direction='forward')
                //     right_val -> [20.0, 60.0, NaN]   dtype float64
                //     time and left_val stay int64 — they gain no gap
                //   with every left row matched, right_val stays int64
                //
                // Note the rule here is PER COLUMN, unlike Series.unstack where
                // a gap widens the whole frame: merge builds each output column
                // independently, so only the column that gains the gap moves.
                //
                // reindex_join_column_with_invented_gap is the helper the nywa8
                // join sweep already built for this, including the guard that a
                // source ALREADY carrying a missing value is nullable and keeps
                // its dtype. merge_asof was the sibling that sweep did not
                // reach; calling it rather than re-deriving the rule here.
                Ok(reindex_join_column_with_invented_gap(
                    right_col,
                    right_matches,
                )?)
            }
        }
    };

    let built: Vec<Result<Column, JoinError>> = {
        let thread_count = join_parallel_thread_count();
        if specs.len() > 1 && n_out >= DENSE_I64_INNER_PARALLEL_MIN_VALUES && thread_count > 1 {
            let mut slots: Vec<Option<Result<Column, JoinError>>> =
                (0..specs.len()).map(|_| None).collect();
            let chunk = specs.len().div_ceil(thread_count).max(1);
            let build_one = &build_one;
            std::thread::scope(|scope| {
                for (spec_chunk, slot_chunk) in specs.chunks(chunk).zip(slots.chunks_mut(chunk)) {
                    scope.spawn(move || {
                        for ((_, task), slot) in spec_chunk.iter().zip(slot_chunk) {
                            *slot = Some(build_one(task));
                        }
                    });
                }
            });
            slots
                .into_iter()
                .map(|c| c.expect("every asof output column must be built"))
                .collect()
        } else {
            specs.iter().map(|(_, task)| build_one(task)).collect()
        }
    };

    for ((output_name, _), column) in specs.into_iter().zip(built) {
        insert_merged_output_column(&mut out_columns, &mut column_order, output_name, column?)?;
    }

    Ok(MergedDataFrame {
        index: left.index().clone(),
        columns: out_columns,
        column_order,
    })
}

impl DataFrameMergeExt for fp_frame::DataFrame {
    fn merge(
        &self,
        other: &fp_frame::DataFrame,
        on: &[&str],
        how: JoinType,
    ) -> Result<MergedDataFrame, JoinError> {
        merge_dataframes_on(self, other, on, how)
    }

    fn merge_with_options(
        &self,
        other: &fp_frame::DataFrame,
        left_on: &[&str],
        right_on: &[&str],
        how: JoinType,
        options: MergeExecutionOptions,
    ) -> Result<MergedDataFrame, JoinError> {
        merge_dataframes_on_with_options(self, other, left_on, right_on, how, options)
    }

    fn join_on_index(
        &self,
        other: &fp_frame::DataFrame,
        how: JoinType,
    ) -> Result<MergedDataFrame, JoinError> {
        let left = self.reset_index(false)?;
        let right = other.reset_index(false)?;
        merge_dataframes_on(&left, &right, &["index"], how)
    }

    fn merge_asof(
        &self,
        other: &fp_frame::DataFrame,
        on: &str,
        direction: &str,
    ) -> Result<MergedDataFrame, JoinError> {
        self.merge_asof_with_options(other, on, direction, MergeAsofOptions::new())
    }

    fn merge_asof_with_options(
        &self,
        other: &fp_frame::DataFrame,
        on: &str,
        direction: &str,
        options: MergeAsofOptions,
    ) -> Result<MergedDataFrame, JoinError> {
        let dir = match direction {
            "backward" => AsofDirection::Backward,
            "forward" => AsofDirection::Forward,
            "nearest" => AsofDirection::Nearest,
            _ => {
                return Err(JoinError::Frame(FrameError::CompatibilityRejected(
                    format!("merge_asof: invalid direction '{direction}'"),
                )));
            }
        };
        crate::merge_asof_with_options(self, other, on, dir, options)
    }

    fn merge_ordered(
        &self,
        other: &fp_frame::DataFrame,
        on: &[&str],
        fill_method: Option<&str>,
    ) -> Result<MergedDataFrame, JoinError> {
        crate::merge_ordered(self, other, on, fill_method)
    }
}

#[cfg(test)]
mod tests {
    use fp_columnar::{Column, ValidityMask};
    use fp_frame::{ColumnStore, Series};
    use fp_index::{Index, IndexLabel};
    use fp_types::{DType, NullKind, Scalar};

    use super::{
        DataFrameMergeExt, DenseI64InnerOutputPlan, DenseI64LaneData, FusedInt64OutputColumn,
        FusedInt64Side, InnerPositionPlan, JoinExecutionOptions, JoinType, PositionSelection,
        ResolvedMergeSuffixes, build_dense_i64_inner_output_data,
        build_single_key_dense_cycle_i64_left_merge_output,
        build_single_key_dense_i64_left_merge_output,
        build_single_key_dense_i64_right_merge_output,
        build_single_key_inner_contiguous_no_overlap_output, dense_int64_outer_positions,
        join_series, join_series_with_options, join_series_with_trace,
        lower_hex_overlap_plan_from_certificates, ordered_unique_int64_outer_positions,
        ordered_unique_utf8_inner_position_plan, ordered_unique_utf8_inner_positions,
        ordered_utf8_lower_hex_overlap_len, scalar_utf8_left_positions,
        scalar_utf8_outer_positions, sorted_contiguous_utf8_inner_positions,
        strictly_increasing_utf8_key_spans, utf8_span_lower_bound,
    };

    fn contiguous_utf8_column(values: &[&str]) -> Column {
        let mut bytes = Vec::new();
        let mut offsets = Vec::with_capacity(values.len() + 1);
        offsets.push(0);
        for value in values {
            bytes.extend_from_slice(value.as_bytes());
            offsets.push(bytes.len());
        }
        Column::from_utf8_contiguous(bytes, offsets)
    }

    fn utf8_key_merge_frame(keys: &[&str], value_name: &str, base: i64) -> DataFrame {
        let index = Index::new(
            (0..keys.len())
                .map(|row| IndexLabel::Int64(row as i64))
                .collect(),
        );
        let mut columns = ColumnStore::new();
        columns.insert("id".to_owned(), contiguous_utf8_column(keys));
        columns.insert(
            value_name.to_owned(),
            Column::from_i64_values((0..keys.len()).map(|row| base + row as i64).collect()),
        );
        DataFrame::new_with_column_order(
            index,
            columns,
            vec!["id".to_owned(), value_name.to_owned()],
        )
        .expect("utf8 key frame")
    }

    fn scalar_utf8_column(values: &[&str]) -> Column {
        Column::from_values(
            values
                .iter()
                .map(|value| Scalar::Utf8((*value).to_owned()))
                .collect(),
        )
        .expect("scalar utf8 column")
    }

    #[test]
    fn scalar_utf8_left_positions_preserve_duplicate_order_blackthrush() {
        let left = scalar_utf8_column(&["b", "a", "b", "x"]);
        let right = scalar_utf8_column(&["a", "b", "b"]);

        let (left_positions, right_positions) =
            scalar_utf8_left_positions(&left, &right).expect("scalar utf8 left positions");

        assert_eq!(
            left_positions,
            vec![Some(0), Some(0), Some(1), Some(2), Some(2), Some(3)]
        );
        assert_eq!(
            right_positions,
            vec![Some(1), Some(2), Some(0), Some(1), Some(2), None]
        );
    }

    #[test]
    fn scalar_utf8_outer_positions_sort_keys_and_keep_unmatched_blackthrush() {
        let left = scalar_utf8_column(&["b", "a", "b", "x"]);
        let right = scalar_utf8_column(&["a", "b", "b", "z"]);

        let (left_positions, right_positions) =
            scalar_utf8_outer_positions(&left, &right).expect("scalar utf8 outer positions");

        assert_eq!(
            left_positions,
            vec![Some(1), Some(0), Some(0), Some(2), Some(2), Some(3), None,]
        );
        assert_eq!(
            right_positions,
            vec![Some(0), Some(1), Some(2), Some(1), Some(2), None, Some(3),]
        );
    }

    #[test]
    fn dense_outer_positions_group_repeated_keys_e186m() {
        // Each side's rows grouped by key in one counting pass: keys
        // ascending, a key's left rows in order, each with its right rows
        // in order, a one-sided key with None opposite (br-frankenpandas-e186m).
        let left = Column::from_i64_values(vec![3, 1, 3, 2]);
        let right = Column::from_i64_values(vec![1, 3, 3, 5]);
        let (left_positions, right_positions) =
            dense_int64_outer_positions(&left, &right).expect("dense outer positions");
        assert_eq!(
            left_positions,
            vec![Some(1), Some(3), Some(0), Some(0), Some(2), Some(2), None]
        );
        assert_eq!(
            right_positions,
            vec![Some(0), None, Some(1), Some(2), Some(1), Some(2), Some(3)]
        );
        // A key holding a missing value, or keys spread past the dense table,
        // decline (NEGATIVE).
        let gappy = Column::new(
            DType::Int64,
            vec![Scalar::Int64(1), Scalar::Null(NullKind::Null)],
        )
        .expect("int column with a gap");
        assert!(dense_int64_outer_positions(&gappy, &right).is_none());
        let sparse = Column::from_i64_values(vec![0, 1_000_000_000, 0]);
        assert!(dense_int64_outer_positions(&sparse, &right).is_none());
    }

    #[test]
    fn inner_join_multiplies_cardinality_for_duplicates() {
        let left = Series::from_values(
            "left",
            vec!["k".into(), "k".into(), "x".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
        )
        .expect("left");

        let right = Series::from_values(
            "right",
            vec!["k".into(), "k".into()],
            vec![Scalar::Int64(10), Scalar::Int64(20)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Inner).expect("join");
        assert_eq!(out.index.labels().len(), 4);
        assert_eq!(
            out.left_values.values(),
            &[
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2)
            ]
        );
    }

    #[test]
    fn left_join_injects_missing_for_unmatched_right_rows() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right =
            Series::from_values("right", vec!["a".into()], vec![Scalar::Int64(10)]).expect("right");

        let out = join_series(&left, &right, JoinType::Left).expect("join");
        // The right side gains a gap, so pandas widens it to float64 and the
        // gap is a NaN — on a LEFT join exactly as on an outer one. MEASURED,
        // live pandas 2.2.3, l=[10,20,30]@[1,2,3] joined with r=[200]@[2]:
        //   how='left'  -> l int64 [10,20,30]   r float64 [nan, 200.0, nan]
        //   how='outer' -> same
        // This assertion previously pinned Int64 + Null(Null), which was
        // FrankenPandas' own pre-fix answer. (br-frankenpandas-nywa8)
        assert_eq!(
            out.right_values.values(),
            &[Scalar::Float64(10.0), Scalar::Null(NullKind::NaN)]
        );
    }

    #[test]
    fn arena_join_matches_global_allocator_behavior() {
        let left = Series::from_values(
            "left",
            vec!["k".into(), "k".into(), "x".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
        )
        .expect("left");

        let right = Series::from_values(
            "right",
            vec!["k".into(), "k".into()],
            vec![Scalar::Int64(10), Scalar::Int64(20)],
        )
        .expect("right");

        let global = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions {
                use_arena: false,
                arena_budget_bytes: 0,
            },
        )
        .expect("global join");

        let arena = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions::default(),
        )
        .expect("arena join");

        assert_eq!(arena, global);
    }

    #[test]
    fn arena_join_falls_back_when_budget_is_too_small() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "a".into(), "a".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["a".into(), "a".into()],
            vec![Scalar::Int64(10), Scalar::Int64(20)],
        )
        .expect("right");

        let options = JoinExecutionOptions {
            use_arena: true,
            arena_budget_bytes: 1,
        };
        let (fallback_out, trace) =
            join_series_with_trace(&left, &right, JoinType::Inner, options).expect("fallback join");
        let global_out = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions {
                use_arena: false,
                arena_budget_bytes: 0,
            },
        )
        .expect("global join");

        assert_eq!(fallback_out, global_out);
        assert!(!trace.used_arena);
        assert!(trace.estimated_bytes > options.arena_budget_bytes);
    }

    #[test]
    fn arena_join_is_stable_across_many_small_operations() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(10), Scalar::Int64(20)],
        )
        .expect("right");

        let options = JoinExecutionOptions::default();
        for _ in 0..1_000 {
            let out = join_series_with_options(&left, &right, JoinType::Inner, options)
                .expect("arena join");
            assert_eq!(out.index.labels().len(), 2);
            assert_eq!(
                out.right_values.values(),
                &[Scalar::Int64(10), Scalar::Int64(20)]
            );
        }
    }

    /// AG-06-T test #8: 100K-row inner join with arena -> correct output, no OOM.
    #[test]
    fn arena_large_join_100k_rows() {
        let n = 100_000;
        let labels: Vec<IndexLabel> = (0..n).map(|i| IndexLabel::Int64(i as i64 % 1000)).collect();
        let values: Vec<Scalar> = (0..n).map(|i| Scalar::Int64(i as i64)).collect();

        let left = Series::from_values("left", labels.clone(), values.clone()).expect("left");
        let right = Series::from_values("right", labels, values).expect("right");

        let out = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions::default(),
        )
        .expect("100K arena join");

        // With 1000 distinct keys, each appearing 100 times on each side,
        // inner join produces 100 * 100 * 1000 = 10M rows.
        // But that's too large; use a budget that forces fallback.
        let out_fallback = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions {
                use_arena: true,
                arena_budget_bytes: 1,
            },
        )
        .expect("100K fallback join");

        assert_eq!(out.index.labels().len(), out_fallback.index.labels().len());
    }

    #[test]
    fn right_join_contains_all_right_labels() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["b".into(), "c".into()],
            vec![Scalar::Int64(20), Scalar::Int64(30)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Right).expect("join");
        // Right join: all right labels preserved. "b" matches, "c" unmatched.
        assert_eq!(out.index.labels().len(), 2);
        assert_eq!(
            out.index.labels(),
            &[IndexLabel::Utf8("b".into()), IndexLabel::Utf8("c".into())]
        );
        // "b" matched -> left=2, right=20. "c" unmatched -> left is a gap, so
        // the LEFT lane widens to float64 with a NaN (br-frankenpandas-nywa8;
        // the widening follows the invented gap, not the join type).
        assert_eq!(
            out.left_values.values(),
            &[Scalar::Float64(2.0), Scalar::Null(NullKind::NaN)]
        );
        assert_eq!(
            out.right_values.values(),
            &[Scalar::Int64(20), Scalar::Int64(30)]
        );
    }

    #[test]
    fn right_join_multiplies_cardinality_for_duplicates() {
        let left = Series::from_values(
            "left",
            vec!["k".into(), "k".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["k".into(), "x".into()],
            vec![Scalar::Int64(10), Scalar::Int64(30)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Right).expect("join");
        // "k" in right matches 2 left rows -> 2 output rows for "k", plus 1 for "x" unmatched.
        assert_eq!(out.index.labels().len(), 3);
        assert_eq!(
            out.right_values.values(),
            &[Scalar::Int64(10), Scalar::Int64(10), Scalar::Int64(30)]
        );
    }

    #[test]
    fn outer_join_contains_all_labels_from_both_sides() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["b".into(), "c".into()],
            vec![Scalar::Int64(20), Scalar::Int64(30)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Outer).expect("join");
        // Outer: "a" (left only), "b" (both), "c" (right only) -> 3 rows
        assert_eq!(out.index.labels().len(), 3);
        assert_eq!(
            out.left_values.values(),
            &[
                Scalar::Float64(1.0),
                Scalar::Float64(2.0),
                Scalar::Null(NullKind::NaN)
            ]
        );
        assert_eq!(
            out.right_values.values(),
            &[
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(20.0),
                Scalar::Float64(30.0)
            ]
        );
    }

    #[test]
    fn outer_join_sorts_union_labels_like_pandas() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "c".into()],
            vec![Scalar::Int64(1), Scalar::Int64(3)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["b".into(), "c".into()],
            vec![Scalar::Int64(20), Scalar::Int64(30)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Outer).expect("join");
        assert_eq!(
            out.index.labels(),
            &[
                IndexLabel::Utf8("a".into()),
                IndexLabel::Utf8("b".into()),
                IndexLabel::Utf8("c".into())
            ]
        );
        assert_eq!(
            out.left_values.values(),
            &[
                Scalar::Float64(1.0),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(3.0)
            ]
        );
        assert_eq!(
            out.right_values.values(),
            &[
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(20.0),
                Scalar::Float64(30.0)
            ]
        );
    }

    #[test]
    fn outer_join_with_duplicates() {
        let left = Series::from_values(
            "left",
            vec!["k".into(), "k".into(), "a".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["k".into(), "z".into()],
            vec![Scalar::Int64(10), Scalar::Int64(99)],
        )
        .expect("right");

        let out = join_series(&left, &right, JoinType::Outer).expect("join");
        // "k" x "k": 2 matched rows. "a": left-only (1 row). "z": right-only (1 row).
        assert_eq!(out.index.labels().len(), 4);
    }

    #[test]
    fn arena_right_join_matches_global() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["b".into(), "c".into()],
            vec![Scalar::Int64(20), Scalar::Int64(30)],
        )
        .expect("right");

        let global = join_series_with_options(
            &left,
            &right,
            JoinType::Right,
            JoinExecutionOptions {
                use_arena: false,
                arena_budget_bytes: 0,
            },
        )
        .expect("global");
        let arena = join_series_with_options(
            &left,
            &right,
            JoinType::Right,
            JoinExecutionOptions::default(),
        )
        .expect("arena");
        assert_eq!(arena, global);
    }

    #[test]
    fn arena_outer_join_matches_global() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["b".into(), "c".into()],
            vec![Scalar::Int64(20), Scalar::Int64(30)],
        )
        .expect("right");

        let global = join_series_with_options(
            &left,
            &right,
            JoinType::Outer,
            JoinExecutionOptions {
                use_arena: false,
                arena_budget_bytes: 0,
            },
        )
        .expect("global");
        let arena = join_series_with_options(
            &left,
            &right,
            JoinType::Outer,
            JoinExecutionOptions::default(),
        )
        .expect("arena");
        assert_eq!(arena, global);
    }

    /// AG-06-T test #6: arena is scoped per-operation. Two sequential
    /// operations each get their own arena (verified by both succeeding).
    #[test]
    fn arena_reset_between_operations() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .expect("left");
        let right = Series::from_values(
            "right",
            vec!["a".into(), "c".into()],
            vec![Scalar::Int64(10), Scalar::Int64(30)],
        )
        .expect("right");

        // Operation 1: inner join
        let out1 = join_series_with_options(
            &left,
            &right,
            JoinType::Inner,
            JoinExecutionOptions::default(),
        )
        .expect("op1");
        assert_eq!(out1.index.labels().len(), 1);

        // Operation 2: left join (arena from op1 was freed)
        let out2 = join_series_with_options(
            &left,
            &right,
            JoinType::Left,
            JoinExecutionOptions::default(),
        )
        .expect("op2");
        assert_eq!(out2.index.labels().len(), 2);
    }

    // ---- DataFrame merge tests (bd-2gi.17) ----

    use fp_frame::{DataFrame, FrameError};

    use super::{
        JoinError, MergeExecutionOptions, MergeValidateMode, MergedDataFrame,
        build_single_key_dense_right_merge_output, dense_int64_right_positions, merge_dataframes,
        merge_dataframes_on, merge_dataframes_on_with, merge_dataframes_on_with_options,
        ordered_identity_int64_keys_match, resolve_merge_suffixes,
    };

    fn make_left_df() -> DataFrame {
        DataFrame::from_dict(
            &["id", "val_a"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "val_a",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap()
    }

    fn make_right_df() -> DataFrame {
        DataFrame::from_dict(
            &["id", "val_b"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)],
                ),
                (
                    "val_b",
                    vec![Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(400)],
                ),
            ],
        )
        .unwrap()
    }

    #[test]
    fn merge_preserves_pandas_column_order_for_nonalphabetical_names() {
        // br-frankenpandas-691lh: output columns follow pandas order — key/left
        // columns in the LEFT frame's source order, then right non-key columns —
        // not alphabetical (the columns map is a BTreeMap). Verified vs pandas
        // 2.2.3: merge(left[k,zebra,apple], right[k,mango], on=k)
        //   -> [k, zebra, apple, mango].
        let left = DataFrame::from_dict(
            &["k", "zebra", "apple"],
            vec![
                ("k", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("zebra", vec![Scalar::Int64(10), Scalar::Int64(20)]),
                ("apple", vec![Scalar::Int64(30), Scalar::Int64(40)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k", "mango"],
            vec![
                ("k", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("mango", vec![Scalar::Int64(50), Scalar::Int64(60)]),
            ],
        )
        .unwrap();
        let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).unwrap();
        let order: Vec<&str> = merged.column_order.iter().map(String::as_str).collect();
        assert_eq!(order, ["k", "zebra", "apple", "mango"]);
    }

    #[test]
    fn merge_outer_gap_widens_int64_and_keeps_int64_nullable_4qg5w_11() {
        // DISC-011's merge row (pandas 2.2.3): the row an outer merge invents
        // is float64 NaN in a numpy int64 column and NA in a nullable Int64.
        let frame = |key: &str, keys: &[i64], name: &str, dtype: DType, values: &[i64]| {
            let ints = |xs: &[i64]| xs.iter().map(|x| Scalar::Int64(*x)).collect::<Vec<_>>();
            let labels = (0..keys.len() as i64).map(IndexLabel::Int64).collect();
            let columns = std::collections::BTreeMap::from([
                (
                    key.to_owned(),
                    Column::new(DType::Int64, ints(keys)).unwrap(),
                ),
                (name.to_owned(), Column::new(dtype, ints(values)).unwrap()),
            ]);
            DataFrame::new_with_column_order(
                Index::new(labels),
                columns,
                vec![key.to_owned(), name.to_owned()],
            )
            .unwrap()
        };
        for (dtype, widened) in [
            (DType::Int64, DType::Float64),
            (DType::Int64Nullable, DType::Int64Nullable),
        ] {
            let left = frame("k", &[1, 2], "v", dtype.clone(), &[7, 8]);
            let right = frame("k", &[2, 3], "w", dtype.clone(), &[5, 6]);
            let merged = merge_dataframes(&left, &right, "k", JoinType::Outer).unwrap();
            let v = merged.columns.get("v").unwrap();
            assert_eq!(v.dtype(), widened, "{dtype:?}");
            match widened {
                DType::Float64 => {
                    assert_eq!(v.values()[0], Scalar::Float64(7.0));
                    assert_eq!(v.values()[2], Scalar::Null(NullKind::NaN));
                }
                _ => {
                    assert_eq!(v.values()[0], Scalar::Int64(7));
                    assert!(v.values()[2].is_missing(), "{dtype:?}: {:?}", v.values());
                }
            }
        }
    }

    #[test]
    fn join_row_count_lattice_n8npw() {
        // Invariant (br-frankenpandas-n8npw): inner<=left<=outer and inner<=right<=outer
        // by row count. Seeded LCG, no mocks.
        let mut s: u64 = 0x4e57_0b1c_2d3e_4f55;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        for iter in 0..300u32 {
            let ln = (next() % 6) as usize + 1;
            let rn = (next() % 6) as usize + 1;
            let lk: Vec<Scalar> = (0..ln)
                .map(|_| Scalar::Int64((next() % 4) as i64))
                .collect();
            let rk: Vec<Scalar> = (0..rn)
                .map(|_| Scalar::Int64((next() % 4) as i64))
                .collect();
            let left = DataFrame::from_dict(
                &["k", "lv"],
                vec![
                    ("k", lk),
                    ("lv", (0..ln).map(|i| Scalar::Int64(i as i64)).collect()),
                ],
            )
            .unwrap();
            let right = DataFrame::from_dict(
                &["k", "rv"],
                vec![
                    ("k", rk),
                    ("rv", (0..rn).map(|i| Scalar::Int64(i as i64)).collect()),
                ],
            )
            .unwrap();
            let rows = |jt| {
                let m = merge_dataframes(&left, &right, "k", jt).unwrap();
                merged_values(&m, "k").unwrap().len()
            };
            let inner = rows(JoinType::Inner);
            let lj = rows(JoinType::Left);
            let rj = rows(JoinType::Right);
            let outer = rows(JoinType::Outer);
            assert!(
                inner <= lj && lj <= outer,
                "inner<=left<=outer iter={iter}: {inner} {lj} {outer}"
            );
            assert!(
                inner <= rj && rj <= outer,
                "inner<=right<=outer iter={iter}: {inner} {rj} {outer}"
            );
        }
    }

    #[test]
    fn right_join_null_fill_multiset_7je8m() {
        use std::collections::HashMap;
        // Differential (br-frankenpandas-7je8m): RIGHT join preserves every right row;
        // matched left payload cross-product else null. (key, lv-or-None, rv) multiset
        // vs oracle. Seeded LCG, no mocks.
        let mut s: u64 = 0x4e57_0b1c_2d3e_4f54;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        for iter in 0..300u32 {
            let ln = (next() % 6) as usize + 1;
            let rn = (next() % 6) as usize + 1;
            let lk: Vec<i64> = (0..ln).map(|_| (next() % 4) as i64).collect();
            let lv: Vec<i64> = (0..ln).map(|i| i as i64).collect();
            let rk: Vec<i64> = (0..rn).map(|_| (next() % 4) as i64).collect();
            let rv: Vec<i64> = (0..rn).map(|i| 100 + i as i64).collect();
            let left = DataFrame::from_dict(
                &["k", "lv"],
                vec![
                    ("k", lk.iter().map(|&x| Scalar::Int64(x)).collect()),
                    ("lv", lv.iter().map(|&x| Scalar::Int64(x)).collect()),
                ],
            )
            .unwrap();
            let right = DataFrame::from_dict(
                &["k", "rv"],
                vec![
                    ("k", rk.iter().map(|&x| Scalar::Int64(x)).collect()),
                    ("rv", rv.iter().map(|&x| Scalar::Int64(x)).collect()),
                ],
            )
            .unwrap();
            let merged = merge_dataframes(&left, &right, "k", JoinType::Right).unwrap();

            let ks = merged_values(&merged, "k").unwrap();
            let lvs = merged_values(&merged, "lv").unwrap();
            let rvs = merged_values(&merged, "rv").unwrap();
            let ki = |v: &Scalar| -> i64 {
                match v {
                    Scalar::Int64(x) => *x,
                    Scalar::Float64(x) => *x as i64,
                    _ => i64::MIN,
                }
            };
            let kopt =
                |v: &Scalar| -> Option<i64> { if v.is_missing() { None } else { Some(ki(v)) } };
            let mut got: Vec<(i64, Option<i64>, i64)> = (0..ks.len())
                .map(|i| (ki(&ks[i]), kopt(&lvs[i]), ki(&rvs[i])))
                .collect();
            // Oracle.
            let mut lby: HashMap<i64, Vec<i64>> = HashMap::new();
            for i in 0..ln {
                lby.entry(lk[i]).or_default().push(lv[i]);
            }
            let mut exp: Vec<(i64, Option<i64>, i64)> = Vec::new();
            for i in 0..rn {
                match lby.get(&rk[i]) {
                    Some(lvals) => {
                        for &a in lvals {
                            exp.push((rk[i], Some(a), rv[i]));
                        }
                    }
                    None => exp.push((rk[i], None, rv[i])),
                }
            }
            got.sort();
            exp.sort();
            assert_eq!(got, exp, "right join multiset iter={iter}");
        }
    }

    #[test]
    fn inner_join_utf8_value_multiset_fr4ns() {
        use std::collections::HashMap;
        // Differential (br-frankenpandas-fr4ns): inner join on Utf8 keys; the (key,
        // lv, rv) multiset == per-key cross-product (5foyp was int/dense; jlf8d a
        // single case). Seeded LCG, no mocks.
        let mut s: u64 = 0x4e57_0b1c_2d3e_4f51;
        let mut next = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 33) as u32
        };
        let key = |n: u32| Scalar::Utf8(format!("{}", (b'a' + (n % 4) as u8) as char));
        for iter in 0..300u32 {
            let ln = (next() % 6) as usize + 1;
            let rn = (next() % 6) as usize + 1;
            let lk: Vec<Scalar> = (0..ln).map(|_| key(next())).collect();
            let lv: Vec<i64> = (0..ln).map(|i| i as i64).collect();
            let rk: Vec<Scalar> = (0..rn).map(|_| key(next())).collect();
            let rv: Vec<i64> = (0..rn).map(|i| 100 + i as i64).collect();
            let left = DataFrame::from_dict(
                &["k", "lv"],
                vec![
                    ("k", lk.clone()),
                    ("lv", lv.iter().map(|&x| Scalar::Int64(x)).collect()),
                ],
            )
            .unwrap();
            let right = DataFrame::from_dict(
                &["k", "rv"],
                vec![
                    ("k", rk.clone()),
                    ("rv", rv.iter().map(|&x| Scalar::Int64(x)).collect()),
                ],
            )
            .unwrap();
            let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).unwrap();

            let ks = merged_values(&merged, "k").unwrap();
            let lvs = merged_values(&merged, "lv").unwrap();
            let rvs = merged_values(&merged, "rv").unwrap();
            let kstr = |v: &Scalar| -> String {
                match v {
                    Scalar::Utf8(x) => x.clone(),
                    _ => String::new(),
                }
            };
            let ki = |v: &Scalar| -> i64 {
                match v {
                    Scalar::Int64(x) => *x,
                    _ => i64::MIN,
                }
            };
            let mut got: Vec<(String, i64, i64)> = (0..ks.len())
                .map(|i| (kstr(&ks[i]), ki(&lvs[i]), ki(&rvs[i])))
                .collect();
            // Oracle: per-key cross product.
            let mut lby: HashMap<String, Vec<i64>> = HashMap::new();
            for i in 0..ln {
                lby.entry(kstr(&lk[i])).or_default().push(lv[i]);
            }
            let mut rby: HashMap<String, Vec<i64>> = HashMap::new();
            for i in 0..rn {
                rby.entry(kstr(&rk[i])).or_default().push(rv[i]);
            }
            let mut exp: Vec<(String, i64, i64)> = Vec::new();
            for (k, lvals) in &lby {
                if let Some(rvals) = rby.get(k) {
                    for &a in lvals {
                        for &b in rvals {
                            exp.push((k.clone(), a, b));
                        }
                    }
                }
            }
            got.sort();
            exp.sort();
            assert_eq!(got, exp, "inner Utf8 multiset iter={iter}");
        }
    }

    #[test]
    fn inner_join_utf8_keys_jlf8d() {
        use std::collections::HashMap;
        // br-frankenpandas-jlf8d: inner join on Utf8 keys (general/hash path).
        let s = |v: &str| Scalar::Utf8(v.to_owned());
        let left = DataFrame::from_dict(
            &["k", "lv"],
            vec![
                ("k", vec![s("a"), s("b"), s("c")]),
                (
                    "lv",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["k", "rv"],
            vec![
                ("k", vec![s("b"), s("c"), s("d")]),
                (
                    "rv",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .expect("right");
        let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).expect("merge");

        let keys = merged_values(&merged, "k").expect("k");
        let lv = merged_values(&merged, "lv").expect("lv");
        let rv = merged_values(&merged, "rv").expect("rv");
        let exp_lv: HashMap<&str, i64> = [("b", 2), ("c", 3)].into_iter().collect();
        let exp_rv: HashMap<&str, i64> = [("b", 10), ("c", 20)].into_iter().collect();
        assert_eq!(keys.len(), 2, "inner keys = {{b,c}}");
        for i in 0..keys.len() {
            let k = match &keys[i] {
                Scalar::Utf8(x) => x.as_str(),
                _ => "?",
            };
            let geti = |s: &Scalar| match s {
                Scalar::Int64(v) => *v,
                _ => i64::MIN,
            };
            assert_eq!(geti(&lv[i]), exp_lv[k], "lv at {k}");
            assert_eq!(geti(&rv[i]), exp_rv[k], "rv at {k}");
        }
    }

    #[test]
    fn merge_indicator_is_held_as_codes_fl3f0() {
        // br-frankenpandas-fl3f0: `_merge` is each row's code into the fixed
        // categories [left_only, right_only, both] (0 / 1 / 2), as pandas'
        // Categorical - a String a row was made into a Scalar-backed
        // categorical - and reads back as those categories. NEGATIVE: a row
        // in neither side would be missing (-1), never a category.
        let left_positions = [Some(0), Some(1), None, Some(2)];
        let right_positions = [None, Some(0), Some(1), Some(1)];
        let column = super::build_merge_indicator_column(&left_positions, &right_positions);
        assert_eq!(column.dtype(), fp_types::DType::Categorical);
        assert_eq!(column.categorical_codes(), Some(&[0, 2, 1, 2][..]));
        let categories: Vec<Scalar> = ["left_only", "right_only", "both"]
            .map(|category| Scalar::Utf8(category.to_owned()))
            .to_vec();
        assert_eq!(
            column.categorical().map(|meta| meta.categories.clone()),
            Some(categories)
        );
        let shown: Vec<Scalar> = ["left_only", "both", "right_only", "both"]
            .map(|value| Scalar::Utf8(value.to_owned()))
            .to_vec();
        assert_eq!(column.values(), shown.as_slice());
        let neither = super::build_merge_indicator_column(&[None], &[None]);
        assert_eq!(neither.categorical_codes(), Some(&[-1][..]));
        assert!(neither.values()[0].is_missing());
    }

    #[test]
    fn merge_indicator_column_d3ec6() {
        use std::collections::BTreeSet;
        // br-frankenpandas-d3ec6: outer-join indicator marks left_only/both/right_only.
        let left = DataFrame::from_dict(
            &["k"],
            vec![(
                "k",
                vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
            )],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["k"],
            vec![(
                "k",
                vec![Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)],
            )],
        )
        .expect("right");
        let opts = super::MergeExecutionOptions {
            indicator_name: Some("_merge".to_owned()),
            ..Default::default()
        };
        let m = super::merge_dataframes_on_with_options(
            &left,
            &right,
            &["k"],
            &["k"],
            JoinType::Outer,
            opts,
        )
        .expect("merge");

        let keys = merged_values(&m, "k").expect("k");
        let ind = merged_values(&m, "_merge").expect("_merge present");
        let lset: BTreeSet<i64> = [1, 2, 3].into_iter().collect();
        let rset: BTreeSet<i64> = [2, 3, 4].into_iter().collect();
        assert_eq!(keys.len(), 4, "outer keys = union");
        for i in 0..keys.len() {
            let k = match &keys[i] {
                Scalar::Int64(v) => *v,
                _ => i64::MIN,
            };
            let exp = match (lset.contains(&k), rset.contains(&k)) {
                (true, true) => "both",
                (true, false) => "left_only",
                (false, true) => "right_only",
                (false, false) => "??",
            };
            assert_eq!(ind[i], Scalar::Utf8(exp.to_owned()), "indicator at key {k}");
        }
    }

    #[test]
    fn merge_overlapping_columns_suffixed_vb10q() {
        // br-frankenpandas-vb10q: a non-key column present in both frames is
        // suffixed _x (left) / _y (right) on merge.
        let mk = |vfactor: i64| {
            DataFrame::from_dict(
                &["k", "v"],
                vec![
                    (
                        "k",
                        vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                    ),
                    (
                        "v",
                        vec![
                            Scalar::Int64(vfactor),
                            Scalar::Int64(2 * vfactor),
                            Scalar::Int64(3 * vfactor),
                        ],
                    ),
                ],
            )
            .expect("frame")
        };
        let left = mk(10); // v = k*10
        let right = mk(100); // v = k*100
        let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).expect("merge");

        let keys = merged_values(&merged, "k").expect("k");
        let vx = merged_values(&merged, "v_x").expect("v_x present");
        let vy = merged_values(&merged, "v_y").expect("v_y present");
        assert_eq!(keys.len(), 3);
        for i in 0..keys.len() {
            let k = match &keys[i] {
                Scalar::Int64(x) => *x,
                _ => i64::MIN,
            };
            assert_eq!(vx[i], Scalar::Int64(k * 10), "v_x at key {k}");
            assert_eq!(vy[i], Scalar::Int64(k * 100), "v_y at key {k}");
        }
    }

    #[test]
    fn int64_join_row_count_matches_cardinality_invariant_ya1po() {
        use std::collections::BTreeMap;

        // Metamorphic harness (br-frankenpandas-ya1po): merge_dataframes row count
        // must equal the pandas-standard cardinality per join type — an
        // ordering-independent invariant guarding the dense/direct-address Int64
        // join fast paths. Deterministic seeded LCG — no rand crate, no mocks.
        let mut state: u64 = 0xa5a5_5a5a_dead_beef;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        let build = |keys: &[i64], payload_name: &str| {
            let n = keys.len();
            DataFrame::from_dict(
                &["k", payload_name],
                vec![
                    (
                        "k",
                        keys.iter().copied().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    (
                        payload_name,
                        (0..n as i64).map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                ],
            )
            .expect("frame")
        };

        for iter in 0..1500u32 {
            let nl = (next() % 9) as usize + 1;
            let nr = (next() % 9) as usize + 1;
            // Small key range so many-to-many (duplicate-key) joins are common.
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 4) as i64).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 4) as i64).collect();
            let left = build(&lk, "lv");
            let right = build(&rk, "rv");

            let mut lc: BTreeMap<i64, i64> = BTreeMap::new();
            let mut rc: BTreeMap<i64, i64> = BTreeMap::new();
            for &k in &lk {
                *lc.entry(k).or_default() += 1;
            }
            for &k in &rk {
                *rc.entry(k).or_default() += 1;
            }
            let mut all_keys: Vec<i64> = lc.keys().chain(rc.keys()).copied().collect();
            all_keys.sort_unstable();
            all_keys.dedup();

            let g = |k: i64, m: &BTreeMap<i64, i64>| m.get(&k).copied().unwrap_or(0);
            let inner: i64 = all_keys.iter().map(|&k| g(k, &lc) * g(k, &rc)).sum();
            let left_exp: i64 = lc.iter().map(|(&k, &l)| l * g(k, &rc).max(1)).sum();
            let right_exp: i64 = rc.iter().map(|(&k, &r)| r * g(k, &lc).max(1)).sum();
            let outer: i64 = all_keys
                .iter()
                .map(|&k| {
                    let (l, r) = (g(k, &lc), g(k, &rc));
                    if l > 0 && r > 0 { l * r } else { l + r }
                })
                .sum();

            let ctx = format!("iter={iter} lk={lk:?} rk={rk:?}");
            for (jt, exp) in [
                (JoinType::Inner, inner),
                (JoinType::Left, left_exp),
                (JoinType::Right, right_exp),
                (JoinType::Outer, outer),
            ] {
                let merged = merge_dataframes(&left, &right, "k", jt).expect("merge");
                let rows = merged_values(&merged, "k").expect("key col").len() as i64;
                assert_eq!(rows, exp, "{jt:?} row count {ctx}");
            }
        }
    }

    #[test]
    fn inner_join_value_multiset_matches_crossproduct_oracle_5foyp() {
        use std::collections::BTreeMap;

        // Value-level oracle (br-frankenpandas-5foyp): an inner join must pair the
        // CORRECT rows, not merely produce the right count. Assert the multiset of
        // output (key, left_payload, right_payload) triples equals the
        // independently-computed per-key cross product. Ordering-independent
        // (sorted-vector compare). Deterministic seeded LCG — no rand, no mocks.
        let mut state: u64 = 0x0ddc_0ffe_e0dd_f00d;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        let build = |keys: &[i64], pname: &str| {
            let n = keys.len();
            DataFrame::from_dict(
                &["k", pname],
                vec![
                    (
                        "k",
                        keys.iter().copied().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    // Distinct per-row payload (= row index) so mis-pairings are visible.
                    (pname, (0..n as i64).map(Scalar::Int64).collect::<Vec<_>>()),
                ],
            )
            .expect("frame")
        };
        // Extract i64; a non-Int64 maps to a sentinel that will never equal a
        // real row index/key, so any dtype regression still fails the multiset
        // assert below (no panic — keeps the helper side-effect-free).
        let geti = |s: &Scalar| match s {
            Scalar::Int64(v) => *v,
            _ => i64::MIN,
        };

        for iter in 0..1500u32 {
            let nl = (next() % 9) as usize + 1;
            let nr = (next() % 9) as usize + 1;
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 4) as i64).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 4) as i64).collect();
            let left = build(&lk, "lv");
            let right = build(&rk, "rv");

            let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).expect("merge");
            let ks = merged_values(&merged, "k").expect("k");
            let lvs = merged_values(&merged, "lv").expect("lv");
            let rvs = merged_values(&merged, "rv").expect("rv");
            let mut got: Vec<(i64, i64, i64)> = (0..ks.len())
                .map(|i| (geti(&ks[i]), geti(&lvs[i]), geti(&rvs[i])))
                .collect();
            got.sort_unstable();

            // Independent oracle: per-key cross product of left/right row payloads.
            let mut lg: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            let mut rg: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            for (i, &k) in lk.iter().enumerate() {
                lg.entry(k).or_default().push(i as i64);
            }
            for (i, &k) in rk.iter().enumerate() {
                rg.entry(k).or_default().push(i as i64);
            }
            let mut exp: Vec<(i64, i64, i64)> = Vec::new();
            for (&k, lps) in &lg {
                if let Some(rps) = rg.get(&k) {
                    for &a in lps {
                        for &b in rps {
                            exp.push((k, a, b));
                        }
                    }
                }
            }
            exp.sort_unstable();

            assert_eq!(
                got, exp,
                "inner join value multiset iter={iter} lk={lk:?} rk={rk:?}"
            );
        }
    }

    #[test]
    fn left_outer_join_nullfill_value_oracle_kaj3t() {
        use std::collections::BTreeMap;

        // Value oracle for LEFT/OUTER null-fill (br-frankenpandas-kaj3t): unmatched
        // rows get NULL-filled on the absent side — the subtlest join behavior.
        // NULL is represented by the i64::MIN sentinel (payloads are 0..n and keys
        // 0..3, so a sentinel never collides with a real value). Deterministic
        // seeded LCG — no rand crate, no mocks.
        const NUL: i64 = i64::MIN;
        let mut state: u64 = 0xfeed_face_cafe_b0ba;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        let build = |keys: &[i64], pname: &str| {
            let n = keys.len();
            DataFrame::from_dict(
                &["k", pname],
                vec![
                    (
                        "k",
                        keys.iter().copied().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    (pname, (0..n as i64).map(Scalar::Int64).collect::<Vec<_>>()),
                ],
            )
            .expect("frame")
        };
        // Int64 -> value. Left/outer joins upcast Int64 payload columns to
        // Float64 when null-fill introduces missing values (pandas parity: Int64
        // can't hold NaN), so accept finite Float64 too. NULL / NaN -> NUL
        // sentinel. Payloads are small whole numbers, so f64 -> i64 is exact.
        let geti = |s: &Scalar| match s {
            Scalar::Int64(v) => *v,
            Scalar::Float64(v) if v.is_finite() => *v as i64,
            _ => NUL,
        };

        for iter in 0..1500u32 {
            let nl = (next() % 9) as usize + 1;
            let nr = (next() % 9) as usize + 1;
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 4) as i64).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 4) as i64).collect();
            let left = build(&lk, "lv");
            let right = build(&rk, "rv");

            // Right rows grouped by key (payload = row index).
            let mut rg: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            for (j, &k) in rk.iter().enumerate() {
                rg.entry(k).or_default().push(j as i64);
            }
            let lkeys: std::collections::BTreeSet<i64> = lk.iter().copied().collect();

            let read = |jt: JoinType| -> Vec<(i64, i64, i64)> {
                let merged = merge_dataframes(&left, &right, "k", jt).expect("merge");
                let ks = merged_values(&merged, "k").expect("k");
                let lvs = merged_values(&merged, "lv").expect("lv");
                let rvs = merged_values(&merged, "rv").expect("rv");
                let mut got: Vec<(i64, i64, i64)> = (0..ks.len())
                    .map(|i| (geti(&ks[i]), geti(&lvs[i]), geti(&rvs[i])))
                    .collect();
                got.sort_unstable();
                got
            };

            // LEFT oracle: every left row appears; matched -> one row per right
            // match, unmatched -> NULL right payload (key still the left key).
            let mut exp_left: Vec<(i64, i64, i64)> = Vec::new();
            for (i, &k) in lk.iter().enumerate() {
                match rg.get(&k) {
                    Some(rps) => {
                        for &j in rps {
                            exp_left.push((k, i as i64, j));
                        }
                    }
                    None => exp_left.push((k, i as i64, NUL)),
                }
            }
            exp_left.sort_unstable();
            assert_eq!(
                read(JoinType::Left),
                exp_left,
                "left join value oracle iter={iter} lk={lk:?} rk={rk:?}"
            );

            // OUTER oracle: LEFT plus right-only rows (no left match) with NULL
            // left payload and the coalesced key.
            let mut exp_outer = exp_left.clone();
            for (j, &k) in rk.iter().enumerate() {
                if !lkeys.contains(&k) {
                    exp_outer.push((k, NUL, j as i64));
                }
            }
            exp_outer.sort_unstable();
            assert_eq!(
                read(JoinType::Outer),
                exp_outer,
                "outer join value oracle iter={iter} lk={lk:?} rk={rk:?}"
            );
        }
    }

    #[test]
    fn left_join_value_multiset_matches_unmatched_oracle_gp0ik() {
        use std::collections::BTreeMap;

        // Value-level LEFT join oracle (br-frankenpandas-gp0ik): matched keys
        // emit the left/right cross product; unmatched left rows emit exactly one
        // row with a missing right payload. Ordering-independent sorted multiset.
        let mut state: u64 = 0x51de_cafe_2026_0618;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        let build = |keys: &[i64], pname: &str| {
            let n = keys.len();
            DataFrame::from_dict(
                &["k", pname],
                vec![
                    (
                        "k",
                        keys.iter().copied().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    (pname, (0..n as i64).map(Scalar::Int64).collect::<Vec<_>>()),
                ],
            )
            .expect("frame")
        };
        let geti = |s: &Scalar| match s {
            Scalar::Int64(v) => *v,
            _ => i64::MIN,
        };
        let get_optional_i64 = |s: &Scalar| match s {
            Scalar::Int64(v) => Some(*v),
            Scalar::Float64(v) if v.is_finite() && v.fract() == 0.0 => Some(*v as i64),
            value if value.is_missing() => None,
            _ => Some(i64::MIN),
        };

        for iter in 0..1500u32 {
            let nl = (next() % 9) as usize + 1;
            let nr = (next() % 9) as usize + 1;
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 5) as i64).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 3) as i64).collect();
            let left = build(&lk, "lv");
            let right = build(&rk, "rv");

            let merged = merge_dataframes(&left, &right, "k", JoinType::Left).expect("merge");
            let ks = merged_values(&merged, "k").expect("k");
            let lvs = merged_values(&merged, "lv").expect("lv");
            let rvs = merged_values(&merged, "rv").expect("rv");
            let mut got: Vec<(i64, i64, Option<i64>)> = (0..ks.len())
                .map(|i| (geti(&ks[i]), geti(&lvs[i]), get_optional_i64(&rvs[i])))
                .collect();
            got.sort_unstable();

            let mut rg: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            for (i, &k) in rk.iter().enumerate() {
                rg.entry(k).or_default().push(i as i64);
            }
            let mut exp: Vec<(i64, i64, Option<i64>)> = Vec::new();
            for (left_pos, &k) in lk.iter().enumerate() {
                if let Some(right_positions) = rg.get(&k) {
                    for &right_pos in right_positions {
                        exp.push((k, left_pos as i64, Some(right_pos)));
                    }
                } else {
                    exp.push((k, left_pos as i64, None));
                }
            }
            exp.sort_unstable();

            assert_eq!(
                got, exp,
                "left join value multiset iter={iter} lk={lk:?} rk={rk:?}"
            );
        }
    }

    #[test]
    fn right_join_value_multiset_matches_unmatched_oracle_pd1h5() {
        use std::collections::BTreeMap;

        // Value-level RIGHT join oracle (br-frankenpandas-pd1h5): matched keys
        // emit the left/right cross product; unmatched right rows emit exactly one
        // row with a missing left payload. Ordering-independent sorted multiset.
        let mut state: u64 = 0x7191_2026_0618_a015;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };

        let build = |keys: &[i64], pname: &str| {
            let n = keys.len();
            DataFrame::from_dict(
                &["k", pname],
                vec![
                    (
                        "k",
                        keys.iter().copied().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    (pname, (0..n as i64).map(Scalar::Int64).collect::<Vec<_>>()),
                ],
            )
            .expect("frame")
        };
        let geti = |s: &Scalar| match s {
            Scalar::Int64(v) => *v,
            Scalar::Float64(v) if v.is_finite() => *v as i64,
            _ => i64::MIN,
        };
        let get_optional_i64 = |s: &Scalar| match s {
            Scalar::Int64(v) => Some(*v),
            Scalar::Float64(v) if v.is_finite() => Some(*v as i64),
            value if value.is_missing() => None,
            _ => Some(i64::MIN),
        };

        for iter in 0..1500u32 {
            let nl = (next() % 9) as usize + 1;
            let nr = (next() % 9) as usize + 1;
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 4) as i64).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 5) as i64).collect();
            let left = build(&lk, "lv");
            let right = build(&rk, "rv");

            let merged = merge_dataframes(&left, &right, "k", JoinType::Right).expect("merge");
            let ks = merged_values(&merged, "k").expect("k");
            let lvs = merged_values(&merged, "lv").expect("lv");
            let rvs = merged_values(&merged, "rv").expect("rv");
            let mut got: Vec<(i64, Option<i64>, i64)> = (0..ks.len())
                .map(|i| (geti(&ks[i]), get_optional_i64(&lvs[i]), geti(&rvs[i])))
                .collect();
            got.sort_unstable();

            let mut lg: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            for (i, &k) in lk.iter().enumerate() {
                lg.entry(k).or_default().push(i as i64);
            }
            let mut exp: Vec<(i64, Option<i64>, i64)> = Vec::new();
            for (right_pos, &k) in rk.iter().enumerate() {
                if let Some(left_positions) = lg.get(&k) {
                    for &left_pos in left_positions {
                        exp.push((k, Some(left_pos), right_pos as i64));
                    }
                } else {
                    exp.push((k, None, right_pos as i64));
                }
            }
            exp.sort_unstable();

            assert_eq!(
                got, exp,
                "right join value multiset iter={iter} lk={lk:?} rk={rk:?}"
            );
        }
    }

    fn merged_values<'a>(
        merged: &'a MergedDataFrame,
        name: &str,
    ) -> Result<&'a [Scalar], JoinError> {
        Ok(merged
            .columns
            .get(name)
            .ok_or_else(|| {
                JoinError::Frame(FrameError::CompatibilityRejected(format!(
                    "missing merged column '{name}'"
                )))
            })?
            .values())
    }

    #[test]
    fn temporal_i64_inner_positions_match_scalar_oracle_with_duplicates_b2hwb() {
        let build_positions_from_scalar_oracle = |left: &Column, right: &Column| {
            let left_keys = super::collect_single_join_keys(left);
            let right_keys = super::collect_single_join_keys(right);
            let mut left_positions = Vec::new();
            let mut right_positions = Vec::new();
            for (left_pos, left_key) in left_keys.iter().enumerate() {
                for (right_pos, right_key) in right_keys.iter().enumerate() {
                    if left_key == right_key {
                        left_positions.push(left_pos);
                        right_positions.push(right_pos);
                    }
                }
            }
            (left_positions, right_positions)
        };

        let left_ns = [30, 10, 20, 10];
        let right_ns = [10, 30, 10, 40];
        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let scalar = |ns| match &temporal {
                DType::Datetime64 { .. } => Scalar::Datetime64(ns),
                DType::Timedelta64 => Scalar::Timedelta64(ns),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            let left = Column::from_values(left_ns.into_iter().map(scalar).collect())
                .expect("left temporal key");
            let right = Column::from_values(right_ns.into_iter().map(scalar).collect())
                .expect("right temporal key");

            assert_eq!(
                super::temporal_i64_inner_positions(&left, &right),
                Some(build_positions_from_scalar_oracle(&left, &right)),
                "raw-nanosecond planner must preserve scalar-oracle pair order for {temporal:?}"
            );
        }

        let nat = fp_types::Timestamp::NAT;
        let ordered = Column::from_datetime64_values(vec![1, 2, 3, 4]);
        let nat_middle = Column::from_datetime64_values(vec![1, 2, nat, 4]);
        let nat_tail = Column::from_datetime64_values(vec![1, 2, 3, nat]);
        let single_nat = Column::from_datetime64_values(vec![nat]);
        for (left, right) in [
            (&nat_middle, &ordered),
            (&ordered, &nat_tail),
            (&single_nat, &ordered),
        ] {
            assert!(
                super::temporal_i64_inner_positions(left, right).is_none(),
                "NaT anywhere must retain the scalar INNER fallback",
            );
        }
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn bench_temporal_i64_inner_validation_fusion_71kgc() {
        let n = 400_000_i64;
        let input_len = usize::try_from(n).expect("positive benchmark length");
        let left = Column::from_datetime64_values_with_validity(
            (0..n).collect(),
            ValidityMask::all_valid(input_len),
        );
        let right = Column::from_datetime64_values_with_validity(
            (0..n).map(|value| value * 2).collect(),
            ValidityMask::all_valid(input_len),
        );

        // Exact pre-71kgc ordered body: separate NaT and strict-order scans
        // followed by the same two-pointer intersection.
        let former = || {
            if !left.validity().all() || !right.validity().all() {
                return None;
            }
            let left_raw = left.as_datetime64_slice()?;
            let right_raw = right.as_datetime64_slice()?;
            let nat = fp_types::Timestamp::NAT;
            if left_raw.contains(&nat) || right_raw.contains(&nat) {
                return None;
            }
            if left_raw.windows(2).any(|pair| pair[0] >= pair[1])
                || right_raw.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return None;
            }

            let mut left_positions = Vec::with_capacity(left_raw.len().min(right_raw.len()));
            let mut right_positions = Vec::with_capacity(left_positions.capacity());
            let (mut left_idx, mut right_idx) = (0usize, 0usize);
            while left_idx < left_raw.len() && right_idx < right_raw.len() {
                match left_raw[left_idx].cmp(&right_raw[right_idx]) {
                    std::cmp::Ordering::Equal => {
                        left_positions.push(left_idx);
                        right_positions.push(right_idx);
                        left_idx += 1;
                        right_idx += 1;
                    }
                    std::cmp::Ordering::Less => left_idx += 1,
                    std::cmp::Ordering::Greater => right_idx += 1,
                }
            }
            Some((left_positions, right_positions))
        };
        let candidate = || super::temporal_i64_inner_positions(&left, &right);

        let former_output = former().expect("former temporal INNER positions");
        let candidate_output = candidate().expect("temporal INNER positions");
        assert_eq!(candidate_output, former_output);
        assert_eq!(candidate_output.0.len(), input_len.div_ceil(2));
        drop((former_output, candidate_output));
        for _ in 0..2 {
            std::hint::black_box(former());
            std::hint::black_box(candidate());
        }

        type InnerPositions = Option<(Vec<usize>, Vec<usize>)>;
        let sample = |plan: &dyn Fn() -> InnerPositions| {
            let start = std::time::Instant::now();
            let output = std::hint::black_box(plan()).expect("supported temporal INNER plan");
            assert_eq!(std::hint::black_box(output.0.len()), input_len.div_ceil(2));
            drop(output);
            start.elapsed().as_secs_f64() * 1_000.0
        };
        let mut former_a = Vec::with_capacity(15);
        let mut former_b = Vec::with_capacity(15);
        let mut candidate_a = Vec::with_capacity(15);
        let mut candidate_b = Vec::with_capacity(15);
        for round in 0..15 {
            if round % 2 == 0 {
                former_a.push(sample(&former));
                candidate_a.push(sample(&candidate));
                candidate_b.push(sample(&candidate));
                former_b.push(sample(&former));
            } else {
                former_b.push(sample(&former));
                candidate_b.push(sample(&candidate));
                candidate_a.push(sample(&candidate));
                former_a.push(sample(&former));
            }
        }

        let report = |label: &str, mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let p50 = samples[samples.len() / 2];
            let p95_idx = samples
                .len()
                .saturating_mul(95)
                .div_ceil(100)
                .saturating_sub(1);
            println!(
                "{label}: p50={p50:.3} ms p95={:.3} ms max={:.3} ms",
                samples[p95_idx],
                samples[samples.len() - 1],
            );
        };
        report("inner_plan_three_pass_former_a", former_a);
        report("inner_plan_three_pass_former_b", former_b);
        report("inner_plan_fused_candidate_a", candidate_a);
        report("inner_plan_fused_candidate_b", candidate_b);
    }

    #[test]
    fn merge_datetime_inner_preserves_dtype_order_and_nat_fallback_b2hwb() -> Result<(), JoinError>
    {
        let left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(30),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(20),
                        Scalar::Datetime64(10),
                    ],
                ),
                (
                    "lv",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                    ],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(30),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(40),
                    ],
                ),
                (
                    "rv",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(101),
                        Scalar::Int64(102),
                        Scalar::Int64(103),
                    ],
                ),
            ],
        )?;
        let merged = merge_dataframes_on(&left, &right, &["key"], JoinType::Inner)?;
        assert_eq!(merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(
            merged_values(&merged, "key")?,
            &[
                Scalar::Datetime64(30),
                Scalar::Datetime64(10),
                Scalar::Datetime64(10),
                Scalar::Datetime64(10),
                Scalar::Datetime64(10),
            ]
        );
        assert_eq!(
            merged_values(&merged, "lv")?,
            &[
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(3),
                Scalar::Int64(3),
            ]
        );
        assert_eq!(
            merged_values(&merged, "rv")?,
            &[
                Scalar::Int64(101),
                Scalar::Int64(100),
                Scalar::Int64(102),
                Scalar::Int64(100),
                Scalar::Int64(102),
            ]
        );

        let nat = fp_types::Timestamp::NAT;
        let nat_left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                ("key", vec![Scalar::Datetime64(nat), Scalar::Datetime64(5)]),
                ("lv", vec![Scalar::Int64(0), Scalar::Int64(1)]),
            ],
        )?;
        let nat_right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                ("key", vec![Scalar::Datetime64(nat), Scalar::Datetime64(5)]),
                ("rv", vec![Scalar::Int64(10), Scalar::Int64(11)]),
            ],
        )?;
        assert!(
            super::temporal_i64_inner_positions(
                nat_left.column("key").expect("left NaT key"),
                nat_right.column("key").expect("right NaT key")
            )
            .is_none(),
            "NaT must retain the scalar Missing-key fallback"
        );
        let nat_merged = merge_dataframes_on(&nat_left, &nat_right, &["key"], JoinType::Inner)?;
        assert_eq!(nat_merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(nat_merged.index.len(), 2);
        assert!(merged_values(&nat_merged, "key")?[0].is_missing());
        assert_eq!(
            &merged_values(&nat_merged, "key")?[1..],
            &[Scalar::Datetime64(5)]
        );

        Ok(())
    }

    #[test]
    fn temporal_i64_left_positions_match_scalar_oracle_with_duplicates_lw0qg() {
        let build_positions_from_scalar_oracle = |left: &Column, right: &Column| {
            let left_keys = super::collect_single_join_keys(left);
            let right_keys = super::collect_single_join_keys(right);
            let mut left_positions = Vec::new();
            let mut right_positions = Vec::new();
            for (left_pos, left_key) in left_keys.iter().enumerate() {
                let mut matched = false;
                for (right_pos, right_key) in right_keys.iter().enumerate() {
                    if left_key == right_key {
                        left_positions.push(Some(left_pos));
                        right_positions.push(Some(right_pos));
                        matched = true;
                    }
                }
                if !matched {
                    left_positions.push(Some(left_pos));
                    right_positions.push(None);
                }
            }
            (left_positions, right_positions)
        };

        let left_ns = [30, 10, 20, 10, 50];
        let right_ns = [10, 30, 10, 40];
        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let scalar = |ns| match &temporal {
                DType::Datetime64 { .. } => Scalar::Datetime64(ns),
                DType::Timedelta64 => Scalar::Timedelta64(ns),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            let left = Column::from_values(left_ns.into_iter().map(scalar).collect())
                .expect("left temporal key");
            let right = Column::from_values(right_ns.into_iter().map(scalar).collect())
                .expect("right temporal key");

            assert_eq!(
                super::temporal_i64_left_positions(&left, &right),
                Some(build_positions_from_scalar_oracle(&left, &right)),
                "raw-nanosecond LEFT planner must preserve scalar-oracle row order for {temporal:?}"
            );
        }
    }

    #[test]
    fn merge_datetime_left_preserves_dtype_order_and_nat_fallback_lw0qg() -> Result<(), JoinError> {
        let left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(30),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(20),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(50),
                    ],
                ),
                (
                    "lv",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(4),
                    ],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(30),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(40),
                    ],
                ),
                (
                    "rv",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(101),
                        Scalar::Int64(102),
                        Scalar::Int64(103),
                    ],
                ),
            ],
        )?;
        let merged = merge_dataframes_on(&left, &right, &["key"], JoinType::Left)?;
        assert_eq!(merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(
            merged_values(&merged, "key")?,
            &[
                Scalar::Datetime64(30),
                Scalar::Datetime64(10),
                Scalar::Datetime64(10),
                Scalar::Datetime64(20),
                Scalar::Datetime64(10),
                Scalar::Datetime64(10),
                Scalar::Datetime64(50),
            ]
        );
        assert_eq!(
            merged_values(&merged, "lv")?,
            &[
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(3),
                Scalar::Int64(4),
            ]
        );
        let right_values = merged_values(&merged, "rv")?;
        assert_eq!(right_values.len(), 7);
        assert_eq!(right_values[0], Scalar::Float64(101.0));
        assert_eq!(
            &right_values[1..3],
            &[Scalar::Float64(100.0), Scalar::Float64(102.0)]
        );
        assert!(right_values[3].is_missing());
        assert_eq!(
            &right_values[4..6],
            &[Scalar::Float64(100.0), Scalar::Float64(102.0)]
        );
        assert!(right_values[6].is_missing());

        let nat = fp_types::Timestamp::NAT;
        let nat_left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(nat),
                        Scalar::Datetime64(5),
                        Scalar::Datetime64(7),
                    ],
                ),
                (
                    "lv",
                    vec![Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(2)],
                ),
            ],
        )?;
        let nat_right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                ("key", vec![Scalar::Datetime64(nat), Scalar::Datetime64(5)]),
                ("rv", vec![Scalar::Int64(10), Scalar::Int64(11)]),
            ],
        )?;
        assert!(
            super::temporal_i64_left_positions(
                nat_left.column("key").expect("left NaT key"),
                nat_right.column("key").expect("right NaT key")
            )
            .is_none(),
            "NaT must retain the scalar Missing-key fallback"
        );
        let nat_merged = merge_dataframes_on(&nat_left, &nat_right, &["key"], JoinType::Left)?;
        assert_eq!(nat_merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(nat_merged.index.len(), 3);
        assert!(merged_values(&nat_merged, "key")?[0].is_missing());
        assert_eq!(
            &merged_values(&nat_merged, "key")?[1..],
            &[Scalar::Datetime64(5), Scalar::Datetime64(7)]
        );
        let nat_right_values = merged_values(&nat_merged, "rv")?;
        assert_eq!(
            &nat_right_values[..2],
            &[Scalar::Float64(10.0), Scalar::Float64(11.0)]
        );
        assert!(nat_right_values[2].is_missing());

        Ok(())
    }

    #[test]
    fn temporal_i64_right_positions_match_scalar_oracle_and_reject_unsupported_8tf5c() {
        let scalar_oracle = |left: &Column, right: &Column| {
            let left_keys = super::collect_single_join_keys(left);
            let right_keys = super::collect_single_join_keys(right);
            right_keys
                .iter()
                .map(|right_key| left_keys.iter().position(|left_key| left_key == right_key))
                .collect::<Vec<_>>()
        };

        let left_ns = [-20, 10, 30, 50];
        let right_ns = [-30, -20, 20, 30, 60];
        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let scalar = |ns| match &temporal {
                DType::Datetime64 { .. } => Scalar::Datetime64(ns),
                DType::Timedelta64 => Scalar::Timedelta64(ns),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            let left = Column::from_values(left_ns.into_iter().map(scalar).collect())
                .expect("left temporal key");
            let right = Column::from_values(right_ns.into_iter().map(scalar).collect())
                .expect("right temporal key");
            assert_eq!(
                super::ordered_unique_temporal_i64_right_match_positions(&left, &right),
                Some(scalar_oracle(&left, &right)),
                "raw-nanosecond RIGHT planner must preserve right-major scalar matches for {temporal:?}",
            );
        }

        let empty_left = Column::from_datetime64_values(Vec::new());
        let ordered_right = Column::from_datetime64_values(vec![1, 2, 3]);
        assert_eq!(
            super::ordered_unique_temporal_i64_right_match_positions(&empty_left, &ordered_right,),
            Some(vec![None; 3]),
        );

        let nat = fp_types::Timestamp::NAT;
        let nat_left = Column::from_datetime64_values(vec![nat, 1, 2]);
        let nat_middle_left = Column::from_datetime64_values(vec![1, nat, 3]);
        let nat_tail_right = Column::from_datetime64_values(vec![1, 2, nat]);
        let single_nat = Column::from_datetime64_values(vec![nat]);
        let duplicate_left = Column::from_datetime64_values(vec![1, 1, 2]);
        let late_duplicate_left = Column::from_datetime64_values(vec![1, 2, 3, 3]);
        let unsorted_right = Column::from_datetime64_values(vec![2, 1, 3]);
        let late_unsorted_right = Column::from_datetime64_values(vec![1, 2, 4, 3]);
        let mixed_right =
            Column::from_values([1, 2, 3].into_iter().map(Scalar::Timedelta64).collect())
                .expect("mixed timedelta key");
        let mut validity = ValidityMask::all_valid(3);
        validity.set(1, false);
        let nullable_left = Column::from_datetime64_values_with_validity(vec![1, 2, 3], validity);
        for (left, right) in [
            (&nat_left, &ordered_right),
            (&nat_middle_left, &ordered_right),
            (&ordered_right, &nat_tail_right),
            (&single_nat, &ordered_right),
            (&duplicate_left, &ordered_right),
            (&late_duplicate_left, &ordered_right),
            (&ordered_right, &unsorted_right),
            (&ordered_right, &late_unsorted_right),
            (&ordered_right, &mixed_right),
            (&nullable_left, &ordered_right),
        ] {
            assert!(
                super::ordered_unique_temporal_i64_right_match_positions(left, right).is_none(),
                "unsupported temporal RIGHT shape must retain the scalar fallback",
            );
        }
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn bench_temporal_i64_right_validation_fusion_69e0m() {
        let n = 400_000_i64;
        let input_len = usize::try_from(n).expect("positive benchmark length");
        let left = Column::from_datetime64_values_with_validity(
            (0..n).collect(),
            ValidityMask::all_valid(input_len),
        );
        let right = Column::from_datetime64_values_with_validity(
            (0..n).map(|value| value * 2).collect(),
            ValidityMask::all_valid(input_len),
        );

        // Exact pre-69e0m body: separate NaT and strict-order scans followed
        // by the same right-major two-pointer match.
        let former = || {
            if !left.validity().all() || !right.validity().all() {
                return None;
            }
            let left_raw = left.as_datetime64_slice()?;
            let right_raw = right.as_datetime64_slice()?;
            let nat = fp_types::Timestamp::NAT;
            if left_raw.contains(&nat) || right_raw.contains(&nat) {
                return None;
            }
            if left_raw.windows(2).any(|pair| pair[0] >= pair[1])
                || right_raw.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return None;
            }

            let mut left_positions = Vec::with_capacity(right_raw.len());
            let mut left_idx = 0usize;
            for &right_value in right_raw {
                while left_idx < left_raw.len() && left_raw[left_idx] < right_value {
                    left_idx += 1;
                }
                left_positions.push(
                    (left_idx < left_raw.len()
                        && matches!(
                            left_raw[left_idx].cmp(&right_value),
                            std::cmp::Ordering::Equal
                        ))
                    .then_some(left_idx),
                );
            }
            Some(left_positions)
        };
        let candidate = || super::ordered_unique_temporal_i64_right_match_positions(&left, &right);

        let former_output = former().expect("former temporal RIGHT positions");
        let candidate_output = candidate().expect("fused temporal RIGHT positions");
        assert_eq!(candidate_output, former_output);
        assert_eq!(candidate_output.len(), input_len);
        drop((former_output, candidate_output));
        for _ in 0..2 {
            std::hint::black_box(former());
            std::hint::black_box(candidate());
        }

        let sample = |plan: &dyn Fn() -> Option<Vec<Option<usize>>>| {
            let start = std::time::Instant::now();
            let output = std::hint::black_box(plan()).expect("supported temporal RIGHT plan");
            assert_eq!(std::hint::black_box(output.len()), input_len);
            drop(output);
            start.elapsed().as_secs_f64() * 1_000.0
        };
        let mut former_a = Vec::with_capacity(15);
        let mut former_b = Vec::with_capacity(15);
        let mut candidate_a = Vec::with_capacity(15);
        let mut candidate_b = Vec::with_capacity(15);
        for round in 0..15 {
            if round % 2 == 0 {
                former_a.push(sample(&former));
                candidate_a.push(sample(&candidate));
                candidate_b.push(sample(&candidate));
                former_b.push(sample(&former));
            } else {
                former_b.push(sample(&former));
                candidate_b.push(sample(&candidate));
                candidate_a.push(sample(&candidate));
                former_a.push(sample(&former));
            }
        }

        let report = |label: &str, mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let p50 = samples[samples.len() / 2];
            let p95_idx = samples
                .len()
                .saturating_mul(95)
                .div_ceil(100)
                .saturating_sub(1);
            println!(
                "{label}: p50={p50:.3} ms p95={:.3} ms max={:.3} ms",
                samples[p95_idx],
                samples[samples.len() - 1],
            );
        };
        report("right_plan_three_pass_former_a", former_a);
        report("right_plan_three_pass_former_b", former_b);
        report("right_plan_fused_candidate_a", candidate_a);
        report("right_plan_fused_candidate_b", candidate_b);
    }

    #[test]
    fn merge_datetime_right_preserves_dtype_order_and_nat_fallback_8tf5c() -> Result<(), JoinError>
    {
        let left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(30),
                        Scalar::Datetime64(50),
                    ],
                ),
                (
                    "lv",
                    vec![Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(2)],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(0),
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(40),
                        Scalar::Datetime64(50),
                        Scalar::Datetime64(60),
                    ],
                ),
                (
                    "rv",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(101),
                        Scalar::Int64(102),
                        Scalar::Int64(103),
                        Scalar::Int64(104),
                    ],
                ),
            ],
        )?;
        let merged = merge_dataframes_on(&left, &right, &["key"], JoinType::Right)?;
        assert_eq!(merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(
            merged_values(&merged, "key")?,
            &[
                Scalar::Datetime64(0),
                Scalar::Datetime64(10),
                Scalar::Datetime64(40),
                Scalar::Datetime64(50),
                Scalar::Datetime64(60),
            ],
        );
        assert_eq!(
            merged_values(&merged, "rv")?,
            &[
                Scalar::Int64(100),
                Scalar::Int64(101),
                Scalar::Int64(102),
                Scalar::Int64(103),
                Scalar::Int64(104),
            ],
        );
        let left_values = merged_values(&merged, "lv")?;
        assert_eq!(left_values.len(), 5);
        assert!(left_values[0].is_missing());
        assert_eq!(left_values[1], Scalar::Float64(0.0));
        assert!(left_values[2].is_missing());
        assert_eq!(left_values[3], Scalar::Float64(2.0));
        assert!(left_values[4].is_missing());

        let nat = fp_types::Timestamp::NAT;
        let nat_left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                ("key", vec![Scalar::Datetime64(nat), Scalar::Datetime64(5)]),
                ("lv", vec![Scalar::Int64(0), Scalar::Int64(1)]),
            ],
        )?;
        let nat_right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(nat),
                        Scalar::Datetime64(5),
                        Scalar::Datetime64(7),
                    ],
                ),
                (
                    "rv",
                    vec![Scalar::Int64(10), Scalar::Int64(11), Scalar::Int64(12)],
                ),
            ],
        )?;
        assert!(
            super::ordered_unique_temporal_i64_right_match_positions(
                nat_left.column("key").expect("left NaT key"),
                nat_right.column("key").expect("right NaT key"),
            )
            .is_none(),
            "NaT must retain the scalar Missing-key fallback",
        );
        let nat_merged = merge_dataframes_on(&nat_left, &nat_right, &["key"], JoinType::Right)?;
        assert_eq!(nat_merged.columns["key"].dtype(), DType::datetime64_naive());
        assert_eq!(nat_merged.index.len(), 3);
        assert!(merged_values(&nat_merged, "key")?[0].is_missing());
        assert_eq!(
            &merged_values(&nat_merged, "key")?[1..],
            &[Scalar::Datetime64(5), Scalar::Datetime64(7)],
        );
        let nat_left_values = merged_values(&nat_merged, "lv")?;
        assert_eq!(
            &nat_left_values[..2],
            &[Scalar::Float64(0.0), Scalar::Float64(1.0)]
        );
        assert!(nat_left_values[2].is_missing());

        Ok(())
    }

    #[test]
    fn temporal_i64_outer_key_coalesce_matches_scalar_and_declines_unsupported_i4gzc() {
        let left_positions = [None, Some(0), Some(1), None, Some(2), Some(3), None];
        let right_positions = [Some(0), Some(1), None, Some(2), Some(3), None, Some(4)];
        let left_ns = vec![-20, 10, 30, 50];
        let right_ns = vec![-30, -20, 20, 30, 60];
        let union_ns = [-30, -20, 10, 20, 30, 50, 60];
        let temporal_column = |dtype: &DType, values: Vec<i64>| {
            let len = values.len();
            match dtype {
                DType::Datetime64 { .. } => Column::from_datetime64_values_with_validity(
                    values,
                    ValidityMask::all_valid(len),
                ),
                DType::Timedelta64 => Column::from_timedelta64_values_with_validity(
                    values,
                    ValidityMask::all_valid(len),
                ),
                _ => unreachable!("test iterates only temporal dtypes"),
            }
        };

        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let left = temporal_column(&temporal, left_ns.clone());
            let right = temporal_column(&temporal, right_ns.clone());
            let candidate = super::coalesce_temporal_i64_key_column(
                &left,
                &right,
                &left_positions,
                &right_positions,
            )
            .expect("supported temporal key coalesce");
            assert_eq!(candidate.dtype(), temporal);
            assert!(candidate.validity().all());
            let candidate_ns = match &temporal {
                DType::Datetime64 { .. } => candidate.as_datetime64_slice(),
                DType::Timedelta64 => candidate.as_timedelta64_slice(),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            assert_eq!(candidate_ns, Some(union_ns.as_slice()));

            let reference_values = left_positions
                .iter()
                .zip(right_positions.iter())
                .map(|(left_pos, right_pos)| match (left_pos, right_pos) {
                    (Some(pos), _) => left.values()[*pos].clone(),
                    (None, Some(pos)) => right.values()[*pos].clone(),
                    (None, None) => Scalar::Null(NullKind::Null),
                })
                .collect::<Vec<_>>();
            let reference = Column::from_values(reference_values).expect("scalar reference");
            assert_eq!(candidate, reference);
        }

        let naive_datetime = DType::datetime64_naive();
        let datetime_left = temporal_column(&naive_datetime, left_ns);
        let datetime_right = temporal_column(&naive_datetime, right_ns);
        let timedelta_right = temporal_column(&DType::Timedelta64, vec![-30, -20, 20, 30, 60]);
        let mut nullable_validity = ValidityMask::all_valid(datetime_left.len());
        nullable_validity.set(1, false);
        let nullable_left =
            Column::from_datetime64_values_with_validity(vec![-20, 10, 30, 50], nullable_validity);
        let nat_left = Column::from_datetime64_values_with_validity(
            vec![fp_types::Timestamp::NAT, 10, 30, 50],
            ValidityMask::all_valid(4),
        );
        for (left, right, left_tape, right_tape) in [
            (
                &nullable_left,
                &datetime_right,
                left_positions.as_slice(),
                right_positions.as_slice(),
            ),
            (
                &datetime_left,
                &timedelta_right,
                left_positions.as_slice(),
                right_positions.as_slice(),
            ),
            (&nat_left, &datetime_right, &[Some(0)], &[Some(0)]),
            (&datetime_left, &datetime_right, &[Some(0)], &[]),
            (&datetime_left, &datetime_right, &[Some(99)], &[None]),
            (&datetime_left, &datetime_right, &[None], &[None]),
        ] {
            assert!(
                super::coalesce_temporal_i64_key_column(left, right, left_tape, right_tape,)
                    .is_none(),
                "unsupported temporal key coalesce must retain Scalar fallback",
            );
        }
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn bench_temporal_i64_outer_key_coalesce_i4gzc() {
        let n = 200_000_i64;
        let input_len = usize::try_from(n).expect("positive benchmark length");
        let left = Column::from_datetime64_values_with_validity(
            (0..n).collect(),
            ValidityMask::all_valid(input_len),
        );
        let right = Column::from_datetime64_values_with_validity(
            (0..n).map(|value| value * 2).collect(),
            ValidityMask::all_valid(input_len),
        );
        let (left_positions, right_positions) =
            super::ordered_unique_temporal_i64_outer_positions(&left, &right)
                .expect("ordered temporal position tapes");
        let expected_rows = 300_000usize;
        assert_eq!(left_positions.len(), expected_rows);

        let former = || {
            let values = left_positions
                .iter()
                .zip(right_positions.iter())
                .map(|(left_pos, right_pos)| match (left_pos, right_pos) {
                    (Some(pos), _) => left.values()[*pos].clone(),
                    (None, Some(pos)) => right.values()[*pos].clone(),
                    (None, None) => Scalar::Null(NullKind::Null),
                })
                .collect::<Vec<_>>();
            Column::from_values(values).expect("former Scalar key coalesce")
        };
        let candidate = || {
            super::coalesce_temporal_i64_key_column(
                &left,
                &right,
                &left_positions,
                &right_positions,
            )
            .expect("typed temporal key coalesce")
        };

        let former_output = former();
        let candidate_output = candidate();
        assert_eq!(candidate_output, former_output);
        drop((former_output, candidate_output));
        for _ in 0..2 {
            std::hint::black_box(former());
            std::hint::black_box(candidate());
        }

        let sample = |build: &dyn Fn() -> Column| {
            let start = std::time::Instant::now();
            let output = std::hint::black_box(build());
            assert_eq!(std::hint::black_box(output.len()), expected_rows);
            drop(output);
            start.elapsed().as_secs_f64() * 1_000.0
        };
        let mut former_a = Vec::with_capacity(15);
        let mut former_b = Vec::with_capacity(15);
        let mut candidate_a = Vec::with_capacity(15);
        let mut candidate_b = Vec::with_capacity(15);
        for round in 0..15 {
            if round % 2 == 0 {
                former_a.push(sample(&former));
                candidate_a.push(sample(&candidate));
                candidate_b.push(sample(&candidate));
                former_b.push(sample(&former));
            } else {
                former_b.push(sample(&former));
                candidate_b.push(sample(&candidate));
                candidate_a.push(sample(&candidate));
                former_a.push(sample(&former));
            }
        }

        let report = |label: &str, mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let p50 = samples[samples.len() / 2];
            let p95_idx = samples
                .len()
                .saturating_mul(95)
                .div_ceil(100)
                .saturating_sub(1);
            println!(
                "{label}: p50={p50:.3} ms p95={:.3} ms max={:.3} ms",
                samples[p95_idx],
                samples[samples.len() - 1],
            );
        };
        report("outer_key_scalar_former_a", former_a);
        report("outer_key_scalar_former_b", former_b);
        report("outer_key_typed_candidate_a", candidate_a);
        report("outer_key_typed_candidate_b", candidate_b);
    }

    #[test]
    fn temporal_i64_outer_positions_match_ordered_union_and_reject_unsupported_rvb6u() {
        let left_ns = [-20, 10, 30, 50];
        let right_ns = [-30, -20, 20, 30, 60];
        let expected = (
            vec![None, Some(0), Some(1), None, Some(2), Some(3), None],
            vec![Some(0), Some(1), None, Some(2), Some(3), None, Some(4)],
        );
        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let scalar = |ns| match &temporal {
                DType::Datetime64 { .. } => Scalar::Datetime64(ns),
                DType::Timedelta64 => Scalar::Timedelta64(ns),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            let left = Column::from_values(left_ns.into_iter().map(scalar).collect())
                .expect("left temporal key");
            let right = Column::from_values(right_ns.into_iter().map(scalar).collect())
                .expect("right temporal key");
            assert_eq!(
                super::ordered_unique_temporal_i64_outer_positions(&left, &right),
                Some(expected.clone()),
                "raw-nanosecond OUTER planner must preserve key-sorted optional positions for {temporal:?}",
            );
        }

        let empty_left = Column::from_datetime64_values(Vec::new());
        let ordered_right = Column::from_datetime64_values(vec![1, 2, 3]);
        assert_eq!(
            super::ordered_unique_temporal_i64_outer_positions(&empty_left, &ordered_right),
            Some((vec![None; 3], vec![Some(0), Some(1), Some(2)])),
        );

        let nat = fp_types::Timestamp::NAT;
        let nat_left = Column::from_datetime64_values(vec![nat, 1, 2]);
        let duplicate_left = Column::from_datetime64_values(vec![1, 1, 2]);
        let unsorted_right = Column::from_datetime64_values(vec![2, 1, 3]);
        let mixed_right =
            Column::from_values([1, 2, 3].into_iter().map(Scalar::Timedelta64).collect())
                .expect("mixed timedelta key");
        let mut validity = ValidityMask::all_valid(3);
        validity.set(1, false);
        let nullable_left = Column::from_datetime64_values_with_validity(vec![1, 2, 3], validity);
        for (left, right) in [
            (&nat_left, &ordered_right),
            (&duplicate_left, &ordered_right),
            (&ordered_right, &unsorted_right),
            (&ordered_right, &mixed_right),
            (&nullable_left, &ordered_right),
        ] {
            assert!(
                super::ordered_unique_temporal_i64_outer_positions(left, right).is_none(),
                "unsupported temporal OUTER shape must retain the scalar fallback",
            );
        }
    }

    #[test]
    #[ignore = "foreground performance probe"]
    fn bench_temporal_i64_outer_validation_fusion_pizud() {
        let n = 400_000_i64;
        let input_len = usize::try_from(n).expect("positive benchmark length");
        let left = Column::from_datetime64_values_with_validity(
            (0..n).collect(),
            ValidityMask::all_valid(input_len),
        );
        let right = Column::from_datetime64_values_with_validity(
            (0..n).map(|value| value * 2).collect(),
            ValidityMask::all_valid(input_len),
        );
        let expected_rows = 600_000usize;

        // Exact pre-pizud body: separate NaT and strict-order scans followed by
        // the same three-way optional-position union.
        let former = || {
            if !left.validity().all() || !right.validity().all() {
                return None;
            }
            let left_raw = left.as_datetime64_slice()?;
            let right_raw = right.as_datetime64_slice()?;
            let nat = fp_types::Timestamp::NAT;
            if left_raw.contains(&nat) || right_raw.contains(&nat) {
                return None;
            }
            if left_raw.windows(2).any(|pair| pair[0] >= pair[1])
                || right_raw.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return None;
            }

            let capacity = left_raw.len().saturating_add(right_raw.len());
            let mut left_positions = Vec::<Option<usize>>::with_capacity(capacity);
            let mut right_positions = Vec::<Option<usize>>::with_capacity(capacity);
            let (mut left_idx, mut right_idx) = (0usize, 0usize);
            while left_idx < left_raw.len() && right_idx < right_raw.len() {
                match left_raw[left_idx].cmp(&right_raw[right_idx]) {
                    std::cmp::Ordering::Equal => {
                        left_positions.push(Some(left_idx));
                        right_positions.push(Some(right_idx));
                        left_idx += 1;
                        right_idx += 1;
                    }
                    std::cmp::Ordering::Less => {
                        left_positions.push(Some(left_idx));
                        right_positions.push(None);
                        left_idx += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        left_positions.push(None);
                        right_positions.push(Some(right_idx));
                        right_idx += 1;
                    }
                }
            }
            while left_idx < left_raw.len() {
                left_positions.push(Some(left_idx));
                right_positions.push(None);
                left_idx += 1;
            }
            while right_idx < right_raw.len() {
                left_positions.push(None);
                right_positions.push(Some(right_idx));
                right_idx += 1;
            }
            Some((left_positions, right_positions))
        };
        let candidate = || super::ordered_unique_temporal_i64_outer_positions(&left, &right);

        let former_output = former().expect("former temporal union");
        let candidate_output = candidate().expect("fused temporal union");
        assert_eq!(candidate_output, former_output);
        assert_eq!(candidate_output.0.len(), expected_rows);
        drop((former_output, candidate_output));
        for _ in 0..2 {
            std::hint::black_box(former());
            std::hint::black_box(candidate());
        }

        let sample = |plan: &dyn Fn() -> Option<super::OptionalJoinPositions>| {
            let start = std::time::Instant::now();
            let output = std::hint::black_box(plan()).expect("supported temporal union");
            assert_eq!(std::hint::black_box(output.0.len()), expected_rows);
            drop(output);
            start.elapsed().as_secs_f64() * 1_000.0
        };
        let mut former_a = Vec::with_capacity(15);
        let mut former_b = Vec::with_capacity(15);
        let mut candidate_a = Vec::with_capacity(15);
        let mut candidate_b = Vec::with_capacity(15);
        for round in 0..15 {
            if round % 2 == 0 {
                former_a.push(sample(&former));
                candidate_a.push(sample(&candidate));
                candidate_b.push(sample(&candidate));
                former_b.push(sample(&former));
            } else {
                former_b.push(sample(&former));
                candidate_b.push(sample(&candidate));
                candidate_a.push(sample(&candidate));
                former_a.push(sample(&former));
            }
        }

        let report = |label: &str, mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let p50 = samples[samples.len() / 2];
            let p95_idx = samples
                .len()
                .saturating_mul(95)
                .div_ceil(100)
                .saturating_sub(1);
            println!(
                "{label}: p50={p50:.3} ms p95={:.3} ms max={:.3} ms",
                samples[p95_idx],
                samples[samples.len() - 1],
            );
        };
        report("outer_plan_three_pass_former_a", former_a);
        report("outer_plan_three_pass_former_b", former_b);
        report("outer_plan_fused_candidate_a", candidate_a);
        report("outer_plan_fused_candidate_b", candidate_b);
    }

    #[test]
    fn merge_temporal_outer_matches_generic_dtype_order_and_null_fill_rvb6u()
    -> Result<(), JoinError> {
        let left_ns = [-20, 10, 30, 50];
        let right_ns = [-30, -20, 20, 30, 60];
        let union_ns = [-30, -20, 10, 20, 30, 50, 60];
        for temporal in [DType::datetime64_naive(), DType::Timedelta64] {
            let scalar = |ns| match &temporal {
                DType::Datetime64 { .. } => Scalar::Datetime64(ns),
                DType::Timedelta64 => Scalar::Timedelta64(ns),
                _ => unreachable!("test iterates only temporal dtypes"),
            };
            let left = DataFrame::from_dict(
                &["key", "lv"],
                vec![
                    ("key", left_ns.into_iter().map(scalar).collect()),
                    (
                        "lv",
                        vec![
                            Scalar::Int64(100),
                            Scalar::Int64(101),
                            Scalar::Int64(102),
                            Scalar::Int64(103),
                        ],
                    ),
                ],
            )?;
            let right = DataFrame::from_dict(
                &["key", "rv"],
                vec![
                    ("key", right_ns.into_iter().map(scalar).collect()),
                    (
                        "rv",
                        vec![
                            Scalar::Int64(200),
                            Scalar::Int64(201),
                            Scalar::Int64(202),
                            Scalar::Int64(203),
                            Scalar::Int64(204),
                        ],
                    ),
                ],
            )?;
            let candidate = merge_dataframes_on(&left, &right, &["key"], JoinType::Outer)?;
            let generic = merge_dataframes_on_with_options(
                &left,
                &right,
                &["key"],
                &["key"],
                JoinType::Outer,
                MergeExecutionOptions {
                    sort: true,
                    ..MergeExecutionOptions::default()
                },
            )?;
            assert_eq!(candidate, generic, "{temporal:?} OUTER output parity");
            assert_eq!(candidate.columns["key"].dtype(), temporal);
            assert_eq!(
                merged_values(&candidate, "key")?,
                union_ns
                    .into_iter()
                    .map(scalar)
                    .collect::<Vec<_>>()
                    .as_slice(),
            );

            let left_values = merged_values(&candidate, "lv")?;
            assert!(left_values[0].is_missing());
            assert_eq!(left_values[1], Scalar::Float64(100.0));
            assert_eq!(left_values[2], Scalar::Float64(101.0));
            assert!(left_values[3].is_missing());
            assert_eq!(left_values[4], Scalar::Float64(102.0));
            assert_eq!(left_values[5], Scalar::Float64(103.0));
            assert!(left_values[6].is_missing());

            let right_values = merged_values(&candidate, "rv")?;
            assert_eq!(right_values[0], Scalar::Float64(200.0));
            assert_eq!(right_values[1], Scalar::Float64(201.0));
            assert!(right_values[2].is_missing());
            assert_eq!(right_values[3], Scalar::Float64(202.0));
            assert_eq!(right_values[4], Scalar::Float64(203.0));
            assert!(right_values[5].is_missing());
            assert_eq!(right_values[6], Scalar::Float64(204.0));
        }

        let nat = fp_types::Timestamp::NAT;
        let nat_left = DataFrame::from_dict(
            &["key", "lv"],
            vec![
                ("key", vec![Scalar::Datetime64(nat), Scalar::Datetime64(5)]),
                ("lv", vec![Scalar::Int64(0), Scalar::Int64(1)]),
            ],
        )?;
        let nat_right = DataFrame::from_dict(
            &["key", "rv"],
            vec![
                (
                    "key",
                    vec![
                        Scalar::Datetime64(nat),
                        Scalar::Datetime64(5),
                        Scalar::Datetime64(7),
                    ],
                ),
                (
                    "rv",
                    vec![Scalar::Int64(10), Scalar::Int64(11), Scalar::Int64(12)],
                ),
            ],
        )?;
        assert!(
            super::ordered_unique_temporal_i64_outer_positions(
                nat_left.column("key").expect("left NaT key"),
                nat_right.column("key").expect("right NaT key"),
            )
            .is_none(),
            "NaT must retain the scalar Missing-key fallback",
        );
        let nat_candidate = merge_dataframes_on(&nat_left, &nat_right, &["key"], JoinType::Outer)?;
        let nat_generic = merge_dataframes_on_with_options(
            &nat_left,
            &nat_right,
            &["key"],
            &["key"],
            JoinType::Outer,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )?;
        assert_eq!(nat_candidate, nat_generic);
        assert_eq!(
            nat_candidate.columns["key"].dtype(),
            DType::datetime64_naive()
        );
        assert!(
            merged_values(&nat_candidate, "key")?
                .iter()
                .any(Scalar::is_missing),
        );

        Ok(())
    }

    #[test]
    fn merge_composite_datetime_component_is_honored_not_missing_j0in7() -> Result<(), JoinError> {
        // A COMPOSITE join key [Utf8, Datetime64] declines the single-key temporal
        // fast path (`temporal_i64_inner_positions`) and routes through the generic
        // Scalar/`scalar_to_key_component` path. The Datetime64 (and Timedelta64)
        // component must map to a Present key by value — NOT collapse to `Missing`.
        // If it collapsed to Missing, rows sharing the Utf8 component would match
        // regardless of timestamp (Missing == Missing), over-matching. Left has two
        // "a" rows at ts=10/20; right has "a" at ts=10/99. Honoring the datetime,
        // the only equal composite keys are ("a",10) and ("b",10) => exactly 2 rows.
        // Under the old Missing-collapse this would be 5 rows.
        let left = DataFrame::from_dict(
            &["region", "ts", "lv"],
            vec![
                (
                    "region",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                    ],
                ),
                (
                    "ts",
                    vec![
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(20),
                        Scalar::Datetime64(10),
                    ],
                ),
                (
                    "lv",
                    vec![Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(2)],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["region", "ts", "rv"],
            vec![
                (
                    "region",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                    ],
                ),
                (
                    "ts",
                    vec![
                        Scalar::Datetime64(10),
                        Scalar::Datetime64(99),
                        Scalar::Datetime64(10),
                    ],
                ),
                (
                    "rv",
                    vec![Scalar::Int64(100), Scalar::Int64(101), Scalar::Int64(102)],
                ),
            ],
        )?;
        let merged = merge_dataframes_on(&left, &right, &["region", "ts"], JoinType::Inner)?;
        assert_eq!(
            merged.index.len(),
            2,
            "datetime composite component must discriminate, not collapse to Missing"
        );
        assert_eq!(merged.columns["ts"].dtype(), DType::datetime64_naive());
        // Pair (lv, rv) up per output row, order-independently.
        let mut pairs: Vec<(i64, i64)> = merged_values(&merged, "lv")?
            .iter()
            .zip(merged_values(&merged, "rv")?)
            .map(|(l, r)| match (l, r) {
                (Scalar::Int64(a), Scalar::Int64(b)) => (*a, *b),
                _ => panic!("unexpected non-Int64 value column"),
            })
            .collect();
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(0, 100), (2, 102)]);

        // The Timedelta64 sibling arm must behave identically.
        let ltd = DataFrame::from_dict(
            &["region", "td", "lv"],
            vec![
                (
                    "region",
                    vec![Scalar::Utf8("a".to_owned()), Scalar::Utf8("a".to_owned())],
                ),
                ("td", vec![Scalar::Timedelta64(10), Scalar::Timedelta64(20)]),
                ("lv", vec![Scalar::Int64(0), Scalar::Int64(1)]),
            ],
        )?;
        let rtd = DataFrame::from_dict(
            &["region", "td", "rv"],
            vec![
                (
                    "region",
                    vec![Scalar::Utf8("a".to_owned()), Scalar::Utf8("a".to_owned())],
                ),
                ("td", vec![Scalar::Timedelta64(10), Scalar::Timedelta64(99)]),
                ("rv", vec![Scalar::Int64(100), Scalar::Int64(101)]),
            ],
        )?;
        let merged_td = merge_dataframes_on(&ltd, &rtd, &["region", "td"], JoinType::Inner)?;
        assert_eq!(
            merged_td.index.len(),
            1,
            "timedelta composite component must discriminate, not collapse to Missing"
        );
        assert_eq!(merged_values(&merged_td, "lv")?, &[Scalar::Int64(0)]);
        assert_eq!(merged_values(&merged_td, "rv")?, &[Scalar::Int64(100)]);

        Ok(())
    }

    fn merged_values_where_indicator(
        merged: &MergedDataFrame,
        column_name: &str,
        indicator_name: &str,
        indicator_value: &str,
    ) -> Result<Vec<Scalar>, JoinError> {
        let values = merged_values(merged, column_name)?;
        let indicators = merged_values(merged, indicator_name)?;
        Ok(values
            .iter()
            .zip(indicators.iter())
            .filter_map(|(value, indicator)| {
                if matches!(indicator, Scalar::Utf8(v) if v == indicator_value) {
                    Some(value.clone())
                } else {
                    None
                }
            })
            .collect())
    }

    #[test]
    fn merge_inner_basic() {
        let left = make_left_df();
        let right = make_right_df();
        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();

        assert_eq!(merged.columns.get("id").unwrap().len(), 2);
        assert_eq!(
            merged.columns.get("id").unwrap().values(),
            &[Scalar::Int64(2), Scalar::Int64(3)]
        );
        assert_eq!(
            merged.columns.get("val_a").unwrap().values(),
            &[Scalar::Int64(20), Scalar::Int64(30)]
        );
        assert_eq!(
            merged.columns.get("val_b").unwrap().values(),
            &[Scalar::Int64(200), Scalar::Int64(300)]
        );
    }

    #[test]
    fn merge_inner_single_key_preserves_duplicate_probe_order() {
        let left = DataFrame::from_dict(
            &["id", "left_value"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "left_value",
                    vec![Scalar::Int64(20), Scalar::Int64(10), Scalar::Int64(21)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "right_value"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(2), Scalar::Int64(1)],
                ),
                (
                    "right_value",
                    vec![Scalar::Int64(200), Scalar::Int64(201), Scalar::Int64(100)],
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();

        assert_eq!(
            merged.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
            ]
        );
        assert_eq!(
            merged.columns.get("left_value").unwrap().values(),
            &[
                Scalar::Int64(20),
                Scalar::Int64(20),
                Scalar::Int64(10),
                Scalar::Int64(21),
                Scalar::Int64(21),
            ]
        );
        assert_eq!(
            merged.columns.get("right_value").unwrap().values(),
            &[
                Scalar::Int64(200),
                Scalar::Int64(201),
                Scalar::Int64(100),
                Scalar::Int64(200),
                Scalar::Int64(201),
            ]
        );
    }

    #[test]
    fn merge_inner_wide_sparse_int64_hash_matches_generic_validated_route() {
        let stride = 1_i64 << 30;
        let left = DataFrame::from_dict(
            &["id", "left_value"],
            vec![
                (
                    "id",
                    vec![3, 1, 3, 0, 2]
                        .into_iter()
                        .map(|v| Scalar::Int64(v * stride))
                        .collect(),
                ),
                (
                    "left_value",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "right_value"],
            vec![
                (
                    "id",
                    vec![3, 2, 3, 1]
                        .into_iter()
                        .map(|v| Scalar::Int64(v * stride))
                        .collect(),
                ),
                (
                    "right_value",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(101),
                        Scalar::Int64(102),
                        Scalar::Int64(103),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(3 * stride),
                Scalar::Int64(3 * stride),
                Scalar::Int64(stride),
                Scalar::Int64(3 * stride),
                Scalar::Int64(3 * stride),
                Scalar::Int64(2 * stride),
            ]
        );
        assert_eq!(
            fast.columns.get("left_value").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(10),
                Scalar::Int64(11),
                Scalar::Int64(12),
                Scalar::Int64(12),
                Scalar::Int64(14),
            ]
        );
        assert_eq!(
            fast.columns.get("right_value").unwrap().values(),
            &[
                Scalar::Int64(100),
                Scalar::Int64(102),
                Scalar::Int64(103),
                Scalar::Int64(100),
                Scalar::Int64(102),
                Scalar::Int64(101),
            ]
        );
    }

    #[test]
    fn dense_i64_inner_parallel_output_data_preserves_row_major_order() {
        let left_keys = vec![-1, 2, 1, 2, 3, 9];
        let min = 1;
        let max = 3;
        let offsets = vec![0, 2, 3, 5];
        let positions = vec![1usize, 4, 0, 2, 3];
        let left_values = vec![10, 20, 30, 40, 50, 60];
        let right_values = vec![100, 101, 102, 103, 104];
        let specs = vec![
            FusedInt64OutputColumn {
                name: "left".to_string(),
                side: FusedInt64Side::Left,
                values: &left_values,
            },
            FusedInt64OutputColumn {
                name: "right".to_string(),
                side: FusedInt64Side::Right,
                values: &right_values,
            },
        ];

        let plan = DenseI64InnerOutputPlan {
            left_keys: &left_keys,
            min,
            max,
            offsets: &offsets,
            positions: &positions,
            output_len: 6,
        };
        let actual = build_dense_i64_inner_output_data(&specs, &plan);

        // 4 matched left rows -> 6 output rows: avg fanout < 2, so the left
        // lane stays fully materialized alongside the right lane.
        assert_eq!(lane_expanded(&actual[0]), vec![20, 30, 30, 40, 50, 50]);
        assert_eq!(
            lane_expanded(&actual[1]),
            vec![100, 101, 104, 100, 102, 103]
        );
        assert!(matches!(actual[0], DenseI64LaneData::Full(_)));
        assert!(matches!(actual[1], DenseI64LaneData::Full(_)));
    }

    fn lane_expanded(lane: &DenseI64LaneData) -> Vec<i64> {
        match lane {
            DenseI64LaneData::RepeatRunLengths { values, run_lens } => {
                let mut out = Vec::new();
                for (&value, &run_len) in values.iter().zip(run_lens.iter()) {
                    out.resize(out.len() + run_len, value);
                }
                out
            }
            DenseI64LaneData::RepeatedSlices { data, segments } => {
                let mut out = Vec::new();
                for &(start, len) in segments.iter() {
                    out.extend_from_slice(&data[start..start + len]);
                }
                out
            }
            DenseI64LaneData::Full(data) => data.clone(),
        }
    }

    #[test]
    fn dense_i64_inner_high_fanout_emits_repeat_run_left_lanes() {
        // 2 matched left rows, each matching 3 right rows -> avg fanout 3:
        // left lane must come back as repeat runs and the right lane as
        // repeated slices. Their expansion equals the old full fill.
        let left_keys = vec![1, 7, 2];
        let min = 1;
        let max = 2;
        let offsets = vec![0, 3, 6];
        let positions = vec![0usize, 2, 4, 1, 3, 5];
        let left_values = vec![10, 20, 30];
        let right_values = vec![100, 101, 102, 103, 104, 105];
        let specs = vec![
            FusedInt64OutputColumn {
                name: "left".to_string(),
                side: FusedInt64Side::Left,
                values: &left_values,
            },
            FusedInt64OutputColumn {
                name: "right".to_string(),
                side: FusedInt64Side::Right,
                values: &right_values,
            },
        ];

        let plan = DenseI64InnerOutputPlan {
            left_keys: &left_keys,
            min,
            max,
            offsets: &offsets,
            positions: &positions,
            output_len: 6,
        };
        let actual = build_dense_i64_inner_output_data(&specs, &plan);

        assert!(matches!(
            actual[0],
            DenseI64LaneData::RepeatRunLengths { .. }
        ));
        assert!(matches!(actual[1], DenseI64LaneData::RepeatedSlices { .. }));
        assert_eq!(lane_expanded(&actual[0]), vec![10, 10, 10, 30, 30, 30]);
        assert_eq!(
            lane_expanded(&actual[1]),
            vec![100, 102, 104, 101, 103, 105]
        );

        // The lazy Column built from shared run lengths is indistinguishable
        // from the eagerly materialized one (values, slice view, length,
        // equality).
        let lazy = fp_columnar::Column::from_i64_repeat_values_run_lengths(
            vec![10, 30],
            std::sync::Arc::from([3usize, 3]),
        );
        let eager = fp_columnar::Column::from_i64_values(vec![10, 10, 10, 30, 30, 30]);
        assert_eq!(lazy.len(), eager.len());
        assert_eq!(lazy.as_i64_slice(), eager.as_i64_slice());
        assert_eq!(lazy.values(), eager.values());
        assert_eq!(lazy, eager);
    }

    #[test]
    fn dense_cycle_left_join_declines_invented_gaps_66wab() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                        Scalar::Int64(15),
                        Scalar::Int64(16),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "rv"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "rv",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();
        let suffixes = ResolvedMergeSuffixes::default();
        let left_key = left.column("id").unwrap();
        let right_key = right.column("id").unwrap();

        let dense_cycle = build_single_key_dense_cycle_i64_left_merge_output(
            &left,
            &right,
            &["id"],
            &["id"],
            left_key,
            right_key,
            &suffixes,
        )
        .unwrap();
        assert!(dense_cycle.is_none());
        assert!(
            build_single_key_dense_i64_left_merge_output(
                &left,
                &right,
                &["id"],
                &["id"],
                left_key,
                right_key,
                &suffixes,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn merge_inner_ordered_identity_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Null(NullKind::Null),
                        Scalar::Int64(30),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "w",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
    }

    #[test]
    fn merge_inner_dense_int64_fused_materialization_matches_generic_route() {
        let left = DataFrame::from_dict(
            &["id", "v", "overlap"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(20),
                        Scalar::Int64(10),
                        Scalar::Int64(21),
                        Scalar::Int64(30),
                    ],
                ),
                (
                    "overlap",
                    vec![
                        Scalar::Int64(200),
                        Scalar::Int64(100),
                        Scalar::Int64(201),
                        Scalar::Int64(300),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w", "overlap"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(4),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(2000),
                        Scalar::Int64(2001),
                        Scalar::Int64(1000),
                        Scalar::Int64(4000),
                    ],
                ),
                (
                    "overlap",
                    vec![
                        Scalar::Int64(20_000),
                        Scalar::Int64(20_001),
                        Scalar::Int64(10_000),
                        Scalar::Int64(40_000),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.column_order,
            ["id", "v", "overlap_x", "w", "overlap_y"]
        );
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
            ]
        );
        assert_eq!(
            fast.columns.get("w").unwrap().values(),
            &[
                Scalar::Int64(2000),
                Scalar::Int64(2001),
                Scalar::Int64(1000),
                Scalar::Int64(2000),
                Scalar::Int64(2001),
            ]
        );
        assert!(
            fast.columns
                .values()
                .all(|column| column.as_i64_slice().is_some())
        );
    }

    #[test]
    fn merge_inner_ordered_unique_int64_subset_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(4),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(4),
                        Scalar::Int64(6),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(400),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[Scalar::Int64(0), Scalar::Int64(2), Scalar::Int64(4)]
        );
        assert_eq!(
            fast.columns.get("v").unwrap().values(),
            &[Scalar::Int64(10), Scalar::Int64(12), Scalar::Int64(14)]
        );
        assert_eq!(
            fast.columns.get("w").unwrap().values(),
            &[Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)]
        );
    }

    #[test]
    fn merge_inner_ordered_identity_falls_back_for_non_identity_keys() {
        let cases = [
            (
                vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(4)],
                vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
            ),
            (
                vec![
                    Scalar::Int64(1),
                    Scalar::Null(NullKind::Null),
                    Scalar::Int64(3),
                ],
                vec![
                    Scalar::Int64(1),
                    Scalar::Null(NullKind::Null),
                    Scalar::Int64(3),
                ],
            ),
        ];

        for (left_keys, right_keys) in cases {
            let left = DataFrame::from_dict(
                &["id", "v"],
                vec![
                    ("id", left_keys),
                    (
                        "v",
                        vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                    ),
                ],
            )
            .unwrap();
            let right = DataFrame::from_dict(
                &["id", "w"],
                vec![
                    ("id", right_keys),
                    (
                        "w",
                        vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)],
                    ),
                ],
            )
            .unwrap();

            let maybe_fast = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
            let generic = merge_dataframes_on_with_options(
                &left,
                &right,
                &["id"],
                &["id"],
                JoinType::Inner,
                MergeExecutionOptions {
                    validate_mode: Some(MergeValidateMode::OneToOne),
                    ..MergeExecutionOptions::default()
                },
            )
            .unwrap();

            assert_eq!(maybe_fast.index, generic.index);
            assert_eq!(maybe_fast.column_order, generic.column_order);
            assert_eq!(maybe_fast.columns, generic.columns);
        }
    }

    #[test]
    fn merge_default_suffixes_match_pandas() {
        // Overlapping non-key column "v" gets pandas default _x/_y suffixes.
        // Verified vs pandas 2.2.3: left{k:[1,2,3],v:[10,20,30]} merged inner on
        // k with right{k:[2,3,4],v:[200,300,400]} -> cols [k,v_x,v_y],
        // k=[2,3], v_x=[20,30], v_y=[200,300].
        let idx: Vec<_> = (0..3).map(|i| (i as i64).into()).collect();
        let left = fp_frame::DataFrame::from_series(vec![
            fp_frame::Series::from_values(
                "k",
                idx.clone(),
                vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
            )
            .unwrap(),
            fp_frame::Series::from_values(
                "v",
                idx.clone(),
                vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
            )
            .unwrap(),
        ])
        .unwrap();
        let right = fp_frame::DataFrame::from_series(vec![
            fp_frame::Series::from_values(
                "k",
                idx.clone(),
                vec![Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)],
            )
            .unwrap(),
            fp_frame::Series::from_values(
                "v",
                idx,
                vec![Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(400)],
            )
            .unwrap(),
        ])
        .unwrap();
        let merged = merge_dataframes(&left, &right, "k", JoinType::Inner).unwrap();

        assert_eq!(
            merged.columns.get("k").unwrap().values(),
            &[Scalar::Int64(2), Scalar::Int64(3)],
            "k"
        );
        assert_eq!(
            merged.columns.get("v_x").unwrap().values(),
            &[Scalar::Int64(20), Scalar::Int64(30)],
            "v_x"
        );
        assert_eq!(
            merged.columns.get("v_y").unwrap().values(),
            &[Scalar::Int64(200), Scalar::Int64(300)],
            "v_y"
        );
        assert!(
            !merged.columns.contains_key("v"),
            "bare 'v' should be suffixed away"
        );
    }

    #[test]
    fn merge_left_preserves_all_left_rows() {
        let left = make_left_df();
        let right = make_right_df();
        let merged = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();

        assert_eq!(merged.columns.get("id").unwrap().len(), 3);
        assert_eq!(
            merged.columns.get("val_a").unwrap().values(),
            &[Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)]
        );
        // val_b widens to Float64 because id=1 invents a missing value.
        assert_eq!(merged.columns.get("val_b").unwrap().dtype(), DType::Float64);
        assert_eq!(
            merged.columns.get("val_b").unwrap().values()[0],
            Scalar::Null(NullKind::NaN)
        );
        assert_eq!(
            merged.columns.get("val_b").unwrap().values()[1],
            Scalar::Float64(200.0)
        );
        assert_eq!(
            merged.columns.get("val_b").unwrap().values()[2],
            Scalar::Float64(300.0)
        );
    }

    #[test]
    fn merge_left_ordered_unique_int64_subset_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(4),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(4),
                        Scalar::Int64(6),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(400),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Left,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(4)
            ]
        );
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Float64(100.0));
        assert!(right_values[1].is_missing());
        assert_eq!(right_values[2], Scalar::Float64(200.0));
        assert!(right_values[3].is_missing());
        assert_eq!(right_values[4], Scalar::Float64(300.0));
    }

    #[test]
    fn merge_left_ordered_unique_int64_retains_lazy_utf8_payload_plan() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                ("id", (0..5_i64).map(Scalar::Int64).collect::<Vec<_>>()),
                ("v", (10..15_i64).map(Scalar::Int64).collect::<Vec<_>>()),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "tag"],
            vec![
                (
                    "id",
                    [0_i64, 2, 4, 6].into_iter().map(Scalar::Int64).collect(),
                ),
                (
                    "tag",
                    ["zero", "two", "four", "six"]
                        .into_iter()
                        .map(|value| Scalar::Utf8(value.to_owned()))
                        .collect(),
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let tags = merged.columns.get("tag").unwrap().values();
        assert_eq!(tags[0], Scalar::Utf8("zero".to_owned()));
        assert!(tags[1].is_missing());
        assert_eq!(tags[2], Scalar::Utf8("two".to_owned()));
        assert!(tags[3].is_missing());
        assert_eq!(tags[4], Scalar::Utf8("four".to_owned()));
    }

    #[test]
    fn merge_left_dense_int64_duplicates_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(15),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(0),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(200),
                        Scalar::Int64(201),
                        Scalar::Int64(300),
                        Scalar::Int64(400),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Left,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(0),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(1),
                Scalar::Int64(5),
            ]
        );
        let left_values = fast.columns.get("v").unwrap().values();
        assert_eq!(left_values[0], Scalar::Int64(10));
        assert_eq!(left_values[1], Scalar::Int64(10));
        assert_eq!(left_values[2], Scalar::Int64(11));
        assert_eq!(left_values[4], Scalar::Int64(12));
        assert_eq!(left_values[6], Scalar::Int64(15));
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Float64(200.0));
        assert_eq!(right_values[1], Scalar::Float64(201.0));
        assert_eq!(right_values[2], Scalar::Float64(400.0));
        assert!(right_values[5].is_missing());
        assert!(right_values[6].is_missing());
    }

    #[test]
    fn merge_left_dense_cycle_probe_declines_invented_gaps_66wab() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();
        let left_key = left.columns().get("id").unwrap();
        let right_key = right.columns().get("id").unwrap();
        assert!(left_key.int64_dense_cycle_witness().is_some());
        assert!(right_key.int64_dense_cycle_witness().is_some());
        let suffixes = resolve_merge_suffixes(None);

        let fused = build_single_key_dense_i64_left_merge_output(
            &left,
            &right,
            &["id"],
            &["id"],
            left_key,
            right_key,
            &suffixes,
        )
        .unwrap();
        assert!(fused.is_none());
    }

    #[test]
    fn partial_int64_merges_promote_invented_gaps_66wab() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();

        let left_join = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let left_gap_column = left_join.columns.get("w").unwrap();
        assert_eq!(left_gap_column.dtype(), DType::Float64);
        assert_eq!(left_gap_column.values()[0], Scalar::Null(NullKind::NaN));
        assert_eq!(left_gap_column.values()[1], Scalar::Float64(100.0));

        let right_join = merge_dataframes(&right, &left, "id", JoinType::Right).unwrap();
        let right_gap_column = right_join.columns.get("w").unwrap();
        assert_eq!(right_gap_column.dtype(), DType::Float64);
        assert_eq!(right_gap_column.values()[0], Scalar::Null(NullKind::NaN));
        assert_eq!(right_gap_column.values()[1], Scalar::Float64(100.0));
    }

    /// A missing value FrankenPandas spells two ways on a float lane: the
    /// `Null(NaN)` marker, and a present `Float64` whose bits are NaN (typed
    /// kernels emit the latter directly). pandas has ONE representation — the
    /// NaN bit pattern in the float64 array — and the fixture format writes
    /// either as `na_n`, so a null-kind assertion on a float lane must accept
    /// both or it fails on a legitimate representation change. What it must
    /// still reject is a carried-over generic `Null(Null)` or a `NaT`.
    ///
    /// br-frankenpandas-nywa8; the trap is WindyHare's window/derived slice.
    fn assert_nan_flavoured(value: &Scalar, what: &str) {
        let ok = match value {
            Scalar::Null(NullKind::NaN) => true,
            Scalar::Float64(v) => v.is_nan(),
            _ => false,
        };
        assert!(
            ok,
            "{what}: expected a NaN-flavoured missing, got {value:?}"
        );
    }

    /// The four merge fixtures that were the last structural rows on
    /// br-frankenpandas-nywa8, run through the SAME entry point the conformance
    /// harness uses (`merge_dataframes_on_with_options`) on their exact
    /// payloads.
    ///
    /// THE RULE, and every line of it MEASURED against live pandas 2.2.3 rather
    /// than inferred from the differ: a lane widens iff the merge INVENTS a gap
    /// in THAT lane. The join type is irrelevant, and a lane that gains no gap
    /// keeps int64.
    ///
    /// ```text
    ///   l={'id':[1,2,3],'left_v':[10,20,30],'shared':[1,2,3]}
    ///   r={'id':[2],'right_v':[200],'shared':[9]}
    ///   l.merge(r, on='id', how='left')
    ///     id int64  left_v int64  shared_x int64      no gap  -> unchanged
    ///     right_v float64 [nan,200.0,nan]
    ///     shared_y float64 [nan,9.0,nan]              gap     -> widened
    ///
    ///   l={'id':[1,2],'left_v':[11,22]}  r={'id':[2,3],'right_v':[220,330]}
    ///   l.merge(r, on='id', how='right')
    ///     left_v float64 [22.0,nan]   right_v int64 [220,330]   id int64
    ///
    ///   l.merge(r, on='id', how='right', sort=True) over id l=[3,1] r=[2,1,3]
    ///     id int64 [1,2,3]  left_v float64 [10.0,nan,30.0]  right_v int64
    /// ```
    ///
    /// THE COMPOSITE OUTER CASE IS THE ONE WORTH THE TEST, because a single
    /// object column carries nywa8's two rules side by side. Measured on
    /// `lk2 = ['a', None, 'c']` outer-merged against `rk2 = ['a', None, 'd']`:
    ///
    /// ```text
    ///   lk2 dtype object, kinds ['str', 'NoneType', 'str', 'float']
    ///                                     ^ RULE 2          ^ RULE 1
    /// ```
    ///
    /// Row 1's `None` was SUPPLIED and object can store it, so pandas keeps it.
    /// Row 3's gap was INVENTED by the outer join, and pandas writes a float nan
    /// there even though the column is object. That is why the rule cannot be
    /// "derive the marker from the column dtype" — the same column answers
    /// differently per cell, and only the site that invents the gap knows which.
    #[test]
    fn merge_widens_only_the_lane_that_gains_an_invented_gap_nywa8() {
        // FP-P2D-014 dataframe_merge_column_left_missing_hardened
        let left = DataFrame::from_dict(
            &["id", "left_v", "shared"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
                (
                    "shared",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "right_v", "shared"],
            vec![
                ("id", vec![Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(200)]),
                ("shared", vec![Scalar::Int64(9)]),
            ],
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Left,
            MergeExecutionOptions::default(),
        )
        .unwrap();
        for gapless in ["id", "left_v", "shared_x"] {
            assert_eq!(
                merged.columns.get(gapless).unwrap().dtype(),
                DType::Int64,
                "{gapless} gains no gap and must stay int64"
            );
        }
        for gapped in ["right_v", "shared_y"] {
            let column = merged.columns.get(gapped).unwrap();
            assert_eq!(column.dtype(), DType::Float64, "{gapped} gains a gap");
            assert_nan_flavoured(&column.values()[0], gapped);
            assert_nan_flavoured(&column.values()[2], gapped);
        }
        assert_eq!(
            merged.columns.get("right_v").unwrap().values()[1],
            Scalar::Float64(200.0)
        );
        assert_eq!(
            merged.columns.get("shared_y").unwrap().values()[1],
            Scalar::Float64(9.0)
        );

        // FP-P2D-014 dataframe_merge_column_right_order_strict
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("left_v", vec![Scalar::Int64(11), Scalar::Int64(22)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                ("right_v", vec![Scalar::Int64(220), Scalar::Int64(330)]),
            ],
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Right,
            MergeExecutionOptions::default(),
        )
        .unwrap();
        assert_eq!(merged.columns.get("id").unwrap().dtype(), DType::Int64);
        assert_eq!(merged.columns.get("right_v").unwrap().dtype(), DType::Int64);
        let left_v = merged.columns.get("left_v").unwrap();
        assert_eq!(left_v.dtype(), DType::Float64);
        assert_eq!(left_v.values()[0], Scalar::Float64(22.0));
        assert_nan_flavoured(&left_v.values()[1], "left_v");

        // FP-P2D-037 dataframe_merge_sort_true_right_hardened
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(3), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(30), Scalar::Int64(10)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(3)],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(200), Scalar::Int64(100), Scalar::Int64(300)],
                ),
            ],
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Right,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();
        assert_eq!(merged.columns.get("id").unwrap().dtype(), DType::Int64);
        assert_eq!(merged.columns.get("right_v").unwrap().dtype(), DType::Int64);
        let left_v = merged.columns.get("left_v").unwrap();
        assert_eq!(left_v.dtype(), DType::Float64);
        assert_eq!(left_v.values()[0], Scalar::Float64(10.0));
        assert_nan_flavoured(&left_v.values()[1], "left_v");
        assert_eq!(left_v.values()[2], Scalar::Float64(30.0));

        // FP-P2D-033 dataframe_merge_composite_left_right_alias_outer_hardened
        let left = DataFrame::from_dict(
            &["lk1", "lk2", "left_v"],
            vec![
                (
                    "lk1",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "lk2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Null(NullKind::Null),
                        Scalar::Utf8("c".to_owned()),
                    ],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["rk1", "rk2", "right_v"],
            vec![
                (
                    "rk1",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(4)],
                ),
                (
                    "rk2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Null(NullKind::Null),
                        Scalar::Utf8("d".to_owned()),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(400)],
                ),
            ],
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["lk1", "lk2"],
            &["rk1", "rk2"],
            JoinType::Outer,
            MergeExecutionOptions::default(),
        )
        .unwrap();
        // Every numeric lane gains a gap under this outer merge, so all four widen.
        for numeric in ["lk1", "rk1", "left_v", "right_v"] {
            assert_eq!(
                merged.columns.get(numeric).unwrap().dtype(),
                DType::Float64,
                "{numeric} gains a gap under the outer merge"
            );
        }
        assert_nan_flavoured(&merged.columns.get("lk1").unwrap().values()[3], "lk1");
        assert_nan_flavoured(&merged.columns.get("left_v").unwrap().values()[3], "left_v");
        assert_nan_flavoured(&merged.columns.get("rk1").unwrap().values()[2], "rk1");
        assert_nan_flavoured(
            &merged.columns.get("right_v").unwrap().values()[2],
            "right_v",
        );

        // The object lanes are the point: SUPPLIED None survives, INVENTED gap
        // is a nan, in the same column.
        let lk2 = merged.columns.get("lk2").unwrap();
        assert_eq!(lk2.values()[0], Scalar::Utf8("a".to_owned()));
        assert_eq!(
            lk2.values()[1],
            Scalar::Null(NullKind::Null),
            "lk2[1]'s None was SUPPLIED and object can hold it (nywa8 Rule 2)"
        );
        assert_eq!(lk2.values()[2], Scalar::Utf8("c".to_owned()));
        assert_nan_flavoured(&lk2.values()[3], "lk2[3] is an INVENTED gap (nywa8 Rule 1)");

        let rk2 = merged.columns.get("rk2").unwrap();
        assert_eq!(rk2.values()[0], Scalar::Utf8("a".to_owned()));
        assert_eq!(
            rk2.values()[1],
            Scalar::Null(NullKind::Null),
            "rk2[1]'s None was SUPPLIED and object can hold it (nywa8 Rule 2)"
        );
        assert_nan_flavoured(&rk2.values()[2], "rk2[2] is an INVENTED gap (nywa8 Rule 1)");
        assert_eq!(rk2.values()[3], Scalar::Utf8("d".to_owned()));
    }

    #[test]
    fn merge_left_all_matched_dense_int64_fused_output_matches_sorted_generic_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(20),
                        Scalar::Int64(21),
                        Scalar::Int64(30),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(101),
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(301),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Left,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(0),
                Scalar::Int64(0),
                Scalar::Int64(0),
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
            ]
        );
        assert_eq!(
            fast.columns.get("v").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(10),
                Scalar::Int64(11),
                Scalar::Int64(11),
                Scalar::Int64(20),
                Scalar::Int64(21),
                Scalar::Int64(30),
                Scalar::Int64(30),
            ]
        );
        assert_eq!(
            fast.columns.get("w").unwrap().values(),
            &[
                Scalar::Int64(100),
                Scalar::Int64(101),
                Scalar::Int64(100),
                Scalar::Int64(101),
                Scalar::Int64(200),
                Scalar::Int64(200),
                Scalar::Int64(300),
                Scalar::Int64(301),
            ]
        );
    }

    #[test]
    fn merge_outer_ordered_unique_int64_subset_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(3)],
                ),
                (
                    "v",
                    vec![Scalar::Int64(10), Scalar::Int64(11), Scalar::Int64(13)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(500),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(5)
            ]
        );
        let left_values = fast.columns.get("v").unwrap().values();
        assert_eq!(left_values[0], Scalar::Float64(10.0));
        assert_eq!(left_values[1], Scalar::Float64(11.0));
        assert!(left_values[2].is_missing());
        assert_eq!(left_values[3], Scalar::Float64(13.0));
        assert!(left_values[4].is_missing());
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Float64(100.0));
        assert!(right_values[1].is_missing());
        assert_eq!(right_values[2], Scalar::Float64(200.0));
        assert_eq!(right_values[3], Scalar::Float64(300.0));
        assert_eq!(right_values[4], Scalar::Float64(500.0));
    }

    #[test]
    fn merge_outer_dense_int64_duplicates_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(15),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(0),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(200),
                        Scalar::Int64(201),
                        Scalar::Int64(300),
                        Scalar::Int64(400),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(0),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(5),
            ]
        );
        let left_values = fast.columns.get("v").unwrap().values();
        assert_eq!(left_values[0], Scalar::Float64(11.0));
        assert_eq!(left_values[1], Scalar::Float64(13.0));
        assert_eq!(left_values[2], Scalar::Float64(10.0));
        assert_eq!(left_values[5], Scalar::Float64(12.0));
        assert!(left_values[6].is_missing());
        assert_eq!(left_values[7], Scalar::Float64(15.0));
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Float64(400.0));
        assert!(right_values[1].is_missing());
        assert_eq!(right_values[2], Scalar::Float64(200.0));
        assert_eq!(right_values[3], Scalar::Float64(201.0));
        assert!(right_values[7].is_missing());
    }

    #[test]
    fn merge_outer_all_matched_dense_int64_duplicates_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(20),
                        Scalar::Int64(10),
                        Scalar::Int64(21),
                        Scalar::Int64(11),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            generic.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
            ]
        );
        assert!(
            generic
                .columns
                .values()
                .all(|column| column.as_i64_slice().is_some())
        );
    }

    #[test]
    fn merge_outer_all_matched_dense_int64_fused_output_matches_sorted_generic_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(20),
                        Scalar::Int64(10),
                        Scalar::Int64(21),
                        Scalar::Int64(11),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();

        let fused = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fused.index, generic.index);
        assert_eq!(fused.column_order, generic.column_order);
        assert_eq!(fused.columns, generic.columns);
    }

    #[test]
    fn merge_left_contiguous_utf8_duplicates_matches_sorted_generic_route() {
        let s = |v: &str| Scalar::Utf8(v.to_owned());
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                ("id", vec![s("a"), s("a"), s("b"), s("c")]),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(20),
                        Scalar::Int64(30),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                ("id", vec![s("a"), s("a"), s("c")]),
                (
                    "w",
                    vec![Scalar::Int64(100), Scalar::Int64(101), Scalar::Int64(300)],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Left).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Left,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[s("a"), s("a"), s("a"), s("a"), s("b"), s("c")]
        );
        assert!(fast.columns.get("w").unwrap().values()[4].is_missing());
    }

    #[test]
    fn merge_outer_object_gaps_are_nan_and_supplied_none_stays_7u2td() {
        // pandas 2.2.3: DataFrame({'k':['a','b'],'s':[None,'y']}).merge(
        //   DataFrame({'k2':['b','c'],'t':['p','q']}), left_on='k',
        //   right_on='k2', how='outer')
        //   -> k [a, b, nan]  s [None, y, nan]  k2 [nan, b, c]  t [nan, p, q]
        let text = |t: &str| Scalar::Utf8(t.to_owned());
        let nan = Scalar::Null(NullKind::NaN);
        let left = DataFrame::from_dict(
            &["k", "s"],
            vec![
                ("k", vec![text("a"), text("b")]),
                ("s", vec![Scalar::Null(NullKind::Null), text("y")]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k2", "t"],
            vec![
                ("k2", vec![text("b"), text("c")]),
                ("t", vec![text("p"), text("q")]),
            ],
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["k"],
            &["k2"],
            JoinType::Outer,
            MergeExecutionOptions::default(),
        )
        .unwrap();
        let column = |name: &str| merged.columns.get(name).unwrap().values().to_vec();
        assert_eq!(column("k"), vec![text("a"), text("b"), nan.clone()]);
        assert_eq!(column("k2"), vec![nan.clone(), text("b"), text("c")]);
        assert_eq!(column("t"), vec![nan.clone(), text("p"), text("q")]);
        // NEGATIVE: the supplied None is kept beside the invented NaN.
        assert_eq!(
            column("s"),
            vec![Scalar::Null(NullKind::Null), text("y"), nan]
        );
    }

    #[test]
    fn merge_outer_contiguous_utf8_duplicates_matches_sorted_generic_route() {
        let s = |v: &str| Scalar::Utf8(v.to_owned());
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                ("id", vec![s("a"), s("a"), s("b"), s("d")]),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(20),
                        Scalar::Int64(40),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                ("id", vec![s("a"), s("c"), s("a")]),
                (
                    "w",
                    vec![Scalar::Int64(100), Scalar::Int64(300), Scalar::Int64(101)],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[s("a"), s("a"), s("a"), s("a"), s("b"), s("c"), s("d")]
        );
        assert!(fast.columns.get("v").unwrap().values()[5].is_missing());
        assert!(fast.columns.get("w").unwrap().values()[4].is_missing());
        assert!(fast.columns.get("w").unwrap().values()[6].is_missing());
    }

    #[test]
    fn merge_outer_fixed_decimal_utf8_all_matched_fuses_sorted_output_wikcu() {
        let s = |v: &str| Scalar::Utf8(v.to_owned());
        let left = DataFrame::from_dict(
            &["id", "lv"],
            vec![
                (
                    "id",
                    vec![
                        s("k00000002"),
                        s("k00000000"),
                        s("k00000002"),
                        s("k00000001"),
                    ],
                ),
                (
                    "lv",
                    vec![
                        Scalar::Float64(20.0),
                        Scalar::Float64(0.0),
                        Scalar::Float64(21.0),
                        Scalar::Float64(10.0),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "rv"],
            vec![
                ("id", vec![s("k00000000"), s("k00000001"), s("k00000002")]),
                (
                    "rv",
                    vec![
                        Scalar::Float64(100.0),
                        Scalar::Float64(110.0),
                        Scalar::Float64(120.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                s("k00000000"),
                s("k00000001"),
                s("k00000002"),
                s("k00000002")
            ]
        );
        assert_eq!(
            fast.columns.get("lv").unwrap().values(),
            &[
                Scalar::Float64(0.0),
                Scalar::Float64(10.0),
                Scalar::Float64(20.0),
                Scalar::Float64(21.0),
            ]
        );
    }

    #[test]
    fn merge_right_dense_int64_duplicates_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(15),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(0),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(200),
                        Scalar::Int64(201),
                        Scalar::Int64(300),
                        Scalar::Int64(400),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Right).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Right,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(0),
            ]
        );
        let left_values = fast.columns.get("v").unwrap().values();
        assert_eq!(left_values[0], Scalar::Float64(10.0));
        assert_eq!(left_values[1], Scalar::Float64(12.0));
        assert_eq!(left_values[2], Scalar::Float64(10.0));
        assert_eq!(left_values[3], Scalar::Float64(12.0));
        assert!(left_values[4].is_missing());
        assert_eq!(left_values[5], Scalar::Float64(11.0));
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Int64(200));
        assert_eq!(right_values[1], Scalar::Int64(200));
        assert_eq!(right_values[2], Scalar::Int64(201));
        assert_eq!(right_values[3], Scalar::Int64(201));
        assert_eq!(right_values[4], Scalar::Int64(300));
        assert_eq!(right_values[5], Scalar::Int64(400));
    }

    #[test]
    fn merge_right_dense_cycle_probe_declines_invented_gaps_66wab() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(0),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(11),
                        Scalar::Int64(12),
                        Scalar::Int64(13),
                        Scalar::Int64(14),
                    ],
                ),
            ],
        )
        .unwrap();
        let left_key = left.columns().get("id").unwrap();
        let right_key = right.columns().get("id").unwrap();
        assert!(left_key.int64_dense_cycle_witness().is_some());
        assert!(right_key.int64_dense_cycle_witness().is_some());
        let suffixes = resolve_merge_suffixes(None);

        let fused = build_single_key_dense_i64_right_merge_output(
            &left,
            &right,
            &["id"],
            &["id"],
            left_key,
            right_key,
            &suffixes,
        )
        .unwrap();
        assert!(fused.is_none());
    }

    #[test]
    fn merge_left_right_all_matched_dense_int64_duplicates_match_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(20),
                        Scalar::Int64(10),
                        Scalar::Int64(21),
                        Scalar::Int64(11),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();

        for join_type in [JoinType::Left, JoinType::Right] {
            let fast = merge_dataframes(&left, &right, "id", join_type).unwrap();
            let generic = merge_dataframes_on_with_options(
                &left,
                &right,
                &["id"],
                &["id"],
                join_type,
                MergeExecutionOptions {
                    validate_mode: Some(MergeValidateMode::ManyToMany),
                    ..MergeExecutionOptions::default()
                },
            )
            .unwrap();

            assert_eq!(fast.index, generic.index);
            assert_eq!(fast.column_order, generic.column_order);
            assert_eq!(fast.columns, generic.columns);
            assert!(
                generic
                    .columns
                    .values()
                    .all(|column| column.as_i64_slice().is_some())
            );
        }
    }

    #[test]
    fn merge_right_all_matched_dense_int64_fused_output_matches_dense_materialization() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                    ],
                ),
                (
                    "v",
                    vec![
                        Scalar::Int64(20),
                        Scalar::Int64(10),
                        Scalar::Int64(21),
                        Scalar::Int64(11),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(101),
                        Scalar::Int64(201),
                    ],
                ),
            ],
        )
        .unwrap();

        let fused = merge_dataframes(&left, &right, "id", JoinType::Right).unwrap();
        let left_key = left.columns().get("id").unwrap();
        let right_key = right.columns().get("id").unwrap();
        let (left_positions, right_positions) =
            dense_int64_right_positions(left_key, right_key).unwrap();
        let suffixes = resolve_merge_suffixes(None);
        let materialized = build_single_key_dense_right_merge_output(
            &left,
            &right,
            &["id"],
            &["id"],
            &left_positions,
            &right_positions,
            &suffixes,
        )
        .unwrap();

        assert_eq!(fused.index, materialized.index);
        assert_eq!(fused.column_order, materialized.column_order);
        assert_eq!(fused.columns, materialized.columns);
        assert_eq!(
            fused.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2),
            ]
        );
        assert!(
            fused
                .columns
                .values()
                .all(|column| column.as_i64_slice().is_some())
        );
    }

    #[test]
    fn merge_right_ordered_unique_int64_subset_matches_generic_validated_route() {
        let left = DataFrame::from_dict(
            &["id", "v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(0), Scalar::Int64(1), Scalar::Int64(3)],
                ),
                (
                    "v",
                    vec![Scalar::Int64(10), Scalar::Int64(11), Scalar::Int64(13)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "w"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(0),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "w",
                    vec![
                        Scalar::Int64(100),
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(500),
                    ],
                ),
            ],
        )
        .unwrap();

        let fast = merge_dataframes(&left, &right, "id", JoinType::Right).unwrap();
        let generic = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Right,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .unwrap();

        assert_eq!(fast.index, generic.index);
        assert_eq!(fast.column_order, generic.column_order);
        assert_eq!(fast.columns, generic.columns);
        assert_eq!(
            fast.columns.get("id").unwrap().values(),
            &[
                Scalar::Int64(0),
                Scalar::Int64(2),
                Scalar::Int64(3),
                Scalar::Int64(5)
            ]
        );
        let left_values = fast.columns.get("v").unwrap().values();
        assert_eq!(left_values[0], Scalar::Float64(10.0));
        assert!(left_values[1].is_missing());
        assert_eq!(left_values[2], Scalar::Float64(13.0));
        assert!(left_values[3].is_missing());
        let right_values = fast.columns.get("w").unwrap().values();
        assert_eq!(right_values[0], Scalar::Int64(100));
        assert_eq!(right_values[1], Scalar::Int64(200));
        assert_eq!(right_values[2], Scalar::Int64(300));
        assert_eq!(right_values[3], Scalar::Int64(500));
    }

    #[test]
    fn merge_right_preserves_all_right_rows() {
        let left = make_left_df();
        let right = make_right_df();
        let merged = merge_dataframes(&left, &right, "id", JoinType::Right).unwrap();

        assert_eq!(merged.columns.get("id").unwrap().len(), 3);
        assert_eq!(
            merged.columns.get("val_b").unwrap().values(),
            &[Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(400)]
        );
        // val_a widens to Float64 because id=4 invents a missing value.
        assert_eq!(merged.columns.get("val_a").unwrap().dtype(), DType::Float64);
        assert_eq!(
            merged.columns.get("val_a").unwrap().values()[0],
            Scalar::Float64(20.0)
        );
        assert_eq!(
            merged.columns.get("val_a").unwrap().values()[1],
            Scalar::Float64(30.0)
        );
        assert_eq!(
            merged.columns.get("val_a").unwrap().values()[2],
            Scalar::Null(NullKind::NaN)
        );
    }

    #[test]
    fn merge_outer_contains_all_rows() {
        let left = make_left_df();
        let right = make_right_df();
        let merged = merge_dataframes(&left, &right, "id", JoinType::Outer).unwrap();

        // ids: 1, 2, 3 from left + 4 from right = 4 rows
        assert_eq!(merged.columns.get("id").unwrap().len(), 4);
    }

    #[test]
    fn merge_inner_sort_false_preserves_left_key_order() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(20), Scalar::Int64(10), Scalar::Int64(21)],
                ),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions::default(),
        )
        .expect("merge");
        assert_eq!(
            merged.columns.get("id").expect("id").values(),
            &[Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(2)]
        );
        assert_eq!(
            merged.columns.get("left_v").expect("left_v").values(),
            &[Scalar::Int64(20), Scalar::Int64(10), Scalar::Int64(21)]
        );
        assert_eq!(
            merged.columns.get("right_v").expect("right_v").values(),
            &[Scalar::Int64(200), Scalar::Int64(100), Scalar::Int64(200)]
        );
    }

    #[test]
    fn merge_inner_sort_true_orders_join_keys_lexicographically() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(20), Scalar::Int64(10), Scalar::Int64(21)],
                ),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");
        assert_eq!(
            merged.columns.get("id").expect("id").values(),
            &[Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(2)]
        );
        assert_eq!(
            merged.columns.get("left_v").expect("left_v").values(),
            &[Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(21)]
        );
        assert_eq!(
            merged.columns.get("right_v").expect("right_v").values(),
            &[Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(200)]
        );
    }

    #[test]
    fn merge_inner_sort_true_orders_float_keys_numerically() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(1.5),
                        Scalar::Float64(-2.5),
                        Scalar::Float64(0.25),
                    ],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(15), Scalar::Int64(-25), Scalar::Int64(2)],
                ),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(-2.5),
                        Scalar::Float64(0.25),
                        Scalar::Float64(1.5),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(250), Scalar::Int64(25), Scalar::Int64(150)],
                ),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");

        assert_eq!(
            merged.columns.get("id").expect("id").values(),
            &[
                Scalar::Float64(-2.5),
                Scalar::Float64(0.25),
                Scalar::Float64(1.5)
            ]
        );
        assert_eq!(
            merged.columns.get("left_v").expect("left_v").values(),
            &[Scalar::Int64(-25), Scalar::Int64(2), Scalar::Int64(15)]
        );
        assert_eq!(
            merged.columns.get("right_v").expect("right_v").values(),
            &[Scalar::Int64(250), Scalar::Int64(25), Scalar::Int64(150)]
        );
    }

    #[test]
    fn merge_right_sort_true_orders_join_keys_lexicographically() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(3), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(30), Scalar::Int64(10)]),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(2), Scalar::Int64(1), Scalar::Int64(3)],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(200), Scalar::Int64(100), Scalar::Int64(300)],
                ),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Right,
            MergeExecutionOptions {
                sort: true,
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");
        assert_eq!(
            merged.columns.get("id").expect("id").values(),
            &[Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)]
        );
        assert_eq!(
            merged.columns.get("left_v").expect("left_v").values(),
            &[
                Scalar::Float64(10.0),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(30.0)
            ]
        );
        assert_eq!(
            merged.columns.get("right_v").expect("right_v").values(),
            &[Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)]
        );
    }

    #[test]
    fn merge_column_name_conflict_adds_suffixes() {
        let left = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(99)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        assert!(merged.columns.contains_key("val_x"));
        assert!(merged.columns.contains_key("val_y"));
        assert_eq!(
            merged.columns.get("val_x").unwrap().values(),
            &[Scalar::Int64(10)]
        );
        assert_eq!(
            merged.columns.get("val_y").unwrap().values(),
            &[Scalar::Int64(99)]
        );
    }

    #[test]
    fn merge_column_name_conflict_honors_custom_suffixes() {
        let left = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(99)]),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                suffixes: Some([Some("_L".to_owned()), Some("_R".to_owned())]),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");
        assert!(merged.columns.contains_key("val_L"));
        assert!(merged.columns.contains_key("val_R"));
        assert_eq!(
            merged.columns.get("val_L").expect("left suffixed").values(),
            &[Scalar::Int64(10)]
        );
        assert_eq!(
            merged
                .columns
                .get("val_R")
                .expect("right suffixed")
                .values(),
            &[Scalar::Int64(99)]
        );
    }

    #[test]
    fn merge_column_name_conflict_allows_one_sided_suffix() {
        let left = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(99)]),
            ],
        )
        .expect("right");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                suffixes: Some([None, Some("_r".to_owned())]),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");
        assert!(merged.columns.contains_key("val"));
        assert!(merged.columns.contains_key("val_r"));
        assert_eq!(
            merged.columns.get("val").expect("left unsuffixed").values(),
            &[Scalar::Int64(10)]
        );
        assert_eq!(
            merged
                .columns
                .get("val_r")
                .expect("right suffixed")
                .values(),
            &[Scalar::Int64(99)]
        );
    }

    #[test]
    fn merge_column_name_conflict_rejects_missing_suffixes_for_overlap() {
        let left = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(99)]),
            ],
        )
        .expect("right");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                suffixes: Some([Some(String::new()), Some(String::new())]),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("merge should reject overlapping columns without suffixes");
        assert!(format!("{err}").contains("columns overlap but no suffix specified"));
    }

    #[test]
    fn merge_column_name_conflict_rejects_duplicate_output_columns_from_suffixes() {
        let left = DataFrame::from_dict(
            &["id", "val", "val_L"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
                ("val_L", vec![Scalar::Int64(77)]),
            ],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(99)]),
            ],
        )
        .expect("right");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                suffixes: Some([Some("_L".to_owned()), Some("_R".to_owned())]),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("merge should reject duplicate output names caused by suffixes");
        assert!(format!("{err}").contains("duplicate column"));
    }

    #[test]
    fn merge_missing_key_column_errors() {
        let left = make_left_df();
        let right = make_right_df();
        let err = merge_dataframes(&left, &right, "nonexistent", JoinType::Inner)
            .expect_err("should fail");
        assert!(format!("{err}").contains("nonexistent"));
    }

    #[test]
    fn merge_duplicate_keys_multiply_cardinality() {
        let left = DataFrame::from_dict(
            &["id", "a"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("a", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "b"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("b", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        // 2 left × 2 right = 4 rows
        assert_eq!(merged.columns.get("id").unwrap().len(), 4);
    }

    #[test]
    fn ordered_identity_int64_guard_uses_strict_unique_certificate() {
        let left = fp_columnar::Column::from_i64_values(vec![1, 2, 3, 4]);
        let right = fp_columnar::Column::from_i64_values(vec![1, 2, 3, 4]);
        assert!(ordered_identity_int64_keys_match(&left, &right));

        let duplicate_left = fp_columnar::Column::from_i64_values(vec![1, 1, 2]);
        let duplicate_right = fp_columnar::Column::from_i64_values(vec![1, 1, 2]);
        assert!(!ordered_identity_int64_keys_match(
            &duplicate_left,
            &duplicate_right
        ));

        let unsorted_left = fp_columnar::Column::from_i64_values(vec![2, 1, 3]);
        let unsorted_right = fp_columnar::Column::from_i64_values(vec![2, 1, 3]);
        assert!(ordered_identity_int64_keys_match(
            &unsorted_left,
            &unsorted_right
        ));
    }

    #[test]
    fn affine_i64_inner_plan_solves_nontrivial_stride_intersection() {
        let left = super::PositiveAffineI64Witness {
            start: -3,
            step: 4,
            len: 8,
        };
        let right = super::PositiveAffineI64Witness {
            start: 1,
            step: 6,
            len: 6,
        };
        assert_eq!(
            super::affine_i64_inner_position_plan(left, right),
            Some(super::AffineInnerPositionPlan {
                left_start: 1,
                left_step: 3,
                right_start: 0,
                right_step: 2,
                len: 3,
            })
        );
    }

    #[test]
    fn affine_i64_inner_plan_matches_brute_force_small_domain() {
        const LENGTHS: [usize; 4] = [2, 3, 7, 11];
        for left_start in -8i128..=8 {
            for right_start in -8i128..=8 {
                for left_step in 1i128..=7 {
                    for right_step in 1i128..=7 {
                        for left_len in LENGTHS {
                            for right_len in LENGTHS {
                                let left = super::PositiveAffineI64Witness {
                                    start: left_start,
                                    step: left_step,
                                    len: left_len,
                                };
                                let right = super::PositiveAffineI64Witness {
                                    start: right_start,
                                    step: right_step,
                                    len: right_len,
                                };
                                let plan = super::affine_i64_inner_position_plan(left, right)
                                    .expect("small affine sequences cannot overflow");
                                let expected = (0..left_len)
                                    .flat_map(|left_row| {
                                        (0..right_len).filter_map(move |right_row| {
                                            let left_key = left_start
                                                + left_step * i128::try_from(left_row).unwrap();
                                            let right_key = right_start
                                                + right_step * i128::try_from(right_row).unwrap();
                                            (left_key == right_key).then_some((left_row, right_row))
                                        })
                                    })
                                    .collect::<Vec<_>>();
                                let actual = (0..plan.len)
                                    .map(|row| {
                                        (
                                            plan.left_start + row * plan.left_step,
                                            plan.right_start + row * plan.right_step,
                                        )
                                    })
                                    .collect::<Vec<_>>();
                                assert_eq!(actual, expected);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn affine_i64_inner_merge_matches_left_major_values() {
        let left_keys = vec![-3, 1, 5, 9, 13, 17, 21, 25];
        let right_keys = vec![1, 7, 13, 19, 25, 31];
        let mut left_columns = std::collections::BTreeMap::new();
        left_columns.insert("id".to_owned(), Column::from_i64_values(left_keys));
        left_columns.insert(
            "left_value".to_owned(),
            Column::from_f64_values((0..8).map(|row| row as f64 + 0.5).collect()),
        );
        let left = DataFrame::new_with_column_order(
            Index::new_known_unique_int64_unit_range(0, 8),
            left_columns,
            vec!["id".to_owned(), "left_value".to_owned()],
        )
        .unwrap();
        let mut right_columns = std::collections::BTreeMap::new();
        right_columns.insert("id".to_owned(), Column::from_i64_values(right_keys));
        right_columns.insert(
            "right_value".to_owned(),
            Column::from_i64_values((100..106).collect()),
        );
        let right = DataFrame::new_with_column_order(
            Index::new_known_unique_int64_unit_range(0, 6),
            right_columns,
            vec!["id".to_owned(), "right_value".to_owned()],
        )
        .unwrap();
        let suffixes = resolve_merge_suffixes(None);
        let merged = super::build_single_key_affine_i64_inner_merge_output(
            &left,
            &right,
            &["id"],
            &["id"],
            left.columns().get("id").unwrap(),
            right.columns().get("id").unwrap(),
            &suffixes,
        )
        .unwrap()
        .expect("certified affine typed inputs must use the fast path");

        assert_eq!(
            merged.columns.get("id").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(13), Scalar::Int64(25)]
        );
        assert_eq!(
            merged.columns.get("left_value").unwrap().values(),
            &[
                Scalar::Float64(1.5),
                Scalar::Float64(4.5),
                Scalar::Float64(7.5),
            ]
        );
        assert_eq!(
            merged.columns.get("right_value").unwrap().values(),
            &[Scalar::Int64(100), Scalar::Int64(102), Scalar::Int64(104)]
        );
    }

    #[test]
    fn merge_identical_duplicate_keys_cross_join_values_jdupk() {
        // Identical left/right key columns that contain duplicates must NOT take
        // the identity 1:1 fast path: pandas cross-joins each duplicate, so a=10
        // and a=20 each pair with b=100 and b=200. (br-frankenpandas-jdupk)
        let left = DataFrame::from_dict(
            &["id", "a"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("a", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "b"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("b", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();
        assert_eq!(
            merged.columns.get("a").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(10),
                Scalar::Int64(20),
                Scalar::Int64(20)
            ]
        );
        assert_eq!(
            merged.columns.get("b").unwrap().values(),
            &[
                Scalar::Int64(100),
                Scalar::Int64(200),
                Scalar::Int64(100),
                Scalar::Int64(200)
            ]
        );
    }

    #[test]
    fn ordered_unique_utf8_inner_positions_match_left_major_hash_order_53lat() {
        let left = contiguous_utf8_column(&["a", "b", "d", "f"]);
        let right = contiguous_utf8_column(&["b", "c", "f"]);
        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");

        assert_eq!(left_positions, vec![1, 3]);
        assert_eq!(right_positions, vec![0, 2]);

        let merged = merge_dataframes(
            &utf8_key_merge_frame(&["a", "b", "d", "f"], "lv", 10),
            &utf8_key_merge_frame(&["b", "c", "f"], "rv", 20),
            "id",
            JoinType::Inner,
        )
        .unwrap();
        assert_eq!(
            merged.columns.get("lv").unwrap().values(),
            &[Scalar::Int64(11), Scalar::Int64(13)]
        );
        assert_eq!(
            merged.columns.get("rv").unwrap().values(),
            &[Scalar::Int64(20), Scalar::Int64(22)]
        );
    }

    #[test]
    fn sorted_contiguous_utf8_inner_positions_preserves_duplicate_order_codb() {
        let left = contiguous_utf8_column(&["a", "a", "b", "d"]);
        let right = contiguous_utf8_column(&["a", "a", "c", "d"]);
        let (left_bytes, left_offsets) = left.as_utf8_contiguous().expect("left contiguous");
        let (right_bytes, right_offsets) = right.as_utf8_contiguous().expect("right contiguous");

        let (left_positions, right_positions) = sorted_contiguous_utf8_inner_positions(
            left_bytes,
            left_offsets,
            right_bytes,
            right_offsets,
        )
        .expect("sorted spans should use two-pointer merge");

        assert_eq!(left_positions, vec![0, 0, 1, 1, 3]);
        assert_eq!(right_positions, vec![0, 1, 0, 1, 3]);
    }

    #[test]
    fn sorted_contiguous_utf8_inner_positions_rejects_unsorted_input_codb() {
        let left = contiguous_utf8_column(&["b", "a"]);
        let right = contiguous_utf8_column(&["a", "b"]);
        let (left_bytes, left_offsets) = left.as_utf8_contiguous().expect("left contiguous");
        let (right_bytes, right_offsets) = right.as_utf8_contiguous().expect("right contiguous");

        assert!(
            sorted_contiguous_utf8_inner_positions(
                left_bytes,
                left_offsets,
                right_bytes,
                right_offsets,
            )
            .is_none()
        );
    }

    #[test]
    fn ordered_unique_utf8_seek_bound_preserves_late_overlap_lr52z() {
        let left = contiguous_utf8_column(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
        let right = contiguous_utf8_column(&["h", "i", "j", "k"]);
        let (left_bytes, left_offsets) =
            strictly_increasing_utf8_key_spans(&left).expect("sorted left");

        assert_eq!(utf8_span_lower_bound(left_bytes, left_offsets, b"h"), 7);

        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert_eq!(left_positions, vec![7, 8, 9]);
        assert_eq!(right_positions, vec![0, 1, 2]);

        let disjoint_left = contiguous_utf8_column(&["a", "b"]);
        let disjoint_right = contiguous_utf8_column(&["c", "d"]);
        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&disjoint_left, &disjoint_right)
                .expect("ordered disjoint utf8 positions");
        assert!(left_positions.is_empty());
        assert!(right_positions.is_empty());
    }

    #[test]
    fn ordered_unique_utf8_bulk_fixed_width_window_jbyuc11() {
        let left = contiguous_utf8_column(&["k000", "k001", "k002", "k003", "k004"]);
        let right = contiguous_utf8_column(&["k002", "k003", "k004", "k005"]);

        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert_eq!(left_positions, vec![2, 3, 4]);
        assert_eq!(right_positions, vec![0, 1, 2]);
    }

    #[test]
    fn ordered_unique_utf8_bulk_window_returns_range_plan_jbyuc11111() {
        let left = contiguous_utf8_column(&["k000", "k001", "k002", "k003", "k004"]);
        let right = contiguous_utf8_column(&["k002", "k003", "k004", "k005"]);

        let plan =
            ordered_unique_utf8_inner_position_plan(&left, &right).expect("ordered utf8 plan");

        assert_eq!(
            plan,
            InnerPositionPlan::ContiguousRanges {
                left_start: 2,
                right_start: 0,
                len: 3
            }
        );
    }

    #[test]
    fn ordered_unique_utf8_lower_hex_certificate_returns_range_plan_jbyuc111111() {
        let left =
            contiguous_utf8_column(&["id_0000000a", "id_0000000b", "id_0000000c", "id_0000000d"]);
        let right = contiguous_utf8_column(&["id_0000000c", "id_0000000d", "id_0000000e"]);
        let (_, _, left_cert) = left
            .as_lower_hex_sequence_utf8_contiguous()
            .expect("left sequence certificate");
        let (_, _, right_cert) = right
            .as_lower_hex_sequence_utf8_contiguous()
            .expect("right sequence certificate");

        assert_eq!(
            ordered_utf8_lower_hex_overlap_len(left_cert, right_cert, 2, 4, 0, 3),
            Some(2)
        );
        assert_eq!(
            lower_hex_overlap_plan_from_certificates(&left, &right),
            Some(InnerPositionPlan::ContiguousRanges {
                left_start: 2,
                right_start: 0,
                len: 2
            })
        );
        let plan =
            ordered_unique_utf8_inner_position_plan(&left, &right).expect("ordered utf8 plan");
        assert_eq!(
            plan,
            InnerPositionPlan::ContiguousRanges {
                left_start: 2,
                right_start: 0,
                len: 2
            }
        );
    }

    #[test]
    fn ordered_unique_utf8_lower_hex_arithmetic_empty_overlap_jbyuc1111111111() {
        let left = contiguous_utf8_column(&["id_00000001", "id_00000002", "id_00000003"]);
        let right = contiguous_utf8_column(&["id_00000008", "id_00000009"]);

        assert_eq!(
            lower_hex_overlap_plan_from_certificates(&left, &right),
            Some(InnerPositionPlan::Gather {
                left_positions: Vec::new(),
                right_positions: Vec::new(),
            })
        );
        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert!(left_positions.is_empty());
        assert!(right_positions.is_empty());
    }

    #[test]
    fn ordered_unique_utf8_lower_hex_prefix_mismatch_falls_back_jbyuc1111111111() {
        let left = contiguous_utf8_column(&["aa_00000001", "aa_00000002", "aa_00000003"]);
        let right = contiguous_utf8_column(&["bb_00000001", "bb_00000002", "bb_00000003"]);

        assert!(
            lower_hex_overlap_plan_from_certificates(&left, &right).is_none(),
            "matching lower-hex counters with different prefixes must not use arithmetic overlap"
        );
        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert!(left_positions.is_empty());
        assert!(right_positions.is_empty());
    }

    #[test]
    fn ordered_utf8_contiguous_no_overlap_output_fast_path_jbyuc111111111() -> Result<(), String> {
        let left = utf8_key_merge_frame(
            &["id_00000000", "id_00000001", "id_00000002", "id_00000003"],
            "lv",
            10,
        );
        let right = utf8_key_merge_frame(&["id_00000002", "id_00000003", "id_00000004"], "rv", 100);
        let plan = ordered_unique_utf8_inner_position_plan(
            left.columns()
                .get("id")
                .ok_or_else(|| "left key column missing".to_owned())?,
            right
                .columns()
                .get("id")
                .ok_or_else(|| "right key column missing".to_owned())?,
        )
        .ok_or_else(|| "ordered utf8 plan unavailable".to_owned())?;
        let InnerPositionPlan::ContiguousRanges {
            left_start,
            right_start,
            len,
        } = plan
        else {
            return Err("expected contiguous range plan".to_owned());
        };

        let merged = build_single_key_inner_contiguous_no_overlap_output(
            &left,
            &right,
            &["id"],
            &["id"],
            PositionSelection::ContiguousRange {
                start: left_start,
                len,
            },
            PositionSelection::ContiguousRange {
                start: right_start,
                len,
            },
        )
        .ok_or_else(|| "no-overlap contiguous output fast path missed".to_owned())?;

        assert_eq!(merged.column_order, ["id", "lv", "rv"]);
        let id_output = merged
            .columns
            .get("id")
            .ok_or_else(|| "id output missing".to_owned())?;
        let (prefix, certificate, certificate_len) = id_output
            .as_lower_hex_sequence_utf8()
            .ok_or_else(|| "id output lost lower-hex sequence witness".to_owned())?;
        assert_eq!(prefix, b"id_");
        assert_eq!(certificate.start(), 2);
        assert_eq!(certificate.hex_width(), 8);
        assert_eq!(certificate_len, 2);
        assert_eq!(
            id_output.values(),
            &[
                Scalar::Utf8("id_00000002".to_owned()),
                Scalar::Utf8("id_00000003".to_owned())
            ]
        );
        assert_eq!(
            merged
                .columns
                .get("lv")
                .ok_or_else(|| "lv output missing".to_owned())?
                .values(),
            &[Scalar::Int64(12), Scalar::Int64(13)]
        );
        assert_eq!(
            merged
                .columns
                .get("rv")
                .ok_or_else(|| "rv output missing".to_owned())?
                .values(),
            &[Scalar::Int64(100), Scalar::Int64(101)]
        );

        let overlapping_right =
            utf8_key_merge_frame(&["id_00000002", "id_00000003", "id_00000004"], "lv", 100);
        assert!(
            build_single_key_inner_contiguous_no_overlap_output(
                &left,
                &overlapping_right,
                &["id"],
                &["id"],
                PositionSelection::ContiguousRange {
                    start: left_start,
                    len,
                },
                PositionSelection::ContiguousRange {
                    start: right_start,
                    len,
                },
            )
            .is_none(),
            "overlapping non-key columns must keep the suffix/error generic path"
        );
        Ok(())
    }

    #[test]
    fn ordered_unique_utf8_uncertified_fixed_width_still_matches_jbyuc111111() {
        let left = contiguous_utf8_column(&["k00A", "k00B", "k00C", "k00D"]);
        let right = contiguous_utf8_column(&["k00B", "k00D"]);

        assert!(left.as_lower_hex_sequence_utf8_contiguous().is_none());
        assert!(right.as_lower_hex_sequence_utf8_contiguous().is_none());
        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert_eq!(left_positions, vec![1, 3]);
        assert_eq!(right_positions, vec![0, 1]);
    }

    #[test]
    fn ordered_unique_utf8_fixed_width_gap_falls_back_jbyuc11() {
        let left = contiguous_utf8_column(&["k000", "k001", "k003", "k004"]);
        let right = contiguous_utf8_column(&["k001", "k002", "k004"]);

        let (left_positions, right_positions) =
            ordered_unique_utf8_inner_positions(&left, &right).expect("ordered utf8 positions");
        assert_eq!(left_positions, vec![1, 3]);
        assert_eq!(right_positions, vec![0, 2]);
    }

    #[test]
    fn ordered_unique_utf8_rejects_unsorted_or_duplicate_keys_53lat() {
        let unsorted_left = contiguous_utf8_column(&["b", "a", "b"]);
        let duplicate_right = contiguous_utf8_column(&["b", "b", "a"]);
        assert!(ordered_unique_utf8_inner_positions(&unsorted_left, &duplicate_right).is_none());

        let left = utf8_key_merge_frame(&["b", "a", "b"], "lv", 10);
        let right = utf8_key_merge_frame(&["b", "b", "a"], "rv", 20);
        let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();

        assert_eq!(
            merged.columns.get("lv").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(10),
                Scalar::Int64(11),
                Scalar::Int64(12),
                Scalar::Int64(12)
            ]
        );
        assert_eq!(
            merged.columns.get("rv").unwrap().values(),
            &[
                Scalar::Int64(20),
                Scalar::Int64(21),
                Scalar::Int64(22),
                Scalar::Int64(20),
                Scalar::Int64(21)
            ]
        );
    }

    #[test]
    fn merge_inner_int64_fast_paths_match_naive_reference_fuzz_jdupk() {
        // Differential guard: merge_dataframes dispatches int64 single-key inner
        // merges to ordered/identity/dense fast paths. Each MUST equal a naive
        // left-major nested-loop join for arbitrary int64 keys (sorted/unsorted,
        // unique/duplicate, overlapping/disjoint, negative). This is the
        // isomorphism proof those perf paths owe; it caught the identity-path
        // row-loss bug. (br-frankenpandas-rw0r5)
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 33
        };
        for _ in 0..400 {
            let nl = (next() % 6 + 1) as usize;
            let nr = (next() % 6 + 1) as usize;
            // small key range forces collisions; offset gives negatives too
            let lk: Vec<i64> = (0..nl).map(|_| (next() % 5) as i64 - 2).collect();
            let rk: Vec<i64> = (0..nr).map(|_| (next() % 5) as i64 - 2).collect();

            let left = DataFrame::from_dict(
                &["id", "a"],
                vec![
                    ("id", lk.iter().map(|&k| Scalar::Int64(k)).collect()),
                    (
                        "a",
                        (0..nl).map(|i| Scalar::Int64(i as i64 + 1000)).collect(),
                    ),
                ],
            )
            .unwrap();
            let right = DataFrame::from_dict(
                &["id", "b"],
                vec![
                    ("id", rk.iter().map(|&k| Scalar::Int64(k)).collect()),
                    (
                        "b",
                        (0..nr).map(|j| Scalar::Int64(j as i64 + 2000)).collect(),
                    ),
                ],
            )
            .unwrap();

            let merged = merge_dataframes(&left, &right, "id", JoinType::Inner).unwrap();

            // Naive reference: pandas inner merge is left-major, right-minor,
            // with pandas 2.2.3 `_get_join_indexers` equal-left-len permutation (ml0az).
            let mut exp_left_pos = Vec::new();
            let mut exp_right_pos = Vec::new();
            for (i, &left_value) in lk.iter().enumerate() {
                for (j, &right_value) in rk.iter().enumerate() {
                    if left_value == right_value {
                        exp_left_pos.push(i);
                        exp_right_pos.push(j);
                    }
                }
            }
            super::permute_inner_merge_equal_left_len_positions(
                &[left.column("id").unwrap()],
                &mut exp_left_pos,
                &mut exp_right_pos,
            );
            let exp_a: Vec<Scalar> = exp_left_pos
                .iter()
                .map(|&i| Scalar::Int64(i as i64 + 1000))
                .collect();
            let exp_b: Vec<Scalar> = exp_right_pos
                .iter()
                .map(|&j| Scalar::Int64(j as i64 + 2000))
                .collect();
            assert_eq!(
                merged.columns.get("a").unwrap().values(),
                exp_a.as_slice(),
                "left payload mismatch for lk={lk:?} rk={rk:?}"
            );
            assert_eq!(
                merged.columns.get("b").unwrap().values(),
                exp_b.as_slice(),
                "right payload mismatch for lk={lk:?} rk={rk:?}"
            );

            // Cardinality guard for left/right/outer (dtype/order independent —
            // catches the row-loss class regardless of int->float promotion).
            let inner_pairs = exp_a.len();
            let left_only = lk.iter().filter(|&key| !rk.contains(key)).count();
            let right_only = rk.iter().filter(|&key| !lk.contains(key)).count();
            for (how, expected_rows) in [
                (JoinType::Left, inner_pairs + left_only),
                (JoinType::Right, inner_pairs + right_only),
                (JoinType::Outer, inner_pairs + left_only + right_only),
            ] {
                let m = merge_dataframes(&left, &right, "id", how).unwrap();
                assert_eq!(
                    m.columns.get("id").unwrap().len(),
                    expected_rows,
                    "{how:?} cardinality mismatch for lk={lk:?} rk={rk:?}"
                );
            }
        }
    }

    #[test]
    fn merge_null_nan_keys_metamorphic_unmatched_rows_do_not_disturb_inner_tn6qb8()
    -> Result<(), JoinError> {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(2.0),
                    ],
                ),
                (
                    "left_v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(20),
                        Scalar::Int64(21),
                        Scalar::Int64(30),
                    ],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(2.0),
                        Scalar::Float64(f64::NAN),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(201)],
                ),
            ],
        )?;

        let baseline = merge_dataframes(&left, &right, "id", JoinType::Inner)?;

        let left_with_unmatched = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(2.0),
                        Scalar::Float64(99.0),
                    ],
                ),
                (
                    "left_v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(20),
                        Scalar::Int64(21),
                        Scalar::Int64(30),
                        Scalar::Int64(990),
                    ],
                ),
            ],
        )?;
        let right_with_unmatched = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(2.0),
                        Scalar::Float64(f64::NAN),
                        Scalar::Float64(100.0),
                    ],
                ),
                (
                    "right_v",
                    vec![
                        Scalar::Int64(200),
                        Scalar::Int64(300),
                        Scalar::Int64(201),
                        Scalar::Int64(1000),
                    ],
                ),
            ],
        )?;

        // When left_len == output_len (5 == 5), pandas 2.2.3 `_get_join_indexers`
        // applies the ml0az permutation while preserving the exact matched multiset.
        let equal_len_transformed = merge_dataframes(
            &left_with_unmatched,
            &right_with_unmatched,
            "id",
            JoinType::Inner,
        )?;
        assert_eq!(
            merged_values(&equal_len_transformed, "left_v")?,
            &[
                Scalar::Int64(30),
                Scalar::Int64(21),
                Scalar::Int64(21),
                Scalar::Int64(20),
                Scalar::Int64(20),
            ]
        );
        assert_eq!(
            merged_values(&equal_len_transformed, "right_v")?,
            &[
                Scalar::Int64(300),
                Scalar::Int64(200),
                Scalar::Int64(201),
                Scalar::Int64(200),
                Scalar::Int64(201),
            ]
        );

        // Adding two unmatched left rows keeps left_len != output_len (6 != 5),
        // so unmatched rows leave the exact inner merge row order invariant.
        let left_with_two_unmatched = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(2.0),
                        Scalar::Float64(99.0),
                        Scalar::Float64(101.0),
                    ],
                ),
                (
                    "left_v",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(20),
                        Scalar::Int64(21),
                        Scalar::Int64(30),
                        Scalar::Int64(990),
                        Scalar::Int64(1010),
                    ],
                ),
            ],
        )?;
        let transformed = merge_dataframes(
            &left_with_two_unmatched,
            &right_with_unmatched,
            "id",
            JoinType::Inner,
        )?;

        assert_eq!(
            merged_values(&baseline, "left_v")?,
            merged_values(&transformed, "left_v")?
        );
        assert_eq!(
            merged_values(&baseline, "right_v")?,
            merged_values(&transformed, "right_v")?
        );
        assert_eq!(
            merged_values(&baseline, "left_v")?,
            &[
                Scalar::Int64(20),
                Scalar::Int64(20),
                Scalar::Int64(21),
                Scalar::Int64(21),
                Scalar::Int64(30),
            ]
        );
        assert_eq!(
            merged_values(&baseline, "right_v")?,
            &[
                Scalar::Int64(200),
                Scalar::Int64(201),
                Scalar::Int64(200),
                Scalar::Int64(201),
                Scalar::Int64(300),
            ]
        );

        Ok(())
    }

    #[test]
    fn merge_mixed_dtype_missing_keys_metamorphic_outer_both_equals_inner_tn6qb8()
    -> Result<(), JoinError> {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Int64(3),
                    ],
                ),
                (
                    "left_v",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                        Scalar::Float64(40.0),
                    ],
                ),
            ],
        )?;
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Float64(2.5),
                        Scalar::Null(NullKind::Null),
                        Scalar::Float64(3.0),
                    ],
                ),
                (
                    "right_v",
                    vec![
                        Scalar::Float64(100.0),
                        Scalar::Float64(250.0),
                        Scalar::Float64(300.0),
                        Scalar::Float64(400.0),
                    ],
                ),
            ],
        )?;
        let options = MergeExecutionOptions {
            indicator_name: Some("_merge".to_owned()),
            sort: true,
            ..MergeExecutionOptions::default()
        };

        let inner = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            options.clone(),
        )?;
        let outer = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            options,
        )?;

        assert_eq!(
            merged_values(&inner, "left_v")?,
            merged_values_where_indicator(&outer, "left_v", "_merge", "both")?
        );
        assert_eq!(
            merged_values(&inner, "right_v")?,
            merged_values_where_indicator(&outer, "right_v", "_merge", "both")?
        );
        assert_eq!(
            merged_values(&inner, "left_v")?,
            &[
                Scalar::Float64(10.0),
                Scalar::Float64(40.0),
                Scalar::Float64(30.0)
            ]
        );
        assert_eq!(
            merged_values(&inner, "right_v")?,
            &[
                Scalar::Float64(100.0),
                Scalar::Float64(400.0),
                Scalar::Float64(300.0)
            ]
        );
        assert_eq!(
            merged_values(&outer, "_merge")?,
            &[
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("left_only".to_owned()),
                Scalar::Utf8("right_only".to_owned()),
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("both".to_owned()),
            ]
        );

        Ok(())
    }

    #[test]
    fn merge_cross_cartesian_product() {
        let left = make_left_df();
        let right = make_right_df();

        let merged = merge_dataframes(&left, &right, "unused_key", JoinType::Cross).unwrap();

        assert_eq!(merged.columns.get("id_x").unwrap().len(), 9);
        assert_eq!(
            &merged.columns.get("id_x").unwrap().values()[0..3],
            &[Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(1)]
        );
        assert_eq!(
            &merged.columns.get("id_y").unwrap().values()[0..3],
            &[Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)]
        );
        assert_eq!(
            &merged.columns.get("val_a").unwrap().values()[0..3],
            &[Scalar::Int64(10), Scalar::Int64(10), Scalar::Int64(10)]
        );
        assert_eq!(
            &merged.columns.get("val_b").unwrap().values()[0..3],
            &[Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(400)]
        );
    }

    #[test]
    fn merge_cross_does_not_require_on_column() {
        let left = make_left_df();
        let right = make_right_df();

        let merged =
            merge_dataframes(&left, &right, "definitely_missing", JoinType::Cross).unwrap();
        assert_eq!(merged.columns.get("id_x").unwrap().len(), 9);
    }

    #[test]
    fn merge_cross_with_empty_side_yields_empty_rows() {
        let left = DataFrame::from_dict(
            &["l"],
            vec![("l", vec![Scalar::Int64(1), Scalar::Int64(2)])],
        )
        .unwrap();
        let right = DataFrame::from_dict(&["r"], vec![("r", vec![])]).unwrap();

        let merged = merge_dataframes(&left, &right, "ignored", JoinType::Cross).unwrap();
        assert_eq!(merged.index.labels().len(), 0);
        assert!(merged.columns.get("l").unwrap().values().is_empty());
        assert!(merged.columns.get("r").unwrap().values().is_empty());
    }

    /// A cross merge keeps each side's own column order, as pandas (the
    /// columns came back sorted by name; buwrx).
    #[test]
    fn merge_cross_keeps_each_sides_column_order_buwrx() {
        let ints = |values: [i64; 2]| values.map(Scalar::Int64).to_vec();
        let left = DataFrame::from_dict(
            &["z", "k", "a"],
            vec![
                ("z", ints([1, 2])),
                ("k", ints([3, 4])),
                ("a", ints([5, 6])),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k", "w", "b"],
            vec![
                ("k", ints([7, 8])),
                ("w", ints([9, 10])),
                ("b", ints([11, 12])),
            ],
        )
        .unwrap();
        let merged = merge_dataframes(&left, &right, "ignored", JoinType::Cross).unwrap();
        assert_eq!(merged.column_order, ["z", "k_x", "a", "k_y", "w", "b"]);
        assert_eq!(
            merged.columns.get("w").unwrap().values(),
            [9, 10, 9, 10].map(Scalar::Int64)
        );
        // NEGATIVE: the rows are still left-major.
        assert_eq!(
            merged.columns.get("z").unwrap().values(),
            [1, 1, 2, 2].map(Scalar::Int64)
        );
    }

    #[test]
    fn text_and_int_keys_join_as_codes_in_row_order_j4657() {
        // A (text, int) merge key's text joins as int64 codes over both
        // sides' strings: an inner / left merge pairs each left row with its
        // equal right rows in their order (a left row without one kept by
        // the left join), as a loop over the rows pairs them; a contiguous
        // and a Scalar text column alike. NEGATIVE: "a" never meets "A" or
        // "a " (codes per byte string), a right-only string matches nothing,
        // the right's first string ("q") is not the left's first code's, an
        // outer merge sorts by the strings (codes would put "b" first), and
        // a missing text key still joins its missing peer (the generic path).
        // No inner merge here is as long as the left frame, where pandas 2.2
        // reorders the rows (br-frankenpandas-ml0az; br-frankenpandas-j4657).
        let left_text = ["b", "a", "A", "a", "c", "b", "a "];
        let left_int = [1_i64, 2, 2, 2, 7, 1, 2];
        let right_text = ["q", "a", "b", "a", "b", "A", "c", "c", "b"];
        let right_int = [5_i64, 2, 1, 2, 3, 9, 7, 7, 1];
        let frame = |text: Column, ints: &[i64], value: &str, base: i64| {
            let rows = ints.len();
            let mut columns = ColumnStore::new();
            columns.insert("t".to_owned(), text);
            columns.insert("i".to_owned(), Column::from_i64_values(ints.to_vec()));
            columns.insert(
                value.to_owned(),
                Column::from_i64_values((0..rows as i64).map(|row| base + row).collect()),
            );
            DataFrame::new_with_column_order(
                Index::new((0..rows as i64).map(IndexLabel::Int64).collect()),
                columns,
                vec!["t".to_owned(), "i".to_owned(), value.to_owned()],
            )
            .unwrap()
        };
        let scalar_text = |values: &[&str]| {
            Column::from_values(
                values
                    .iter()
                    .map(|value| Scalar::Utf8((*value).to_owned()))
                    .collect(),
            )
            .unwrap()
        };
        for contiguous in [true, false] {
            let text = |values: &[&str]| {
                if contiguous {
                    contiguous_utf8_column(values)
                } else {
                    scalar_text(values)
                }
            };
            let left = frame(text(&left_text), &left_int, "lv", 100);
            let right = frame(text(&right_text), &right_int, "rv", 200);
            for join_type in [JoinType::Inner, JoinType::Left] {
                let mut want: Vec<(Scalar, Scalar)> = Vec::new();
                for (l, key) in left_text.iter().zip(&left_int).enumerate() {
                    let matches: Vec<usize> = right_text
                        .iter()
                        .zip(&right_int)
                        .enumerate()
                        .filter(|(_, right_key)| *right_key == key)
                        .map(|(r, _)| r)
                        .collect();
                    for &r in &matches {
                        want.push((Scalar::Int64(100 + l as i64), Scalar::Int64(200 + r as i64)));
                    }
                    if matches.is_empty() && matches!(join_type, JoinType::Left) {
                        want.push((Scalar::Int64(100 + l as i64), Scalar::Null(NullKind::NaN)));
                    }
                }
                let merged = merge_dataframes_on(&left, &right, &["t", "i"], join_type).unwrap();
                let got: Vec<(Scalar, Scalar)> = merged
                    .columns
                    .get("lv")
                    .unwrap()
                    .values()
                    .iter()
                    .cloned()
                    .zip(merged.columns.get("rv").unwrap().values().iter().cloned())
                    .collect();
                assert_eq!(got.len(), want.len(), "{contiguous} {join_type:?}");
                for ((got_l, got_r), (want_l, want_r)) in got.iter().zip(&want) {
                    assert_eq!(got_l, want_l, "{contiguous} {join_type:?}");
                    assert_eq!(got_r.is_missing(), want_r.is_missing());
                    if !want_r.is_missing() {
                        assert_eq!(got_r.to_f64().ok(), want_r.to_f64().ok());
                    }
                }
                // The key columns are the strings, not their codes.
                let keys: Vec<Scalar> = want
                    .iter()
                    .map(|(l, _)| match l {
                        Scalar::Int64(row) => {
                            Scalar::Utf8(left_text[(*row - 100) as usize].to_owned())
                        }
                        _ => unreachable!(),
                    })
                    .collect();
                assert_eq!(merged.columns.get("t").unwrap().values(), keys.as_slice());
            }
            // Inner pairs: b/1's two left rows with right rows 2 and 8, a/2's
            // two with rows 1 and 3, c/7 with rows 6 and 7; A/2 none (right A
            // is 9), "a " none.
            let inner = merge_dataframes_on(&left, &right, &["t", "i"], JoinType::Inner).unwrap();
            assert_eq!(inner.columns.get("lv").unwrap().len(), 10);
            let outer = merge_dataframes_on(&left, &right, &["t", "i"], JoinType::Outer).unwrap();
            let outer_keys: Vec<String> = outer
                .columns
                .get("t")
                .unwrap()
                .values()
                .iter()
                .map(|value| match value {
                    Scalar::Utf8(text) => text.clone(),
                    other => format!("{other:?}"),
                })
                .collect();
            let mut sorted = outer_keys.clone();
            sorted.sort();
            assert_eq!(outer_keys, sorted, "{contiguous}");
        }
        // A missing text key meets its missing peer through the generic path.
        let left = frame(
            Column::from_values(vec![
                Scalar::Utf8("a".to_owned()),
                Scalar::Null(NullKind::Null),
            ])
            .unwrap(),
            &[1, 1],
            "lv",
            100,
        );
        let right = frame(
            Column::from_values(vec![
                Scalar::Null(NullKind::Null),
                Scalar::Utf8("a".to_owned()),
            ])
            .unwrap(),
            &[1, 1],
            "rv",
            200,
        );
        let merged = merge_dataframes_on(&left, &right, &["t", "i"], JoinType::Inner).unwrap();
        assert_eq!(
            merged.columns.get("lv").unwrap().values(),
            &[Scalar::Int64(100), Scalar::Int64(101)]
        );
        assert_eq!(
            merged.columns.get("rv").unwrap().values(),
            &[Scalar::Int64(201), Scalar::Int64(200)]
        );
    }

    #[test]
    fn merge_composite_inner_multiplies_cardinality_for_duplicates() {
        let left = DataFrame::from_dict(
            &["k1", "k2", "left_v"],
            vec![
                (
                    "k1",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(1)],
                ),
                (
                    "k2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                    ],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k1", "k2", "right_v"],
            vec![
                (
                    "k1",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(1)],
                ),
                (
                    "k2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("c".to_owned()),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)],
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on(&left, &right, &["k1", "k2"], JoinType::Inner).unwrap();
        assert_eq!(merged.columns.get("k1").unwrap().len(), 4);
        assert_eq!(
            merged.columns.get("k1").unwrap().values(),
            &[
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(1)
            ]
        );
        assert_eq!(
            merged.columns.get("k2").unwrap().values(),
            &[
                Scalar::Utf8("a".to_owned()),
                Scalar::Utf8("a".to_owned()),
                Scalar::Utf8("a".to_owned()),
                Scalar::Utf8("a".to_owned())
            ]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(10),
                Scalar::Int64(20),
                Scalar::Int64(20)
            ]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[
                Scalar::Int64(100),
                Scalar::Int64(200),
                Scalar::Int64(100),
                Scalar::Int64(200)
            ]
        );
    }

    #[test]
    fn merge_composite_outer_sorts_join_keys_lexicographically() {
        let left = DataFrame::from_dict(
            &["k1", "k2", "left_v"],
            vec![
                ("k1", vec![Scalar::Int64(2), Scalar::Int64(1)]),
                (
                    "k2",
                    vec![Scalar::Utf8("y".to_owned()), Scalar::Utf8("x".to_owned())],
                ),
                ("left_v", vec![Scalar::Int64(20), Scalar::Int64(10)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k1", "k2", "right_v"],
            vec![
                ("k1", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                (
                    "k2",
                    vec![Scalar::Utf8("y".to_owned()), Scalar::Utf8("z".to_owned())],
                ),
                ("right_v", vec![Scalar::Int64(200), Scalar::Int64(300)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on(&left, &right, &["k1", "k2"], JoinType::Outer).unwrap();
        assert_eq!(
            merged.columns.get("k1").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)]
        );
        assert_eq!(
            merged.columns.get("k2").unwrap().values(),
            &[
                Scalar::Utf8("x".to_owned()),
                Scalar::Utf8("y".to_owned()),
                Scalar::Utf8("z".to_owned())
            ]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[
                Scalar::Float64(10.0),
                Scalar::Float64(20.0),
                Scalar::Null(NullKind::NaN)
            ]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(200.0),
                Scalar::Float64(300.0)
            ]
        );
    }

    #[test]
    fn merge_composite_outer_contiguous_utf8_key_coalesce_matches_scalar_route_blackthrush() {
        let contiguous_frame =
            |k1: &[&str], k2: &[&str], value_name: &str, values: &[i64]| -> DataFrame {
                let index = Index::new(
                    (0..k1.len())
                        .map(|row| IndexLabel::Int64(row as i64))
                        .collect(),
                );
                let mut columns = ColumnStore::new();
                columns.insert("k1".to_owned(), contiguous_utf8_column(k1));
                columns.insert("k2".to_owned(), contiguous_utf8_column(k2));
                columns.insert(
                    value_name.to_owned(),
                    Column::from_i64_values(values.to_vec()),
                );
                DataFrame::new_with_column_order(
                    index,
                    columns,
                    vec!["k1".to_owned(), "k2".to_owned(), value_name.to_owned()],
                )
                .expect("contiguous frame")
            };
        let scalar_frame =
            |k1: &[&str], k2: &[&str], value_name: &str, values: &[i64]| -> DataFrame {
                DataFrame::from_dict(
                    &["k1", "k2", value_name],
                    vec![
                        (
                            "k1",
                            k1.iter()
                                .map(|value| Scalar::Utf8((*value).to_owned()))
                                .collect(),
                        ),
                        (
                            "k2",
                            k2.iter()
                                .map(|value| Scalar::Utf8((*value).to_owned()))
                                .collect(),
                        ),
                        (
                            value_name,
                            values.iter().copied().map(Scalar::Int64).collect(),
                        ),
                    ],
                )
                .expect("scalar frame")
            };

        let left_fast =
            contiguous_frame(&["b", "a", "c"], &["y", "x", "z"], "left_v", &[20, 10, 30]);
        let right_fast = contiguous_frame(&["b", "d"], &["y", "w"], "right_v", &[200, 400]);
        let left_scalar = scalar_frame(&["b", "a", "c"], &["y", "x", "z"], "left_v", &[20, 10, 30]);
        let right_scalar = scalar_frame(&["b", "d"], &["y", "w"], "right_v", &[200, 400]);

        let fast =
            merge_dataframes_on(&left_fast, &right_fast, &["k1", "k2"], JoinType::Outer).unwrap();
        let scalar =
            merge_dataframes_on(&left_scalar, &right_scalar, &["k1", "k2"], JoinType::Outer)
                .unwrap();

        for name in ["k1", "k2", "left_v", "right_v"] {
            assert_eq!(
                fast.columns.get(name).unwrap().values(),
                scalar.columns.get(name).unwrap().values(),
                "column {name}"
            );
        }
        assert!(
            fast.columns
                .get("k1")
                .unwrap()
                .as_utf8_contiguous()
                .is_some()
        );
        assert!(
            fast.columns
                .get("k2")
                .unwrap()
                .as_utf8_contiguous()
                .is_some()
        );
    }

    #[test]
    fn merge_composite_inner_matches_missing_key_components() {
        let left = DataFrame::from_dict(
            &["k1", "k2", "left_v"],
            vec![
                ("k1", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                (
                    "k2",
                    vec![Scalar::Null(NullKind::Null), Scalar::Utf8("a".to_owned())],
                ),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k1", "k2", "right_v"],
            vec![
                (
                    "k1",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "k2",
                    vec![
                        Scalar::Null(NullKind::Null),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Null(NullKind::Null),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)],
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on(&left, &right, &["k1", "k2"], JoinType::Inner).unwrap();
        assert_eq!(
            merged.columns.get("k1").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(1)]
        );
        assert_eq!(
            merged.columns.get("k2").unwrap().values(),
            &[Scalar::Null(NullKind::Null), Scalar::Utf8("a".to_owned())]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[Scalar::Int64(10), Scalar::Int64(20)]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[Scalar::Int64(100), Scalar::Int64(200)]
        );
    }

    #[test]
    fn merge_composite_outer_keeps_right_only_rows_with_missing_keys() {
        let left = DataFrame::from_dict(
            &["k1", "k2", "left_v"],
            vec![
                ("k1", vec![Scalar::Int64(1)]),
                ("k2", vec![Scalar::Null(NullKind::Null)]),
                ("left_v", vec![Scalar::Int64(10)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k1", "k2", "right_v"],
            vec![
                ("k1", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                (
                    "k2",
                    vec![Scalar::Null(NullKind::Null), Scalar::Null(NullKind::Null)],
                ),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on(&left, &right, &["k1", "k2"], JoinType::Outer).unwrap();
        assert_eq!(
            merged.columns.get("k1").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(2)]
        );
        assert_eq!(
            merged.columns.get("k2").unwrap().values(),
            &[Scalar::Null(NullKind::Null), Scalar::Null(NullKind::Null)]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[Scalar::Float64(10.0), Scalar::Null(NullKind::NaN)]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[Scalar::Int64(100), Scalar::Int64(200)]
        );
    }

    #[test]
    fn merge_composite_missing_key_column_errors() {
        let left = DataFrame::from_dict(
            &["k1", "k2", "left_v"],
            vec![
                ("k1", vec![Scalar::Int64(1)]),
                ("k2", vec![Scalar::Utf8("x".to_owned())]),
                ("left_v", vec![Scalar::Int64(10)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["k1", "right_v"],
            vec![
                ("k1", vec![Scalar::Int64(1)]),
                ("right_v", vec![Scalar::Int64(100)]),
            ],
        )
        .unwrap();

        let err = merge_dataframes_on(&left, &right, &["k1", "k2"], JoinType::Inner)
            .expect_err("should fail");
        assert!(format!("{err}").contains("right DataFrame missing key column 'k2'"));
    }

    #[test]
    fn merge_composite_key_alias_inner_keeps_both_key_sets() {
        let left = DataFrame::from_dict(
            &["lk1", "lk2", "left_v"],
            vec![
                (
                    "lk1",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "lk2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                        Scalar::Utf8("c".to_owned()),
                    ],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["rk1", "rk2", "right_v"],
            vec![
                (
                    "rk1",
                    vec![Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)],
                ),
                (
                    "rk2",
                    vec![
                        Scalar::Utf8("b".to_owned()),
                        Scalar::Utf8("c".to_owned()),
                        Scalar::Utf8("d".to_owned()),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(200), Scalar::Int64(300), Scalar::Int64(400)],
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on_with(
            &left,
            &right,
            &["lk1", "lk2"],
            &["rk1", "rk2"],
            JoinType::Inner,
        )
        .unwrap();
        assert_eq!(
            merged.columns.get("lk1").unwrap().values(),
            &[Scalar::Int64(2), Scalar::Int64(3)]
        );
        assert_eq!(
            merged.columns.get("lk2").unwrap().values(),
            &[Scalar::Utf8("b".to_owned()), Scalar::Utf8("c".to_owned())]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[Scalar::Int64(20), Scalar::Int64(30)]
        );
        assert_eq!(
            merged.columns.get("rk1").unwrap().values(),
            &[Scalar::Int64(2), Scalar::Int64(3)]
        );
        assert_eq!(
            merged.columns.get("rk2").unwrap().values(),
            &[Scalar::Utf8("b".to_owned()), Scalar::Utf8("c".to_owned())]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[Scalar::Int64(200), Scalar::Int64(300)]
        );
    }

    #[test]
    fn merge_composite_key_alias_outer_propagates_missing_per_side() {
        let left = DataFrame::from_dict(
            &["lk1", "lk2", "left_v"],
            vec![
                (
                    "lk1",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "lk2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Null(NullKind::Null),
                        Scalar::Utf8("c".to_owned()),
                    ],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["rk1", "rk2", "right_v"],
            vec![
                (
                    "rk1",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(4)],
                ),
                (
                    "rk2",
                    vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Null(NullKind::Null),
                        Scalar::Utf8("d".to_owned()),
                    ],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(400)],
                ),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on_with(
            &left,
            &right,
            &["lk1", "lk2"],
            &["rk1", "rk2"],
            JoinType::Outer,
        )
        .unwrap();

        assert_eq!(
            merged.columns.get("lk1").unwrap().values(),
            &[
                Scalar::Float64(1.0),
                Scalar::Float64(2.0),
                Scalar::Float64(3.0),
                Scalar::Null(NullKind::NaN)
            ]
        );
        assert_eq!(
            merged.columns.get("rk1").unwrap().values(),
            &[
                Scalar::Float64(1.0),
                Scalar::Float64(2.0),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(4.0)
            ]
        );
        assert_eq!(
            merged.columns.get("left_v").unwrap().values(),
            &[
                Scalar::Float64(10.0),
                Scalar::Float64(20.0),
                Scalar::Float64(30.0),
                Scalar::Null(NullKind::NaN)
            ]
        );
        assert_eq!(
            merged.columns.get("right_v").unwrap().values(),
            &[
                Scalar::Float64(100.0),
                Scalar::Float64(200.0),
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(400.0)
            ]
        );
    }

    #[test]
    fn merge_key_alias_lists_must_have_equal_lengths() {
        let left = make_left_df();
        let right = make_right_df();
        let err = merge_dataframes_on_with(&left, &right, &["id", "id"], &["id"], JoinType::Inner)
            .expect_err("should fail");
        assert!(format!("{err}").contains("equal length"));
    }

    #[test]
    fn merge_indicator_default_name_tracks_row_provenance() {
        let left = make_left_df();
        let right = make_right_df();

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                indicator_name: Some("_merge".to_owned()),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");

        let indicator = merged.columns.get("_merge").expect("indicator");
        assert_eq!(
            indicator.values(),
            &[
                Scalar::Utf8("left_only".to_owned()),
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("right_only".to_owned())
            ]
        );
        // pandas 2.2.3: _merge is a category over the fixed [left_only,
        // right_only, both] (br-frankenpandas-hrxn9), not an object column.
        assert_eq!(indicator.dtype(), fp_types::DType::Categorical);
        assert_eq!(
            indicator.categorical().map(|meta| meta.categories.clone()),
            Some(
                ["left_only", "right_only", "both"]
                    .map(|c| Scalar::Utf8(c.to_owned()))
                    .to_vec()
            )
        );
    }

    #[test]
    fn merge_indicator_custom_name_preserves_suffix_behavior() {
        let left = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("val", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .unwrap();
        let right = DataFrame::from_dict(
            &["id", "val"],
            vec![
                ("id", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                ("val", vec![Scalar::Int64(200), Scalar::Int64(300)]),
            ],
        )
        .unwrap();

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Outer,
            MergeExecutionOptions {
                indicator_name: Some("origin".to_owned()),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("merge");

        assert!(merged.columns.contains_key("val_x"));
        assert!(merged.columns.contains_key("val_y"));
        assert_eq!(
            merged.columns.get("origin").expect("indicator").values(),
            &[
                Scalar::Utf8("left_only".to_owned()),
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("right_only".to_owned())
            ]
        );
    }

    #[test]
    fn merge_indicator_rejects_conflicting_column_name() {
        let left = make_left_df();
        let right = make_right_df();

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                indicator_name: Some("id".to_owned()),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("expected indicator name conflict");
        assert!(format!("{err}").contains("conflicts with an existing column"));
    }

    #[test]
    fn merge_cross_indicator_marks_all_rows_both() {
        // Restored after br-frankenpandas-glsam revert: pandas 2.2.3
        // supports `how='cross', indicator=...` and emits "both" for every
        // cross-product row (verified against FP-P2D-039 fixture provenance
        // pandas_version=2.2.3). The Explore-agent claim that pandas raises
        // was incorrect; this test locks in the actual pandas behavior.
        let left = DataFrame::from_dict(
            &["l"],
            vec![("l", vec![Scalar::Int64(1), Scalar::Int64(2)])],
        )
        .unwrap();
        let right = DataFrame::from_dict(&["r"], vec![("r", vec![Scalar::Int64(9)])]).unwrap();

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["ignored"],
            &["ignored"],
            JoinType::Cross,
            MergeExecutionOptions {
                indicator_name: Some("_merge".to_owned()),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("cross merge");
        assert_eq!(
            merged.columns.get("_merge").expect("indicator").values(),
            &[
                Scalar::Utf8("both".to_owned()),
                Scalar::Utf8("both".to_owned())
            ]
        );
    }

    #[test]
    fn merge_cross_validate_mode_contract_ohb5f() {
        let left = DataFrame::from_dict(
            &["l"],
            vec![("l", vec![Scalar::Int64(1), Scalar::Int64(2)])],
        )
        .expect("left");
        let right = DataFrame::from_dict(
            &["r"],
            vec![("r", vec![Scalar::Int64(10), Scalar::Int64(20)])],
        )
        .expect("right");

        let many_to_many = merge_dataframes_on_with_options(
            &left,
            &right,
            &["missing_left_key"],
            &["missing_right_key"],
            JoinType::Cross,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("cross merge validate=many_to_many");
        assert_eq!(many_to_many.index.len(), 4);

        for validate_mode in [
            MergeValidateMode::OneToOne,
            MergeValidateMode::OneToMany,
            MergeValidateMode::ManyToOne,
        ] {
            let err = merge_dataframes_on_with_options(
                &left,
                &right,
                &["missing_left_key"],
                &["missing_right_key"],
                JoinType::Cross,
                MergeExecutionOptions {
                    validate_mode: Some(validate_mode),
                    ..MergeExecutionOptions::default()
                },
            )
            .expect_err("enforcing validate modes are not meaningful for cross joins");
            let message = format!("{err}");
            assert!(message.contains(validate_mode.as_str()));
            assert!(message.contains("not supported for cross join"));
        }
    }

    #[test]
    fn merge_validate_one_to_one_rejects_duplicate_left_keys() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right frame");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("one_to_one must reject duplicate left keys");
        assert!(format!("{err}").contains("left keys are not unique"));
    }

    #[test]
    fn repeated_non_key_columns_keep_their_own_data_through_merge_i17d4() {
        // pandas 2.2.3: merging a frame whose columns are ['a', 'a', 'k'] on
        // 'k' keeps both 'a' columns, each its own data (the first was read
        // for both); when the other side has an 'a' too, each copy takes its
        // side's suffix (a_x, a_x beside a_y).
        let f = Scalar::Float64;
        let column = |values: [f64; 2]| {
            Column::new(DType::Float64, values.iter().map(|v| f(*v)).collect()).expect("column")
        };
        let left = DataFrame::new_with_column_order(
            Index::new(vec![0_i64.into(), 1_i64.into()]),
            ColumnStore::from_pairs(vec![
                ("a".to_owned(), column([1.0, 4.0])),
                ("a".to_owned(), column([5.75, 2.25])),
                ("k".to_owned(), column([1.0, 2.0])),
            ]),
            vec!["a".to_owned(), "a".to_owned(), "k".to_owned()],
        )
        .expect("left frame");
        let right = |other: &str| {
            DataFrame::from_dict(
                &["k", other],
                vec![("k", vec![f(1.0), f(2.0)]), (other, vec![f(5.0), f(6.0)])],
            )
            .expect("right frame")
        };
        let merge = |right: &DataFrame| {
            merge_dataframes_on_with_options(
                &left,
                right,
                &["k"],
                &["k"],
                JoinType::Inner,
                MergeExecutionOptions::default(),
            )
            .expect("merge")
        };
        let merged = merge(&right("z"));
        assert_eq!(merged.column_order, vec!["a", "a", "k", "z"]);
        let second_a = merged.columns.get_all("a").nth(1).expect("second a");
        assert_eq!(second_a.values(), &[f(5.75), f(2.25)]);

        let suffixed = merge(&right("a"));
        assert_eq!(suffixed.column_order, vec!["a_x", "a_x", "k", "a_y"]);
        let second_x = suffixed.columns.get_all("a_x").nth(1).expect("second a_x");
        assert_eq!(second_x.values(), &[f(5.75), f(2.25)]);
        let right_a = suffixed.columns.get("a_y").expect("a_y");
        assert_eq!(right_a.values(), &[f(5.0), f(6.0)]);

        // NEGATIVE: unique keys merge under their own names, unsuffixed.
        let plain = merge_dataframes_on_with_options(
            &right("q"),
            &right("z"),
            &["k"],
            &["k"],
            JoinType::Inner,
            MergeExecutionOptions::default(),
        )
        .expect("plain merge");
        assert_eq!(plain.column_order, vec!["k", "q", "z"]);
    }

    #[test]
    fn merge_validate_one_to_one_names_both_sides_when_both_duplicate_z6jxh() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right frame");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("one_to_one must reject keys repeated on both sides");
        // pandas 2.2.3: 'Merge keys are not unique in either left or right
        // dataset' - both sides named, not the left first (z6jxh).
        assert!(format!("{err}").contains("left and right keys are not unique"));

        // The composite-key path (text keys) answers alike; NEGATIVE: with
        // only the right side repeating, only the right is named.
        let text_keys = |values: [&str; 2]| {
            DataFrame::from_dict(
                &["id"],
                vec![(
                    "id",
                    values.iter().map(|v| Scalar::Utf8((*v).into())).collect(),
                )],
            )
            .expect("text-keyed frame")
        };
        let validate = |left: &DataFrame, right: &DataFrame| {
            merge_dataframes_on_with_options(
                left,
                right,
                &["id"],
                &["id"],
                JoinType::Inner,
                MergeExecutionOptions {
                    validate_mode: Some(MergeValidateMode::OneToOne),
                    ..MergeExecutionOptions::default()
                },
            )
            .expect_err("one_to_one must reject a repeated key")
            .to_string()
        };
        let both = validate(&text_keys(["a", "a"]), &text_keys(["a", "a"]));
        assert!(
            both.contains("left and right keys are not unique"),
            "{both}"
        );
        let right_only = validate(&text_keys(["a", "b"]), &text_keys(["a", "a"]));
        assert!(
            right_only.contains(": right keys are not unique"),
            "{right_only}"
        );
    }

    #[test]
    fn merge_validate_one_to_many_allows_duplicate_right_keys() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "right_v",
                    vec![Scalar::Int64(100), Scalar::Int64(101), Scalar::Int64(200)],
                ),
            ],
        )
        .expect("right frame");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("one_to_many should allow duplicate right keys");
        assert_eq!(merged.columns.get("id").expect("id").values().len(), 3);
    }

    #[test]
    fn merge_validate_one_to_many_rejects_duplicate_left_keys_9hsb3() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right frame");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("one_to_many must reject duplicate left keys");
        assert!(format!("{err}").contains("left keys are not unique"));
    }

    #[test]
    fn merge_validate_many_to_one_rejects_duplicate_right_keys() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(101)]),
            ],
        )
        .expect("right frame");

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .expect_err("many_to_one must reject duplicate right keys");
        assert!(format!("{err}").contains("right keys are not unique"));
    }

    #[test]
    fn merge_validate_many_to_one_allows_duplicate_left_keys_9hsb3() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                (
                    "id",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "left_v",
                    vec![Scalar::Int64(10), Scalar::Int64(11), Scalar::Int64(20)],
                ),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right frame");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToOne),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("many_to_one should allow duplicate left keys");
        assert_eq!(merged.columns.get("id").expect("id").values().len(), 3);
    }

    #[test]
    fn merge_validate_many_to_many_allows_duplicates_on_both_sides() {
        let left = DataFrame::from_dict(
            &["id", "left_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("left_v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .expect("left frame");
        let right = DataFrame::from_dict(
            &["id", "right_v"],
            vec![
                ("id", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ("right_v", vec![Scalar::Int64(100), Scalar::Int64(200)]),
            ],
        )
        .expect("right frame");

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::ManyToMany),
                ..MergeExecutionOptions::default()
            },
        )
        .expect("many_to_many should allow duplicate keys on both sides");
        assert_eq!(merged.columns.get("id").expect("id").values().len(), 4);
    }

    #[test]
    fn join_series_cross_cartesian_product() {
        let left = Series::from_values(
            "left",
            vec!["a".into(), "b".into()],
            vec![Scalar::Int64(1), Scalar::Int64(2)],
        )
        .unwrap();
        let right = Series::from_values(
            "right",
            vec!["x".into(), "y".into()],
            vec![Scalar::Int64(10), Scalar::Int64(20)],
        )
        .unwrap();

        let out = join_series(&left, &right, JoinType::Cross).unwrap();
        assert_eq!(out.index.labels().len(), 4);
        assert_eq!(
            out.left_values.values(),
            &[
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
                Scalar::Int64(2)
            ]
        );
        assert_eq!(
            out.right_values.values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(20),
                Scalar::Int64(10),
                Scalar::Int64(20)
            ]
        );
    }

    // ── DataFrameMergeExt trait tests ──

    #[test]
    fn dataframe_merge_via_trait() {
        use fp_frame::DataFrame;

        use super::{DataFrameMergeExt, merge_dataframes_on};

        let left = DataFrame::from_series(vec![
            Series::from_values(
                "key",
                vec![0_i64.into(), 1_i64.into()],
                vec![Scalar::Int64(1), Scalar::Int64(2)],
            )
            .unwrap(),
            Series::from_values(
                "val_l",
                vec![0_i64.into(), 1_i64.into()],
                vec![Scalar::Int64(10), Scalar::Int64(20)],
            )
            .unwrap(),
        ])
        .unwrap();

        let right = DataFrame::from_series(vec![
            Series::from_values(
                "key",
                vec![0_i64.into(), 1_i64.into()],
                vec![Scalar::Int64(1), Scalar::Int64(3)],
            )
            .unwrap(),
            Series::from_values(
                "val_r",
                vec![0_i64.into(), 1_i64.into()],
                vec![Scalar::Int64(100), Scalar::Int64(300)],
            )
            .unwrap(),
        ])
        .unwrap();

        // Instance method
        let result = left.merge(&right, &["key"], JoinType::Inner).unwrap();
        assert_eq!(result.index.len(), 1); // only key=1 matches

        // Standalone function should give same result
        let result2 = merge_dataframes_on(&left, &right, &["key"], JoinType::Inner).unwrap();
        assert_eq!(result.index.len(), result2.index.len());
    }

    // ── merge_asof tests ──

    fn compute_asof_matches_datetime64_former_nsslz(
        left: super::Datetime64AsofKey<'_>,
        right: super::Datetime64AsofKey<'_>,
        direction: super::AsofDirection,
        allow_exact_matches: bool,
        tolerance: Option<super::AsofTolerance>,
    ) -> Vec<Option<usize>> {
        let mut right_valid_values = Vec::new();
        let mut right_valid_positions = Vec::new();
        for i in 0..right.data.len() {
            if right.is_valid(i) {
                right_valid_values.push(right.data[i]);
                right_valid_positions.push(i);
            }
        }
        super::compute_asof_matches_datetime64_prepared(
            left,
            &right_valid_values,
            Some(&right_valid_positions),
            direction,
            allow_exact_matches,
            tolerance,
        )
    }

    #[test]
    fn merge_asof_datetime64_borrowed_dense_right_matches_former_nsslz() {
        let dense_left = Column::from_datetime64_values_with_validity(
            vec![-15, -10, -5, 0, 5, 30, 35],
            ValidityMask::all_valid(7),
        );
        let dense_right = Column::from_datetime64_values_with_validity(
            vec![-10, 0, 10, 20, 30],
            ValidityMask::all_valid(5),
        );

        let nat_right = Column::from_datetime64_values_with_validity(
            vec![fp_types::Timestamp::NAT, -10, 0, 20, 30],
            ValidityMask::all_valid(5),
        );
        let nat_left = Column::from_datetime64_values_with_validity(
            vec![fp_types::Timestamp::NAT, -10, -5, 0, 5, 30, 35],
            ValidityMask::all_valid(7),
        );

        for (left, right) in [
            (&dense_left, &dense_right),
            (&dense_left, &nat_right),
            (&nat_left, &dense_right),
        ] {
            let left_key = super::datetime64_key_parts(left).expect("Datetime64 left key");
            let right_key = super::datetime64_key_parts(right).expect("Datetime64 right key");
            for direction in [
                super::AsofDirection::Backward,
                super::AsofDirection::Forward,
                super::AsofDirection::Nearest,
            ] {
                for allow_exact_matches in [false, true] {
                    for tolerance in [None, Some(super::AsofTolerance::Float(7.0))] {
                        assert_eq!(
                            super::compute_asof_matches_datetime64(
                                left_key,
                                right_key,
                                direction,
                                allow_exact_matches,
                                tolerance,
                            ),
                            compute_asof_matches_datetime64_former_nsslz(
                                left_key,
                                right_key,
                                direction,
                                allow_exact_matches,
                                tolerance,
                            ),
                            "direction={direction:?} exact={allow_exact_matches} tolerance={tolerance:?}",
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "foreground release A/B only"]
    fn datetime64_asof_borrowed_dense_right_ab_nsslz() {
        use std::{hint::black_box, time::Instant};

        const ITEMS: usize = 131_072;
        const SAMPLES: usize = 10;

        fn elapsed(run: impl FnOnce() -> Vec<Option<usize>>) -> u128 {
            let started = Instant::now();
            let output = black_box(run());
            black_box(output.len());
            let elapsed = started.elapsed().as_nanos();
            drop(output);
            elapsed
        }

        let left = Column::from_datetime64_values_with_validity(
            (0..ITEMS).map(|i| i as i64 * 4 + 1).collect(),
            ValidityMask::all_valid(ITEMS),
        );
        let right = Column::from_datetime64_values_with_validity(
            (0..ITEMS).map(|i| i as i64 * 4).collect(),
            ValidityMask::all_valid(ITEMS),
        );
        let left_key = super::datetime64_key_parts(&left).expect("Datetime64 left key");
        let right_key = super::datetime64_key_parts(&right).expect("Datetime64 right key");
        let former = || {
            compute_asof_matches_datetime64_former_nsslz(
                left_key,
                right_key,
                super::AsofDirection::Backward,
                true,
                None,
            )
        };
        let candidate = || {
            super::compute_asof_matches_datetime64(
                left_key,
                right_key,
                super::AsofDirection::Backward,
                true,
                None,
            )
        };

        assert_eq!(candidate(), former());
        black_box(former());
        black_box(candidate());

        let mut former_ns = Vec::with_capacity(SAMPLES);
        let mut candidate_ns = Vec::with_capacity(SAMPLES);
        for sample in 0..SAMPLES {
            if sample.is_multiple_of(2) {
                former_ns.push(elapsed(former));
                candidate_ns.push(elapsed(candidate));
            } else {
                candidate_ns.push(elapsed(candidate));
                former_ns.push(elapsed(former));
            }
        }
        former_ns.sort_unstable();
        candidate_ns.sort_unstable();
        let former_p50 = former_ns[SAMPLES / 2];
        let candidate_p50 = candidate_ns[SAMPLES / 2];
        println!(
            "datetime64_asof_borrowed_dense_right_ab items={ITEMS} samples={SAMPLES} former_p50_ns={former_p50} candidate_p50_ns={candidate_p50} speedup={:.6}x",
            former_p50 as f64 / candidate_p50 as f64,
        );
        println!("former_samples_ns={former_ns:?}");
        println!("candidate_samples_ns={candidate_ns:?}");
    }

    #[test]
    fn merge_asof_default_options_keep_exact_matches() {
        let left = fp_frame::DataFrame::from_dict(
            &["t"],
            vec![("t", vec![Scalar::Int64(1), Scalar::Int64(2)])],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["t", "v"],
            vec![
                ("t", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
            ],
        )
        .unwrap();
        for options in [
            super::MergeAsofOptions::default(),
            super::MergeAsofOptions::new(),
        ] {
            let result = super::merge_asof_with_options(
                &left,
                &right,
                "t",
                super::AsofDirection::Backward,
                options,
            )
            .unwrap();
            assert_eq!(result.columns["v"].values(), &[10.into(), 20.into()]);
        }
        let result = super::merge_asof_with_options(
            &left,
            &right,
            "t",
            super::AsofDirection::Backward,
            super::MergeAsofOptions::default().allow_exact_matches(false),
        )
        .unwrap();
        assert!(result.columns["v"].values()[0].is_missing());
        assert_eq!(result.columns["v"].values()[1], Scalar::Float64(10.0));
    }

    #[test]
    fn merge_asof_rejects_missing_ordering_keys_in_every_match_path() {
        let cases = [
            (
                DType::Int64,
                vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
            ),
            (
                DType::Float64,
                vec![
                    Scalar::Float64(1.0),
                    Scalar::Float64(2.0),
                    Scalar::Float64(3.0),
                ],
            ),
            (
                DType::datetime64_naive(),
                vec![
                    Scalar::Datetime64(1),
                    Scalar::Datetime64(2),
                    Scalar::Datetime64(3),
                ],
            ),
            (
                DType::Timedelta64,
                vec![
                    Scalar::Timedelta64(1),
                    Scalar::Timedelta64(2),
                    Scalar::Timedelta64(3),
                ],
            ),
        ];
        for (dtype, values) in cases {
            let frame = |values: Vec<Scalar>| {
                let mut columns = ColumnStore::new();
                columns.insert("t".to_owned(), Column::new(dtype.clone(), values).unwrap());
                columns.insert("g".to_owned(), Column::from_i64_values(vec![1, 1, 1]));
                fp_frame::DataFrame::new_with_column_order(
                    Index::new_known_unique_int64_unit_range(0, 3),
                    columns,
                    vec!["t".to_owned(), "g".to_owned()],
                )
                .unwrap()
            };
            let clean = frame(values.clone());
            let mut missing = values;
            // The null diagnostic takes precedence over an earlier inversion.
            missing.swap(0, 1);
            missing[2] = Scalar::Null(NullKind::NaN);
            let invalid = frame(missing);
            for (side, left, right) in [("left", &invalid, &clean), ("right", &clean, &invalid)] {
                for by in [None, Some(vec!["g".to_owned()])] {
                    for direction in [
                        super::AsofDirection::Backward,
                        super::AsofDirection::Forward,
                        super::AsofDirection::Nearest,
                    ] {
                        let error = super::merge_asof_with_options(
                            left,
                            right,
                            "t",
                            direction,
                            super::MergeAsofOptions {
                                by: by.clone(),
                                ..Default::default()
                            },
                        )
                        .expect_err("missing ordering keys must fail before matching");
                        assert!(matches!(
                            error,
                            super::JoinError::Frame(
                                fp_frame::FrameError::CompatibilityRejected(message)
                            ) if message == format!("Merge keys contain null values on {side} side")
                        ));
                    }
                }
            }
        }
    }

    #[test]
    fn merge_asof_group_keys_use_value_equality() {
        let left = fp_frame::DataFrame::from_dict(
            &["t", "g", "h"],
            vec![
                ("t", vec![2.into(), 4.into(), 6.into(), 8.into()]),
                (
                    "g",
                    vec![
                        Scalar::Float64(-0.0),
                        Scalar::Float64(0.0),
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                    ],
                ),
                ("h", vec![Scalar::Utf8("x".to_owned()); 4]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["u", "g", "h", "v"],
            vec![
                ("u", vec![1.into(), 3.into(), 5.into(), 7.into()]),
                (
                    "g",
                    vec![
                        Scalar::Float64(0.0),
                        Scalar::Float64(-0.0),
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::Null),
                    ],
                ),
                ("h", vec![Scalar::Utf8("x".to_owned()); 4]),
                ("v", vec![10.into(), 30.into(), 50.into(), 70.into()]),
            ],
        )
        .unwrap();
        for by in [vec!["g".to_owned()], vec!["g".to_owned(), "h".to_owned()]] {
            let result = super::merge_asof_on_with_options(
                &left,
                &right,
                "t",
                "u",
                super::AsofDirection::Backward,
                super::MergeAsofOptions::default().by(by),
            )
            .unwrap();
            assert_eq!(
                result.columns["v"].values(),
                &[10.into(), 30.into(), 50.into(), 70.into()]
            );
        }
    }

    #[test]
    fn merge_asof_group_identity_is_independent_of_group_key_count() {
        use fp_types::{Interval, IntervalClosed, Period, PeriodFreq};

        let period = |ordinal, freq| Scalar::Period(Period::new(ordinal, freq));
        let interval = |left, right, closed| Scalar::Interval(Interval::new(left, right, closed));
        let cases = [
            (
                "object booleans and integers",
                vec![
                    Scalar::Bool(true),
                    Scalar::Bool(false),
                    Scalar::Utf8("1".to_owned()),
                    Scalar::Int64(9_007_199_254_740_993),
                ],
                vec![
                    Scalar::Int64(1),
                    Scalar::Int64(0),
                    Scalar::Int64(1),
                    Scalar::Int64(9_007_199_254_740_992),
                ],
                [
                    [Some(0.0), Some(1.0), None, None],
                    [Some(0.0), Some(1.0), None, None],
                    [Some(0.0), Some(1.0), None, None],
                ],
            ),
            (
                "period frequency",
                vec![
                    period(0, PeriodFreq::Monthly),
                    period(0, PeriodFreq::Daily),
                    period(1, PeriodFreq::Monthly),
                    period(2, PeriodFreq::Monthly),
                ],
                vec![
                    period(0, PeriodFreq::Daily),
                    period(0, PeriodFreq::Monthly),
                    period(1, PeriodFreq::Monthly),
                    period(3, PeriodFreq::Monthly),
                ],
                [
                    [None, Some(0.0), Some(2.0), None],
                    [Some(1.0), None, Some(2.0), None],
                    [Some(1.0), Some(0.0), Some(2.0), None],
                ],
            ),
            (
                "interval endpoints and closedness",
                vec![
                    Scalar::Interval(
                        Interval::new(-0.0, 1.0, IntervalClosed::Right).with_int_endpoints(),
                    ),
                    interval(0.0, 1.0, IntervalClosed::Left),
                    interval(2.0, 3.0, IntervalClosed::Right),
                    interval(4.0, 5.0, IntervalClosed::Right),
                ],
                vec![
                    interval(0.0, 1.0, IntervalClosed::Left),
                    interval(0.0, 1.0, IntervalClosed::Right),
                    interval(2.0, 3.0, IntervalClosed::Right),
                    interval(4.0, 5.0, IntervalClosed::Left),
                ],
                [
                    [None, Some(0.0), Some(2.0), None],
                    [Some(1.0), None, Some(2.0), None],
                    [Some(1.0), Some(0.0), Some(2.0), None],
                ],
            ),
        ];

        for (case, left_groups, right_groups, expected) in cases {
            for float_ordering in [false, true] {
                let frame = |groups: Vec<Scalar>, value_name: &str| {
                    let ordering = if float_ordering {
                        Column::from_f64_values(vec![1.0, 2.0, 3.0, 4.0])
                    } else {
                        Column::from_i64_values(vec![1, 2, 3, 4])
                    };
                    fp_frame::DataFrame::new_with_column_order(
                        Index::new_known_unique_int64_unit_range(0, 4),
                        ColumnStore::from_pairs([
                            ("t".to_owned(), ordering),
                            ("g".to_owned(), Column::from_object_values(groups)),
                            ("h".to_owned(), Column::from_i64_constant(7, 4)),
                            (
                                value_name.to_owned(),
                                Column::from_i64_values(vec![0, 1, 2, 3]),
                            ),
                        ]),
                        vec![
                            "t".to_owned(),
                            "g".to_owned(),
                            "h".to_owned(),
                            value_name.to_owned(),
                        ],
                    )
                    .unwrap()
                };
                let left = frame(left_groups.clone(), "left_row");
                let right = frame(right_groups.clone(), "right_row");
                // Exercise object equality without constructor coercion.
                assert_eq!(left.column("g").unwrap().values(), left_groups.as_slice());
                assert_eq!(right.column("g").unwrap().values(), right_groups.as_slice());

                for (direction, expected_rows) in [
                    super::AsofDirection::Backward,
                    super::AsofDirection::Forward,
                    super::AsofDirection::Nearest,
                ]
                .into_iter()
                .zip(expected)
                {
                    // A constant second grouping key must not change matches.
                    // Each expected row is an original right-input position;
                    // the None entries are genuine nonmatching groups.
                    for by in [vec!["g".to_owned()], vec!["g".to_owned(), "h".to_owned()]] {
                        let result = super::merge_asof_with_options(
                            &left,
                            &right,
                            "t",
                            direction,
                            super::MergeAsofOptions::default().by(by.clone()),
                        )
                        .unwrap();
                        let actual: Vec<Option<f64>> = result.columns["right_row"]
                            .values()
                            .iter()
                            .map(|value| {
                                if value.is_missing() {
                                    None
                                } else {
                                    Some(value.to_f64().unwrap())
                                }
                            })
                            .collect();
                        assert_eq!(
                            actual.as_slice(),
                            expected_rows.as_slice(),
                            "{case}, float_ordering={float_ordering}, direction={direction:?}, by={by:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn merge_asof_rejects_group_and_numeric_width_mismatches() {
        let left = fp_frame::DataFrame::from_dict(
            &["t", "g"],
            vec![
                ("t", vec![1.into(), 2.into()]),
                ("g", vec![1.into(), 2.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["u", "h"],
            vec![
                ("u", vec![1.into(), 2.into()]),
                ("h", vec![Scalar::Float64(1.0), Scalar::Float64(2.0)]),
            ],
        )
        .unwrap();
        let error = super::merge_asof_on_with_options(
            &left,
            &right,
            "t",
            "u",
            super::AsofDirection::Backward,
            super::MergeAsofOptions {
                left_by: Some(vec!["g".to_owned()]),
                right_by: Some(vec!["h".to_owned()]),
                ..Default::default()
            },
        )
        .expect_err("asof grouping keys must have matching dtypes");
        assert!(error.to_string().contains("incompatible merge keys"));
        let narrow = left
            .column("t")
            .unwrap()
            .cast_to_width(fp_types::NumericWidth::Int32, false)
            .unwrap();
        let right = right.with_column("u", narrow).unwrap();
        let error = super::merge_asof_on_with_options(
            &left,
            &right,
            "t",
            "u",
            super::AsofDirection::Backward,
            super::MergeAsofOptions::default(),
        )
        .expect_err("equal storage types must not hide a numeric width mismatch");
        assert!(error.to_string().contains("right dtype('int32')"));
    }

    #[test]
    fn merge_asof_distinct_ordering_and_grouping_keys() {
        let left = fp_frame::DataFrame::from_dict(
            &["t", "symbol", "venue", "price"],
            vec![
                (
                    "t",
                    vec![Scalar::Int64(1), Scalar::Int64(3), Scalar::Int64(5)],
                ),
                (
                    "symbol",
                    vec![
                        Scalar::Utf8("a".into()),
                        Scalar::Utf8("b".into()),
                        Scalar::Utf8("a".into()),
                    ],
                ),
                (
                    "venue",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "price",
                    vec![Scalar::Int64(7), Scalar::Int64(8), Scalar::Int64(9)],
                ),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["u", "ticker", "venue", "price"],
            vec![
                (
                    "u",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(4)],
                ),
                (
                    "ticker",
                    vec![
                        Scalar::Utf8("a".into()),
                        Scalar::Utf8("b".into()),
                        Scalar::Utf8("a".into()),
                    ],
                ),
                (
                    "venue",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "price",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();
        let options = super::MergeAsofOptions {
            left_by: Some(vec!["symbol".to_owned(), "venue".to_owned()]),
            right_by: Some(vec!["ticker".to_owned(), "venue".to_owned()]),
            suffixes: Some([Some("_trade".to_owned()), Some("_quote".to_owned())]),
            ..super::MergeAsofOptions::new()
        };
        let result = super::merge_asof_on_with_options(
            &left,
            &right,
            "t",
            "u",
            super::AsofDirection::Backward,
            options,
        )
        .unwrap();
        assert_eq!(
            result.column_order,
            [
                "t",
                "symbol",
                "venue",
                "price_trade",
                "u",
                "ticker",
                "price_quote"
            ]
        );
        assert_eq!(
            result.columns["u"].values(),
            &[Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(4)]
        );
        assert_eq!(
            result.columns["price_quote"].values(),
            &[Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)]
        );
    }

    #[test]
    fn merge_asof_exact_integer_keys_do_not_round_or_treat_min_as_nat() {
        for base in [1_i64 << 53, i64::MIN] {
            let left = fp_frame::DataFrame::from_dict(
                &["t", "g"],
                vec![
                    ("t", vec![Scalar::Int64(base), Scalar::Int64(base + 3)]),
                    ("g", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                ],
            )
            .unwrap();
            let right = fp_frame::DataFrame::from_dict(
                &["u", "g", "v"],
                vec![
                    ("u", vec![Scalar::Int64(base + 1), Scalar::Int64(base + 4)]),
                    ("g", vec![Scalar::Int64(1), Scalar::Int64(1)]),
                    ("v", vec![Scalar::Int64(10), Scalar::Int64(20)]),
                ],
            )
            .unwrap();
            for by in [None, Some(vec!["g".to_owned()])] {
                let options = super::MergeAsofOptions {
                    by,
                    ..super::MergeAsofOptions::new()
                };
                let result = super::merge_asof_on_with_options(
                    &left,
                    &right,
                    "t",
                    "u",
                    super::AsofDirection::Backward,
                    options,
                )
                .unwrap();
                assert!(result.columns["v"].values()[0].is_missing());
                assert_eq!(result.columns["v"].values()[1], Scalar::Float64(10.0));
            }
        }
    }

    #[test]
    fn merge_asof_strided_large_ids_match_dense_keys() {
        // Neighbouring IDs collapse to one float at this magnitude. The
        // right view deliberately places every key one unit after the left.
        let frame = |offset: i64, masked: bool| {
            let input: Vec<i64> = (0..2048).map(|i| (1_i64 << 60) + i * 4 + offset).collect();
            let column = Column::from_i64_values(input)
                .take_affine_positions_without_materialized_positions(0, 2, 1024)
                .unwrap();
            let key = if masked {
                column.with_dtype(DType::Int64Nullable)
            } else {
                column
            };
            let mut cols = ColumnStore::new();
            cols.insert("t".into(), key);
            cols.insert(
                "g".into(),
                Column::from_i64_values((0..1024).map(|i| i % 2).collect()),
            );
            fp_frame::DataFrame::new_with_column_order(
                Index::default_range(1024),
                cols,
                vec!["t".into(), "g".into()],
            )
            .unwrap()
        };
        for masked in [false, true] {
            let left = frame(0, masked);
            let right = frame(1, masked);
            for grouped in [false, true] {
                let mut opts = super::MergeAsofOptions::new();
                if grouped {
                    opts = opts.by(vec!["g".into()]);
                }
                for (direction, look_back) in [
                    (super::AsofDirection::Backward, true),
                    (super::AsofDirection::Forward, false),
                    (super::AsofDirection::Nearest, false),
                ] {
                    let (_, positions) = super::merge_asof_on_with_indexer(
                        &left,
                        &right,
                        "t",
                        "t",
                        direction,
                        opts.clone(),
                    )
                    .unwrap();
                    let step = if grouped { 2 } else { 1 };
                    let expected: Vec<_> = (0usize..1024)
                        .map(|i| {
                            if look_back {
                                i.checked_sub(step)
                            } else {
                                Some(i)
                            }
                        })
                        .collect();
                    assert_eq!(positions, expected);
                }
            }
        }
    }

    #[test]
    fn merge_asof_respects_exact_integer_distance_limits() {
        let frame = |values: Vec<i64>| {
            fp_frame::DataFrame::from_dict(
                &["t", "g"],
                vec![
                    ("g", vec![Scalar::Int64(1); values.len()]),
                    ("t", values.into_iter().map(Scalar::Int64).collect()),
                ],
            )
            .unwrap()
        };
        let limit = (1_i64 << 53) + 3;
        let left = frame(vec![-limit - 1, -limit, limit, limit + 1]);
        let right = frame(vec![0]);
        for by in [None, Some(vec!["g".to_owned()])] {
            let opts = super::MergeAsofOptions {
                by,
                ..Default::default()
            };
            let (_, positions) = super::merge_asof_on_with_tolerance(
                &left,
                &right,
                "t",
                "t",
                super::AsofDirection::Nearest,
                opts,
                Some(super::AsofTolerance::Integer(limit)),
            )
            .unwrap();
            assert_eq!(positions, vec![None, Some(0), Some(0), None]);
        }
        let float_limit = (1_i64 << 53) as f64;
        let left = frame(vec![(1_i64 << 53) + 1]);
        let (_, positions) = super::merge_asof_on_with_indexer(
            &left,
            &right,
            "t",
            "t",
            super::AsofDirection::Backward,
            super::MergeAsofOptions::new().tolerance(float_limit),
        )
        .unwrap();
        assert_eq!(positions, vec![None]);
    }

    #[test]
    fn merge_asof_grouped_datetimes_span_years_without_losing_nanoseconds() {
        let frame = |key: &str, times: Vec<i64>| {
            let mut columns = ColumnStore::new();
            columns.insert(
                key.to_owned(),
                Column::from_temporal_nanos(DType::datetime64_naive(), times),
            );
            columns.insert("g".to_owned(), Column::from_i64_values(vec![1, 1]));
            columns.insert("v".to_owned(), Column::from_i64_values(vec![10, 20]));
            fp_frame::DataFrame::new_with_column_order(
                Index::new_known_unique_int64_unit_range(0, 2),
                columns,
                vec![key.to_owned(), "g".to_owned(), "v".to_owned()],
            )
            .unwrap()
        };
        let left = frame("t", vec![1, 100_000_000_000_000_001]);
        let right = frame("u", vec![2, 100_000_000_000_000_002]);
        let result = super::merge_asof_on_with_options(
            &left,
            &right,
            "t",
            "u",
            super::AsofDirection::Backward,
            super::MergeAsofOptions::new().by(vec!["g".to_owned()]),
        )
        .unwrap();
        assert!(result.columns["v_y"].values()[0].is_missing());
        assert_eq!(result.columns["v_y"].values()[1], Scalar::Float64(10.0));
    }

    #[test]
    fn merge_asof_rejects_incomplete_or_conflicting_group_key_options() {
        let frame = fp_frame::DataFrame::from_dict(
            &["t", "g"],
            vec![("t", vec![Scalar::Int64(1)]), ("g", vec![Scalar::Int64(1)])],
        )
        .unwrap();
        for options in [
            super::MergeAsofOptions {
                left_by: Some(vec!["g".to_owned()]),
                ..super::MergeAsofOptions::new()
            },
            super::MergeAsofOptions {
                left_by: Some(vec!["g".to_owned()]),
                right_by: Some(vec![]),
                ..super::MergeAsofOptions::new()
            },
            super::MergeAsofOptions {
                by: Some(vec!["g".to_owned()]),
                right_by: Some(vec!["g".to_owned()]),
                ..super::MergeAsofOptions::new()
            },
        ] {
            assert!(
                super::merge_asof_with_options(
                    &frame,
                    &frame,
                    "t",
                    super::AsofDirection::Backward,
                    options
                )
                .is_err()
            );
        }
    }

    #[test]
    fn merge_asof_gather_preserves_float32_with_and_without_unmatched_rows() {
        let left = fp_frame::DataFrame::from_dict(
            &["t"],
            vec![("t", vec![Scalar::Int64(1), Scalar::Int64(3)])],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["u", "v"],
            vec![
                ("u", vec![Scalar::Int64(2), Scalar::Int64(4)]),
                ("v", vec![Scalar::Float64(1.25), Scalar::Float64(2.5)]),
            ],
        )
        .unwrap();
        let source = right
            .column("v")
            .unwrap()
            .cast_to_width(fp_types::NumericWidth::Float32, false)
            .unwrap();
        let right = right.with_column("v", source).unwrap();
        for direction in [
            super::AsofDirection::Backward,
            super::AsofDirection::Forward,
        ] {
            let merged = super::merge_asof_on_with_options(
                &left,
                &right,
                "t",
                "u",
                direction,
                super::MergeAsofOptions::new(),
            )
            .unwrap();
            let result = &merged.columns["v"];
            assert_eq!(result.dtype(), DType::Float64);
            assert_eq!(result.width(), Some(fp_types::NumericWidth::Float32));
            if direction == super::AsofDirection::Backward {
                assert!(result.values()[0].is_missing());
                assert_eq!(result.values()[1], Scalar::Float64(1.25));
            } else {
                assert_eq!(
                    result.values(),
                    &[Scalar::Float64(1.25), Scalar::Float64(2.5)]
                );
            }
        }
    }

    #[test]
    fn merge_asof_backward() {
        use super::DataFrameMergeExt;

        // Left: trades at times 1, 3, 5, 7
        let left = fp_frame::DataFrame::from_dict(
            &["time", "price"],
            vec![
                (
                    "time",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(3),
                        Scalar::Int64(5),
                        Scalar::Int64(7),
                    ],
                ),
                (
                    "price",
                    vec![
                        Scalar::Float64(100.0),
                        Scalar::Float64(101.0),
                        Scalar::Float64(102.0),
                        Scalar::Float64(103.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // Right: quotes at times 2, 4, 6
        let right = fp_frame::DataFrame::from_dict(
            &["time", "bid"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(2), Scalar::Int64(4), Scalar::Int64(6)],
                ),
                (
                    "bid",
                    vec![
                        Scalar::Float64(99.5),
                        Scalar::Float64(100.5),
                        Scalar::Float64(101.5),
                    ],
                ),
            ],
        )
        .unwrap();

        let result = left.merge_asof(&right, "time", "backward").unwrap();
        // For time=1: no right row <= 1, so bid=NaN
        // For time=3: last right row <= 3 is time=2 → bid=99.5
        // For time=5: last right row <= 5 is time=4 → bid=100.5
        // For time=7: last right row <= 7 is time=6 → bid=101.5
        let bid_col = result.columns.get("bid").unwrap();
        assert!(bid_col.values()[0].is_missing());
        assert_eq!(bid_col.values()[1], Scalar::Float64(99.5));
        assert_eq!(bid_col.values()[2], Scalar::Float64(100.5));
        assert_eq!(bid_col.values()[3], Scalar::Float64(101.5));
    }

    /// A right column that gains an UNMATCHED row gains a gap, and an all-valid
    /// numpy int64 cannot hold one — pandas widens that column to float64,
    /// exactly as it does across the join family.
    ///
    /// Measured, live pandas 2.2.3:
    /// ```text
    ///   L = DataFrame({'time':[1,5,10], 'left_val':[10,50,100]})
    ///   R = DataFrame({'time':[2,6],    'right_val':[20,60]})
    ///   pd.merge_asof(L, R, on='time', direction='forward')
    ///     right_val -> [20.0, 60.0, NaN]  dtype float64
    ///     dtypes: time int64, left_val int64, right_val float64
    ///
    ///   L2 = DataFrame({'time':[1,5]}, ...); R2 = DataFrame({'time':[2,4]}, ...)
    ///   pd.merge_asof(L2, R2, on='time', direction='backward')
    ///     right_val -> [NaN, 40.0]        dtype float64
    ///
    ///   with every left row matched (times 3,7 against 2,4)
    ///     right_val -> [20, 40]           dtype int64
    /// ```
    /// The rule is PER COLUMN here — `time` and `left_val` gain no gap and stay
    /// int64 — unlike `Series.unstack`, where a gap widens the whole frame
    /// because it reshapes one block. Both fixtures on FP-P2D-056 pinned the
    /// present values as int64 beside the NaN, which is FrankenPandas' own
    /// pre-fix answer.
    #[test]
    fn merge_asof_unmatched_row_widens_that_column_to_float64() {
        use super::DataFrameMergeExt;

        let int_frame = |name: &str, times: Vec<i64>, vals: Vec<i64>| {
            fp_frame::DataFrame::from_dict(
                &["time", name],
                vec![
                    (
                        "time",
                        times.into_iter().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                    (
                        name,
                        vals.into_iter().map(Scalar::Int64).collect::<Vec<_>>(),
                    ),
                ],
            )
            .unwrap()
        };

        let left = int_frame("left_val", vec![1, 5, 10], vec![10, 50, 100]);
        let right = int_frame("right_val", vec![2, 6], vec![20, 60]);
        let forward = left.merge_asof(&right, "time", "forward").unwrap();
        assert_eq!(
            forward.columns.get("right_val").unwrap().values(),
            &[
                Scalar::Float64(20.0),
                Scalar::Float64(60.0),
                Scalar::Null(NullKind::NaN),
            ]
        );
        // The columns that gain NO gap keep int64 — this is per column, not
        // frame-wide.
        assert_eq!(
            forward.columns.get("left_val").unwrap().values(),
            &[Scalar::Int64(10), Scalar::Int64(50), Scalar::Int64(100)]
        );
        assert_eq!(
            forward.columns.get("time").unwrap().dtype(),
            fp_types::DType::Int64
        );

        let backward = int_frame("left_val", vec![1, 5], vec![10, 50])
            .merge_asof(
                &int_frame("right_val", vec![2, 4], vec![20, 40]),
                "time",
                "backward",
            )
            .unwrap();
        assert_eq!(
            backward.columns.get("right_val").unwrap().values(),
            &[Scalar::Null(NullKind::NaN), Scalar::Float64(40.0)]
        );

        // The control that this is about the GAP and not about merge_asof always
        // widening: with every left row matched, right_val stays int64.
        let matched = int_frame("left_val", vec![3, 7], vec![10, 50])
            .merge_asof(
                &int_frame("right_val", vec![2, 4], vec![20, 40]),
                "time",
                "backward",
            )
            .unwrap();
        assert_eq!(
            matched.columns.get("right_val").unwrap().values(),
            &[Scalar::Int64(20), Scalar::Int64(40)]
        );
    }

    #[test]
    fn merge_asof_forward() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(3)]),
                ("val", vec![Scalar::Float64(10.0), Scalar::Float64(30.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(5)]),
                ("quote", vec![Scalar::Float64(20.0), Scalar::Float64(50.0)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Forward).unwrap();
        // time=1: first right >= 1 is time=2 → quote=20
        // time=3: first right >= 3 is time=5 → quote=50
        let quote_col = result.columns.get("quote").unwrap();
        assert_eq!(quote_col.values()[0], Scalar::Float64(20.0));
        assert_eq!(quote_col.values()[1], Scalar::Float64(50.0));
    }

    #[test]
    fn merge_asof_nearest() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(3), Scalar::Int64(7)]),
                ("val", vec![Scalar::Float64(1.0), Scalar::Float64(2.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "ref_val"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(5), Scalar::Int64(10)],
                ),
                (
                    "ref_val",
                    vec![
                        Scalar::Float64(100.0),
                        Scalar::Float64(500.0),
                        Scalar::Float64(1000.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Nearest).unwrap();
        // time=3: nearest is 1(dist=2) or 5(dist=2), first found = 1 → ref_val=100
        // Actually: for nearest, it finds the one with smallest dist. dist(3,1)=2, dist(3,5)=2
        // ties go to first found, so ref_val = 100
        // time=7: nearest is 5(dist=2) or 10(dist=3) → ref_val=500
        let ref_col = result.columns.get("ref_val").unwrap();
        assert_eq!(ref_col.values()[1], Scalar::Float64(500.0)); // time=7 → 5 is nearest
    }

    #[test]
    fn merge_asof_nearest_excludes_exact_finds_neighbor() {
        // Regression: with direction=nearest and allow_exact_matches=false,
        // an exact-equal key must be skipped over to reach the nearest
        // non-equal key, rather than yielding no match. Verified against
        // pandas 2.2.3: merge_asof(left=5, right=[3,5,5], nearest,
        // allow_exact_matches=False) -> matches value 3.
        use super::{AsofDirection, MergeAsofOptions};

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(5)]),
                ("val", vec![Scalar::Int64(1)]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["time", "ref_val"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(3), Scalar::Int64(5), Scalar::Int64(5)],
                ),
                (
                    "ref_val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let opts = MergeAsofOptions::new().allow_exact_matches(false);
        let result =
            super::merge_asof_with_options(&left, &right, "time", AsofDirection::Nearest, opts)
                .unwrap();
        let ref_col = result.columns.get("ref_val").unwrap();
        assert_eq!(ref_col.values()[0], Scalar::Float64(10.0)); // value 3 is nearest non-exact
    }

    #[test]
    fn merge_asof_exact_match() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(4)]),
                ("val", vec![Scalar::Float64(1.0), Scalar::Float64(2.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(4)]),
                ("quote", vec![Scalar::Float64(20.0), Scalar::Float64(40.0)]),
            ],
        )
        .unwrap();

        // Backward: exact match should work (right_val <= left_val includes ==).
        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        assert_eq!(
            result.columns.get("quote").unwrap().values()[0],
            Scalar::Float64(20.0)
        );
        assert_eq!(
            result.columns.get("quote").unwrap().values()[1],
            Scalar::Float64(40.0)
        );

        // Forward: exact match should work (right_val >= left_val includes ==).
        let result = super::merge_asof(&left, &right, "time", AsofDirection::Forward).unwrap();
        assert_eq!(
            result.columns.get("quote").unwrap().values()[0],
            Scalar::Float64(20.0)
        );
    }

    #[test]
    fn merge_asof_datetime64_wide_ns_range_uses_i64_path() {
        use super::AsofDirection;

        let day_ns = 86_400_000_000_000i64;
        let base = 1_600_000_000_000_000_000i64;
        let dt = |days: i64| Scalar::Datetime64(base + days * day_ns);

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![dt(0), dt(200), dt(400)]),
                (
                    "val",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![dt(-1), dt(199), dt(401)]),
                (
                    "quote",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        let quote_col = result.columns.get("quote").unwrap();
        assert_eq!(quote_col.values()[0], Scalar::Int64(10));
        assert_eq!(quote_col.values()[1], Scalar::Int64(20));
        assert_eq!(quote_col.values()[2], Scalar::Int64(20));
    }

    #[test]
    fn merge_asof_no_matches_backward() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Float64(10.0)]),
            ],
        )
        .unwrap();

        // Right starts at time=5, so backward from time=1 finds nothing.
        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(5)]),
                ("quote", vec![Scalar::Float64(50.0)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        assert!(result.columns.get("quote").unwrap().values()[0].is_missing());
    }

    #[test]
    fn merge_asof_no_matches_forward() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(10)]),
                ("val", vec![Scalar::Float64(10.0)]),
            ],
        )
        .unwrap();

        // Right ends at time=5, so forward from time=10 finds nothing.
        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(5)]),
                ("quote", vec![Scalar::Float64(50.0)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Forward).unwrap();
        assert!(result.columns.get("quote").unwrap().values()[0].is_missing());
    }

    #[test]
    fn merge_asof_nan_in_key() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                (
                    "time",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(4)]),
                (
                    "quote",
                    vec![Scalar::Float64(200.0), Scalar::Float64(400.0)],
                ),
            ],
        )
        .unwrap();

        // pandas 2.2.3 rejects missing ordering keys even when dtypes agree.
        let error = super::merge_asof(&left, &right, "time", AsofDirection::Backward)
            .expect_err("missing left ordering keys must be rejected");
        assert!(matches!(
            error,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message == "Merge keys contain null values on left side"
        ));
    }

    #[test]
    fn merge_asof_rejects_incompatible_key_dtypes_sopel() {
        use super::{AsofDirection, MergeAsofOptions};

        // pandas 2.2.3: a NaN makes the left `time` column float64, and
        // `merge_asof` refuses it against an int64 right key rather than
        // coercing both to a common numeric lane.
        let left = fp_frame::DataFrame::from_dict(
            &["time", "left_val", "group"],
            vec![
                (
                    "time",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Float64(4.0),
                    ],
                ),
                (
                    "left_val",
                    vec![Scalar::Int64(10), Scalar::Int64(20), Scalar::Int64(30)],
                ),
                (
                    "group",
                    vec![
                        Scalar::Utf8("a".into()),
                        Scalar::Utf8("a".into()),
                        Scalar::Utf8("a".into()),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["time", "right_val", "group"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(3)]),
                ("right_val", vec![Scalar::Int64(100), Scalar::Int64(300)]),
                (
                    "group",
                    vec![Scalar::Utf8("a".into()), Scalar::Utf8("a".into())],
                ),
            ],
        )
        .unwrap();

        for options in [
            MergeAsofOptions::new(),
            MergeAsofOptions::new().by(vec!["group".to_owned()]),
        ] {
            let error = super::merge_asof_with_options(
                &left,
                &right,
                "time",
                AsofDirection::Backward,
                options,
            )
            .expect_err("mixed float64/int64 asof keys must be rejected");
            assert!(matches!(
                error,
                super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                    if message.contains("incompatible merge keys")
                        && message.contains("float64")
                        && message.contains("int64")
            ));
        }

        // This is the fixture-shaped representation: the null marker makes
        // the left lane nullable Int64, while the all-valid right lane stays
        // numpy int64. pandas rejects that pair as incompatible too.
        let mut nullable_columns = ColumnStore::new();
        nullable_columns.insert(
            "time".to_owned(),
            Column::new(
                DType::Int64Nullable,
                vec![
                    Scalar::Int64(1),
                    Scalar::Null(NullKind::NaN),
                    Scalar::Int64(4),
                ],
            )
            .unwrap(),
        );
        nullable_columns.insert(
            "left_val".to_owned(),
            Column::from_i64_values(vec![10, 20, 30]),
        );
        let nullable_left = fp_frame::DataFrame::new_with_column_order(
            Index::new_known_unique_int64_unit_range(0, 3),
            nullable_columns,
            vec!["time".to_owned(), "left_val".to_owned()],
        )
        .unwrap();
        let error = super::merge_asof(&nullable_left, &right, "time", AsofDirection::Backward)
            .expect_err("nullable Int64 and int64 asof keys must be rejected");
        assert!(matches!(
            error,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message.contains("incompatible merge keys")
                    && message.contains("left dtype('Int64')")
                    && message.contains("right dtype('int64')")
        ));
    }

    #[test]
    fn merge_asof_nan_in_right_key() {
        use super::AsofDirection;

        // A missing ordering key also invalidates the right input; it must
        // not be skipped while matching the remaining candidates.
        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(3), Scalar::Int64(5)],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                (
                    "time",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Int64(4),
                    ],
                ),
                (
                    "quote",
                    vec![
                        Scalar::Float64(200.0),
                        Scalar::Float64(999.0),
                        Scalar::Float64(400.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let error = super::merge_asof(&left, &right, "time", AsofDirection::Backward)
            .expect_err("missing right ordering keys must be rejected");
        assert!(matches!(
            error,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message == "Merge keys contain null values on right side"
        ));
    }

    #[test]
    fn merge_asof_overlapping_columns_apply_suffixes() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "shared", "left_only"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("shared", vec![Scalar::Int64(10), Scalar::Int64(20)]),
                ("left_only", vec![Scalar::Int64(1), Scalar::Int64(2)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "shared", "right_only"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("shared", vec![Scalar::Int64(100), Scalar::Int64(200)]),
                ("right_only", vec![Scalar::Int64(9), Scalar::Int64(8)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        let shared_left = result.columns.get("shared_x").unwrap().values();
        let shared_right = result.columns.get("shared_y").unwrap().values();

        assert_eq!(shared_left[0], Scalar::Int64(10));
        assert_eq!(shared_left[1], Scalar::Int64(20));
        assert_eq!(shared_right[0], Scalar::Int64(100));
        assert_eq!(shared_right[1], Scalar::Int64(200));
    }

    #[test]
    fn merge_asof_duplicate_column_gets_suffix() {
        use super::AsofDirection;

        // Both left and right have a "val" column besides the key.
        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Float64(10.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Float64(99.0)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        // Overlapping columns should receive default merge suffixes.
        assert!(result.columns.contains_key("val_x"));
        assert!(result.columns.contains_key("val_y"));
        assert_eq!(
            result.columns.get("val_x").unwrap().values()[0],
            Scalar::Float64(10.0)
        );
        assert_eq!(
            result.columns.get("val_y").unwrap().values()[0],
            Scalar::Float64(99.0)
        );
    }

    #[test]
    fn merge_asof_missing_column_errors() {
        use super::AsofDirection;

        let left =
            fp_frame::DataFrame::from_dict(&["a"], vec![("a", vec![Scalar::Int64(1)])]).unwrap();

        let right =
            fp_frame::DataFrame::from_dict(&["b"], vec![("b", vec![Scalar::Int64(1)])]).unwrap();

        let err = super::merge_asof(&left, &right, "time", AsofDirection::Backward);
        assert!(err.is_err());
    }

    #[test]
    fn merge_asof_invalid_direction_errors() {
        let left =
            fp_frame::DataFrame::from_dict(&["time"], vec![("time", vec![Scalar::Int64(1)])])
                .unwrap();
        let right =
            fp_frame::DataFrame::from_dict(&["time"], vec![("time", vec![Scalar::Int64(1)])])
                .unwrap();

        let err = left.merge_asof(&right, "time", "sideways");
        assert!(matches!(
            err,
            Err(super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(msg)))
                if msg.contains("invalid direction")
        ));
    }

    #[test]
    fn merge_asof_unsorted_left_errors() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(1)]),
                ("val", vec![Scalar::Float64(10.0), Scalar::Float64(20.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                (
                    "quote",
                    vec![Scalar::Float64(100.0), Scalar::Float64(200.0)],
                ),
            ],
        )
        .unwrap();

        let err = super::merge_asof(&left, &right, "time", AsofDirection::Backward)
            .expect_err("unsorted left should error");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(msg))
                if msg.contains("sorted")
        ));
    }

    #[test]
    fn merge_asof_unsorted_right_errors() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Int64(1), Scalar::Int64(2)]),
                ("val", vec![Scalar::Float64(10.0), Scalar::Float64(20.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(1)]),
                (
                    "quote",
                    vec![Scalar::Float64(200.0), Scalar::Float64(100.0)],
                ),
            ],
        )
        .unwrap();

        let err = super::merge_asof(&left, &right, "time", AsofDirection::Backward)
            .expect_err("unsorted right should error");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(msg))
                if msg.contains("sorted")
        ));
    }

    #[test]
    fn merge_asof_non_numeric_key_errors() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                ("time", vec![Scalar::Utf8("a".into())]),
                ("val", vec![Scalar::Float64(10.0)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Utf8("b".into())]),
                ("quote", vec![Scalar::Float64(20.0)]),
            ],
        )
        .unwrap();

        let err = super::merge_asof(&left, &right, "time", AsofDirection::Backward)
            .expect_err("non-numeric key should error");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(msg))
                if msg.contains("numeric")
        ));
    }

    #[test]
    fn merge_asof_preserves_all_left_rows() {
        use super::AsofDirection;

        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                (
                    "time",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(4),
                        Scalar::Int64(5),
                    ],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                        Scalar::Float64(40.0),
                        Scalar::Float64(50.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(3)]),
                ("quote", vec![Scalar::Float64(300.0)]),
            ],
        )
        .unwrap();

        let result = super::merge_asof(&left, &right, "time", AsofDirection::Backward).unwrap();
        // All 5 left rows should be present.
        assert_eq!(result.index.len(), 5);
    }

    // ── merge_asof options tests ──

    #[test]
    fn merge_asof_allow_exact_matches_false_backward() {
        use super::{AsofDirection, MergeAsofOptions, merge_asof_with_options};

        // Left: keys 1, 2, 3
        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // Right: keys 1, 2, 3 (exact matches exist)
        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "quote",
                    vec![
                        Scalar::Float64(100.0),
                        Scalar::Float64(200.0),
                        Scalar::Float64(300.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // With allow_exact_matches=true (default), all should match
        let result_with_exact = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new(),
        )
        .unwrap();

        let quote_col = result_with_exact.columns.get("quote").unwrap();
        assert_eq!(quote_col.values()[0], Scalar::Float64(100.0)); // 1 matches 1
        assert_eq!(quote_col.values()[1], Scalar::Float64(200.0)); // 2 matches 2
        assert_eq!(quote_col.values()[2], Scalar::Float64(300.0)); // 3 matches 3

        // With allow_exact_matches=false, exact matches should be excluded
        let result_no_exact = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().allow_exact_matches(false),
        )
        .unwrap();

        let quote_col_no_exact = result_no_exact.columns.get("quote").unwrap();
        // 1 has no previous right key, should be null
        assert!(matches!(quote_col_no_exact.values()[0], Scalar::Null(_)));
        // 2 should match previous (1)
        assert_eq!(quote_col_no_exact.values()[1], Scalar::Float64(100.0));
        // 3 should match previous (2)
        assert_eq!(quote_col_no_exact.values()[2], Scalar::Float64(200.0));
    }

    #[test]
    fn merge_asof_tolerance() {
        use super::{AsofDirection, MergeAsofOptions, merge_asof_with_options};

        // Left: keys 1, 5, 10
        let left = fp_frame::DataFrame::from_dict(
            &["time", "val"],
            vec![
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(5), Scalar::Int64(10)],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(50.0),
                        Scalar::Float64(100.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // Right: keys 2, 6
        let right = fp_frame::DataFrame::from_dict(
            &["time", "quote"],
            vec![
                ("time", vec![Scalar::Int64(2), Scalar::Int64(6)]),
                (
                    "quote",
                    vec![Scalar::Float64(200.0), Scalar::Float64(600.0)],
                ),
            ],
        )
        .unwrap();

        // With tolerance=2, matches within 2 units are valid
        let result = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().tolerance(2.0),
        )
        .unwrap();

        let quote_col = result.columns.get("quote").unwrap();
        // 1 < 2, no previous match, null
        assert!(matches!(quote_col.values()[0], Scalar::Null(_)));
        // 5 finds 2 (diff = 3), but tolerance is 2, so null
        assert!(matches!(quote_col.values()[1], Scalar::Null(_)));
        // 10 finds 6 (diff = 4), but tolerance is 2, so null
        assert!(matches!(quote_col.values()[2], Scalar::Null(_)));

        // With tolerance=5, all should match
        let result_wider = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().tolerance(5.0),
        )
        .unwrap();

        let quote_col_wider = result_wider.columns.get("quote").unwrap();
        // 1 < 2, still no previous
        assert!(matches!(quote_col_wider.values()[0], Scalar::Null(_)));
        // 5 finds 2 (diff = 3 <= 5)
        assert_eq!(quote_col_wider.values()[1], Scalar::Float64(200.0));
        // 10 finds 6 (diff = 4 <= 5)
        assert_eq!(quote_col_wider.values()[2], Scalar::Float64(600.0));
    }

    #[test]
    fn merge_asof_by_column() {
        use super::{AsofDirection, MergeAsofOptions, merge_asof_with_options};

        // Left: two groups (A and B), each with times
        let left = fp_frame::DataFrame::from_dict(
            &["group", "time", "val"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                        Scalar::Utf8("B".into()),
                    ],
                ),
                (
                    "time",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                        Scalar::Int64(3),
                        Scalar::Int64(4),
                    ],
                ),
                (
                    "val",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(30.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(40.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // Right: same groups with quotes
        let right = fp_frame::DataFrame::from_dict(
            &["group", "time", "quote"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                        Scalar::Utf8("A".into()),
                    ],
                ),
                (
                    "time",
                    vec![Scalar::Int64(2), Scalar::Int64(3), Scalar::Int64(4)],
                ),
                (
                    "quote",
                    vec![
                        Scalar::Float64(200.0),
                        Scalar::Float64(400.0),
                        Scalar::Float64(300.0),
                    ],
                ),
            ],
        )
        .unwrap();

        // Merge with 'by' column
        let result = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().by(vec!["group".to_string()]),
        )
        .unwrap();

        let quote_col = result.columns.get("quote").unwrap();
        // Left after 2d3338b1's reorder is (A,1), (A,2), (B,3), (B,4) — globally
        // sorted by time. Right is (A,2), (B,3), (A,4). Backward grouped asof:
        // Row 0: (A,1) → no right A with time <= 1 → null
        assert!(matches!(quote_col.values()[0], Scalar::Null(_)));
        // Row 1: (A,2) → right A time=2 → 200.0
        assert_eq!(quote_col.values()[1], Scalar::Float64(200.0));
        // Row 2: (B,3) → right B time=3 → 400.0
        assert_eq!(quote_col.values()[2], Scalar::Float64(400.0));
        // Row 3: (B,4) → right B time=3 (latest <= 4) → 400.0
        assert_eq!(quote_col.values()[3], Scalar::Float64(400.0));
    }

    #[test]
    fn merge_asof_by_column_requires_globally_sorted_left_keys() {
        use super::{AsofDirection, MergeAsofOptions, merge_asof_with_options};

        let left = fp_frame::DataFrame::from_dict(
            &["group", "time"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                        Scalar::Utf8("B".into()),
                    ],
                ),
                (
                    "time",
                    vec![
                        Scalar::Int64(1),
                        Scalar::Int64(3),
                        Scalar::Int64(1),
                        Scalar::Int64(2),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["group", "time", "quote"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                        Scalar::Utf8("A".into()),
                    ],
                ),
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
                (
                    "quote",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(20.0),
                        Scalar::Float64(30.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let err = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().by(vec!["group".to_string()]),
        )
        .expect_err("pandas requires globally sorted left keys even with by=");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message.contains("left") && message.contains("sorted")
        ));
    }

    #[test]
    fn merge_asof_by_column_requires_globally_sorted_right_keys() {
        use super::{AsofDirection, MergeAsofOptions, merge_asof_with_options};

        let left = fp_frame::DataFrame::from_dict(
            &["group", "time"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                        Scalar::Utf8("A".into()),
                    ],
                ),
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)],
                ),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["group", "time", "quote"],
            vec![
                (
                    "group",
                    vec![
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("A".into()),
                        Scalar::Utf8("B".into()),
                    ],
                ),
                (
                    "time",
                    vec![Scalar::Int64(1), Scalar::Int64(3), Scalar::Int64(2)],
                ),
                (
                    "quote",
                    vec![
                        Scalar::Float64(10.0),
                        Scalar::Float64(30.0),
                        Scalar::Float64(20.0),
                    ],
                ),
            ],
        )
        .unwrap();

        let err = merge_asof_with_options(
            &left,
            &right,
            "time",
            AsofDirection::Backward,
            MergeAsofOptions::new().by(vec!["group".to_string()]),
        )
        .expect_err("pandas requires globally sorted right keys even with by=");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message.contains("right") && message.contains("sorted")
        ));
    }

    #[test]
    fn merge_ordered_sorts_and_ffills_values() {
        let left = fp_frame::DataFrame::from_dict(
            &["date", "left_val"],
            vec![
                ("date", vec![Scalar::Int64(1), Scalar::Int64(3)]),
                ("left_val", vec![Scalar::Int64(10), Scalar::Int64(30)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["date", "right_val"],
            vec![
                ("date", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                ("right_val", vec![Scalar::Int64(200), Scalar::Int64(300)]),
            ],
        )
        .unwrap();

        let result = super::merge_ordered(&left, &right, &["date"], Some("ffill")).unwrap();
        let frame = fp_frame::DataFrame::new(result.index, result.columns).unwrap();

        assert_eq!(
            frame.column("date").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(2), Scalar::Int64(3)]
        );
        // TEST-CHANGE (hayfo): left_val is int64, as live pandas 2.2.3's
        // (it asserted the float64 the value fill left behind).
        assert_eq!(
            frame.column("left_val").unwrap().values(),
            &[Scalar::Int64(10), Scalar::Int64(10), Scalar::Int64(30)]
        );
        // NEGATIVE: a leading gap stays NaN, so the column stays float64.
        assert_eq!(
            frame.column("right_val").unwrap().values(),
            &[
                Scalar::Null(NullKind::NaN),
                Scalar::Float64(200.0),
                Scalar::Float64(300.0),
            ]
        );
    }

    /// A filled bool column stays bool, a suffixed overlap its side's int64
    /// (live pandas 2.2.3: v bool, s_x int64, s_y float64).
    #[test]
    fn merge_ordered_ffill_keeps_each_sides_dtype() {
        let left = fp_frame::DataFrame::from_dict(
            &["k", "v", "s"],
            vec![
                ("k", vec![Scalar::Int64(1), Scalar::Int64(3)]),
                ("v", vec![Scalar::Bool(true), Scalar::Bool(false)]),
                ("s", vec![Scalar::Int64(1), Scalar::Int64(2)]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["k", "s"],
            vec![
                ("k", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                ("s", vec![Scalar::Int64(5), Scalar::Int64(6)]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered(&left, &right, &["k"], Some("ffill")).unwrap();
        let frame = fp_frame::DataFrame::new(result.index, result.columns).unwrap();
        assert_eq!(
            frame.column("v").unwrap().values(),
            &[Scalar::Bool(true), Scalar::Bool(true), Scalar::Bool(false)]
        );
        assert_eq!(
            frame.column("s_x").unwrap().values(),
            &[Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)]
        );
        assert_eq!(frame.column("s_y").unwrap().dtype(), DType::Float64);
    }

    #[test]
    fn merge_ordered_ffill_preserves_missing_source_cells() {
        let left = fp_frame::DataFrame::from_dict(
            &["k", "value", "row"],
            vec![
                ("k", vec![1.into(), 3.into(), 5.into()]),
                (
                    "value",
                    vec![
                        Scalar::Float64(1.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Float64(3.0),
                    ],
                ),
                ("row", vec![10.into(), 30.into(), 50.into()]),
            ],
        )
        .unwrap();
        let right =
            fp_frame::DataFrame::from_dict(&["k"], vec![("k", vec![2.into(), 4.into(), 6.into()])])
                .unwrap();
        let merged = super::merge_ordered(&left, &right, &["k"], Some("ffill")).unwrap();
        assert_eq!(
            merged.columns["k"].values(),
            &[1.into(), 2.into(), 3.into(), 4.into(), 5.into(), 6.into()],
        );
        let values = merged.columns["value"].values();
        assert_eq!(values[0], Scalar::Float64(1.0));
        assert_eq!(values[1], Scalar::Float64(1.0));
        assert!(values[2].is_missing());
        assert!(values[3].is_missing());
        assert_eq!(values[4], Scalar::Float64(3.0));
        assert_eq!(values[5], Scalar::Float64(3.0));
        assert_eq!(
            merged.columns["row"].values(),
            &[
                10.into(),
                10.into(),
                30.into(),
                30.into(),
                50.into(),
                50.into()
            ],
        );
    }

    #[test]
    fn merge_ordered_separate_keys_and_join_directions() {
        let left = fp_frame::DataFrame::from_dict(
            &["a", "value"],
            vec![
                ("a", vec![3.into(), 1.into()]),
                ("value", vec![30.into(), 10.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["b", "value"],
            vec![
                ("b", vec![2.into(), 3.into()]),
                ("value", vec![20.into(), 300.into()]),
            ],
        )
        .unwrap();
        for (how, rows) in [
            (JoinType::Outer, 3),
            (JoinType::Left, 2),
            (JoinType::Right, 2),
            (JoinType::Inner, 1),
        ] {
            let result = super::merge_ordered_with_options(
                &left,
                &right,
                &["a"],
                &["b"],
                how,
                Some("ffill"),
                super::MergeExecutionOptions {
                    suffixes: Some([Some("_left".to_owned()), Some("_right".to_owned())]),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result.index.len(), rows);
            assert_eq!(result.column_order, ["a", "value_left", "b", "value_right"]);
            if how == JoinType::Outer {
                assert_eq!(
                    result.columns["a"].values(),
                    &[1.into(), 1.into(), 3.into()]
                );
                assert_eq!(result.columns["value_left"].dtype(), DType::Int64);
                assert!(result.columns["b"].values()[0].is_missing());
                assert_eq!(result.columns["b"].values()[1], Scalar::Float64(2.0));
            }
        }
    }

    #[test]
    fn merge_ordered_suffixes_distinct_key_overlapping_right_payload() {
        let left = fp_frame::DataFrame::from_dict(
            &["lk", "rk"],
            vec![
                ("lk", vec![1.into(), 3.into()]),
                ("rk", vec![100.into(), 200.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["lk", "rk"],
            vec![
                ("lk", vec![90.into(), 91.into()]),
                ("rk", vec![2.into(), 3.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_with_options(
            &left,
            &right,
            &["lk"],
            &["rk"],
            JoinType::Outer,
            None,
            super::MergeExecutionOptions::default(),
        )
        .unwrap();
        assert_eq!(result.column_order, ["lk_x", "rk_x", "lk_y", "rk_y"]);
        assert_eq!(result.columns["lk_x"].values()[0], Scalar::Float64(1.0));
        assert!(result.columns["lk_x"].values()[1].is_missing());
        assert_eq!(result.columns["lk_y"].values()[1], Scalar::Float64(90.0));
        assert_eq!(result.columns["rk_y"].values()[1], Scalar::Float64(2.0));
    }

    #[test]
    fn merge_ordered_grouped_ffill_is_local_and_preserves_source_nulls_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "t", "value"],
            vec![
                (
                    "g",
                    vec![
                        Scalar::Utf8("b".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                    ],
                ),
                ("t", vec![3.into(), 1.into(), 1.into()]),
                (
                    "value",
                    vec![
                        Scalar::Float64(30.0),
                        Scalar::Null(NullKind::NaN),
                        Scalar::Float64(10.0),
                    ],
                ),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["t", "other"],
            vec![
                ("t", vec![2.into(), 4.into()]),
                ("other", vec![200.into(), 400.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_grouped_with_options(
            &left,
            &right,
            &["t"],
            &["t"],
            JoinType::Outer,
            Some("ffill"),
            &super::MergeOrderedGroupBy::Left(vec!["g".to_owned()]),
            super::MergeExecutionOptions::default(),
        )
        .unwrap();
        assert_eq!(result.column_order, ["g", "t", "value", "other"]);
        assert_eq!(
            result.columns["t"].values(),
            &[
                1.into(),
                2.into(),
                3.into(),
                4.into(),
                1.into(),
                2.into(),
                4.into()
            ]
        );
        assert_eq!(
            result.columns["g"]
                .values()
                .iter()
                .map(Scalar::as_str)
                .collect::<Vec<_>>(),
            vec![
                Some("b"),
                Some("b"),
                Some("b"),
                Some("b"),
                Some("a"),
                Some("a"),
                Some("a")
            ]
        );
        let values = result.columns["value"].values();
        assert_eq!(
            &values[..4],
            &[
                Scalar::Float64(10.0),
                Scalar::Float64(10.0),
                Scalar::Float64(30.0),
                Scalar::Float64(30.0),
            ]
        );
        assert!(values[4..].iter().all(Scalar::is_missing));
        let other = result.columns["other"].values();
        assert!(other[0].is_missing());
        assert!(
            other[4].is_missing(),
            "forward fill must restart for group a"
        );
        assert_eq!(other[1], Scalar::Float64(200.0));
        assert_eq!(other[2], Scalar::Float64(200.0));
        assert_eq!(other[3], Scalar::Float64(400.0));
        assert_eq!(other[5], Scalar::Float64(200.0));
        assert_eq!(other[6], Scalar::Float64(400.0));
        assert_eq!(result.columns["value"].dtype(), DType::Float64);
        assert_eq!(result.columns["other"].dtype(), DType::Float64);
    }

    #[test]
    fn merge_ordered_grouped_unmatched_first_keeps_source_order_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "t", "v"],
            vec![
                (
                    "g",
                    vec![
                        Scalar::Utf8("z".to_owned()),
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("z".to_owned()),
                    ],
                ),
                ("t", vec![5.into(), 1.into(), 3.into()]),
                ("v", vec![50.into(), 10.into(), 30.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["g", "t", "w"],
            vec![
                (
                    "g",
                    vec![Scalar::Utf8("a".to_owned()), Scalar::Utf8("b".to_owned())],
                ),
                ("t", vec![2.into(), 4.into()]),
                ("w", vec![20.into(), 40.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_grouped_with_options(
            &left,
            &right,
            &["t"],
            &["t"],
            JoinType::Inner,
            Some("ffill"),
            &super::MergeOrderedGroupBy::Left(vec!["g".to_owned()]),
            super::MergeExecutionOptions::default(),
        )
        .unwrap();
        // pandas preserves an unmatched group even for an inner merge.
        // Its unsuffixed columns define the schema of the whole result.
        assert_eq!(result.column_order, ["g", "t", "v", "w"]);
        assert_eq!(result.columns["t"].values(), &[5.into(), 3.into()]);
        assert_eq!(result.columns["v"].values(), &[50.into(), 30.into()]);
        assert!(
            result.columns["g"]
                .values()
                .iter()
                .all(|value| value.as_str() == Some("z"))
        );
        assert!(result.columns["w"].values().iter().all(Scalar::is_missing));
        assert_eq!(result.columns["w"].dtype(), DType::Float64);
    }

    #[test]
    fn merge_ordered_right_groups_match_composite_keys_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "h", "lk", "v"],
            vec![
                (
                    "g",
                    vec![Scalar::Utf8("x".to_owned()), Scalar::Utf8("x".to_owned())],
                ),
                ("h", vec![1.into(), 2.into()]),
                ("lk", vec![2.into(), 4.into()]),
                ("v", vec![20.into(), 40.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["g", "h", "rk", "v"],
            vec![
                (
                    "g",
                    vec![Scalar::Utf8("x".to_owned()), Scalar::Utf8("x".to_owned())],
                ),
                ("h", vec![2.into(), 1.into()]),
                ("rk", vec![3.into(), 1.into()]),
                ("v", vec![300.into(), 100.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_grouped_with_options(
            &left,
            &right,
            &["lk"],
            &["rk"],
            JoinType::Outer,
            Some("ffill"),
            &super::MergeOrderedGroupBy::Right(vec!["g".to_owned(), "h".to_owned()]),
            super::MergeExecutionOptions {
                suffixes: Some([Some("_l".to_owned()), Some("_r".to_owned())]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            result.column_order,
            [
                "g_l", "h_l", "lk", "v_l", "g_r", "h_r", "rk", "v_r", "g", "h"
            ]
        );
        assert_eq!(
            result.columns["h"].values(),
            &[2.into(), 2.into(), 1.into(), 1.into()]
        );
        assert_eq!(
            result.columns["rk"].values(),
            &[3.into(), 3.into(), 1.into(), 1.into()]
        );
        assert_eq!(
            result.columns["v_r"].values(),
            &[300.into(), 300.into(), 100.into(), 100.into()]
        );
        let left_values = result.columns["v_l"].values();
        assert!(left_values[0].is_missing());
        assert_eq!(left_values[1], Scalar::Float64(40.0));
        assert!(left_values[2].is_missing());
        assert_eq!(left_values[3], Scalar::Float64(20.0));
        assert_eq!(result.columns["h"].dtype(), DType::Int64);
        assert_eq!(result.columns["v_r"].dtype(), DType::Int64);
    }

    #[test]
    fn merge_ordered_grouped_empty_inner_keeps_schema_and_dtypes_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "t", "v"],
            vec![
                (
                    "g",
                    vec![Scalar::Utf8("b".to_owned()), Scalar::Utf8("a".to_owned())],
                ),
                ("t", vec![1.into(), 3.into()]),
                ("v", vec![10.into(), 30.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["t", "w"],
            vec![
                ("t", vec![2.into(), 4.into()]),
                ("w", vec![20.into(), 40.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_grouped_with_options(
            &left,
            &right,
            &["t"],
            &["t"],
            JoinType::Inner,
            None,
            &super::MergeOrderedGroupBy::Left(vec!["g".to_owned()]),
            super::MergeExecutionOptions::default(),
        )
        .unwrap();
        assert!(result.index.is_empty());
        assert_eq!(result.column_order, ["g", "t", "v", "w"]);
        assert_eq!(result.columns["g"].dtype(), DType::Utf8);
        for name in ["t", "v", "w"] {
            assert_eq!(result.columns[name].dtype(), DType::Int64);
            assert!(result.columns[name].is_empty());
        }
    }

    #[test]
    fn merge_ordered_grouped_visits_unused_categories_after_observed_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "t", "v"],
            vec![
                (
                    "g",
                    vec![Scalar::Utf8("b".to_owned()), Scalar::Utf8("a".to_owned())],
                ),
                ("t", vec![1.into(), 2.into()]),
                ("v", vec![10.into(), 20.into()]),
            ],
        )
        .unwrap()
        .with_column(
            "g",
            Column::from_categorical_codes(
                vec![1, 0],
                fp_types::CategoricalMetadata {
                    categories: vec![
                        Scalar::Utf8("a".to_owned()),
                        Scalar::Utf8("b".to_owned()),
                        Scalar::Utf8("c".to_owned()),
                    ],
                    ordered: false,
                },
            ),
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(
            &["t", "w"],
            vec![
                ("t", vec![2.into(), 3.into()]),
                ("w", vec![200.into(), 300.into()]),
            ],
        )
        .unwrap();
        let result = super::merge_ordered_grouped_with_options(
            &left,
            &right,
            &["t"],
            &["t"],
            JoinType::Outer,
            None,
            &super::MergeOrderedGroupBy::Left(vec!["g".to_owned()]),
            super::MergeExecutionOptions::default(),
        )
        .unwrap();
        assert_eq!(
            result.columns["g"]
                .values()
                .iter()
                .map(Scalar::as_str)
                .collect::<Vec<_>>(),
            vec![
                Some("b"),
                Some("b"),
                Some("b"),
                Some("a"),
                Some("a"),
                Some("c"),
                Some("c")
            ]
        );
        assert_eq!(
            result.columns["t"].values(),
            &[
                1.into(),
                2.into(),
                3.into(),
                2.into(),
                3.into(),
                2.into(),
                3.into()
            ]
        );
        assert_eq!(result.columns["g"].dtype(), DType::Utf8);
        assert!(
            result.columns["v"].values()[5..]
                .iter()
                .all(Scalar::is_missing)
        );
    }

    #[test]
    fn merge_ordered_grouped_rejects_absent_or_empty_groups_u6p7i() {
        let left = fp_frame::DataFrame::from_dict(
            &["g", "t"],
            vec![
                (
                    "g",
                    vec![Scalar::Null(NullKind::Null), Scalar::Null(NullKind::NaN)],
                ),
                ("t", vec![1.into(), 3.into()]),
            ],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict(&["t"], vec![("t", vec![2.into()])]).unwrap();
        for (names, expected) in [
            (vec!["g".to_owned()], "No objects to concatenate"),
            (vec![], "No group keys passed!"),
            (vec!["missing".to_owned()], "missing key column 'missing'"),
        ] {
            let error = super::merge_ordered_grouped_with_options(
                &left,
                &right,
                &["t"],
                &["t"],
                JoinType::Outer,
                None,
                &super::MergeOrderedGroupBy::Left(names),
                super::MergeExecutionOptions::default(),
            )
            .expect_err("invalid group selection");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn merge_ordered_invalid_fill_method_errors() {
        let left = fp_frame::DataFrame::from_dict(
            &["date", "left_val"],
            vec![
                ("date", vec![Scalar::Int64(1)]),
                ("left_val", vec![Scalar::Int64(10)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["date", "right_val"],
            vec![
                ("date", vec![Scalar::Int64(2)]),
                ("right_val", vec![Scalar::Int64(200)]),
            ],
        )
        .unwrap();

        let err = super::merge_ordered(&left, &right, &["date"], Some("sideways"))
            .expect_err("invalid fill method should error");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message.contains("fill_method must be 'ffill' or None")
        ));
    }

    #[test]
    fn merge_ordered_rejects_bfill_like_pandas() {
        let left = fp_frame::DataFrame::from_dict(
            &["date", "left_val"],
            vec![
                ("date", vec![Scalar::Int64(1), Scalar::Int64(3)]),
                ("left_val", vec![Scalar::Int64(10), Scalar::Int64(30)]),
            ],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict(
            &["date", "right_val"],
            vec![
                ("date", vec![Scalar::Int64(2), Scalar::Int64(3)]),
                ("right_val", vec![Scalar::Int64(200), Scalar::Int64(300)]),
            ],
        )
        .unwrap();

        let err = super::merge_ordered(&left, &right, &["date"], Some("bfill"))
            .expect_err("pandas only accepts fill_method='ffill' or None");
        assert!(matches!(
            err,
            super::JoinError::Frame(fp_frame::FrameError::CompatibilityRejected(message))
                if message.contains("fill_method must be 'ffill' or None")
        ));
    }

    // ── join() pandas-named alias (br-frankenpandas-nk54a) ──────────────

    #[test]
    fn dataframe_join_aliases_join_on_index() {
        use std::collections::BTreeMap;

        use fp_columnar::Column;
        use fp_frame::DataFrame;
        use fp_index::Index;
        use fp_types::{DType, Scalar};

        use super::DataFrameMergeExt;

        fn build(name1: &str, name2: &str, vals1: &[i64], vals2: &[i64]) -> DataFrame {
            let mut cols = BTreeMap::new();
            cols.insert(
                name1.to_owned(),
                Column::new(
                    DType::Int64,
                    vals1.iter().map(|v| Scalar::Int64(*v)).collect(),
                )
                .unwrap(),
            );
            cols.insert(
                name2.to_owned(),
                Column::new(
                    DType::Int64,
                    vals2.iter().map(|v| Scalar::Int64(*v)).collect(),
                )
                .unwrap(),
            );
            DataFrame::new_with_column_order(
                Index::new(
                    (0..vals1.len() as i64)
                        .map(fp_index::IndexLabel::Int64)
                        .collect(),
                ),
                cols,
                vec![name1.to_owned(), name2.to_owned()],
            )
            .unwrap()
        }

        let left = build("a", "b", &[10, 20, 30], &[1, 2, 3]);
        let right = build("c", "d", &[100, 200, 300], &[7, 8, 9]);

        let via_join = left.join(&right, super::JoinType::Inner).unwrap();
        let via_join_on_index = left.join_on_index(&right, super::JoinType::Inner).unwrap();

        // Both produce the same MergedDataFrame shape & values.
        let join_keys: Vec<&String> = via_join.columns.keys().collect();
        let idx_keys: Vec<&String> = via_join_on_index.columns.keys().collect();
        assert_eq!(join_keys, idx_keys);
        assert_eq!(via_join.index, via_join_on_index.index);
        for k in via_join.columns.keys() {
            assert_eq!(
                via_join.columns.get(k).unwrap().values(),
                via_join_on_index.columns.get(k).unwrap().values(),
                "column {k} differs"
            );
        }
    }

    /// The branch-free ordered outer merge answers the three-way merge's
    /// positions - interleaved, equal and disjoint keys, either side
    /// exhausted first, an empty side (br-frankenpandas-m3z4g). NEGATIVE:
    /// a key that is not strictly increasing takes no ordered merge.
    #[test]
    fn ordered_outer_positions_match_the_three_way_merge_m3z4g() {
        type Positions = (Vec<Option<usize>>, Vec<Option<usize>>);
        let reference = |left: &[i64], right: &[i64]| -> Positions {
            let (mut l, mut r) = (0, 0);
            let (mut out_left, mut out_right) = (Vec::new(), Vec::new());
            while l < left.len() || r < right.len() {
                let take_left = r == right.len() || (l < left.len() && left[l] <= right[r]);
                let take_right = l == left.len() || (r < right.len() && right[r] <= left[l]);
                out_left.push(take_left.then_some(l));
                out_right.push(take_right.then_some(r));
                l += usize::from(take_left);
                r += usize::from(take_right);
            }
            (out_left, out_right)
        };
        let twos: Vec<i64> = (0..40).map(|k| k * 2).collect();
        let threes: Vec<i64> = (0..40).map(|k| k * 3).collect();
        let late: Vec<i64> = (100..110).collect();
        let cases: [(&[i64], &[i64]); 6] = [
            (&twos, &threes),
            (&threes, &twos),
            (&twos, &twos),
            (&twos, &late),
            (&late, &twos),
            (&twos, &[]),
        ];
        for (left, right) in cases {
            let got = ordered_unique_int64_outer_positions(
                &Column::from_i64_values(left.to_vec()),
                &Column::from_i64_values(right.to_vec()),
            );
            assert_eq!(got, Some(reference(left, right)), "{left:?} {right:?}");
        }
        let repeated = Column::from_i64_values(vec![1, 2, 2, 3]);
        assert!(
            ordered_unique_int64_outer_positions(&repeated, &Column::from_i64_values(vec![1]))
                .is_none()
        );
    }

    #[test]
    fn ordered_join_positions_match_set_union_and_lookup_for_every_subset() {
        let keys = [i64::MIN, -17, 0, 2, 51, i64::MAX];
        let subsets: Vec<Vec<i64>> = (0..1 << keys.len())
            .map(|mask| {
                keys.iter()
                    .enumerate()
                    .filter_map(|(i, &key)| (mask & (1 << i) != 0).then_some(key))
                    .collect()
            })
            .collect();
        for left in &subsets {
            for right in &subsets {
                let l = Column::from_i64_values(left.clone());
                let r = Column::from_i64_values(right.clone());
                let lookup = |keys: &[i64], side: &[i64]| -> Vec<Option<usize>> {
                    keys.iter()
                        .map(|key| side.binary_search(key).ok())
                        .collect()
                };
                let union: Vec<_> = keys
                    .into_iter()
                    .filter(|key| left.contains(key) || right.contains(key))
                    .collect();
                assert_eq!(
                    super::ordered_unique_int64_left_match_positions(&l, &r),
                    Some(lookup(left, right))
                );
                assert_eq!(
                    super::ordered_unique_int64_right_match_positions(&l, &r),
                    Some(lookup(right, left))
                );
                assert_eq!(
                    ordered_unique_int64_outer_positions(&l, &r),
                    Some((lookup(&union, left), lookup(&union, right)))
                );
            }
        }
    }
}

#[cfg(test)]
mod typed_validate_cardinality_uza04 {
    //! `validate=` must stop costing the whole fast-path family.
    //!
    //! br-frankenpandas-uza04. `validate_merge_cardinality` lives in exactly
    //! one place — the generic `collect_composite_keys` branch — so
    //! `validate_mode_allows_fast_positions` returned false for every enforcing
    //! mode purely to route execution there. Asking for a cardinality guarantee
    //! therefore disabled `dense_packed_int64_inner_positions`, the typed
    //! two-key and multi-key position paths, and the single-key inner/left
    //! shortcuts, and additionally built a `Vec<CompositeJoinKey>` off
    //! `column.values()[row]` on both sides.
    //!
    //! `typed_validate_merge_cardinality` settles the common shape (one
    //! all-valid Int64 key) off the raw buffer, so a PASSING validation lets
    //! the merge take the same path it would have taken with no `validate=`.
    //! These tests pin the two things that has to preserve: the rejections, and
    //! the output.

    use fp_columnar::Column;
    use fp_frame::DataFrame;
    use fp_index::Index;
    use fp_types::{NullKind, Scalar};

    use super::{
        JoinType, MergeExecutionOptions, MergeValidateMode, merge_dataframes_on_with,
        merge_dataframes_on_with_options, typed_single_int64_key_has_duplicates,
    };

    fn int_frame(name: &str, keys: Vec<i64>, payload: Vec<i64>) -> DataFrame {
        let index = Index::new_known_unique_int64_unit_range(0, keys.len());
        DataFrame::new_with_column_order(
            index,
            std::collections::BTreeMap::from([
                ("id".to_owned(), Column::from_i64_values(keys)),
                (name.to_owned(), Column::from_i64_values(payload)),
            ]),
            vec!["id".to_owned(), name.to_owned()],
        )
        .expect("typed int frame")
    }

    fn merge(
        left: &DataFrame,
        right: &DataFrame,
        validate: Option<MergeValidateMode>,
    ) -> Result<super::MergedDataFrame, super::JoinError> {
        merge_dataframes_on_with_options(
            left,
            right,
            &["id"],
            &["id"],
            JoinType::Inner,
            MergeExecutionOptions {
                validate_mode: validate,
                ..MergeExecutionOptions::default()
            },
        )
    }

    /// THE DUPLICATE-KEY NEGATIVE CASE. The typed checker is now what rejects a
    /// non-unique left key under `one_to_many`, so it has to reject with the
    /// same message the generic checker produced — a caller cannot tell which
    /// one ran.
    #[test]
    fn duplicate_left_keys_still_reject_under_one_to_many_uza04() {
        let left = int_frame("left_v", vec![1, 2, 2, 3], vec![10, 20, 21, 30]);
        let right = int_frame("right_v", vec![1, 2, 3], vec![100, 200, 300]);
        let error = merge(&left, &right, Some(MergeValidateMode::OneToMany))
            .expect_err("duplicate left keys must be rejected");
        assert!(
            format!("{error}")
                .contains("merge validate='one_to_many' failed: left keys are not unique"),
            "message must match the generic checker exactly, got: {error}"
        );
    }

    #[test]
    fn duplicate_right_keys_still_reject_under_many_to_one_uza04() {
        let left = int_frame("left_v", vec![1, 2, 3], vec![10, 20, 30]);
        let right = int_frame("right_v", vec![1, 2, 2], vec![100, 200, 201]);
        let error = merge(&left, &right, Some(MergeValidateMode::ManyToOne))
            .expect_err("duplicate right keys must be rejected");
        assert!(
            format!("{error}")
                .contains("merge validate='many_to_one' failed: right keys are not unique"),
            "message must match the generic checker exactly, got: {error}"
        );
    }

    /// PRECEDENCE. With BOTH sides duplicated under `one_to_one`, pandas —
    /// and the generic checker — name BOTH sides ('not unique in either left
    /// or right dataset'; this pinned a left-first report pandas 2.2.3 does
    /// not make, z6jxh). The typed checker must not answer from whichever
    /// side it happened to inspect first.
    #[test]
    fn one_to_one_names_both_sides_when_both_repeat_uza04() {
        let left = int_frame("left_v", vec![1, 1, 2], vec![10, 11, 20]);
        let right = int_frame("right_v", vec![1, 1, 2], vec![100, 101, 200]);
        let error = merge(&left, &right, Some(MergeValidateMode::OneToOne))
            .expect_err("both sides duplicated must be rejected");
        let message = format!("{error}");
        assert!(
            message.contains("left and right keys are not unique"),
            "both sides must be named, got: {message}"
        );
    }

    #[test]
    fn one_to_one_still_catches_a_right_only_duplicate_uza04() {
        let left = int_frame("left_v", vec![1, 2, 3], vec![10, 20, 30]);
        let right = int_frame("right_v", vec![1, 2, 2], vec![100, 200, 201]);
        let error = merge(&left, &right, Some(MergeValidateMode::OneToOne))
            .expect_err("right duplicate must be rejected");
        assert!(
            format!("{error}")
                .contains("merge validate='one_to_one' failed: right keys are not unique"),
            "got: {error}"
        );
    }

    /// THE SAFETY PROPERTY OF THE WHOLE LEVER: a validation that PASSES must
    /// leave the merge output byte-identical to the unvalidated merge, because
    /// it now takes the same fast path. If enabling those paths changed row
    /// order, pairing, or column content, this is what catches it.
    #[test]
    fn a_passing_validation_produces_the_unvalidated_output_uza04() {
        let left = int_frame("left_v", vec![5, 1, 4, 2, 3], vec![50, 10, 40, 20, 30]);
        let right = int_frame("right_v", vec![3, 1, 2, 9], vec![300, 100, 200, 900]);

        let unvalidated = merge(&left, &right, None).expect("plain merge");
        for mode in [
            MergeValidateMode::OneToOne,
            MergeValidateMode::OneToMany,
            MergeValidateMode::ManyToOne,
            MergeValidateMode::ManyToMany,
        ] {
            let validated = merge(&left, &right, Some(mode)).expect("validation should pass");
            assert_eq!(
                validated.index.len(),
                unvalidated.index.len(),
                "{mode:?}: row count changed"
            );
            assert_eq!(
                validated.column_order, unvalidated.column_order,
                "{mode:?}: column order changed"
            );
            for name in ["id", "left_v", "right_v"] {
                assert_eq!(
                    validated.columns.get(name).expect("column").values(),
                    unvalidated.columns.get(name).expect("column").values(),
                    "{mode:?}: column {name} differs from the unvalidated merge"
                );
            }
        }
    }

    /// NON-VACUITY, both directions. Every assertion above would still pass if
    /// the typed checker declined everything and the generic path did all the
    /// work — the lever would simply not exist.
    #[test]
    fn the_typed_checker_fires_on_typed_keys_and_declines_otherwise_uza04() {
        let unique = Column::from_i64_values(vec![1, 2, 3]);
        assert_eq!(
            typed_single_int64_key_has_duplicates(&[&unique]),
            Some(false),
            "an all-valid Int64 key must be answered typed"
        );
        let duplicated = Column::from_i64_values(vec![1, 2, 2]);
        assert_eq!(
            typed_single_int64_key_has_duplicates(&[&duplicated]),
            Some(true),
            "and duplicates must be seen"
        );

        // A key with a missing value has no contiguous all-valid buffer, so the
        // typed checker declines and null-key duplicate semantics stay owned by
        // the generic path.
        let nullable = Column::from_values(vec![
            Scalar::Int64(1),
            Scalar::Null(NullKind::Null),
            Scalar::Int64(3),
        ])
        .expect("nullable int column");
        assert_eq!(
            typed_single_int64_key_has_duplicates(&[&nullable]),
            None,
            "a nullable key must decline"
        );

        // Utf8 keys decline too (this lever is Int64-only for now).
        let text = Column::from_values(vec![
            Scalar::Utf8("a".to_owned()),
            Scalar::Utf8("b".to_owned()),
        ])
        .expect("utf8 column");
        assert_eq!(
            typed_single_int64_key_has_duplicates(&[&text]),
            None,
            "a Utf8 key must decline"
        );

        // Multi-key merges decline: the composite question is not this one.
        assert_eq!(
            typed_single_int64_key_has_duplicates(&[&unique, &duplicated]),
            None,
            "more than one key column must decline"
        );
    }

    /// A shape the typed checker DECLINES must still be validated — the generic
    /// path has to keep running for it. A nullable left key with a repeated
    /// value under `one_to_many` is the case that would silently start passing
    /// if the skip flag were set too broadly.
    #[test]
    fn a_declined_shape_is_still_validated_by_the_generic_path_uza04() {
        let index = Index::new_known_unique_int64_unit_range(0, 3);
        let left = DataFrame::new_with_column_order(
            index,
            std::collections::BTreeMap::from([
                (
                    "id".to_owned(),
                    Column::from_values(vec![
                        Scalar::Int64(1),
                        Scalar::Int64(1),
                        Scalar::Null(NullKind::Null),
                    ])
                    .expect("nullable id column"),
                ),
                (
                    "left_v".to_owned(),
                    Column::from_i64_values(vec![10, 11, 30]),
                ),
            ]),
            vec!["id".to_owned(), "left_v".to_owned()],
        )
        .expect("nullable left frame");
        let right = int_frame("right_v", vec![1, 2, 3], vec![100, 200, 300]);

        let error = merge(&left, &right, Some(MergeValidateMode::OneToMany))
            .expect_err("a duplicated nullable left key must still be rejected");
        assert!(
            format!("{error}").contains("left keys are not unique"),
            "the generic checker must still own declined shapes, got: {error}"
        );
    }

    #[test]
    fn merge_suffix_collision_preserves_duplicate_columns() {
        let left = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("key", vec![Scalar::Int64(1)]),
                ("a", vec![Scalar::Int64(10)]),
                ("a_y", vec![Scalar::Int64(20)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("key", vec![Scalar::Int64(1)]),
                ("a", vec![Scalar::Int64(30)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let options = MergeExecutionOptions {
            suffixes: Some([Some("_x".to_string()), Some("_y".to_string())]),
            ..MergeExecutionOptions::default()
        };

        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["key"],
            &["key"],
            JoinType::Inner,
            options,
        )
        .expect("merge with suffix collision should succeed and produce duplicate columns");

        assert_eq!(
            merged.column_order,
            vec![
                "key".to_string(),
                "a_x".to_string(),
                "a_y".to_string(),
                "a_y".to_string()
            ]
        );
        assert_eq!(merged.columns.occurrences("a_y"), 2);
        assert_eq!(
            merged.columns.column_at(2).unwrap().values(),
            &[Scalar::Int64(20)]
        );
        assert_eq!(
            merged.columns.column_at(3).unwrap().values(),
            &[Scalar::Int64(30)]
        );
    }

    #[test]
    fn merge_suffixes_intra_frame_duplicate_rejected() {
        // Left side collision: left has val and val_L, suffix _L produces duplicate val_L
        let left = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
                ("val_L", vec![Scalar::Int64(77)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let right = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(100)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let options = MergeExecutionOptions {
            suffixes: Some([Some("_L".to_string()), Some("_R".to_string())]),
            ..MergeExecutionOptions::default()
        };

        let err = merge_dataframes_on_with_options(
            &left,
            &right,
            &["id"],
            &["id"],
            JoinType::Inner,
            options.clone(),
        )
        .expect_err("merge causing duplicate column within left must be rejected");

        assert!(
            format!("{err}").contains("duplicate columns {'val_L'}"),
            "expected duplicate columns error, got: {err}"
        );

        // Right side collision: right has val and val_R, suffix _R produces duplicate val_R
        let right_with_dup = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(100)]),
                ("val_R", vec![Scalar::Int64(88)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let left_simple = fp_frame::DataFrame::from_dict_with_index(
            vec![
                ("id", vec![Scalar::Int64(1)]),
                ("val", vec![Scalar::Int64(10)]),
            ],
            vec![0_i64.into()],
        )
        .unwrap();

        let err_r = merge_dataframes_on_with_options(
            &left_simple,
            &right_with_dup,
            &["id"],
            &["id"],
            JoinType::Inner,
            options,
        )
        .expect_err("merge causing duplicate column within right must be rejected");

        assert!(
            format!("{err_r}").contains("duplicate columns {'val_R'}"),
            "expected duplicate columns error, got: {err_r}"
        );
    }

    #[test]
    fn inner_merge_equal_left_len_with_duplicates_matches_pandas_ml0az() {
        let left = fp_frame::DataFrame::from_dict_with_index(
            vec![
                (
                    "k",
                    vec![
                        Scalar::Int64(2),
                        Scalar::Int64(1),
                        Scalar::Int64(9),
                        Scalar::Int64(2),
                    ],
                ),
                (
                    "lv",
                    vec![
                        Scalar::Int64(10),
                        Scalar::Int64(20),
                        Scalar::Int64(30),
                        Scalar::Int64(40),
                    ],
                ),
            ],
            vec![0_i64.into(), 1_i64.into(), 2_i64.into(), 3_i64.into()],
        )
        .unwrap();
        let right = fp_frame::DataFrame::from_dict_with_index(
            vec![
                (
                    "k",
                    vec![Scalar::Int64(1), Scalar::Int64(1), Scalar::Int64(2)],
                ),
                (
                    "rv",
                    vec![Scalar::Int64(100), Scalar::Int64(200), Scalar::Int64(300)],
                ),
            ],
            vec![0_i64.into(), 1_i64.into(), 2_i64.into()],
        )
        .unwrap();

        let merged =
            merge_dataframes_on_with(&left, &right, &["k"], &["k"], JoinType::Inner).unwrap();
        assert_eq!(
            merged.columns.get("k").unwrap().values(),
            &[
                Scalar::Int64(2),
                Scalar::Int64(1),
                Scalar::Int64(1),
                Scalar::Int64(2),
            ]
        );
        assert_eq!(
            merged.columns.get("lv").unwrap().values(),
            &[
                Scalar::Int64(10),
                Scalar::Int64(20),
                Scalar::Int64(20),
                Scalar::Int64(40),
            ]
        );
        assert_eq!(
            merged.columns.get("rv").unwrap().values(),
            &[
                Scalar::Int64(300),
                Scalar::Int64(100),
                Scalar::Int64(200),
                Scalar::Int64(300),
            ]
        );
    }
}

#[cfg(test)]
mod extension_join_key_tests {
    use fp_columnar::Column;
    use fp_frame::{ColumnStore, DataFrame};
    use fp_index::Index;
    use fp_types::{DType, Interval, IntervalClosed, NullKind, Period, PeriodFreq, Scalar};

    use super::{
        JoinType, MergeExecutionOptions, MergeValidateMode, MergedDataFrame, merge_dataframes,
        merge_dataframes_on_with_options,
    };

    type KeyFactory = fn(i32) -> Scalar;

    fn frame(keys: Vec<Scalar>, dtype: DType, side: &str) -> DataFrame {
        frame_column(Column::new(dtype, keys).unwrap(), side)
    }

    fn frame_column(keys: Column, side: &str) -> DataFrame {
        let len = keys.len();
        let rows = (0..len)
            .map(|row| i64::try_from(row).expect("small fixture"))
            .collect();
        DataFrame::new_with_column_order(
            Index::new_known_unique_int64_unit_range(0, len),
            ColumnStore::from_pairs([
                ("key".to_owned(), keys),
                (side.to_owned(), Column::from_i64_values(rows)),
            ]),
            vec!["key".to_owned(), side.to_owned()],
        )
        .unwrap()
    }

    fn row_pairs(merged: &MergedDataFrame) -> Vec<(Option<f64>, Option<f64>)> {
        let row = |value: &Scalar| {
            if value.is_missing() {
                None
            } else {
                Some(value.to_f64().unwrap())
            }
        };
        merged.columns["left_row"]
            .values()
            .iter()
            .zip(merged.columns["right_row"].values())
            .map(|(left, right)| (row(left), row(right)))
            .collect()
    }

    fn period(ordinal: i32) -> Scalar {
        Scalar::Period(Period::new(i64::from(ordinal), PeriodFreq::Monthly))
    }

    fn interval(left: i32) -> Scalar {
        Scalar::Interval(Interval::new(
            f64::from(left),
            f64::from(left) + 1.0,
            IntervalClosed::Right,
        ))
    }

    fn assert_join_values(dtype: DType, key: fn(i32) -> Scalar, missing: Scalar) {
        let left = frame(
            vec![key(2), key(0), key(2), missing.clone()],
            dtype.clone(),
            "left_row",
        );
        let right = frame(
            vec![key(1), key(2), missing, key(2)],
            dtype.clone(),
            "right_row",
        );
        // Recorded from the live pandas 2.2.3 oracle: keep the duplicate
        // product, and match a missing key only to the other missing key.
        let cases = [
            (
                JoinType::Inner,
                vec![
                    (Some(0.0), Some(1.0)),
                    (Some(0.0), Some(3.0)),
                    (Some(2.0), Some(1.0)),
                    (Some(2.0), Some(3.0)),
                    (Some(3.0), Some(2.0)),
                ],
            ),
            (
                JoinType::Left,
                vec![
                    (Some(0.0), Some(1.0)),
                    (Some(0.0), Some(3.0)),
                    (Some(1.0), None),
                    (Some(2.0), Some(1.0)),
                    (Some(2.0), Some(3.0)),
                    (Some(3.0), Some(2.0)),
                ],
            ),
            (
                JoinType::Right,
                vec![
                    (None, Some(0.0)),
                    (Some(0.0), Some(1.0)),
                    (Some(2.0), Some(1.0)),
                    (Some(3.0), Some(2.0)),
                    (Some(0.0), Some(3.0)),
                    (Some(2.0), Some(3.0)),
                ],
            ),
        ];
        for (how, expected) in cases {
            let merged = merge_dataframes_on_with_options(
                &left,
                &right,
                &["key"],
                &["key"],
                how,
                MergeExecutionOptions::default(),
            )
            .unwrap();
            assert_eq!(row_pairs(&merged), expected, "{dtype:?} {how:?}");
        }
        // Exercise the independent single-key shortcut too.
        let shortcut = merge_dataframes(&left, &right, "key", JoinType::Inner).unwrap();
        assert_eq!(shortcut.index.len(), 5);

        // With no missing keys, outer/sort=True must order by the actual
        // Period ordinals or Interval endpoints, not just the variant tag.
        let left = frame(vec![key(2), key(0), key(2)], dtype.clone(), "left_row");
        let right = frame(vec![key(1), key(2), key(2)], dtype, "right_row");
        for sort in [false, true] {
            let merged = merge_dataframes_on_with_options(
                &left,
                &right,
                &["key"],
                &["key"],
                JoinType::Outer,
                MergeExecutionOptions {
                    sort,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                row_pairs(&merged),
                vec![
                    (Some(1.0), None),
                    (None, Some(0.0)),
                    (Some(0.0), Some(1.0)),
                    (Some(0.0), Some(2.0)),
                    (Some(2.0), Some(1.0)),
                    (Some(2.0), Some(2.0)),
                ]
            );
        }
    }

    #[test]
    fn period_keys_preserve_values_duplicates_and_nat() {
        assert_join_values(
            DType::Period,
            period,
            Scalar::Period(Period::new(i64::MIN, PeriodFreq::Monthly)),
        );
    }

    #[test]
    fn interval_keys_preserve_values_duplicates_and_missing() {
        assert_join_values(DType::Interval, interval, Scalar::Null(NullKind::NaN));
    }

    #[test]
    fn sorted_temporal_merges_put_nat_first_and_keep_duplicate_order() {
        let families: [(DType, KeyFactory); 3] = [
            (DType::Period, period),
            (DType::Timedelta64, |value| {
                Scalar::Timedelta64(i64::from(value))
            }),
            (DType::Datetime64 { tz: None }, |value| {
                Scalar::Datetime64(i64::from(value))
            }),
        ];
        for (dtype, key) in families {
            let left = frame(
                vec![key(2), key(0), key(2), Scalar::Null(NullKind::NaT)],
                dtype.clone(),
                "left_row",
            );
            let right = frame(
                vec![key(1), key(2), Scalar::Null(NullKind::NaT), key(2)],
                dtype.clone(),
                "right_row",
            );
            let product = [
                (Some(0.0), Some(1.0)),
                (Some(0.0), Some(3.0)),
                (Some(2.0), Some(1.0)),
                (Some(2.0), Some(3.0)),
            ];
            for how in [
                JoinType::Inner,
                JoinType::Left,
                JoinType::Right,
                JoinType::Outer,
            ] {
                let mut expected = vec![(Some(3.0), Some(2.0))];
                if matches!(how, JoinType::Left | JoinType::Outer) {
                    expected.push((Some(1.0), None));
                }
                if matches!(how, JoinType::Right | JoinType::Outer) {
                    expected.push((None, Some(0.0)));
                }
                if how == JoinType::Right {
                    expected.extend([product[0], product[2], product[1], product[3]]);
                } else {
                    expected.extend(product);
                }
                for sort in [false, true] {
                    if !sort && how != JoinType::Outer {
                        continue;
                    }
                    let merged = merge_dataframes_on_with_options(
                        &left,
                        &right,
                        &["key"],
                        &["key"],
                        how,
                        MergeExecutionOptions {
                            sort,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(row_pairs(&merged), expected, "{dtype:?} {how:?} {sort}");
                }
            }
        }
    }

    #[test]
    fn sorted_non_temporal_merges_keep_missing_last() {
        let families: [(DType, KeyFactory); 2] = [
            (DType::Interval, interval),
            (DType::Float64, |value| Scalar::Float64(f64::from(value))),
        ];
        for (dtype, key) in families {
            let left = frame(
                vec![Scalar::Null(NullKind::NaN), key(1), key(0)],
                dtype.clone(),
                "left_row",
            );
            let right = frame(
                vec![key(0), Scalar::Null(NullKind::NaN), key(2)],
                dtype,
                "right_row",
            );
            let merged = merge_dataframes(&left, &right, "key", JoinType::Outer).unwrap();
            assert_eq!(
                row_pairs(&merged),
                vec![
                    (Some(2.0), Some(0.0)),
                    (Some(1.0), None),
                    (None, Some(2.0)),
                    (Some(0.0), Some(1.0)),
                ]
            );
        }
    }

    #[test]
    fn categorical_merges_use_compatible_left_dictionary_order() {
        for ordered in [false, true] {
            for right_categories in [["c", "b", "a"], ["a", "b", "c"], ["a", "b", "d"]] {
                let left = frame_column(
                    Column::from_categorical_codes(
                        vec![0, 1, -1],
                        fp_types::CategoricalMetadata::new(
                            ["c", "b", "a"].map(|v| Scalar::Utf8(v.to_owned())).to_vec(),
                            ordered,
                        ),
                    ),
                    "left_row",
                );
                let right = frame_column(
                    Column::from_categorical_codes(
                        vec![if right_categories[0] == "c" { 2 } else { 0 }, 1, -1],
                        fp_types::CategoricalMetadata::new(
                            right_categories
                                .map(|v| Scalar::Utf8(v.to_owned()))
                                .to_vec(),
                            ordered,
                        ),
                    ),
                    "right_row",
                );
                let compatible = right_categories == ["c", "b", "a"]
                    || (!ordered && right_categories == ["a", "b", "c"]);
                let expected = if compatible {
                    vec![
                        (Some(2.0), Some(2.0)),
                        (Some(0.0), None),
                        (Some(1.0), Some(1.0)),
                        (None, Some(0.0)),
                    ]
                } else {
                    vec![
                        (None, Some(0.0)),
                        (Some(1.0), Some(1.0)),
                        (Some(0.0), None),
                        (Some(2.0), Some(2.0)),
                    ]
                };
                for sort in [false, true] {
                    let merged = merge_dataframes_on_with_options(
                        &left,
                        &right,
                        &["key"],
                        &["key"],
                        JoinType::Outer,
                        MergeExecutionOptions {
                            sort,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(
                        row_pairs(&merged),
                        expected,
                        "{ordered} {right_categories:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn categorical_numeric_dtype_mismatch_uses_value_order() {
        let left = frame_column(
            Column::from_categorical_codes(
                vec![0, 1, -1],
                fp_types::CategoricalMetadata::new(vec![Scalar::Int64(2), Scalar::Int64(1)], false),
            ),
            "left_row",
        );
        let right = frame_column(
            Column::from_categorical_codes(
                vec![0, 1, -1],
                fp_types::CategoricalMetadata::new(
                    vec![Scalar::Float64(1.0), Scalar::Float64(2.0)],
                    false,
                ),
            ),
            "right_row",
        );
        let merged = merge_dataframes(&left, &right, "key", JoinType::Outer).unwrap();
        assert_eq!(
            row_pairs(&merged),
            vec![
                (Some(1.0), Some(0.0)),
                (Some(0.0), Some(1.0)),
                (Some(2.0), Some(2.0)),
            ]
        );
    }

    #[test]
    fn composite_temporal_sort_places_nat_within_each_prefix() {
        let keys = vec![
            Scalar::Null(NullKind::NaT),
            period(2),
            Scalar::Null(NullKind::NaT),
            period(0),
        ];
        let groups = Column::new(
            DType::Utf8,
            ["b", "a", "a", "b"]
                .map(|v| Scalar::Utf8(v.to_owned()))
                .to_vec(),
        )
        .unwrap();
        let left = frame(keys.clone(), DType::Period, "left_row")
            .with_column("group", groups.clone())
            .unwrap();
        let right = frame(keys, DType::Period, "right_row")
            .with_column("group", groups)
            .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["group", "key"],
            &["group", "key"],
            JoinType::Inner,
            MergeExecutionOptions {
                sort: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            row_pairs(&merged),
            vec![
                (Some(2.0), Some(2.0)),
                (Some(1.0), Some(1.0)),
                (Some(0.0), Some(0.0)),
                (Some(3.0), Some(3.0)),
            ]
        );
    }

    #[test]
    fn extension_keys_validate_real_cardinality() {
        for (dtype, keys) in [
            (DType::Period, vec![period(2), period(0), period(1)]),
            (DType::Interval, vec![interval(2), interval(0), interval(1)]),
        ] {
            let left = frame(keys.clone(), dtype.clone(), "left_row");
            let right = frame(keys.clone(), dtype.clone(), "right_row");
            let options = MergeExecutionOptions {
                validate_mode: Some(MergeValidateMode::OneToOne),
                ..Default::default()
            };
            let merged = merge_dataframes_on_with_options(
                &left,
                &right,
                &["key"],
                &["key"],
                JoinType::Inner,
                options.clone(),
            )
            .unwrap();
            assert_eq!(
                row_pairs(&merged),
                vec![
                    (Some(0.0), Some(0.0)),
                    (Some(1.0), Some(1.0)),
                    (Some(2.0), Some(2.0)),
                ]
            );
            let repeated = frame(vec![keys[0].clone(), keys[0].clone()], dtype, "right_row");
            assert!(
                merge_dataframes_on_with_options(
                    &left,
                    &repeated,
                    &["key"],
                    &["key"],
                    JoinType::Inner,
                    options,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn period_keys_include_frequency() {
        let left = frame(vec![period(0)], DType::Period, "left_row");
        let right = frame(
            vec![Scalar::Period(Period::new(0, PeriodFreq::Daily))],
            DType::Period,
            "right_row",
        );
        let merged = merge_dataframes(&left, &right, "key", JoinType::Inner).unwrap();
        assert!(
            merged.index.is_empty(),
            "equal ordinals on different frequency axes must not match"
        );
    }

    #[test]
    fn interval_keys_match_numeric_endpoints_and_distinguish_closedness() {
        let integer = Interval::new(-0.0, 1.0, IntervalClosed::Right).with_int_endpoints();
        let left = frame(vec![Scalar::Interval(integer)], DType::Interval, "left_row");
        let right = frame(
            vec![
                Scalar::Interval(Interval::new(0.0, 1.0, IntervalClosed::Left)),
                interval(0),
            ],
            DType::Interval,
            "right_row",
        );
        let merged = merge_dataframes(&left, &right, "key", JoinType::Inner).unwrap();
        assert_eq!(row_pairs(&merged), vec![(Some(0.0), Some(1.0))]);
    }

    #[test]
    fn interval_sort_uses_closed_spelling_when_endpoints_tie() {
        let keys = [
            IntervalClosed::Right,
            IntervalClosed::Left,
            IntervalClosed::Both,
            IntervalClosed::Neither,
        ]
        .map(|closed| Scalar::Interval(Interval::new(0.0, 1.0, closed)));
        let left = frame(keys.to_vec(), DType::Interval, "left_row");
        let right = frame(keys.to_vec(), DType::Interval, "right_row");
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["key"],
            &["key"],
            JoinType::Inner,
            MergeExecutionOptions {
                sort: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            row_pairs(&merged),
            vec![
                (Some(2.0), Some(2.0)),
                (Some(1.0), Some(1.0)),
                (Some(3.0), Some(3.0)),
                (Some(0.0), Some(0.0)),
            ]
        );
    }

    #[test]
    fn extension_key_order_is_transitive_with_floats_and_strings() {
        let keys = [
            Scalar::Int64(0),
            Scalar::Float64(0.5),
            Scalar::Utf8("key".to_owned()),
            period(0),
            interval(0),
        ]
        .map(|value| super::scalar_to_key_component(&value));
        for left in &keys {
            for middle in &keys {
                for right in &keys {
                    if left < middle && middle < right {
                        assert!(
                            left < right,
                            "non-transitive join keys: {left:?} < {middle:?} < {right:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn composite_keys_keep_each_extension_component() {
        let left = frame(
            vec![period(0), period(0), period(1)],
            DType::Period,
            "left_row",
        )
        .with_column(
            "span",
            Column::new(DType::Interval, vec![interval(0), interval(1), interval(0)]).unwrap(),
        )
        .unwrap();
        let right = frame(
            vec![period(0), period(1), period(1)],
            DType::Period,
            "right_row",
        )
        .with_column(
            "span",
            Column::new(DType::Interval, vec![interval(1), interval(0), interval(2)]).unwrap(),
        )
        .unwrap();
        let merged = merge_dataframes_on_with_options(
            &left,
            &right,
            &["key", "span"],
            &["key", "span"],
            JoinType::Inner,
            MergeExecutionOptions::default(),
        )
        .unwrap();
        assert_eq!(
            row_pairs(&merged),
            vec![(Some(1.0), Some(0.0)), (Some(2.0), Some(1.0))]
        );
    }
}

#[cfg(test)]
mod asof_indexer_contract_tests {
    use std::collections::BTreeMap;

    use fp_columnar::Column;
    use fp_frame::DataFrame;
    use fp_index::Index;
    use fp_types::Scalar;

    use super::{AsofDirection, MergeAsofOptions, merge_asof_on_with_indexer};

    #[test]
    fn source_indexer_matches_emitted_rows_for_simple_and_grouped_exact_integer_keys() {
        let base = (1_i64 << 53) + 1;
        let left = DataFrame::new(
            Index::from_range(0, 3, 1),
            BTreeMap::from([
                (
                    "time".to_owned(),
                    Column::from_i64_values_owned(vec![base + 1, base + 3, base + 5]),
                ),
                (
                    "group".to_owned(),
                    Column::from_values(vec![
                        Scalar::from("a"),
                        Scalar::from("b"),
                        Scalar::from("a"),
                    ])
                    .unwrap(),
                ),
            ]),
        )
        .unwrap();
        let right = DataFrame::new(
            Index::from_range(0, 3, 1),
            BTreeMap::from([
                (
                    "tick".to_owned(),
                    Column::from_i64_values_owned(vec![base + 2, base + 3, base + 4]),
                ),
                (
                    "bucket".to_owned(),
                    Column::from_values(vec![
                        Scalar::from("a"),
                        Scalar::from("a"),
                        Scalar::from("b"),
                    ])
                    .unwrap(),
                ),
                (
                    "right_row".to_owned(),
                    Column::from_i64_values_owned(vec![100, 101, 102]),
                ),
            ]),
        )
        .unwrap();
        for grouped in [false, true] {
            for (direction, simple, groups) in [
                (
                    AsofDirection::Backward,
                    [None, Some(1), Some(2)],
                    [None, None, Some(1)],
                ),
                (
                    AsofDirection::Forward,
                    [Some(0), Some(1), None],
                    [Some(0), Some(2), None],
                ),
                (
                    AsofDirection::Nearest,
                    [Some(0), Some(1), Some(2)],
                    [Some(0), Some(2), Some(1)],
                ),
            ] {
                let options = MergeAsofOptions {
                    left_by: grouped.then(|| vec!["group".to_owned()]),
                    right_by: grouped.then(|| vec!["bucket".to_owned()]),
                    ..MergeAsofOptions::new()
                };
                let (merged, positions) =
                    merge_asof_on_with_indexer(&left, &right, "time", "tick", direction, options)
                        .unwrap();
                assert_eq!(
                    positions.as_slice(),
                    if grouped { &groups } else { &simple }
                );
                assert_eq!(merged.columns["time"], left.columns()["time"]);
                for (row, position) in positions.iter().enumerate() {
                    let actual = merged.columns["right_row"].scalar_at(row).unwrap();
                    match position {
                        Some(source) => assert_eq!(
                            actual.to_f64().unwrap(),
                            100.0 + f64::from(u32::try_from(*source).unwrap())
                        ),
                        None => assert!(actual.is_missing()),
                    }
                }
            }
        }
    }
}
