// Calls the generated TypeScript's own exports: host.mjs <vectors>, beside
// `refund.ts`. An `i64` there is a `number`, so a vector that needs a wider
// one must be refused with a `RangeError`: its line is `beyond`.
import { readFileSync } from "node:fs";
import { classify, planFor, quote, spend } from "./refund.ts";

const plans = ["free", "pro", "enterprise"];
const verdicts = ["approve", "review", "deny"];

function shown([name, ...args]) {
  switch (name) {
    case "quote": {
      const q = quote(...args.map(Number));
      return [q.refund, q.fee, q.days, q.failures, Number(q.waived)];
    }
    case "spend":
      return [spend(...args.map(Number))];
    case "classify": {
      const [plan, note, amount, risk, repeat] = args;
      const text = Buffer.from(note, "hex").toString("utf8");
      const r = classify(plans[plan], text, Number(amount), Number(risk), repeat === "1");
      return [verdicts.indexOf(r.verdict), r.reason, r.limit];
    }
    case "plan_for":
      return [plans.indexOf(planFor(Number(args[0])))];
  }
  throw new Error(`no export ${name}`);
}

let out = "";
for (const row of readFileSync(process.argv[2], "utf8").trimEnd().split("\n")) {
  const vector = row.split("\t");
  const wide = vector.some((cell) => /^-?\d{16,}$/.test(cell) && !Number.isSafeInteger(Number(cell)));
  try {
    out += [vector[0], ...shown(vector)].join("|") + "\n";
  } catch (error) {
    // A result can be too wide where no argument is.
    if (!(error instanceof RangeError) || (!wide && vector[0] !== "quote")) throw error;
    out += "beyond\n";
  }
}
process.stdout.write(out);
