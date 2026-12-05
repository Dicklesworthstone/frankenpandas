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

/** One line of analysis for the data lab, with what its answer shows. */
export interface Recipe {
  title: string;
  code: string;
  /** True of this data; engine.test.ts checks each against the engine's answer. */
  note: string;
}
export interface Dataset {
  name: "penguins" | "lanes";
  label: string;
  csv: string;
  source: string;
  recipes: Recipe[];
}

/** The data lab's two datasets and their analyses, in the order the figure lists them. */
export const labDatasets: Dataset[] = [
  {
    name: "penguins",
    label: "Palmer penguins",
    csv: penguins,
    source: "344 penguins measured at Palmer Station, Antarctica, 2007–2009. Real gaps included. CC0, from the palmerpenguins project.",
    recipes: [
      { title: "Body mass by species", code: `penguins.groupby("species")["body_mass_g"].mean().plot.bar()`, note: "Gentoo average 5,076 g, about 1.4 kg more than Adelie. The two unmeasured birds are skipped, as pandas skips them." },
      { title: "Who lives where", code: `penguins.pivot_table(values="body_mass_g", index="species", columns="island", aggfunc="count")`, note: "Gentoo live only on Biscoe and Chinstrap only on Dream. Species and island pairs with no birds come back NaN, exactly as in pandas." },
      { title: "The real gaps", code: `penguins.isna().sum()`, note: "Two birds were never measured and eleven have no recorded sex. The CSV's NA cells come in as missing values, as pandas reads them." },
      { title: "Heavier by sex", code: `penguins.pivot_table(values="body_mass_g", index="species", columns="sex", aggfunc="mean")`, note: "Males are heavier in every species; Gentoo males average 5,485 g." },
      { title: "Flipper lengths", code: `penguins["flipper_length_mm"].plot.hist()`, note: "Two humps: the smaller Adelie and Chinstrap, and the larger Gentoo. The SVG is drawn by FrankenPandas itself." },
      { title: "What goes with mass", code: `penguins[["bill_length_mm", "bill_depth_mm", "flipper_length_mm", "body_mass_g"]].corr()`, note: "Flipper length and body mass move together, with a correlation of 0.87." },
      { title: "The heaviest five", code: `penguins.nlargest(5, "body_mass_g")`, note: "All five are male Gentoo from Biscoe, led by one at 6,300 g." },
      { title: "A query string", code: `penguins.query("species == 'Gentoo' and body_mass_g > 5500")`, note: "28 penguins. The string is parsed and evaluated by fp-expr, FrankenPandas' own expression engine." },
      { title: "Summary statistics", code: `penguins.describe()`, note: "Count, mean, spread and quartiles of every numeric column, with the missing values left out of each." },
    ],
  },
  {
    name: "lanes",
    label: "Its own benchmarks",
    csv: lanes,
    source: "The 146 certified benchmark lanes against pandas: FrankenPandas analyzing its own results.",
    recipes: [
      { title: "The six fastest categories", code: `lanes.groupby("category")["ratio"].median().nlargest(6).sort_values().plot.barh()`, note: "String operations lead, with a median speedup of 10×; joins follow at 8.6×." },
      { title: "The biggest wins", code: `lanes.nlargest(6, "ratio")[["workload", "size", "ratio"]]`, note: "Up to 533× faster: a lazy transpose reads one column without building the rest." },
      { title: "Single-thread wins", code: `lanes.query("threads == 1 and ratio > 10")[["workload", "size", "ratio"]]`, note: "Twenty lanes are more than 10× faster with FrankenPandas on one thread." },
      { title: "What was measured", code: `lanes["category"].value_counts().plot.pie()`, note: "Eleven categories, from math functions to joins, strings and IO." },
      { title: "Median by category", code: `lanes.groupby("category")["ratio"].median().sort_values(ascending=False)`, note: "The median certified lane in every category is faster than pandas." },
    ],
  },
];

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
