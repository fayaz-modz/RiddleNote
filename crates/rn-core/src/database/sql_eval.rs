use super::codec::{err, DbError, DbResult, Value};
use super::sql::{object_name_last, strip_sql_literals};
use sqlparser::ast::{
    BinaryOperator, CaseWhen, DataType as SqlDataType, Expr as SqlExpr, FunctionArg,
    FunctionArgExpr, FunctionArguments, UnaryOperator, Value as SqlValueExt,
};
use std::collections::HashMap;

pub(super) fn count_placeholders(expr: &SqlExpr) -> usize {
    strip_sql_literals(&expr.to_string()).matches('?').count()
}

pub(super) fn has_numbered_placeholder(expr: &SqlExpr) -> bool {
    let s = strip_sql_literals(&expr.to_string());
    let b = s.as_bytes();
    (0..b.len().saturating_sub(1)).any(|i| b[i] == b'?' && b[i + 1].is_ascii_digit())
}

pub(super) fn truthy(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Int(i) => Some(*i != 0),
        Value::Real(bits) => Some(f64::from_bits(*bits) != 0.0),
        Value::Null => None,
        Value::Text(s) => s.parse::<f64>().ok().map(|f| f != 0.0).or(Some(false)),
        _ => Some(false),
    }
}

pub(super) fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Int(x), Value::Real(y)) => (*x as f64) == f64::from_bits(*y),
        (Value::Real(x), Value::Int(y)) => f64::from_bits(*x) == (*y as f64),
        (Value::Bool(x), Value::Int(y)) => (*x as i64) == *y,
        (Value::Int(x), Value::Bool(y)) => *x == (*y as i64),
        _ => a == b,
    }
}

fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    let num = |v: &Value| -> Option<f64> {
        match v {
            Value::Int(i) => Some(*i as f64),
            Value::Real(bits) => Some(f64::from_bits(*bits)),
            Value::Bool(x) => Some(if *x { 1.0 } else { 0.0 }),
            _ => None,
        }
    };
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return x.partial_cmp(&y);
    }
    match (a, b) {
        (Value::Text(x), Value::Text(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

fn textify(v: &Value) -> DbResult<String> {
    Ok(match v {
        Value::Null => return err("cannot render NULL as text here"),
        Value::Text(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Real(bits) => {
            let f = f64::from_bits(*bits);
            serde_json::Number::from_f64(f).map(|n| n.to_string()).unwrap_or_else(|| f.to_string())
        }
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Ref { key, .. } => textify(key)?,
        Value::RefKey(key) => textify(key)?,
    })
}

fn numeric_op(op: &BinaryOperator, a: &Value, b: &Value) -> DbResult<Value> {
    if matches!(a, Value::Null) || matches!(b, Value::Null) {
        return Ok(Value::Null);
    }
    let (xi, xf) = match a {
        Value::Int(i) => (*i, *i as f64),
        Value::Real(bits) => (f64::from_bits(*bits) as i64, f64::from_bits(*bits)),
        _ => return err("arithmetic requires numeric operands"),
    };
    let _ = xi;
    let both_int = matches!(a, Value::Int(_)) && matches!(b, Value::Int(_));
    if both_int {
        let (x, y) = (match a { Value::Int(i) => *i, _ => unreachable!() },
                      match b { Value::Int(i) => *i, _ => unreachable!() });
        let r = match op {
            BinaryOperator::Plus => x.wrapping_add(y),
            BinaryOperator::Minus => x.wrapping_sub(y),
            BinaryOperator::Multiply => x.wrapping_mul(y),
            BinaryOperator::Divide => {
                if y == 0 { return Ok(Value::Null); }
                x.wrapping_div(y)
            }
            BinaryOperator::Modulo => {
                if y == 0 { return Ok(Value::Null); }
                x.wrapping_rem(y)
            }
            _ => return err("unsupported arithmetic operator"),
        };
        return Ok(Value::Int(r));
    }
    let yf = match b {
        Value::Int(i) => *i as f64,
        Value::Real(bits) => f64::from_bits(*bits),
        _ => return err("arithmetic requires numeric operands"),
    };
    let r = match op {
        BinaryOperator::Plus => xf + yf,
        BinaryOperator::Minus => xf - yf,
        BinaryOperator::Multiply => xf * yf,
        BinaryOperator::Divide => {
            if yf == 0.0 { return Ok(Value::Null); }
            xf / yf
        }
        BinaryOperator::Modulo => xf % yf,
        _ => return err("unsupported arithmetic operator"),
    };
    Ok(Value::from_f64(r))
}

fn literal_to_value(v: &SqlValueExt) -> DbResult<Value> {
    Ok(match v {
        SqlValueExt::Number(s, neg) => {
            let txt = if *neg && !s.starts_with('-') { format!("-{s}") } else { s.clone() };
            if let Ok(i) = txt.parse::<i64>() {
                Value::Int(i)
            } else if let Ok(f) = txt.parse::<f64>() {
                Value::from_f64(f)
            } else {
                return err(format!("bad numeric literal: {s}"));
            }
        }
        SqlValueExt::SingleQuotedString(s)
        | SqlValueExt::DoubleQuotedString(s)
        | SqlValueExt::TripleSingleQuotedString(s)
        | SqlValueExt::TripleDoubleQuotedString(s)
        | SqlValueExt::EscapedStringLiteral(s)
        | SqlValueExt::UnicodeStringLiteral(s)
        | SqlValueExt::NationalStringLiteral(s) => Value::Text(s.clone()),
        SqlValueExt::DollarQuotedString(d) => Value::Text(d.value.clone()),
        SqlValueExt::HexStringLiteral(s) => Value::Bytes(hex::decode(s).unwrap_or_default()),
        SqlValueExt::SingleQuotedByteStringLiteral(s)
        | SqlValueExt::DoubleQuotedByteStringLiteral(s) => Value::Bytes(s.clone().into_bytes()),
        SqlValueExt::Boolean(b) => Value::Bool(*b),
        SqlValueExt::Null => Value::Null,
        SqlValueExt::Placeholder(_) => return err("internal: placeholder handled by evaluator"),
        _ => return err("unsupported literal in write expression"),
    })
}

pub(super) type WriteEnv = HashMap<String, Value>;

pub(super) fn eval_write_expr(expr: &SqlExpr, env: &WriteEnv, params: &[Value], cursor: &mut usize) -> DbResult<Value> {
    match expr {
        SqlExpr::Value(v) => {
            if let SqlValueExt::Placeholder(p) = &v.value {
                if p == "?" {
                    let val = params.get(*cursor).cloned()
                        .ok_or_else(|| DbError(format!("missing parameter {}", *cursor + 1)))?;
                    *cursor += 1;
                    return Ok(val);
                }
                if let Some(num) = p.strip_prefix('?').and_then(|s| s.parse::<usize>().ok()) {
                    if num >= 1 {
                        if let Some(val) = params.get(num - 1) {
                            return Ok(val.clone());
                        }
                    }
                    return err(format!("missing parameter {p}"));
                }
                return err(format!("named parameters are not supported: {p}"));
            }
            literal_to_value(&v.value)
        }
        SqlExpr::Identifier(id) => {
            let key = id.value.to_lowercase();
            if key == "true" { return Ok(Value::Bool(true)); }
            if key == "false" { return Ok(Value::Bool(false)); }
            env.get(&key).cloned()
                .ok_or_else(|| DbError(format!("unknown column {} in write expression", id.value)))
        }
        SqlExpr::CompoundIdentifier(parts) => {
            let full = parts.iter().map(|p| p.value.to_lowercase()).collect::<Vec<_>>().join(".");
            if let Some(v) = env.get(&full) {
                return Ok(v.clone());
            }
            let last = parts.last().map(|p| p.value.to_lowercase()).unwrap_or_default();
            env.get(&last).cloned()
                .ok_or_else(|| DbError(format!("unknown column {full} in write expression")))
        }
        SqlExpr::Nested(e) => eval_write_expr(e, env, params, cursor),
        SqlExpr::UnaryOp { op, expr } => {
            let v = eval_write_expr(expr, env, params, cursor)?;
            Ok(match op {
                UnaryOperator::Minus => match v {
                    Value::Int(i) => Value::Int(i.wrapping_neg()),
                    Value::Real(bits) => Value::from_f64(-f64::from_bits(bits)),
                    Value::Null => Value::Null,
                    _ => return err("unary minus requires a number"),
                },
                UnaryOperator::Plus => v,
                UnaryOperator::Not => match truthy(&v) {
                    Some(b) => Value::Bool(!b),
                    None => Value::Null,
                },
                _ => return err("unsupported unary operator in write expression"),
            })
        }
        SqlExpr::BinaryOp { left, op, right } => {
            match op {
                BinaryOperator::And => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    return Ok(match (truthy(&l), truthy(&r)) {
                        (Some(false), _) | (_, Some(false)) => Value::Bool(false),
                        (Some(true), Some(true)) => Value::Bool(true),
                        _ => Value::Null,
                    });
                }
                BinaryOperator::Or => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    return Ok(match (truthy(&l), truthy(&r)) {
                        (Some(true), _) | (_, Some(true)) => Value::Bool(true),
                        (Some(false), Some(false)) => Value::Bool(false),
                        _ => Value::Null,
                    });
                }
                BinaryOperator::StringConcat => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    if matches!(l, Value::Null) || matches!(r, Value::Null) {
                        return Ok(Value::Null);
                    }
                    return Ok(Value::Text(format!("{}{}", textify(&l)?, textify(&r)?)));
                }
                BinaryOperator::Eq | BinaryOperator::NotEq | BinaryOperator::Gt
                | BinaryOperator::Lt | BinaryOperator::GtEq | BinaryOperator::LtEq => {
                    let l = eval_write_expr(left, env, params, cursor)?;
                    let r = eval_write_expr(right, env, params, cursor)?;
                    if matches!(l, Value::Null) || matches!(r, Value::Null) {
                        return Ok(Value::Null);
                    }
                    let ord = compare_values(&l, &r);
                    let res = match op {
                        BinaryOperator::Eq => values_equal(&l, &r),
                        BinaryOperator::NotEq => !values_equal(&l, &r),
                        _ => match ord {
                            Some(o) => match op {
                                BinaryOperator::Gt => o == std::cmp::Ordering::Greater,
                                BinaryOperator::Lt => o == std::cmp::Ordering::Less,
                                BinaryOperator::GtEq => o != std::cmp::Ordering::Less,
                                BinaryOperator::LtEq => o != std::cmp::Ordering::Greater,
                                _ => unreachable!(),
                            },
                            None => return err("cannot compare these values"),
                        },
                    };
                    return Ok(Value::Bool(res));
                }
                _ => {}
            }
            let l = eval_write_expr(left, env, params, cursor)?;
            let r = eval_write_expr(right, env, params, cursor)?;
            numeric_op(op, &l, &r)
        }
        SqlExpr::Case { operand, conditions, else_result, .. } => {
            let operand_v = match operand {
                Some(o) => Some(eval_write_expr(o, env, params, cursor)?),
                None => None,
            };
            for CaseWhen { condition, result } in conditions {
                let matched = match &operand_v {
                    None => {
                        let c = eval_write_expr(condition, env, params, cursor)?;
                        truthy(&c).unwrap_or(false)
                    }
                    Some(ov) => {
                        let c = eval_write_expr(condition, env, params, cursor)?;
                        values_equal(ov, &c)
                    }
                };
                if matched {
                    return eval_write_expr(result, env, params, cursor);
                }
            }
            match else_result {
                Some(e) => eval_write_expr(e, env, params, cursor),
                None => Ok(Value::Null),
            }
        }
        SqlExpr::Cast { expr, data_type, .. } => {
            let v = eval_write_expr(expr, env, params, cursor)?;
            let t = data_type.to_string().to_uppercase();
            if t.contains("INT") {
                Ok(match v {
                    Value::Int(i) => Value::Int(i),
                    Value::Real(bits) => Value::Int(f64::from_bits(bits) as i64),
                    Value::Text(s) => Value::Int(s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0)),
                    Value::Bool(b) => Value::Int(if b { 1 } else { 0 }),
                    other => other,
                })
            } else if t.contains("REAL") || t.contains("DOUBLE") || t.contains("FLOAT") {
                Ok(match v {
                    Value::Int(i) => Value::from_f64(i as f64),
                    Value::Text(s) => Value::from_f64(s.trim().parse::<f64>().unwrap_or(0.0)),
                    other => other,
                })
            } else if t.contains("TEXT") || t.contains("CHAR") || t.contains("CLOB") {
                match v { Value::Null => Ok(Value::Null), other => Ok(Value::Text(textify(&other)?)) }
            } else {
                let _ = SqlDataType::Text;
                Ok(v)
            }
        }
        SqlExpr::IsNull(e) => Ok(Value::Bool(matches!(eval_write_expr(e, env, params, cursor)?, Value::Null))),
        SqlExpr::IsNotNull(e) => Ok(Value::Bool(!matches!(eval_write_expr(e, env, params, cursor)?, Value::Null))),
        SqlExpr::In { expr, target, negated, .. } => {
            let list: &[SqlExpr] = match target {
                sqlparser::ast::InTarget::List(l) => l,
                _ => return err("only IN (value, ...) lists are supported in writes"),
            };
            let v = eval_write_expr(expr, env, params, cursor)?;
            let mut found = false;
            for item in list {
                let iv = eval_write_expr(item, env, params, cursor)?;
                if values_equal(&v, &iv) { found = true; break; }
            }
            Ok(Value::Bool(if *negated { !found } else { found }))
        }
        SqlExpr::Function(f) => {
            let name = object_name_last(&f.name).to_lowercase();
            let mut arg_exprs: Vec<SqlExpr> = Vec::new();
            if let FunctionArguments::List(list) = &f.parameters {
                for a in &list.args {
                    let e = match a {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => e.clone(),
                        FunctionArg::Named { arg: FunctionArgExpr::Expr(e), .. } => e.clone(),
                        FunctionArg::ExprNamed { arg: FunctionArgExpr::Expr(e), .. } => e.clone(),
                        _ => return err(format!("unsupported argument form for function {name}")),
                    };
                    arg_exprs.push(e);
                }
            } else {
                return err(format!("unsupported function form for {name}"));
            }
            let mut args: Vec<Value> = Vec::new();
            for e in &arg_exprs {
                args.push(eval_write_expr(e, env, params, cursor)?);
            }
            eval_scalar_function(&name, &args)
        }
        _ => err("unsupported expression in write (only literals, params, columns, arithmetic, CASE and allowlisted functions)"),
    }
}

fn eval_scalar_function(name: &str, args: &[Value]) -> DbResult<Value> {
    let a0 = args.first().cloned().unwrap_or(Value::Null);
    Ok(match name {
        "coalesce" | "ifnull" => args.iter().find(|v| !matches!(v, Value::Null)).cloned().unwrap_or(Value::Null),
        "nullif" => {
            if args.len() == 2 && values_equal(&a0, &args[1]) { Value::Null } else { a0 }
        }
        "abs" => match a0 {
            Value::Int(i) => Value::Int(i.abs()),
            Value::Real(bits) => Value::from_f64(f64::from_bits(bits).abs()),
            Value::Text(s) => Value::from_f64(s.trim().parse::<f64>().map(|f| f.abs()).unwrap_or(0.0)),
            other => other,
        },
        "length" => match &a0 {
            Value::Text(s) => Value::Int(s.chars().count() as i64),
            Value::Bytes(b) => Value::Int(b.len() as i64),
            Value::Null => Value::Null,
            other => Value::Int(textify(other)?.chars().count() as i64),
        },
        "upper" => Value::Text(textify(&a0)?.to_uppercase()),
        "lower" => Value::Text(textify(&a0)?.to_lowercase()),
        "trim" => Value::Text(textify(&a0)?.trim().to_string()),
        "ltrim" => Value::Text(textify(&a0)?.trim_start().to_string()),
        "rtrim" => Value::Text(textify(&a0)?.trim_end().to_string()),
        "round" => {
            let x = match &a0 {
                Value::Int(i) => *i as f64,
                Value::Real(bits) => f64::from_bits(*bits),
                Value::Text(s) => s.trim().parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            let n = args.get(1).map(|v| match v { Value::Int(i) => *i, _ => 0 }).unwrap_or(0).clamp(-10, 10);
            let f = 10f64.powi(n as i32);
            Value::from_f64((x * f).round() / f)
        }
        "min" | "max" => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                Value::Null
            } else {
                let mut best = a0.clone();
                for v in &args[1..] {
                    if let (Some(o), true) = (compare_values(v, &best), name == "min") {
                        if o == std::cmp::Ordering::Less { best = v.clone(); }
                    } else if let (Some(o), false) = (compare_values(v, &best), name == "min") {
                        if o == std::cmp::Ordering::Greater { best = v.clone(); }
                    }
                }
                best
            }
        }
        "hex" => {
            let bytes = match &a0 {
                Value::Bytes(b) => b.clone(),
                Value::Text(s) => s.clone().into_bytes(),
                Value::Null => return Ok(Value::Null),
                other => textify(other)?.into_bytes(),
            };
            Value::Text(hex::encode(bytes).to_uppercase())
        }
        "typeof" => Value::Text(match &a0 {
            Value::Null => "null",
            Value::Int(_) | Value::Bool(_) => "integer",
            Value::Real(_) => "real",
            Value::Text(_) => "text",
            Value::Bytes(_) => "blob",
            Value::Ref { .. } | Value::RefKey(_) => "text",
        }.into()),
        "substr" | "substring" => {
            let s = textify(&a0)?;
            let chars: Vec<char> = s.chars().collect();
            let start = args.get(1).map(|v| match v { Value::Int(i) => *i, _ => 1 }).unwrap_or(1);
            let begin = if start < 0 { (chars.len() as i64 + start).max(0) } else if start > 0 { (start - 1).min(chars.len() as i64) } else { 0 } as usize;
            let end = match args.get(2) {
                Some(Value::Int(len)) if *len >= 0 => (begin + *len as usize).min(chars.len()),
                _ => chars.len(),
            };
            Value::Text(chars[begin.min(chars.len())..end.min(chars.len())].iter().collect())
        }
        other => return err(format!("function {other} is not allowed in writes")),
    })
}
