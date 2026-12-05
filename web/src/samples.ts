// The tables and example lines the figures start from, shared by the build, the tests and the
// figures in the browser.
import bench from "./data/bench.json";
import penguinsCsv from "./data/penguins.csv" with { type: "text" };

/** Twelve orders over four days; order 4 has no unit count, which read_csv turns into NaN. */
export const orders = `day,region,product,units,price
1,north,apple,12,0.5
1,south,pear,7,0.75
1,east,fig,3,2.0
2,north,pear,,0.75
2,west,apple,20,0.5
2,south,apple,9,0.5
3,east,pear,14,0.75
3,north,fig,5,2.0
3,west,pear,11,0.75
4,north,fig,8,2.0
4,east,apple,16,0.5
4,west,apple,6,0.5`;

export const regions = `region,manager,target
north,Ana,60
south,Ben,70
east,Chi,80
west,Dee,50`;

/**
 * Palmer Penguins: 344 penguins measured at Palmer Station, Antarctica, 2007 to 2009. Real data
 * with real gaps (two birds have no measurements, eleven no recorded sex). CC0, from Horst, Hill and
 * Gorman's palmerpenguins package (https://allisonhorst.github.io/palmerpenguins/).
 */
export const penguins = penguinsCsv.trim();

/** FrankenPandas' own certified benchmark lanes against pandas, from src/data/bench.json. */
export const lanes = [
  "workload,category,size,dtype,ratio,fp_us,pandas_us,threads",
  ...bench.lanes.map((l) => [l.workload, l.category, l.size, l.dtype, l.ratio, l.fp_us, l.pd_us, l.fp_threads].join(",")),
].join("\n");

export const tables = { df: orders, regions, penguins, lanes };

export interface Example {
  /** The label on the button. */
  label: string;
  code: string;
}

/** The playground's buttons: one line of everyday pandas each, touching different parts of the library. */
export const playExamples: Example[] = [
  { label: "filter + groupby", code: `df.query("units > 6").groupby("region").agg(total=("units", "sum"), orders=("units", "count"))` },
  { label: "pivot_table", code: `df.pivot_table(values="units", index="region", columns="product", aggfunc="sum")` },
  { label: "merge", code: `df.merge(regions, on="region").groupby("manager")["units"].sum()` },
  { label: "describe", code: `df["units"].describe()` },
  { label: "rolling", code: `df["units"].rolling(3).mean()` },
  { label: "top 3 orders", code: `df.sort_values("units", ascending=False).head(3)` },
  { label: "eval", code: `df.eval("units * price")` },
  { label: "fill the gap", code: `df.fillna(0).groupby("day")["units"].sum()` },
  { label: "melt", code: `df.head(3).melt(id_vars=["region"], value_vars=["units", "price"])` },
  { label: "string methods", code: `df["region"].str.upper().value_counts()` },
  { label: "correlation", code: `df[["day", "units", "price"]].corr()` },
  { label: "a mistake", code: `df.groupby("regoin").sum()` },
];

export interface AlignPreset {
  label: string;
  left: { index: (string | number)[]; values: (number | null)[] };
  right: { index: (string | number)[]; values: (number | null)[] };
}

export const alignPresets: AlignPreset[] = [
  { label: "partial overlap", left: { index: ["a", "b", "c"], values: [1, 2, 3] }, right: { index: ["b", "c", "d"], values: [10, 20, 30] } },
  { label: "repeated label", left: { index: ["a", "b", "b"], values: [1, 2, 3] }, right: { index: ["b", "c"], values: [10, 20] } },
  { label: "same labels, new order", left: { index: ["a", "b", "c"], values: [1, 2, 3] }, right: { index: ["c", "a", "b"], values: [30, 10, 20] } },
  { label: "no overlap", left: { index: ["a", "b"], values: [1, 2] }, right: { index: ["x", "y"], values: [10, 20] } },
];

/** Operations the proof figure replays, by the order they appear in its menu. */
export const replayOps = [
  "series_add",
  "series_sub",
  "series_mul",
  "series_div",
  "series_value_counts",
  "series_isnull",
  "series_isna",
  "series_notna",
  "series_notnull",
  "series_between",
  "dataframe_head",
  "dataframe_tail",
  "dataframe_sort_values",
  "dataframe_merge",
];

/** Packet fields the page's replay reads; a packet that sets any other field is left to the CI harness. */
export const replayFields = new Set([
  "packet_id", "case_id", "mode", "operation", "fixture_provenance", "oracle_source", "requirement_level",
  "left", "right", "frame", "frame_right", "expected_series", "expected_frame", "expected_error_contains",
  "join_type", "merge_on", "head_n", "tail_n", "sort_column", "sort_ascending", "value_counts_normalize",
  "between_left", "between_right", "between_inclusive",
]);
