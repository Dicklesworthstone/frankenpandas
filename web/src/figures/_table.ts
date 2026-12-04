// Engine output (engine/src/table.rs) as HTML, the way pandas prints it: the index on the left,
// dtypes under the column names, numbers right-aligned, missing values marked. A string function,
// so the build can render the hero's first answer and the figures can render the rest.

export interface Cell {
  t: string;
  na: boolean;
  k: string;
}
export interface FrameOut {
  kind: "frame";
  index: string[];
  index_name?: string | null;
  columns: string[];
  dtypes?: string[];
  cells: (Cell | null)[][];
}
export interface SeriesOut {
  kind: "series";
  name?: string | null;
  index: string[];
  index_name?: string | null;
  dtype?: string;
  values: Cell[];
}
export interface ScalarOut {
  kind: "scalar";
  value: Cell;
  text?: string;
}
export type Out = FrameOut | SeriesOut | ScalarOut | { kind: "svg"; svg: string } | { kind: "error"; text: string } | { kind: "none" };

const esc = (s: string) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
const numeric = (k: string) => k === "int64" || k === "float64";

function td(c: Cell | null | undefined, mark?: string) {
  if (!c) return `<td class="na${mark ? " " + mark : ""}"></td>`;
  const cls = [c.na ? "na" : numeric(c.k) ? "n" : c.k === "bool" ? "b" : "", mark ?? ""].filter(Boolean).join(" ");
  return `<td${cls ? ` class="${cls}"` : ""}>${esc(c.t)}</td>`;
}

export interface TableOpts {
  caption?: string;
  /** The scrollable region's accessible name; each table on the page needs a different one. */
  label?: string;
  /** Extra classes for cells, by [row][column]; a Series has one column. */
  marks?: (string | undefined)[][];
  /** Extra classes for rows. */
  rowMarks?: (string | undefined)[];
  maxRows?: number;
}

// The index column's header: pandas prints the index name there, or nothing.
const corner = (name: string | null | undefined) => `<th class="ix" scope="col">${name ? esc(name) : '<span class="sr">index</span>'}</th>`;

export function tableHtml(out: Out, opts: TableOpts = {}): string {
  if (out.kind === "error") return `<div class="out-error" role="status">${esc(out.text ?? "")}</div>`;
  if (out.kind === "none") return `<div class="out-none">no value</div>`;
  if (out.kind === "svg") return `<div class="out-svg">${out.svg}</div>`;
  if (out.kind === "scalar") return `<div class="out-scalar"><span${out.value.na ? ' class="na"' : ""}>${esc(out.value.t)}</span><small>${esc(out.value.k)}</small></div>`;
  const max = opts.maxRows ?? 200;
  const tr = (r: number, cells: string) => `<tr${opts.rowMarks?.[r] ? ` class="${opts.rowMarks[r]}"` : ""}>${cells}</tr>`;
  let head: string;
  let body = "";
  let rows: number;
  let shape: string;
  if (out.kind === "frame") {
    rows = out.cells.length;
    head = `<tr>${corner(out.index_name)}${out.columns.map((c, i) => `<th scope="col">${esc(c)}${out.dtypes?.[i] ? `<small>${esc(out.dtypes[i]!)}</small>` : ""}</th>`).join("")}</tr>`;
    out.cells.slice(0, max).forEach((row, r) => {
      body += tr(r, `<th class="ix" scope="row">${esc(out.index[r] ?? "")}</th>${row.map((c, j) => td(c, opts.marks?.[r]?.[j])).join("")}`);
    });
    shape = `${rows} row${rows === 1 ? "" : "s"} × ${out.columns.length} column${out.columns.length === 1 ? "" : "s"}`;
  } else {
    rows = out.values.length;
    head = `<tr>${corner(out.index_name)}<th scope="col">${esc(out.name ?? "") || '<span class="sr">values</span>'}${out.dtype ? `<small>${esc(out.dtype)}</small>` : ""}</th></tr>`;
    out.values.slice(0, max).forEach((c, r) => {
      body += tr(r, `<th class="ix" scope="row">${esc(out.index[r] ?? "")}</th>${td(c, opts.marks?.[r]?.[0])}`);
    });
    shape = `Series · ${rows} row${rows === 1 ? "" : "s"}${out.dtype ? ` · ${out.dtype}` : ""}`;
  }
  const more = rows > max ? ` · first ${max} shown` : "";
  const label = esc(`${opts.label ?? opts.caption ?? (out.kind === "frame" ? "DataFrame" : "Series")}, ${shape}`);
  return `<figure class="out"><div class="tbl" tabindex="0" role="region" aria-label="${label}"><table><thead>${head}</thead><tbody>${body}</tbody></table></div><figcaption>${opts.caption ? `${esc(opts.caption)} · ` : ""}${shape}${more}</figcaption></figure>`;
}
