use crate::check::header;
use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use wasm_encoder::{BlockType, Function, Ieee32, Instruction as I, MemArg, MemArgTarget, ValType};

pub fn mem(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

pub fn f32c(v: f32) -> I<'static> {
    I::F32Const(Ieee32::from(v))
}

fn emit_clamp_const(f: &mut Function, lo: f32, hi: f32) {
    f.instruction(&f32c(lo));
    f.instruction(&I::F32Max);
    f.instruction(&f32c(hi));
    f.instruction(&I::F32Min);
}

/// `fn polyblep(t: f32, dt: f32) -> f32`
/// Classic 2nd-order polynomial band-limited step residual.
pub fn emit_polyblep() -> Function {
    let (t, dt) = (0, 1);
    let x = 2;
    let mut f = Function::new([(1, ValType::F32)]);

    f.instruction(&I::LocalGet(dt));
    f.instruction(&f32c(1e-7));
    f.instruction(&I::F32Le);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(t));
    f.instruction(&I::LocalGet(dt));
    f.instruction(&I::F32Lt);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(t));
    f.instruction(&I::LocalGet(dt));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(x));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(t));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(dt));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Gt);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(t));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(dt));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(x));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Add);
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&f32c(0.0));
    f.instruction(&I::End);
    f
}

/// Cytomic TPT State Variable Filter (Andrew Simper):
/// `fn svf(ptr: i32, x: f32, hz: f32, res: f32, mode: i32) -> f32`
/// Layout at `ptr`: `+0: ic1eq (f32)`, `+4: ic2eq (f32)`.
/// Modes: 0=LP, 1=HP, 2=BP, 3=Notch.
pub fn emit_svf(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_tan = math[pact_spec::abi::math_imports::TAN_F32];
    let (ptr, x, hz, res, mode) = (0, 1, 2, 3, 4);
    let (g, k, a1, a2, a3) = (5, 6, 7, 8, 9);
    let (ic1, ic2, v1, v2, v3) = (10, 11, 12, 13, 14);
    let mut f = Function::new([(10, ValType::F32)]);

    f.instruction(&f32c(PI));
    f.instruction(&I::LocalGet(hz));
    f.instruction(&f32c(10.0));
    f.instruction(&I::F32Max);
    f.instruction(&I::I32Const(header::SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&f32c(0.45));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Min);
    f.instruction(&I::F32Mul);
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(fn_tan));
    f.instruction(&I::LocalSet(g));

    f.instruction(&f32c(2.0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(res));
    emit_clamp_const(&mut f, 0.0, 0.99);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(k));

    f.instruction(&f32c(1.0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(g));
    f.instruction(&I::LocalGet(g));
    f.instruction(&I::LocalGet(k));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(a1));
    f.instruction(&I::LocalGet(g));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(a2));
    f.instruction(&I::LocalGet(g));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a3));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(ic1));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::LocalSet(ic2));

    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(ic2));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(v3));

    f.instruction(&I::LocalGet(a1));
    f.instruction(&I::LocalGet(ic1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(a2));
    f.instruction(&I::LocalGet(v3));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(v1));

    f.instruction(&I::LocalGet(ic2));
    f.instruction(&I::LocalGet(a2));
    f.instruction(&I::LocalGet(ic1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(a3));
    f.instruction(&I::LocalGet(v3));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(v2));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(v1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(ic1));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(v2));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(ic2));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(4, 2)));

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(v2));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(k));
    f.instruction(&I::LocalGet(v1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(v2));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(v1));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(k));
    f.instruction(&I::LocalGet(v1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::End);
    f
}

/// `fn onepole(ptr: i32, x: f32, hz: f32, highpass: i32) -> f32`
pub fn emit_onepole(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    let (ptr, x, hz, highpass) = (0, 1, 2, 3);
    let (a, y) = (4, 5);
    let mut f = Function::new([(2, ValType::F32)]);

    f.instruction(&f32c(-TAU));
    f.instruction(&I::LocalGet(hz));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Max);
    f.instruction(&I::I32Const(header::SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&f32c(0.45));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Min);
    f.instruction(&I::F32Mul);
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(fn_exp));
    f.instruction(&I::LocalSet(a));

    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(a));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(a));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(y));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(y));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::Drop);

    f.instruction(&I::LocalGet(highpass));
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(y));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(y));
    f.instruction(&I::End);
    f.instruction(&I::End);
    f
}

/// Audio EQ Cookbook Biquad (Transposed Direct Form II):
/// `fn biquad(ptr: i32, x: f32, hz: f32, q: f32, db: f32, mode: i32) -> f32`
/// Modes: 0=LP, 1=HP, 2=BP, 3=Peak, 4=LowShelf, 5=HighShelf.
/// Layout at `ptr`: `+0: z1 (f32)`, `+4: z2 (f32)`.
pub fn emit_biquad(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_sin = math[pact_spec::abi::math_imports::SIN_F32];
    let fn_cos = math[pact_spec::abi::math_imports::COS_F32];
    let fn_exp2 = math[pact_spec::abi::math_imports::EXP2_F32];
    let (ptr, x, hz, q, db, mode) = (0, 1, 2, 3, 4, 5);
    let (w0, cos_w0, sin_w0, alpha, amplitude) = (6, 7, 8, 9, 10);
    let (b0, b1, b2, a0, a1, a2) = (11, 12, 13, 14, 15, 16);
    let (y, tmp) = (17, 18);
    let mut f = Function::new([(13, ValType::F32)]);

    f.instruction(&f32c(TAU));
    f.instruction(&I::LocalGet(hz));
    f.instruction(&f32c(10.0));
    f.instruction(&I::F32Max);
    f.instruction(&I::I32Const(header::SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&f32c(0.45));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Min);
    f.instruction(&I::F32Mul);
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(w0));
    f.instruction(&I::Call(fn_cos));
    f.instruction(&I::LocalSet(cos_w0));
    f.instruction(&I::LocalGet(w0));
    f.instruction(&I::Call(fn_sin));
    f.instruction(&I::LocalTee(sin_w0));

    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(q));
    emit_clamp_const(&mut f, 0.1, 20.0);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(alpha));

    f.instruction(&I::LocalGet(db));
    emit_clamp_const(&mut f, -36.0, 36.0);
    f.instruction(&f32c(0.083_048_2));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(fn_exp2));
    f.instruction(&I::LocalSet(amplitude));

    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(b0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(a0));

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalTee(b1));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(b0));
    f.instruction(&I::LocalSet(b2));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a1));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(tmp));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(b0));
    f.instruction(&I::LocalSet(b2));
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Neg);
    f.instruction(&I::LocalSet(b1));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a1));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::LocalSet(b0));
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(b1));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Neg);
    f.instruction(&I::LocalSet(b2));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a1));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(b0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(b1));
    f.instruction(&I::LocalSet(a1));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(b2));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Sqrt);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(tmp));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b1));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b2));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a1));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(mode));
    f.instruction(&I::I32Const(5));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Sqrt);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(alpha));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(tmp));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b0));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b1));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(b2));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(a0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(a1));
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(amplitude));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(cos_w0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(tmp));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(a2));
    f.instruction(&I::End);

    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(a0));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(tmp));
    for idx in [b0, b1, b2, a1, a2] {
        f.instruction(&I::LocalGet(idx));
        f.instruction(&I::LocalGet(tmp));
        f.instruction(&I::F32Mul);
        f.instruction(&I::LocalSet(idx));
    }

    f.instruction(&I::LocalGet(b0));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(y));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(b1));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(a1));
    f.instruction(&I::LocalGet(y));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(b2));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(a2));
    f.instruction(&I::LocalGet(y));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(4, 2)));

    f.instruction(&I::LocalGet(y));
    f.instruction(&I::End);
    f
}

/// `fn adsr_tick(ptr: i32, gate: f32, atk_ms: f32, dec_ms: f32, sus: f32, rel_ms: f32) -> f32`
/// Layout at `ptr`: `+0: stage (i32: 0=idle,1=atk,2=dec,3=rel)`, `+4: level (f32)`, `+8: prev_gate (f32)`.
pub fn emit_adsr() -> Function {
    let (ptr, gate, attack_ms, decay_ms, sustain, release_ms) = (0, 1, 2, 3, 4, 5);
    let (stage, level, prev_gate, step, clamped_sustain) = (6, 7, 8, 9, 10);
    let mut f = Function::new([(1, ValType::I32), (4, ValType::F32)]);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(stage));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::LocalSet(level));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(prev_gate));

    f.instruction(&I::LocalGet(sustain));
    emit_clamp_const(&mut f, 0.0, 1.0);
    f.instruction(&I::LocalSet(clamped_sustain));

    f.instruction(&I::LocalGet(gate));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Gt);
    f.instruction(&I::LocalGet(prev_gate));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Le);
    f.instruction(&I::I32And);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(stage));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(gate));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Le);
    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32And);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::LocalSet(stage));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(attack_ms));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalGet(level));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(level));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Ge);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(level));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::LocalSet(stage));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(decay_ms));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(step));
    f.instruction(&I::LocalGet(level));
    f.instruction(&I::LocalGet(step));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(clamped_sustain));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(level));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(release_ms));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(step));
    f.instruction(&I::LocalGet(level));
    f.instruction(&I::LocalGet(step));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalTee(level));
    f.instruction(&f32c(1e-5));
    f.instruction(&I::F32Le);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(level));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(stage));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(stage));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(level));
    f.instruction(&I::F32Store(mem(4, 2)));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(gate));
    f.instruction(&I::F32Store(mem(8, 2)));

    f.instruction(&I::LocalGet(level));
    f.instruction(&I::End);
    f
}

/// `fn smooth_tick(ptr: i32, target: f32, time_ms: f32) -> f32`
/// Layout at `ptr`: `+0: value (f32)`, `+4: inited (i32)`.
pub fn emit_smooth(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    let (ptr, target, time_ms) = (0, 1, 2);
    let (coefficient, value) = (3, 4);
    let mut f = Function::new([(2, ValType::F32)]);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(target));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Store(mem(4, 2)));
    f.instruction(&I::LocalGet(target));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&f32c(-1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(time_ms));
    f.instruction(&f32c(0.05));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::Call(fn_exp));
    f.instruction(&I::LocalSet(coefficient));

    f.instruction(&I::LocalGet(target));
    f.instruction(&I::LocalGet(coefficient));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(target));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(value));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(value));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// `fn env_follower_tick(ptr: i32, x: f32, atk_ms: f32, rel_ms: f32) -> f32`
pub fn emit_env_follower(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    let (ptr, x, attack_ms, release_ms) = (0, 1, 2, 3);
    let (rectified, current, time_ms, coefficient) = (4, 5, 6, 7);
    let mut f = Function::new([(4, ValType::F32)]);

    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Abs);
    f.instruction(&I::LocalSet(rectified));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(current));

    f.instruction(&I::LocalGet(rectified));
    f.instruction(&I::LocalGet(current));
    f.instruction(&I::F32Gt);
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(attack_ms));
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(release_ms));
    f.instruction(&I::End);
    f.instruction(&f32c(0.05));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(time_ms));

    f.instruction(&f32c(-1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(time_ms));
    f.instruction(&I::F32Div);
    f.instruction(&I::Call(fn_exp));
    f.instruction(&I::LocalSet(coefficient));

    f.instruction(&I::LocalGet(rectified));
    f.instruction(&I::LocalGet(coefficient));
    f.instruction(&I::LocalGet(current));
    f.instruction(&I::LocalGet(rectified));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(current));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(current));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// Delay / Allpass layout at `ptr`:
/// `+0: write_idx (i32)`, `+4: cap (i32)`, `+8..: buf ([f32; cap])`.
/// `fn delay_write(ptr: i32, x: f32)`
pub fn emit_delay_write() -> Function {
    let (ptr, x) = (0, 1);
    let (write_idx, capacity) = (2, 3);
    let mut f = Function::new([(2, ValType::I32)]);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(write_idx));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::LocalTee(capacity));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(write_idx));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::F32Store(mem(8, 2)));

    f.instruction(&I::LocalGet(write_idx));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalTee(write_idx));
    f.instruction(&I::LocalGet(capacity));
    f.instruction(&I::I32GeS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(write_idx));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(write_idx));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// Fractional linearly-interpolated delay read:
/// `fn delay_read(ptr: i32, delay_samples: f32) -> f32`
/// Note: `delay_samples = 1.0` reads the most recently written sample (`write_idx - 1`).
pub fn emit_delay_read() -> Function {
    let (ptr, delay_samples) = (0, 1);
    let (write_idx, capacity, i0, i1) = (2, 3, 4, 5);
    let (delay, fraction, s0, s1) = (6, 7, 8, 9);
    let mut f = Function::new([(4, ValType::I32), (4, ValType::F32)]);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(write_idx));
    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::LocalTee(capacity));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(delay_samples));
    f.instruction(&I::LocalGet(capacity));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Sub);
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::F32Min);
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(delay));

    f.instruction(&I::LocalGet(delay));
    f.instruction(&I::F32Floor);
    f.instruction(&I::LocalTee(fraction));
    f.instruction(&I::I32TruncF32S);
    f.instruction(&I::LocalSet(i0));
    f.instruction(&I::LocalGet(delay));
    f.instruction(&I::LocalGet(fraction));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(fraction));

    f.instruction(&I::LocalGet(write_idx));
    f.instruction(&I::LocalGet(i0));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(i0));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(i0));
    f.instruction(&I::LocalGet(capacity));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(i0));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(i0));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(i1));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(i1));
    f.instruction(&I::LocalGet(capacity));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(i1));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(i0));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(s0));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(i1));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(s1));

    f.instruction(&I::LocalGet(s0));
    f.instruction(&I::LocalGet(fraction));
    f.instruction(&I::LocalGet(s1));
    f.instruction(&I::LocalGet(s0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::End);
    f
}

/// `fn delay_process(ptr: i32, x: f32, delay_samples: f32, fb: f32) -> f32`
pub fn emit_delay_process(fn_read: u32, fn_write: u32) -> Function {
    let (ptr, x, delay_samples, feedback) = (0, 1, 2, 3);
    let delayed = 4;
    let mut f = Function::new([(1, ValType::F32)]);

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(delay_samples));
    f.instruction(&I::Call(fn_read));
    f.instruction(&I::LocalSet(delayed));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(delayed));
    f.instruction(&I::LocalGet(feedback));
    emit_clamp_const(&mut f, -0.995, 0.995);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::Call(fn_write));

    f.instruction(&I::LocalGet(delayed));
    f.instruction(&I::End);
    f
}

/// Schroeder allpass diffuser:
/// `fn allpass_tick(ptr: i32, x: f32, delay_samples: f32, gain: f32) -> f32`
pub fn emit_allpass_tick(fn_read: u32, fn_write: u32) -> Function {
    let (ptr, x, delay_samples, gain) = (0, 1, 2, 3);
    let (clamped_gain, delayed, v) = (4, 5, 6);
    let mut f = Function::new([(3, ValType::F32)]);

    f.instruction(&I::LocalGet(gain));
    emit_clamp_const(&mut f, -0.95, 0.95);
    f.instruction(&I::LocalSet(clamped_gain));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(delay_samples));
    f.instruction(&I::Call(fn_read));
    f.instruction(&I::LocalSet(delayed));

    f.instruction(&I::LocalGet(x));
    f.instruction(&I::LocalGet(clamped_gain));
    f.instruction(&I::LocalGet(delayed));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(v));

    f.instruction(&I::LocalGet(ptr));
    f.instruction(&I::LocalGet(v));
    f.instruction(&I::Call(fn_write));

    f.instruction(&I::LocalGet(delayed));
    f.instruction(&I::LocalGet(clamped_gain));
    f.instruction(&I::LocalGet(v));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::End);
    f
}

/// Deterministic xorshift32 white noise in `[-1.0, 1.0]`: `fn noise() -> f32`
pub fn emit_noise() -> Function {
    let state = 0;
    let mut f = Function::new([(1, ValType::I32)]);

    f.instruction(&I::I32Const(header::RNG_STATE as i32));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalTee(state));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0x1234_5678));
    f.instruction(&I::LocalSet(state));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(state));
    f.instruction(&I::LocalGet(state));
    f.instruction(&I::I32Const(13));
    f.instruction(&I::I32Shl);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(state));

    f.instruction(&I::LocalGet(state));
    f.instruction(&I::LocalGet(state));
    f.instruction(&I::I32Const(17));
    f.instruction(&I::I32ShrU);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(state));

    f.instruction(&I::LocalGet(state));
    f.instruction(&I::LocalGet(state));
    f.instruction(&I::I32Const(5));
    f.instruction(&I::I32Shl);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(state));

    f.instruction(&I::I32Const(header::RNG_STATE as i32));
    f.instruction(&I::LocalGet(state));
    f.instruction(&I::I32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(state));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&f32c(4.656_613e-10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::End);
    f
}

/// `fn bytes_eq(a: i32, b: i32, len: i32) -> i32`
pub fn emit_bytes_eq() -> Function {
    let (a, b, len) = (0, 1, 2);
    let i = 3;
    let mut f = Function::new([(1, ValType::I32)]);

    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::LocalGet(len));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));

    f.instruction(&I::LocalGet(a));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalGet(b));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Ne);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(i));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(i));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::I32Const(1));
    f.instruction(&I::End);
    f
}

/// Compact JSON numeric property extractor for `arg("key", default)` inside tools:
/// `fn arg_f32(args_ptr: i32, args_len: i32, pat_ptr: i32, pat_len: i32, default: f32) -> f32`
/// Finds `"key"` followed by optional whitespace + `:` + optional whitespace + signed decimal number.
pub fn emit_arg_f32(fn_bytes_eq: u32) -> Function {
    let (args_ptr, args_len, pat_ptr, pat_len, default) = (0, 1, 2, 3, 4);
    let (i, pos, byte, negative, has_digit) = (5, 6, 7, 8, 9);
    let (value, scale) = (10, 11);
    let mut f = Function::new([(5, ValType::I32), (2, ValType::F32)]);

    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::LocalGet(pat_len));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32GtU);
    f.instruction(&I::BrIf(1));

    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(pat_ptr));
    f.instruction(&I::LocalGet(pat_len));
    f.instruction(&I::Call(fn_bytes_eq));
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(i));
    f.instruction(&I::LocalGet(pat_len));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalTee(byte));
    f.instruction(&I::I32Const(b' ' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(byte));
    f.instruction(&I::I32Const(b'\t' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32Eqz);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b':' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));

    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalTee(byte));
    f.instruction(&I::I32Const(b' ' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(byte));
    f.instruction(&I::I32Const(b'\t' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32Eqz);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(negative));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'-' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(negative));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(value));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(has_digit));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'0' as i32));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(byte));
    f.instruction(&I::I32Const(10));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(value));
    f.instruction(&f32c(10.0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(byte));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(value));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(has_digit));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'.' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&f32c(0.1));
    f.instruction(&I::LocalSet(scale));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::LocalGet(args_len));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(args_ptr));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'0' as i32));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(byte));
    f.instruction(&I::I32Const(10));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(value));
    f.instruction(&I::LocalGet(byte));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::LocalGet(scale));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(value));
    f.instruction(&I::LocalGet(scale));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(scale));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(has_digit));
    f.instruction(&I::LocalGet(pos));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(pos));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(has_digit));
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(negative));
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(value));
    f.instruction(&I::F32Neg);
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(value));
    f.instruction(&I::End);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(i));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(i));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(default));
    f.instruction(&I::End);
    f
}
