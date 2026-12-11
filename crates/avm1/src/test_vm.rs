//! A tiny AVM1 interpreter for tests: runs the subset of actions the compiler emits for plain
//! frame-script control flow (variables, arithmetic, comparisons, branches, objects, `for..in`,
//! `trace`) so tests can check what compiled scripts do, not only that they parse.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Obj(usize),
}

impl Val {
    fn to_num(&self) -> f64 {
        match self {
            Val::Num(n) => *n,
            Val::Bool(b) => f64::from(u8::from(*b)),
            Val::Str(s) => s.trim().parse().unwrap_or(f64::NAN),
            Val::Null => 0.0,
            Val::Undefined | Val::Obj(_) => f64::NAN,
        }
    }

    fn to_str(&self) -> String {
        match self {
            Val::Num(n) if n.fract() == 0.0 && n.is_finite() => format!("{}", *n as i64),
            Val::Num(n) => n.to_string(),
            Val::Str(s) => s.clone(),
            Val::Bool(b) => b.to_string(),
            Val::Null => "null".into(),
            Val::Undefined => "undefined".into(),
            Val::Obj(_) => "[object Object]".into(),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0 && !n.is_nan(),
            Val::Str(s) => !s.is_empty(),
            Val::Obj(_) => true,
            Val::Null | Val::Undefined => false,
        }
    }

    fn loose_eq(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::Null | Val::Undefined, Val::Null | Val::Undefined) => true,
            (Val::Null | Val::Undefined, _) | (_, Val::Null | Val::Undefined) => false,
            (Val::Str(a), Val::Str(b)) => a == b,
            (Val::Obj(a), Val::Obj(b)) => a == b,
            (a, b) => a.to_num() == b.to_num(),
        }
    }
}

/// What a run left behind: traced lines and the operand stack at `ActionEnd`.
pub struct Run {
    pub traces: Vec<String>,
    pub stack: Vec<Val>,
}

fn cstr(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    let end = bytes[*pos..].iter().position(|&b| b == 0).ok_or("unterminated string")?;
    let s = String::from_utf8_lossy(&bytes[*pos..*pos + end]).into_owned();
    *pos += end + 1;
    Ok(s)
}

/// Run a top-level action stream. Fails on an unsupported action, a stack underflow, a constant
/// reference outside the current pool, or after `max_steps` actions (a runaway loop).
pub fn run(bytes: &[u8], max_steps: usize) -> Result<Run, String> {
    let mut pool: Vec<String> = Vec::new();
    let mut stack: Vec<Val> = Vec::new();
    let mut vars: HashMap<String, Val> = HashMap::new();
    let mut objects: Vec<Vec<(String, Val)>> = Vec::new();
    let mut traces = Vec::new();
    let mut pc = 0usize;
    let mut steps = 0usize;
    macro_rules! pop {
        () => {
            stack.pop().ok_or_else(|| format!("stack underflow at byte {pc}"))?
        };
    }
    loop {
        steps += 1;
        if steps > max_steps {
            return Err("step limit reached".into());
        }
        let op = *bytes.get(pc).ok_or("ran off the end")?;
        let mut next = pc + 1;
        let mut payload: &[u8] = &[];
        if op >= 0x80 {
            let len = usize::from(u16::from_le_bytes([bytes[pc + 1], bytes[pc + 2]]));
            payload = &bytes[pc + 3..pc + 3 + len];
            next = pc + 3 + len;
        }
        match op {
            0x00 => return Ok(Run { traces, stack }),
            0x88 => {
                let count = usize::from(u16::from_le_bytes([payload[0], payload[1]]));
                let mut p = 2;
                pool.clear();
                for _ in 0..count {
                    pool.push(cstr(payload, &mut p)?);
                }
            }
            0x96 => {
                let mut p = 0;
                while p < payload.len() {
                    let ty = payload[p];
                    p += 1;
                    let v = match ty {
                        0 => Val::Str(cstr(payload, &mut p)?),
                        2 => Val::Null,
                        3 => Val::Undefined,
                        5 => {
                            p += 1;
                            Val::Bool(payload[p - 1] != 0)
                        }
                        6 => {
                            let hi = u32::from_le_bytes([payload[p], payload[p + 1], payload[p + 2], payload[p + 3]]);
                            let lo = u32::from_le_bytes([payload[p + 4], payload[p + 5], payload[p + 6], payload[p + 7]]);
                            p += 8;
                            Val::Num(f64::from_bits((u64::from(hi) << 32) | u64::from(lo)))
                        }
                        7 => {
                            let v = i32::from_le_bytes([payload[p], payload[p + 1], payload[p + 2], payload[p + 3]]);
                            p += 4;
                            Val::Num(f64::from(v))
                        }
                        8 | 9 => {
                            let idx = if ty == 8 {
                                p += 1;
                                usize::from(payload[p - 1])
                            } else {
                                p += 2;
                                usize::from(u16::from_le_bytes([payload[p - 2], payload[p - 1]]))
                            };
                            Val::Str(pool.get(idx).cloned().ok_or_else(|| format!("constant {idx} not in pool of {}", pool.len()))?)
                        }
                        other => return Err(format!("unsupported push type {other}")),
                    };
                    stack.push(v);
                }
            }
            0x17 => {
                pop!();
            }
            0x4C => {
                let v = stack.last().cloned().ok_or("stack underflow")?;
                stack.push(v);
            }
            0x4D => {
                let a = pop!();
                let b = pop!();
                stack.push(a);
                stack.push(b);
            }
            0x1C => {
                let name = pop!().to_str();
                stack.push(vars.get(&name).cloned().unwrap_or(Val::Undefined));
            }
            0x1D | 0x3C => {
                let v = pop!();
                let name = pop!().to_str();
                vars.insert(name, v);
            }
            0x41 => {
                let name = pop!().to_str();
                vars.entry(name).or_insert(Val::Undefined);
            }
            0x47 => {
                let b = pop!();
                let a = pop!();
                stack.push(if matches!(a, Val::Str(_)) || matches!(b, Val::Str(_)) {
                    Val::Str(a.to_str() + &b.to_str())
                } else {
                    Val::Num(a.to_num() + b.to_num())
                });
            }
            0x0B => {
                let b = pop!().to_num();
                let a = pop!().to_num();
                stack.push(Val::Num(a - b));
            }
            0x48 | 0x67 => {
                let b = pop!().to_num();
                let a = pop!().to_num();
                stack.push(Val::Bool(if op == 0x48 { a < b } else { a > b }));
            }
            0x49 => {
                let b = pop!();
                let a = pop!();
                stack.push(Val::Bool(a.loose_eq(&b)));
            }
            0x12 => {
                let v = pop!();
                stack.push(Val::Bool(!v.truthy()));
            }
            0x26 => {
                let v = pop!();
                traces.push(v.to_str());
            }
            0x43 => {
                let n = pop!().to_num() as usize;
                let mut props = Vec::with_capacity(n);
                for _ in 0..n {
                    let v = pop!();
                    let k = pop!().to_str();
                    props.push((k, v));
                }
                props.reverse();
                objects.push(props);
                stack.push(Val::Obj(objects.len() - 1));
            }
            0x4E => {
                let k = pop!().to_str();
                let o = pop!();
                let v = match o {
                    Val::Obj(i) => objects[i].iter().find(|(name, _)| *name == k).map_or(Val::Undefined, |(_, v)| v.clone()),
                    _ => Val::Undefined,
                };
                stack.push(v);
            }
            0x55 => {
                let o = pop!();
                stack.push(Val::Null);
                if let Val::Obj(i) = o {
                    for (k, _) in &objects[i] {
                        stack.push(Val::Str(k.clone()));
                    }
                }
            }
            0x99 | 0x9D => {
                let rel = i16::from_le_bytes([payload[0], payload[1]]);
                let taken = op == 0x99 || pop!().truthy();
                if taken {
                    next = usize::try_from(next as isize + isize::from(rel)).map_err(|_| "branch before start")?;
                }
            }
            other => return Err(format!("unsupported action {other:#x} at byte {pc}")),
        }
        pc = next;
    }
}
