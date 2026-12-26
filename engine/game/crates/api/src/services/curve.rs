//! A curve patch's curve (`gfx.programs.patchCurve`): a list of float operations over the curve's five inputs, as the
//! renderer emits them in the fragment programs the patch takes (`game.h`'s `GAME_CURVE_*`, `gpu/vk/program_hooks.h`
//! checks them again, `ir_opt/curve_pass.h` emits them).
//!
//! Values 0 to 4 are the inputs: the scene's red, green and blue (before the exposure), the exposure and the peak.
//! Operation `i` is value `5 + i`; the last three are the colour written. [`CurveBuilder`] makes the list, [`evaluate`]
//! runs it on floats as the GPU would (for a mod's tests), and [`of_json`] reads a script's.

use crate::error::{ApiError, ApiResult};

/// The curve's inputs (`GAME_CURVE_INPUTS`).
pub const INPUTS: u32 = 5;
/// A curve's operations, at most (`program_hooks.h`'s `kCurveOpsMax`).
pub const OPS_MAX: usize = 4096;
/// The constants a patch finds, at least and at most (`kCurveFindMax`).
pub const FIND_MIN: usize = 2;
/// At most.
pub const FIND_MAX: usize = 16;

/// One operation: its operands are values (inputs, or earlier operations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CurveOp {
    /// A constant.
    Imm(f32),
    /// a + b.
    Add(u32, u32),
    /// a - b.
    Sub(u32, u32),
    /// a * b.
    Mul(u32, u32),
    /// a * b + c.
    Fma(u32, u32, u32),
    /// a / b (a times b's reciprocal).
    Div(u32, u32),
    /// -a.
    Neg(u32),
    /// |a|.
    Abs(u32),
    /// The smaller.
    Min(u32, u32),
    /// The larger.
    Max(u32, u32),
    /// The square root.
    Sqrt(u32),
    /// log2.
    Log2(u32),
    /// exp2.
    Exp2(u32),
    /// The bool `c` ? a : b.
    Select(u32, u32, u32),
    /// a > b, a bool.
    Gt(u32, u32),
    /// a < b, a bool.
    Lt(u32, u32),
    /// a == b, a bool.
    Eq(u32, u32),
    /// Both bools.
    And(u32, u32),
}

/// The operations' names, in `GAME_CURVE_*` order from 1 (a script's `["fma", a, b, c]`).
pub const NAMES: [&str; 18] = [
    "imm", "add", "sub", "mul", "fma", "div", "neg", "abs", "min", "max", "sqrt", "log2", "exp2", "select", "gt", "lt",
    "eq", "and",
];

impl CurveOp {
    /// Its `GAME_CURVE_*` and operands.
    fn parts(self) -> (u32, [u32; 3]) {
        use CurveOp::*;
        match self {
            Imm(f) => (1, [f.to_bits(), 0, 0]),
            Add(a, b) => (2, [a, b, 0]),
            Sub(a, b) => (3, [a, b, 0]),
            Mul(a, b) => (4, [a, b, 0]),
            Fma(a, b, c) => (5, [a, b, c]),
            Div(a, b) => (6, [a, b, 0]),
            Neg(a) => (7, [a, 0, 0]),
            Abs(a) => (8, [a, 0, 0]),
            Min(a, b) => (9, [a, b, 0]),
            Max(a, b) => (10, [a, b, 0]),
            Sqrt(a) => (11, [a, 0, 0]),
            Log2(a) => (12, [a, 0, 0]),
            Exp2(a) => (13, [a, 0, 0]),
            Select(c, a, b) => (14, [c, a, b]),
            Gt(a, b) => (15, [a, b, 0]),
            Lt(a, b) => (16, [a, b, 0]),
            Eq(a, b) => (17, [a, b, 0]),
            And(a, b) => (18, [a, b, 0]),
        }
    }

    /// Whether it makes a bool.
    #[must_use]
    pub fn is_bool(self) -> bool {
        matches!(self, CurveOp::Gt(..) | CurveOp::Lt(..) | CurveOp::Eq(..) | CurveOp::And(..))
    }

    /// Its operands, each with whether it must be a bool.
    fn operands(self) -> Vec<(u32, bool)> {
        use CurveOp::*;
        match self {
            Imm(_) => vec![],
            Neg(a) | Abs(a) | Sqrt(a) | Log2(a) | Exp2(a) => vec![(a, false)],
            Add(a, b) | Sub(a, b) | Mul(a, b) | Div(a, b) | Min(a, b) | Max(a, b) | Gt(a, b) | Lt(a, b) | Eq(a, b) => {
                vec![(a, false), (b, false)]
            }
            And(a, b) => vec![(a, true), (b, true)],
            Fma(a, b, c) => vec![(a, false), (b, false), (c, false)],
            Select(c, a, b) => vec![(c, true), (a, false), (b, false)],
        }
    }
}

/// Why `ops` is not a curve: each operand an earlier value of the type it takes, constants finite, at least three
/// operations and at most [`OPS_MAX`], the last three floats.
pub fn check(ops: &[CurveOp]) -> Result<(), String> {
    if ops.len() < 3 {
        return Err("a curve has at least three operations (its last three are the colour)".into());
    }
    if ops.len() > OPS_MAX {
        return Err(format!("a curve has at most {OPS_MAX} operations"));
    }
    let mut is_bool = vec![false; INPUTS as usize];
    for (i, op) in ops.iter().enumerate() {
        if let CurveOp::Imm(f) = op
            && !f.is_finite()
        {
            return Err(format!("operation {i}: a constant is a finite number"));
        }
        for (v, want_bool) in op.operands() {
            let Some(&b) = is_bool.get(v as usize) else {
                return Err(format!("operation {i} uses value {v}, which is not made before it"));
            };
            if b != want_bool {
                return Err(format!(
                    "operation {i} takes value {v} as a {}, which it is not",
                    if want_bool { "bool" } else { "float" }
                ));
            }
        }
        is_bool.push(op.is_bool());
    }
    if is_bool[is_bool.len() - 3..].iter().any(|&b| b) {
        return Err("a curve's last three operations are the colour: floats".into());
    }
    Ok(())
}

/// The curve as `game.h`'s words, 4 an operation.
#[must_use]
pub fn encode(ops: &[CurveOp]) -> Vec<u32> {
    let mut out = Vec::with_capacity(ops.len() * 4);
    for op in ops {
        let (code, [a, b, c]) = op.parts();
        out.extend_from_slice(&[code, a, b, c]);
    }
    out
}

/// The curve run on floats, as the renderer emits it (`a / b` as `a * (1 / b)`): the colour from the inputs.
#[must_use]
pub fn evaluate(ops: &[CurveOp], inputs: [f32; 5]) -> [f32; 3] {
    #[derive(Clone, Copy)]
    enum V {
        F(f32),
        B(bool),
    }
    let mut v: Vec<V> = inputs.iter().map(|&x| V::F(x)).collect();
    let f = |v: &[V], i: u32| match v.get(i as usize) {
        Some(V::F(x)) => *x,
        _ => f32::NAN,
    };
    let b = |v: &[V], i: u32| matches!(v.get(i as usize), Some(V::B(true)));
    for op in ops {
        use CurveOp::*;
        let r = match *op {
            Imm(x) => V::F(x),
            Add(x, y) => V::F(f(&v, x) + f(&v, y)),
            Sub(x, y) => V::F(f(&v, x) - f(&v, y)),
            Mul(x, y) => V::F(f(&v, x) * f(&v, y)),
            Fma(x, y, z) => V::F(f(&v, x).mul_add(f(&v, y), f(&v, z))),
            Div(x, y) => V::F(f(&v, x) * (1.0 / f(&v, y))),
            Neg(x) => V::F(-f(&v, x)),
            Abs(x) => V::F(f(&v, x).abs()),
            Min(x, y) => V::F(f(&v, x).min(f(&v, y))),
            Max(x, y) => V::F(f(&v, x).max(f(&v, y))),
            Sqrt(x) => V::F(f(&v, x).sqrt()),
            Log2(x) => V::F(f(&v, x).log2()),
            Exp2(x) => V::F(f(&v, x).exp2()),
            Select(c, x, y) => V::F(if b(&v, c) { f(&v, x) } else { f(&v, y) }),
            Gt(x, y) => V::B(f(&v, x) > f(&v, y)),
            Lt(x, y) => V::B(f(&v, x) < f(&v, y)),
            Eq(x, y) => V::B(f(&v, x) == f(&v, y)),
            And(x, y) => V::B(b(&v, x) && b(&v, y)),
        };
        v.push(r);
    }
    let n = v.len() as u32;
    [f(&v, n.wrapping_sub(3)), f(&v, n.wrapping_sub(2)), f(&v, n.wrapping_sub(1))]
}

/// A float value of a curve being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct F(pub u32);
/// A bool value of a curve being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct B(pub u32);

/// Makes a curve's operations: each method adds one and gives its value. [`CurveBuilder::finish`] ends it with the
/// colour.
#[derive(Debug, Clone, Default)]
pub struct CurveBuilder {
    ops: Vec<CurveOp>,
}

impl CurveBuilder {
    /// A curve with no operations yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// The inputs: the scene's red, green and blue, the exposure, the peak.
    #[must_use]
    pub fn inputs(&self) -> ([F; 3], F, F) {
        ([F(0), F(1), F(2)], F(3), F(4))
    }
    fn push(&mut self, op: CurveOp) -> u32 {
        self.ops.push(op);
        INPUTS + u32::try_from(self.ops.len() - 1).unwrap_or(u32::MAX - INPUTS)
    }
    /// A constant.
    pub fn imm(&mut self, x: f32) -> F {
        F(self.push(CurveOp::Imm(x)))
    }
    /// a + b.
    pub fn add(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Add(a.0, b.0)))
    }
    /// a - b.
    pub fn sub(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Sub(a.0, b.0)))
    }
    /// a * b.
    pub fn mul(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Mul(a.0, b.0)))
    }
    /// a * b + c.
    pub fn fma(&mut self, a: F, b: F, c: F) -> F {
        F(self.push(CurveOp::Fma(a.0, b.0, c.0)))
    }
    /// a / b.
    pub fn div(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Div(a.0, b.0)))
    }
    /// -a.
    pub fn neg(&mut self, a: F) -> F {
        F(self.push(CurveOp::Neg(a.0)))
    }
    /// |a|.
    pub fn abs(&mut self, a: F) -> F {
        F(self.push(CurveOp::Abs(a.0)))
    }
    /// The smaller.
    pub fn min(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Min(a.0, b.0)))
    }
    /// The larger.
    pub fn max(&mut self, a: F, b: F) -> F {
        F(self.push(CurveOp::Max(a.0, b.0)))
    }
    /// The square root.
    pub fn sqrt(&mut self, a: F) -> F {
        F(self.push(CurveOp::Sqrt(a.0)))
    }
    /// log2.
    pub fn log2(&mut self, a: F) -> F {
        F(self.push(CurveOp::Log2(a.0)))
    }
    /// exp2.
    pub fn exp2(&mut self, a: F) -> F {
        F(self.push(CurveOp::Exp2(a.0)))
    }
    /// c ? a : b.
    pub fn select(&mut self, c: B, a: F, b: F) -> F {
        F(self.push(CurveOp::Select(c.0, a.0, b.0)))
    }
    /// a > b.
    pub fn gt(&mut self, a: F, b: F) -> B {
        B(self.push(CurveOp::Gt(a.0, b.0)))
    }
    /// a < b.
    pub fn lt(&mut self, a: F, b: F) -> B {
        B(self.push(CurveOp::Lt(a.0, b.0)))
    }
    /// a == b.
    pub fn eq(&mut self, a: F, b: F) -> B {
        B(self.push(CurveOp::Eq(a.0, b.0)))
    }
    /// a && b.
    pub fn and(&mut self, a: B, b: B) -> B {
        B(self.push(CurveOp::And(a.0, b.0)))
    }
    /// The operations, the colour `out` last (each copied to the end as `out + 0`, unless it is the end already).
    #[must_use]
    pub fn finish(mut self, out: [F; 3]) -> Vec<CurveOp> {
        let n = INPUTS + u32::try_from(self.ops.len()).unwrap_or(0);
        if out != [F(n.wrapping_sub(3)), F(n.wrapping_sub(2)), F(n.wrapping_sub(1))] {
            let zero = self.imm(0.0);
            for c in out {
                self.add(c, zero);
            }
        }
        self.ops
    }
}

/// A script's curve (`[["imm", 0.5], ["fma", 0, 5, 1], ...]`) as operations, checked.
pub fn of_json(v: &serde_json::Value) -> ApiResult<Vec<CurveOp>> {
    let Some(list) = v.as_array() else {
        return Err(ApiError::argument("options.curve is a list of operations, each [name, ...operands]"));
    };
    if list.len() > OPS_MAX {
        return Err(ApiError::argument(format!("options.curve has at most {OPS_MAX} operations")));
    }
    let mut ops = Vec::with_capacity(list.len());
    for (i, item) in list.iter().enumerate() {
        let bad = || ApiError::argument(format!("options.curve[{i}] is [name, ...operands] ({})", NAMES.join(", ")));
        let parts = item.as_array().ok_or_else(bad)?;
        let name = parts.first().and_then(serde_json::Value::as_str).ok_or_else(bad)?;
        let nums: Vec<f64> = parts[1..].iter().map(|p| p.as_f64().ok_or_else(bad)).collect::<ApiResult<_>>()?;
        let value = |k: usize| -> ApiResult<u32> {
            let n = *nums.get(k).ok_or_else(bad)?;
            if n.fract() != 0.0 || !(0.0..f64::from(u32::MAX)).contains(&n) {
                return Err(ApiError::argument(format!("options.curve[{i}]'s operands are values: whole numbers")));
            }
            Ok(n as u32)
        };
        let arity = match name {
            "imm" | "neg" | "abs" | "sqrt" | "log2" | "exp2" => 1,
            "fma" | "select" => 3,
            _ if NAMES.contains(&name) => 2,
            _ => return Err(bad()),
        };
        if nums.len() != arity {
            return Err(ApiError::argument(format!("options.curve[{i}]: {name} takes {arity} operands")));
        }
        use CurveOp::*;
        let op = match name {
            "imm" => Imm(nums[0] as f32),
            "add" => Add(value(0)?, value(1)?),
            "sub" => Sub(value(0)?, value(1)?),
            "mul" => Mul(value(0)?, value(1)?),
            "fma" => Fma(value(0)?, value(1)?, value(2)?),
            "div" => Div(value(0)?, value(1)?),
            "neg" => Neg(value(0)?),
            "abs" => Abs(value(0)?),
            "min" => Min(value(0)?, value(1)?),
            "max" => Max(value(0)?, value(1)?),
            "sqrt" => Sqrt(value(0)?),
            "log2" => Log2(value(0)?),
            "exp2" => Exp2(value(0)?),
            "select" => Select(value(0)?, value(1)?, value(2)?),
            "gt" => Gt(value(0)?, value(1)?),
            "lt" => Lt(value(0)?, value(1)?),
            "eq" => Eq(value(0)?, value(1)?),
            _ => And(value(0)?, value(1)?),
        };
        ops.push(op);
    }
    check(&ops).map_err(|e| ApiError::argument(format!("options.curve: {e}")))?;
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_built_curve_runs_and_encodes() {
        let mut c = CurveBuilder::new();
        let ([r, g, b], exposure, peak) = c.inputs();
        let half = c.imm(0.5);
        let out = [c.mul(r, exposure), c.min(g, peak), c.fma(b, half, half)];
        let ops = c.finish(out);
        assert!(check(&ops).is_ok());
        assert_eq!(evaluate(&ops, [2.0, 9.0, 1.0, 3.0, 4.0]), [6.0, 4.0, 1.0]);
        let words = encode(&ops);
        assert_eq!(words.len(), ops.len() * 4);
        assert_eq!(&words[..4], &[1, 0.5f32.to_bits(), 0, 0]);
        assert_eq!(&words[4..8], &[4, 0, 3, 0]);
    }

    #[test]
    fn a_colour_not_last_is_moved_to_the_end() {
        let c = CurveBuilder::new();
        let ([r, g, b], _, _) = c.inputs();
        let ops = c.finish([b, g, r]);
        assert!(check(&ops).is_ok());
        assert_eq!(evaluate(&ops, [1.0, 2.0, 3.0, 0.0, 0.0]), [3.0, 2.0, 1.0]);
    }

    #[test]
    fn bad_curves_are_refused() {
        use CurveOp::*;
        assert!(check(&[Imm(1.0), Imm(2.0)]).is_err(), "too short");
        assert!(check(&[Add(0, 9), Imm(1.0), Imm(1.0)]).is_err(), "a value before it is made");
        assert!(check(&[Gt(0, 1), Add(5, 0), Imm(1.0), Imm(1.0)]).is_err(), "a bool as a float");
        assert!(check(&[Select(0, 1, 2), Imm(1.0), Imm(1.0)]).is_err(), "a float as a bool");
        assert!(check(&[Imm(1.0), Imm(1.0), Gt(0, 1)]).is_err(), "a bool in the colour");
        assert!(check(&[Imm(f32::NAN), Imm(1.0), Imm(1.0)]).is_err(), "not a number");
        assert!(check(&vec![Imm(1.0); OPS_MAX + 1]).is_err(), "too long");
    }

    #[test]
    fn a_scripts_curve_is_read() {
        let ops =
            of_json(&json!([["imm", 2], ["mul", 0, 5], ["gt", 6, 4], ["select", 7, 6, 4], ["add", 1, 5], ["abs", 2]]))
                .unwrap();
        assert_eq!(ops[3], CurveOp::Select(7, 6, 4));
        assert_eq!(evaluate(&ops, [3.0, 1.0, -2.0, 1.0, 5.0]), [6.0, 3.0, 2.0]);
        for bad in [json!(1), json!([["nope", 1]]), json!([["add", 1]]), json!([["add", 0.5, 1]]), json!([[1, 2]])] {
            assert!(of_json(&bad).is_err(), "{bad}");
        }
    }
}
