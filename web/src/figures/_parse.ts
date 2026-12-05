// Splits one line of pandas into the calls the engine runs (engine/src/run.rs):
//   df.query("units > 6").groupby("region")["units"].sum()
//   → start "df", steps [query("units > 6"), groupby("region"), __getitem__("units"), sum()]
// It reads Python literals (strings with Python's escapes and the r/u prefixes; ints, including
// 0x/0o/0b and 1_000; floats; True/False/None; lists, tuples and dicts) and bare names, which stand
// for the page's tables. Query and eval strings are left whole for fp-expr. A float JSON would
// print as an int (2.0, 1e3) travels as { $float }, so the engine can tell fillna(0.0) from fillna(0).

export type Value = string | number | boolean | null | Value[] | { [k: string]: Value };
export interface Step {
  m: string;
  /** Whether the line calls it, `df.head()`, or only names it, `df.T`. */
  call: boolean;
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

// A record with no prototype, so a key such as "__proto__" is kept like any other.
const record = (): Record<string, Value> => Object.create(null) as Record<string, Value>;

const ESCAPES: Record<string, string> = { "\\": "\\", "'": "'", '"': '"', a: "\x07", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t", v: "\v" };

// The string literal whose opening quote is at i, read with Python's rules.
function readString(src: string, i: number, raw: boolean, start: number): { v: string; end: number } {
  const q = src[i]!;
  const close = src.startsWith(q.repeat(3), i) ? q.repeat(3) : q;
  let j = i + close.length;
  let v = "";
  const unclosed = () => new ParseError("this string is never closed", start);
  for (;;) {
    if (j >= src.length) throw unclosed();
    if (src.startsWith(close, j)) return { v, end: j + close.length };
    const c = src[j]!;
    if (c === "\n" && close.length === 1) throw unclosed();
    if (c !== "\\") {
      v += c;
      j++;
      continue;
    }
    const e = src[j + 1];
    if (e === undefined) throw unclosed();
    if (raw) {
      // In a raw string a backslash stays, and the character after it never closes the string.
      v += c + e;
      j += 2;
    } else if (e === "\n") {
      j += 2;
    } else if (Object.hasOwn(ESCAPES, e)) {
      v += ESCAPES[e];
      j += 2;
    } else if (/[0-7]/.test(e)) {
      const oct = /^[0-7]{1,3}/.exec(src.slice(j + 1))![0];
      v += String.fromCodePoint(parseInt(oct, 8));
      j += 1 + oct.length;
    } else if (e === "x" || e === "u" || e === "U") {
      const n = e === "x" ? 2 : e === "u" ? 4 : 8;
      const hex = src.slice(j + 2, j + 2 + n);
      const code = /^[0-9a-fA-F]+$/.test(hex) && hex.length === n ? parseInt(hex, 16) : NaN;
      if (!(code <= 0x10ffff)) throw new ParseError(`this \\${e} escape needs ${n} hex digits for a valid character`, j);
      v += String.fromCodePoint(code);
      j += 2 + n;
    } else if (e === "N") {
      throw new ParseError("\\N{…} escapes are not read here; type the character itself", j);
    } else {
      // Python keeps an unknown escape as written, backslash included.
      v += c + e;
      j += 2;
    }
  }
}

const NUMBER = /^(?:0[xX](?:_?[0-9a-fA-F])+|0[oO](?:_?[0-7])+|0[bB](?:_?[01])+|(?:\d(?:_?\d)*(?:\.(?:\d(?:_?\d)*)?)?|\.\d(?:_?\d)*)(?:[eE][-+]?\d(?:_?\d)*)?)/;

function lex(src: string): Tok[] {
  const out: Tok[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    const prev = out.at(-1);
    // A minus sign starts a number only where a value may start: Python's binary minus is not read here.
    const sign = c === "-" && (!prev || (prev.t === "op" && "([{,=:".includes(prev.v)));
    if (/\s/.test(c)) {
      i++;
    } else if (c === "#") {
      // A comment runs to the end of the line.
      while (i < src.length && src[i] !== "\n") i++;
    } else if (c === '"' || c === "'") {
      const { v, end } = readString(src, i, false, i);
      out.push({ t: "str", v, at: i });
      i = end;
    } else if ((/[0-9.]/.test(c) && NUMBER.test(src.slice(i))) || (sign && NUMBER.test(src.slice(i + 1)))) {
      const m = NUMBER.exec(src.slice(sign ? i + 1 : i))!;
      const end = i + (sign ? 1 : 0) + m[0].length;
      if (/[\w]/.test(src[end] ?? "")) throw new ParseError("this number is not valid Python", i);
      out.push({ t: "num", v: src.slice(i, end), at: i });
      i = end;
    } else if (/[A-Za-z_]/.test(c)) {
      const m = /^[A-Za-z_]\w*/.exec(src.slice(i))!;
      const after = src[i + m[0].length];
      const prefix = m[0].toLowerCase();
      if ((after === '"' || after === "'") && /^(?:r|u|b|f|rb|br|fr|rf)$/.test(prefix)) {
        if (prefix.includes("f")) throw new ParseError("f-strings are not read here; write the text out", i);
        if (prefix.includes("b")) throw new ParseError("bytes literals are not read here; use a str", i);
        const { v, end } = readString(src, i + m[0].length, prefix.includes("r"), i);
        out.push({ t: "str", v, at: i });
        i = end;
      } else {
        out.push({ t: "name", v: m[0], at: i });
        i += m[0].length;
      }
    } else if ("()[]{},.=:".includes(c)) {
      out.push({ t: "op", v: c, at: i });
      i++;
    } else if ("<>!&|~".includes(c) && out.reduce((d, t) => d + (t.t !== "op" ? 0 : t.v === "[" ? 1 : t.v === "]" ? -1 : 0), 0) > 0) {
      // A comparison inside a subscript is a boolean mask; query reads the same condition.
      throw new ParseError("boolean masks such as df[df.units > 6] are not wired here; write df.query(\"units > 6\")", i);
    } else {
      throw new ParseError(`this page reads method chains; it does not read \`${c}\` outside a string`, i);
    }
  }
  return out;
}

// What a name that is not a table most likely meant.
function unknownName(name: string, names: string[], at: number) {
  if (name === "pd" || name === "np") return new ParseError(`${name}.* functions are not wired here; start the line with a table (${names.join(" or ")}) and chain methods on it`, at);
  if (name === "lambda") return new ParseError(`lambda functions are not read here; pass a function name such as "sum"`, at);
  return new ParseError(`NameError: name '${name}' is not defined (the tables here are ${names.join(" and ")})`, at);
}

export function parse(src: string, names: string[]): Parsed {
  const toks = lex(src);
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

  function number(t: Tok): Value {
    const neg = t.v.startsWith("-");
    const body = (neg ? t.v.slice(1) : t.v).replaceAll("_", "");
    const radix = /^0[xob]/i.test(body);
    const float = !radix && /[.eE]/.test(body);
    if (!radix && !float && /^0+[1-9]/.test(body)) throw new ParseError("leading zeros in an int are not valid Python; write 7, or 0o7 for octal", t.at);
    const n = (neg ? -1 : 1) * Number(body);
    if (!Number.isFinite(n) || (!float && !Number.isSafeInteger(n))) throw new ParseError("this number is too large for this page", t.at);
    return float && Number.isInteger(n) ? { $float: n } : n;
  }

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
      return number(t);
    }
    if (t.t === "name") {
      p++;
      if (t.v === "True") return true;
      if (t.v === "False") return false;
      if (t.v === "None") return null;
      if (!names.includes(t.v)) throw unknownName(t.v, names, t.at);
      return { $name: t.v };
    }
    if (t.v === "[" || t.v === "(") {
      const close = t.v === "[" ? "]" : ")";
      p++;
      const items: Value[] = [];
      let comma = false;
      while (peek()?.v !== close) {
        items.push(value());
        if (peek()?.v !== ",") break;
        p++;
        comma = true;
      }
      eat(close);
      // (5) is 5; (5,) is a one-item tuple.
      return t.v === "(" && items.length === 1 && !comma ? items[0]! : items;
    }
    if (t.v === "{") {
      p++;
      const obj = record();
      while (peek()?.v !== "}") {
        const at = peek()?.at ?? src.length;
        const k = value();
        if (typeof k !== "string") throw new ParseError("dict keys should be strings here", at);
        eat(":");
        obj[k] = value();
        if (peek()?.v !== ",") break;
        p++;
      }
      eat("}");
      return obj;
    }
    throw new ParseError(`unexpected \`${t.v}\``, t.at);
  }

  function args(): { a: Value[]; k: Record<string, Value> } {
    eat("(");
    const a: Value[] = [];
    const k = record();
    while (peek()?.v !== ")") {
      const t = peek();
      if (t?.t === "name" && toks[p + 1]?.v === "=") {
        if (Object.hasOwn(k, t.v)) throw new ParseError(`SyntaxError: keyword argument repeated: ${t.v}`, t.at);
        p += 2;
        k[t.v] = value();
      } else {
        if (Object.keys(k).length) throw new ParseError("a positional argument follows a keyword argument", t?.at ?? src.length);
        a.push(value());
      }
      if (peek()?.v !== ",") break;
      p++;
    }
    eat(")");
    return { a, k };
  }

  const first = eat();
  if (first.t !== "name") throw new ParseError("start the line with a table name, such as df", first.at);
  if (!names.includes(first.v)) throw unknownName(first.v, names, first.at);
  const steps: Step[] = [];
  while (p < toks.length) {
    const t = peek()!;
    if (t.v === ".") {
      p++;
      const name = eat();
      if (name.t !== "name") throw new ParseError("expected a method name after the dot", name.at);
      if (peek()?.v === "(") {
        const { a, k } = args();
        // df.plot(...) is the plot accessor, called.
        if (name.v === "plot") steps.push({ m: "plot", call: false, a: [], k: record() }, { m: "__call__", call: true, a, k });
        else steps.push({ m: name.v, call: true, a, k });
      } else {
        steps.push({ m: name.v, call: false, a: [], k: record() });
      }
    } else if (t.v === "[") {
      p++;
      const key = value();
      // Checked before the `]`, so df[df.units == 6] gets this message rather than "expected `]`".
      if (typeof key === "object" && key !== null && "$name" in key) {
        throw new ParseError("boolean masks such as df[df.units > 6] are not wired here; write df.query(\"units > 6\")", t.at);
      }
      eat("]");
      steps.push({ m: "__getitem__", call: true, a: [key], k: record() });
    } else if (t.v === "(") {
      throw new ParseError("this is not callable here; call a method, as in df.head()", t.at);
    } else {
      throw new ParseError(`unexpected \`${t.v}\`; chain calls with a dot`, t.at);
    }
  }
  return { start: first.v, steps };
}
