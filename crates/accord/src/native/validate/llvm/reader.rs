//! A deliberately small reader of pre-optimization, scalar LLVM text.
//! Model every edge, including the false branch of a constant condition.
//! Reject cycles, effects, memory, missing predecessors and unknown syntax.
use super::super::{Kind, Query, Trace, Ty, Width, number};
use std::collections::{HashMap, HashSet};

type Checked<T> = Result<T, &'static str>;
type Env<'a> = HashMap<&'a str, Value>;

#[derive(Clone)]
enum Value {
    Int(u32, String),
    Pair(u32, String, String),
}

pub(super) fn function<'a>(module: &'a str, symbol: &str) -> Checked<&'a str> {
    let prefix = format!(" {symbol}(");
    let mut starts = module.match_indices("define internal ").filter(|(i, _)| {
        (*i == 0 || module.as_bytes()[*i - 1] == b'\n')
            && module[*i..]
                .lines()
                .next()
                .is_some_and(|line| line.contains(&prefix))
    });
    let (i, _) = starts.next().ok_or("missing function")?;
    if starts.next().is_some() {
        return Err("ambiguous function");
    }
    let end = module[i..].find("\n}\n").ok_or("missing closing brace")?;
    Ok(&module[i..i + end + 2])
}

// The emitter uses named values and labels, never unnamed numeric slots.
fn identifier(name: &str) -> Checked<&str> {
    let mut bytes = name.bytes();
    let initial = |b: u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'.' | b'$');
    if !bytes.next().is_some_and(initial)
        || !bytes.all(|b| initial(b) || b.is_ascii_digit() || b == b'-')
    {
        return Err("invalid identifier");
    }
    Ok(name)
}

fn bits(ty: &Ty) -> Checked<u32> {
    match ty {
        Ty::Bool => Ok(1),
        Ty::Int(Width::U8) => Ok(8),
        Ty::Int(Width::I32) => Ok(32),
        Ty::Int(Width::I64) => Ok(64),
        _ => Err("non-scalar value"),
    }
}
fn width(t: &str) -> Checked<u32> {
    match t {
        "i1" => Ok(1),
        "i8" => Ok(8),
        "i32" => Ok(32),
        "i64" => Ok(64),
        _ => Err("unexpected width"),
    }
}

// The environment represents i8 unsigned and i32/i64 signed. Only the LLVM
// operator determines signedness. Convert through the bit pattern.
fn interpret(q: &mut Query, x: &str, w: u32, signed: bool) -> String {
    let modulus = 1_i128 << w;
    let offset = if signed { modulus / 2 } else { 0 };
    q.int(format!("(- (mod (+ {x} {offset}) {modulus}) {offset})"))
}
fn operand(env: &Env, s: &str, w: u32) -> Checked<String> {
    if s.starts_with('%') {
        return match env.get(s) {
            Some(Value::Int(k, v)) if *k == w => Ok(v.clone()),
            _ => Err("undefined or mistyped register"),
        };
    }
    if w == 1 {
        return match s {
            "true" | "1" => Ok("1".into()),
            "false" | "0" => Ok("0".into()),
            _ => Err("unexpected boolean"),
        };
    }
    let n = s.parse::<i128>().map_err(|_| "unsupported operand")?;
    let limit = 1_i128 << w;
    if n.to_string() != s || n < -limit / 2 || n >= limit {
        return Err("noncanonical integer");
    }
    let pattern = n.rem_euclid(limit);
    Ok(number(if w > 8 && pattern >= limit / 2 {
        pattern - limit
    } else {
        pattern
    }))
}

fn comma(s: &str) -> Checked<&str> {
    s.strip_suffix(',').ok_or("missing comma")
}

fn expression(q: &mut Query, env: &Env, text: &str) -> Checked<Value> {
    let tokens: Vec<_> = text.split_ascii_whitespace().collect();
    match tokens.as_slice() {
        ["icmp", relation, t, a, b] => {
            let w = width(t)?;
            let mut x = operand(env, comma(a)?, w)?;
            let mut y = operand(env, b, w)?;
            let op = match *relation {
                "eq" => "=",
                "ne" => "distinct",
                "slt" | "ult" => "<",
                "sle" | "ule" => "<=",
                "sgt" | "ugt" => ">",
                "sge" | "uge" => ">=",
                _ => return Err("unknown comparison"),
            };
            if !matches!(*relation, "eq" | "ne") && relation.starts_with('s') != (w > 8) {
                x = interpret(q, &x, w, w <= 8);
                y = interpret(q, &y, w, w <= 8);
            }
            Ok(Value::Int(1, q.int(format!("(ite ({op} {x} {y}) 1 0)"))))
        }
        [op @ ("and" | "or" | "xor"), "i1", a, b] => {
            let x = operand(env, comma(a)?, 1)?;
            let y = operand(env, b, 1)?;
            Ok(Value::Int(
                1,
                q.int(format!("(ite ({op} (= {x} 1) (= {y} 1)) 1 0)")),
            ))
        }
        [op @ ("add" | "sub" | "mul"), t, a, b] => {
            let w = width(t)?;
            let x = operand(env, comma(a)?, w)?;
            let y = operand(env, b, w)?;
            let symbol = arithmetic(op)?;
            Ok(Value::Int(
                w,
                interpret(q, &format!("({symbol} {x} {y})"), w, w > 8),
            ))
        }
        ["call", first, "i1}", callee, a, t, b] => {
            let w = width(t)?;
            if *first != format!("{{{t},") || w == 1 {
                return Err("bad arithmetic result");
            }
            let intrinsic = callee
                .strip_prefix("@llvm.")
                .and_then(|s| s.strip_suffix(&format!(".with.overflow.{t}({t}")))
                .ok_or("unknown call")?;
            let signed = match intrinsic.as_bytes().first() {
                Some(b's') => true,
                Some(b'u') => false,
                _ => return Err("bad signedness"),
            };
            let op = arithmetic(&intrinsic[1..])?;
            let x = operand(env, comma(a)?, w)?;
            let y = operand(env, b.strip_suffix(')').ok_or("unfinished call")?, w)?;
            let (x, y) = if signed == (w > 8) {
                (x, y)
            } else {
                (interpret(q, &x, w, signed), interpret(q, &y, w, signed))
            };
            let full = q.int(format!("({op} {x} {y})"));
            let lo = if signed { -(1_i128 << (w - 1)) } else { 0 };
            let hi = lo + (1_i128 << w) - 1;
            let overflow = q.int(format!("(ite (<= {} {full} {hi}) 0 1)", number(lo)));
            Ok(Value::Pair(w, interpret(q, &full, w, w > 8), overflow))
        }
        ["extractvalue", first, "i1}", id, slot] => {
            let Some(Value::Pair(w, v, flag)) = env.get(comma(id)?) else {
                return Err("bad aggregate");
            };
            if *first != format!("{{i{w},") {
                return Err("bad aggregate width");
            }
            match *slot {
                "0" => Ok(Value::Int(*w, v.clone())),
                "1" => Ok(Value::Int(1, flag.clone())),
                _ => Err("bad aggregate index"),
            }
        }
        _ => Err("unsupported instruction"),
    }
}
fn arithmetic(op: &str) -> Checked<&'static str> {
    match op {
        "add" => Ok("+"),
        "sub" => Ok("-"),
        "mul" => Ok("*"),
        _ => Err("unknown arithmetic"),
    }
}

// Accept only the emitter's constant byte arrays. A stop is modeled as a
// terminal operation only when the runtime can read its entire message.
fn message(module: &str, call: &str) -> Checked<()> {
    let (name, count) = call
        .strip_prefix("call void @accord_stop(ptr @accord.message.")
        .and_then(|s| s.strip_suffix(')'))
        .and_then(|s| s.split_once(", i64 "))
        .ok_or("unsupported call")?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return Err("bad message symbol");
    }
    let length: usize = count.parse().map_err(|_| "bad length")?;
    if count != length.to_string() {
        return Err("noncanonical length");
    }
    let prefix = format!("@accord.message.{name} = ");
    let mut defs = module.lines().filter_map(|s| s.strip_prefix(&prefix));
    let data = defs
        .next()
        .and_then(|s| {
            s.strip_prefix(&format!(
                "private unnamed_addr constant [{length} x i8] c\""
            ))
        })
        .and_then(|s| s.strip_suffix('"'))
        .ok_or("stop length does not match message")?;
    if defs.next().is_some() {
        return Err("duplicate message");
    }
    let mut bytes = data.bytes();
    let mut actual = Vec::with_capacity(data.len());
    while let Some(b) = bytes.next() {
        actual.push(match b {
            b'\\' => {
                let mut digit = || {
                    bytes
                        .next()
                        .and_then(|v| char::from(v).to_digit(16))
                        .map(|n| n as u8)
                        .ok_or("invalid escape")
                };
                digit()? * 16 + digit()?
            }
            b'"' => return Err("embedded quote"),
            32..=126 => b,
            _ => return Err("unexpected byte"),
        });
    }
    if length != actual.len() || std::str::from_utf8(&actual).is_err() {
        return Err("malformed message");
    }
    Ok(())
}

struct Graph<'a> {
    module: &'a str,
    blocks: HashMap<&'a str, Vec<&'a str>>,
    incoming: HashMap<&'a str, HashSet<&'a str>>,
    ret: u32,
}
fn branch(text: &str) -> Checked<(Option<&str>, &str, Option<&str>)> {
    if let Some(next) = text.strip_prefix("br label %") {
        return Ok((None, next, None));
    }
    let (test, rest) = text
        .strip_prefix("br i1 ")
        .and_then(|s| s.split_once(", label %"))
        .ok_or("bad terminator")?;
    let (yes, no) = rest.split_once(", label %").ok_or("missing branch")?;
    if yes == no {
        return Err("duplicate edge");
    }
    Ok((Some(test), yes, Some(no)))
}

pub(super) fn read(
    module: &str,
    body: &str,
    symbol: &str,
    params: &[Ty],
    ret: &Ty,
    q: &mut Query,
) -> Checked<Trace> {
    let mut graph = Graph {
        module,
        blocks: HashMap::new(),
        incoming: HashMap::new(),
        ret: bits(ret)?,
    };
    let mut lines = body.lines();
    let mut env = Env::new();
    let mut arguments = Vec::new();
    let mut names = HashSet::new();
    for (i, t) in params.iter().enumerate() {
        arguments.push(format!("i{} %arg.{i}", bits(t)?));
    }
    for (i, arg) in arguments.iter().enumerate() {
        let (_, id) = arg.split_once(' ').ok_or("invalid argument")?;
        names.insert(id.trim_start_matches('%'));
        env.insert(id, Value::Int(bits(&params[i])?, format!("p{i}")));
    }
    let signature = format!(
        "define internal i{} {symbol}({}) {{",
        graph.ret,
        arguments.join(", ")
    );
    if lines.next() != Some(signature.as_str()) || lines.next_back() != Some("}") {
        return Err("wrong signature");
    }
    let mut at = None;
    for line in lines {
        if let Some(label) = line.strip_suffix(':') {
            if at.is_none() && label != "entry" {
                return Err("wrong entry");
            }
            if !names.insert(identifier(label)?) {
                return Err("duplicate label");
            }
            graph.blocks.insert(label, Vec::new());
            at = Some(label);
        } else {
            let inst = line.strip_prefix("  ").ok_or("invalid instruction")?;
            if let Some((id, _)) = inst.split_once(" = ")
                && !names.insert(identifier(id.strip_prefix('%').ok_or("invalid register")?)?)
            {
                return Err("duplicate register");
            }
            graph
                .blocks
                .get_mut(at.ok_or("missing block")?)
                .ok_or("missing block")?
                .push(inst);
        }
    }
    for (&label, block) in &graph.blocks {
        let end = block.last().ok_or("empty block")?;
        if end.starts_with("ret ") {
            continue;
        }
        let (_, yes, no) = branch(end)?;
        for next in [Some(yes), no].into_iter().flatten() {
            if next == "entry" || !graph.blocks.contains_key(next) {
                return Err("bad successor");
            }
            graph.incoming.entry(next).or_default().insert(label);
        }
    }
    let mut trace = Trace::default();
    let mut visited = HashSet::new();
    let mut pending = vec![("entry", "", env, String::from("true"), Vec::new())];
    let mut fuel = 4096;
    while let Some((label, prev, mut env, guard, mut path)) = pending.pop() {
        if fuel == 0 || path.contains(&label) {
            return Err("loop or excessive paths");
        }
        fuel -= 1;
        path.push(label);
        visited.insert(label);
        let (end, ops) = graph
            .blocks
            .get(label)
            .and_then(|ls| ls.split_last())
            .ok_or("missing block")?;
        // Phi operands come from the predecessor. None of the definitions
        // in this block exists on the incoming edge, even an earlier phi.
        let mut phis = Vec::new();
        let mut at_start = true;
        let mut stop = false;
        for &inst in ops {
            if stop {
                return Err("instruction after stop");
            }
            if inst.starts_with("call void ") {
                message(graph.module, inst)?;
                stop = true;
                continue;
            }
            let (id, rhs) = inst.split_once(" = ").ok_or("expected assignment")?;
            if let Some(phi) = rhs.strip_prefix("phi ") {
                if !at_start {
                    return Err("late phi");
                }
                let (ty, rest) = phi.split_once(" [ ").ok_or("bad phi")?;
                let w = width(ty)?;
                let mut predecessors = HashSet::new();
                let mut selected = None;
                for item in rest
                    .strip_suffix(" ]")
                    .ok_or("bad phi end")?
                    .split(" ], [ ")
                {
                    let (val, from) = item.split_once(", %").ok_or("bad phi input")?;
                    if !predecessors.insert(from) {
                        return Err("duplicate phi input");
                    }
                    if from == prev {
                        selected = Some(operand(&env, val, w)?);
                    }
                }
                if graph.incoming.get(label) != Some(&predecessors) {
                    return Err("missing or extra predecessor");
                }
                phis.push((id, Value::Int(w, selected.ok_or("missing phi input")?)));
            } else {
                if at_start {
                    env.extend(phis.drain(..));
                    at_start = false;
                }
                let value = expression(q, &env, rhs)?;
                env.insert(id, value);
            }
        }
        env.extend(phis);
        if let Some(rest) = end.strip_prefix("ret ") {
            let (ty, x) = rest.split_once(' ').ok_or("bad return")?;
            if width(ty)? != graph.ret {
                return Err("return width mismatch");
            }
            let value = operand(&env, x, graph.ret)?;
            trace.live = guard;
            if stop {
                trace.exit(Kind::Stop(String::new(), 0), vec![]);
            } else {
                trace.exit(Kind::Return, vec![value]);
            }
        } else {
            if stop {
                return Err("non-terminal stop");
            }
            let (test, yes, no) = branch(end)?;
            if let (Some(cond), Some(no)) = (test, no) {
                let x = operand(&env, cond, 1)?;
                let left = q.guard(format!("(and {guard} (= {x} 1))"));
                let right = q.guard(format!("(and {guard} (= {x} 0))"));
                pending.push((yes, label, env.clone(), left, path.clone()));
                pending.push((no, label, env, right, path));
            } else {
                pending.push((yes, label, env, guard, path));
            }
        }
    }
    if visited.len() != graph.blocks.len() {
        return Err("unreachable block");
    }
    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_definitions_can_identify_the_function() {
        let body = "define internal i32 @f() {\nentry:\n  ret i32 1\n}\n";
        assert_eq!(function(body, "@f"), Ok(body.trim_end()));
        assert!(function(&format!("; {body}"), "@f").is_err());
        assert!(function(&format!("{body}{body}"), "@f").is_err());
    }

    #[test]
    fn a_bad_name_cannot_turn_a_comment_into_an_instruction() {
        for id in ["", "x;ignored", "two names", "0x"] {
            let body = format!(
                "define internal i32 @f() {{\nentry:\n  %{id} = add i32 1, 2\n  ret i32 %{id}\n}}"
            );
            assert!(
                read(
                    &body,
                    &body,
                    "@f",
                    &[],
                    &Ty::Int(Width::I32),
                    &mut Query::default()
                )
                .is_err(),
                "{id}"
            );
            let body = format!(
                "define internal i32 @f() {{\nentry:\n  br label %{id}\n{id}:\n  ret i32 1\n}}"
            );
            assert!(
                read(
                    &body,
                    &body,
                    "@f",
                    &[],
                    &Ty::Int(Width::I32),
                    &mut Query::default()
                )
                .is_err(),
                "{id}"
            );
        }
    }

    #[test]
    fn stop_messages_are_complete_utf8_arrays() {
        let call = "call void @accord_stop(ptr @accord.message.0, i64 2)";
        let array = r#"@accord.message.0 = private unnamed_addr constant [2 x i8] c"\C3\A9""#;
        assert!(message(array, call).is_ok());
        assert!(message(&array.replace("\\C3", "\\FF"), call).is_err());
        assert!(message(&array.replace("\\A9", ""), call).is_err());
        assert!(message(&format!("{array}\n{array}"), call).is_err());
        assert!(message(array, &call.replace("i64 2", "i64 +2")).is_err());
    }

    #[test]
    fn phi_inputs_must_exist_at_the_end_of_the_predecessor() {
        let body = "define internal i32 @f() {
entry:
  br label %done
done:
  %a = phi i32 [ 1, %entry ]
  %b = phi i32 [ %a, %entry ]
  ret i32 %b
}";
        let result = read(
            body,
            body,
            "@f",
            &[],
            &Ty::Int(Width::I32),
            &mut Query::default(),
        );
        assert!(matches!(result, Err("undefined or mistyped register")));
    }
}
