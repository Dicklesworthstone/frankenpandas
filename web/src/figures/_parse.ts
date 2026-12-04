// Splits one line of pandas into the calls the engine runs (engine/src/run.rs):
//   df.query("units > 6").groupby("region")["units"].sum()
//   → start "df", steps [query("units > 6"), groupby("region"), __getitem__("units"), sum()]
// It reads Python literals (strings, numbers, True/False/None, lists, tuples, dicts) and bare
// names, which stand for the page's tables. Query and eval strings are left whole for fp-expr.

export type Value = string | number | boolean | null | Value[] | { [k: string]: Value } | { $name: string };
export interface Step {
  m: string;
  a: Value[];
  k: Record<string, Value>;
}
export interface Parsed {
  start: string;
  steps: Step[];
}

export class ParseError extends Error {
  constructor(
    message: string,
    readonly at: number,
  ) {
    super(message);
  }
}

type Tok = { t: "name" | "str" | "num" | "op"; v: string; at: number };

function lex(src: string): Tok[] {
  const out: Tok[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    if (/\s/.test(c)) {
      i++;
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      let v = "";
      while (j < src.length && src[j] !== c) {
        if (src[j] === "\\" && j + 1 < src.length) {
          const e = src[j + 1]!;
          v += e === "n" ? "\n" : e === "t" ? "\t" : e;
          j += 2;
        } else v += src[j++];
      }
      if (j >= src.length) throw new ParseError("this string is never closed", i);
      out.push({ t: "str", v, at: i });
      i = j + 1;
    } else if (/[0-9]/.test(c) || (c === "-" && /[0-9.]/.test(src[i + 1] ?? "") && !/[\w)\]]/.test(out.at(-1)?.v.slice(-1) ?? ""))) {
      const m = /^-?(\d+\.?\d*(?:[eE][-+]?\d+)?|\.\d+)/.exec(src.slice(i))!;
      out.push({ t: "num", v: m[0], at: i });
      i += m[0].length;
    } else if (/[A-Za-z_]/.test(c)) {
      const m = /^[A-Za-z_]\w*/.exec(src.slice(i))!;
      out.push({ t: "name", v: m[0], at: i });
      i += m[0].length;
    } else if ("()[]{},.=:".includes(c)) {
      out.push({ t: "op", v: c, at: i });
      i++;
    } else {
      throw new ParseError(`this page reads method chains; it does not read \`${c}\` outside a string`, i);
    }
  }
  return out;
}

export function parse(src: string, names: string[]): Parsed {
  const toks = lex(src.trim().replace(/^pd\.DataFrame\b/, ""));
  let p = 0;
  const peek = () => toks[p];
  const eat = (v?: string) => {
    const t = toks[p];
    if (!t || (v !== undefined && t.v !== v)) {
      throw new ParseError(v ? `expected \`${v}\`${t ? ` before \`${t.v}\`` : " at the end of the line"}` : "the line ends too early", t?.at ?? src.length);
    }
    p++;
    return t;
  };

  function value(): Value {
    const t = peek();
    if (!t) throw new ParseError("a value is missing at the end of the line", src.length);
    if (t.t === "str") {
      p++;
      // Adjacent string literals join, as in Python.
      let v = t.v;
      while (peek()?.t === "str") v += eat().v;
      return v;
    }
    if (t.t === "num") {
      p++;
      return Number(t.v);
    }
    if (t.t === "name") {
      p++;
      if (t.v === "True") return true;
      if (t.v === "False") return false;
      if (t.v === "None") return null;
      if (!names.includes(t.v)) throw new ParseError(`NameError: name '${t.v}' is not defined (the tables here are ${names.join(" and ")})`, t.at);
      return { $name: t.v };
    }
    if (t.v === "[" || t.v === "(") {
      const close = t.v === "[" ? "]" : ")";
      p++;
      const items: Value[] = [];
      while (peek()?.v !== close) {
        items.push(value());
        if (peek()?.v === ",") p++;
        else break;
      }
      eat(close);
      return items;
    }
    if (t.v === "{") {
      p++;
      const obj: Record<string, Value> = {};
      while (peek()?.v !== "}") {
        const k = value();
        if (typeof k !== "string") throw new ParseError("dict keys should be strings here", peek()?.at ?? src.length);
        eat(":");
        obj[k] = value();
        if (peek()?.v === ",") p++;
        else break;
      }
      eat("}");
      return obj;
    }
    throw new ParseError(`unexpected \`${t.v}\``, t.at);
  }

  function call(): { a: Value[]; k: Record<string, Value> } {
    eat("(");
    const a: Value[] = [];
    const k: Record<string, Value> = {};
    while (peek()?.v !== ")") {
      const t = peek();
      if (t?.t === "name" && toks[p + 1]?.v === "=") {
        p += 2;
        k[t.v] = value();
      } else {
        if (Object.keys(k).length) throw new ParseError("a positional argument follows a keyword argument", t?.at ?? src.length);
        a.push(value());
      }
      if (peek()?.v === ",") p++;
      else break;
    }
    eat(")");
    return { a, k };
  }

  const first = eat();
  if (first.t !== "name") throw new ParseError("start the line with a table name, such as df", first.at);
  if (!names.includes(first.v)) throw new ParseError(`NameError: name '${first.v}' is not defined (the tables here are ${names.join(" and ")})`, first.at);
  const steps: Step[] = [];
  while (p < toks.length) {
    const t = peek()!;
    if (t.v === ".") {
      p++;
      const name = eat();
      if (name.t !== "name") throw new ParseError("expected a method name after the dot", name.at);
      if (peek()?.v === "(") {
        const { a, k } = call();
        if (name.v === "plot") steps.push({ m: "plot", a: [], k: {} }, { m: "__call__", a, k });
        else steps.push({ m: name.v, a, k });
      } else {
        steps.push({ m: name.v, a: [], k: {} });
      }
    } else if (t.v === "[") {
      p++;
      const key = value();
      eat("]");
      if (typeof key === "object" && key !== null && "$name" in key) {
        throw new ParseError("boolean masks such as df[df.units > 6] are not wired here; write df.query(\"units > 6\")", t.at);
      }
      steps.push({ m: "__getitem__", a: [key], k: {} });
    } else {
      throw new ParseError(`unexpected \`${t.v}\`; chain calls with a dot`, t.at);
    }
  }
  return { start: first.v, steps };
}
