
export type Rat$ = { readonly num: bigint, readonly den: bigint };

function gcd$(a: bigint, b: bigint): bigint {
  if (a < 0n) a = -a;
  while (b !== 0n) [a, b] = [b, a % b];
  return a;
}

export function checkRat$(x: Rat$): Rat$ {
  if (typeof x !== "object" || x === null || Array.isArray(x) ||
      !Object.hasOwn(x, "num") || !Object.hasOwn(x, "den") || Reflect.ownKeys(x).length !== 2)
    throw new TypeError("expected a Rat with bigint num and den");
  const { num, den } = x;
  if (typeof num !== "bigint" || typeof den !== "bigint")
    throw new TypeError("expected bigint fields");
  if (den <= 0n || gcd$(num, den) !== 1n)
    throw new RangeError("expected a reduced Rat with positive denominator");
  return { num, den };
}

export function rat$(num: bigint, den = 1n): Rat$ {
  if (den === 0n) throw new RangeError("division by zero");
  if (den < 0n) { num = -num; den = -den; }
  const g = gcd$(num, den);
  return { num: num / g, den: den / g };
}

export function ratLess$(a: Rat$, b: Rat$): boolean {
  return a.num * b.den < b.num * a.den;
}

export function ratNeg$(a: Rat$): Rat$ {
  return { num: -a.num, den: a.den };
}

export function ratAdd$(a: Rat$, b: Rat$): Rat$ {
  return rat$(a.num * b.den + b.num * a.den, a.den * b.den);
}

export function ratSub$(a: Rat$, b: Rat$): Rat$ {
  return ratAdd$(a, ratNeg$(b));
}

export function ratMul$(a: Rat$, b: Rat$): Rat$ {
  return rat$(a.num * b.num, a.den * b.den);
}

export function ratDiv$(a: Rat$, b: Rat$): Rat$ {
  return rat$(a.num * b.den, a.den * b.num);
}

export function parseRat$(s: string): Rat$[] {
  const match = /^(-?[0-9]+)(?:([./])([0-9]+))?$/.exec(s);
  if (!match) return [];
  const whole = match[1]!;
  const separator = match[2];
  const tail = match[3]!;
  if (!separator) return [rat$(BigInt(whole))];
  if (separator === ".") return [rat$(BigInt(whole + tail), 10n ** BigInt(tail.length))];
  const den = BigInt(tail);
  return den === 0n ? [] : [rat$(BigInt(whole), den)];
}

export function formatRat$(x: Rat$, places: bigint): string {
  if (places < 0n || places > 1000n) throw new RangeError("places must be between 0 and 1000");
  const scaled = (x.num < 0n ? -x.num : x.num) * 10n ** places;
  let q = scaled / x.den;
  const twice = 2n * (scaled % x.den);
  if (twice > x.den || (twice === x.den && q % 2n === 1n)) q++;
  const p = Number(places);
  const digits = q.toString().padStart(p + 1, "0");
  return (x.num < 0n && q !== 0n ? "-" : "") +
    (p ? digits.slice(0, -p) + "." + digits.slice(-p) : digits);
}
