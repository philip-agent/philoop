//! On-demand WebAssembly emitters for PACT's built-in DSP standard library:
//! PolyBLEP, Cytomic TPT SVF, OnePole, Audio EQ Cookbook Biquad, ADSR, Smooth,
//! EnvFollower, fractional Delay, Schroeder Allpass, deterministic xorshift32
//! noise, byte comparison, and compact JSON numeric argument parsing.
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

/// Emit `clamp(top_of_stack, lo, hi)` using Wasm `f32.max` / `f32.min` (safe on NaN-canonical host).
fn emit_clamp_const(f: &mut Function, lo: f32, hi: f32) {
    f.instruction(&f32c(lo));
    f.instruction(&I::F32Max);
    f.instruction(&f32c(hi));
    f.instruction(&I::F32Min);
}

/// `fn polyblep(t: f32, dt: f32) -> f32`
/// Classic 2nd-order polynomial band-limited step residual.
pub fn emit_polyblep() -> Function {
    // params: 0=t, 1=dt
    // locals: 2=x
    let mut f = Function::new([(1, ValType::F32)]);
    // if dt <= 1e-7 -> return 0
    f.instruction(&I::LocalGet(1));
    f.instruction(&f32c(1e-7));
    f.instruction(&I::F32Le);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // if t < dt: x = t / dt; return x + x - x*x - 1
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Lt);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(2));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // if t > 1.0 - dt: x = (t - 1.0) / dt; return x*x + x + x + 1
    f.instruction(&I::LocalGet(0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Gt);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(2));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(2));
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
    // params: 0=ptr, 1=x, 2=hz, 3=res, 4=mode
    // locals: 5=g, 6=k, 7=a1, 8=a2, 9=a3, 10=ic1, 11=ic2, 12=v1, 13=v2, 14=v3
    let mut f = Function::new([(10, ValType::F32)]);

    // sr = mem[SAMPLE_RATE_F32]; fc = clamp(hz, 10.0, 0.45 * sr)
    // g = tan(PI * fc * inv_sr)
    f.instruction(&f32c(PI));
    f.instruction(&I::LocalGet(2));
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
    f.instruction(&I::LocalSet(5)); // g

    // k = 2.0 - 2.0 * clamp(res, 0.0, 0.99)
    f.instruction(&f32c(2.0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(3));
    emit_clamp_const(&mut f, 0.0, 0.99);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(6)); // k

    // a1 = 1.0 / (1.0 + g * (g + k))
    f.instruction(&f32c(1.0));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalTee(7)); // a1
                                    // a2 = g * a1
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(8)); // a2
                                    // a3 = g * a2
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(9)); // a3

    // Load ic1eq, ic2eq
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(10));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::LocalSet(11));

    // v3 = x - ic2eq
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(14));

    // v1 = a1 * ic1eq + a2 * v3
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::LocalGet(14));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(12));

    // v2 = ic2eq + a2 * ic1eq + a3 * v3
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(14));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(13));

    // ic1eq = 2*v1 - ic1eq; ic2eq = 2*v2 - ic2eq
    f.instruction(&I::LocalGet(0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(12));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(0));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(13));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(4, 2)));

    // mode 0 = LP (v2)
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(13));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // mode 1 = HP (x - k*v1 - v2)
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(12));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(13));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // mode 2 = BP (v1)
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(12));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // mode 3 = Notch (x - k*v1)
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(12));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::End);
    f
}

/// `fn onepole(ptr: i32, x: f32, hz: f32, highpass: i32) -> f32`
pub fn emit_onepole(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    // params: 0=ptr, 1=x, 2=hz, 3=highpass
    // locals: 4=a, 5=y
    let mut f = Function::new([(2, ValType::F32)]);
    // a = exp(-TAU * clamp(hz, 1.0, 0.45*sr) * inv_sr)
    f.instruction(&f32c(-TAU));
    f.instruction(&I::LocalGet(2));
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
    f.instruction(&I::LocalSet(4)); // a

    // y = (1 - a) * x + a * z1
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(5));
    // store z1 = y
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::Drop);

    f.instruction(&I::LocalGet(3));
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Sub);
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(5));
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
    // params: 0=ptr, 1=x, 2=hz, 3=q, 4=db, 5=mode
    // locals: 6=w0, 7=cs, 8=sn, 9=alpha, 10=A, 11=b0, 12=b1, 13=b2, 14=a0, 15=a1, 16=a2, 17=y, 18=tmp
    let mut f = Function::new([(13, ValType::F32)]);

    // w0 = TAU * clamp(hz, 10.0, 0.45*sr) * inv_sr
    f.instruction(&f32c(TAU));
    f.instruction(&I::LocalGet(2));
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
    f.instruction(&I::LocalTee(6));
    f.instruction(&I::Call(fn_cos));
    f.instruction(&I::LocalSet(7)); // cs
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::Call(fn_sin));
    f.instruction(&I::LocalTee(8)); // sn

    // alpha = sn / (2.0 * clamp(q, 0.1, 20.0))
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(3));
    emit_clamp_const(&mut f, 0.1, 20.0);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(9)); // alpha

    // A = 10^(db/40) = exp2(clamp(db, -36, 36) * 0.0830482024)
    f.instruction(&I::LocalGet(4));
    emit_clamp_const(&mut f, -36.0, 36.0);
    f.instruction(&f32c(0.083_048_2));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(fn_exp2));
    f.instruction(&I::LocalSet(10)); // A

    // Default pass-through coeffs (overwritten by mode branches)
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(11));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(14));

    // mode 0: Lowpass
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalTee(12)); // b1 = 1 - cs
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(11)); // b0 = (1-cs)/2
    f.instruction(&I::LocalSet(13)); // b2 = b0
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14)); // a0 = 1 + alpha
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(15)); // a1 = -2*cs
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16)); // a2 = 1 - alpha
    f.instruction(&I::End);

    // mode 1: Highpass
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(18));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(11));
    f.instruction(&I::LocalSet(13));
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Neg);
    f.instruction(&I::LocalSet(12));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(15));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16));
    f.instruction(&I::End);

    // mode 2: Bandpass (constant 0 dB peak gain)
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalSet(11));
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(12));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Neg);
    f.instruction(&I::LocalSet(13));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14));
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(15));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16));
    f.instruction(&I::End);

    // mode 3: Peaking EQ
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(11)); // b0 = 1 + alpha*A
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalTee(12)); // b1 = -2*cs
    f.instruction(&I::LocalSet(15)); // a1 = -2*cs
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(13)); // b2 = 1 - alpha*A
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14)); // a0 = 1 + alpha/A
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16)); // a2 = 1 - alpha/A
    f.instruction(&I::End);

    // mode 4: LowShelf
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    // tmp = 2 * sqrt(A) * alpha
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Sqrt);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(18));
    // b0 = A * ((A+1) - (A-1)*cs + tmp)
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(11));
    // b1 = 2*A * ((A-1) - (A+1)*cs)
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(12));
    // b2 = A * ((A+1) - (A-1)*cs - tmp)
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(13));
    // a0 = (A+1) + (A-1)*cs + tmp
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14));
    // a1 = -2 * ((A-1) + (A+1)*cs)
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(15));
    // a2 = (A+1) + (A-1)*cs - tmp
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16));
    f.instruction(&I::End);

    // mode 5: HighShelf
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(5));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Sqrt);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(18));
    // b0 = A * ((A+1) + (A-1)*cs + tmp)
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(11));
    // b1 = -2*A * ((A-1) + (A+1)*cs)
    f.instruction(&f32c(-2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(12));
    // b2 = A * ((A+1) + (A-1)*cs - tmp)
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(13));
    // a0 = (A+1) - (A-1)*cs + tmp
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(14));
    // a1 = 2 * ((A-1) - (A+1)*cs)
    f.instruction(&f32c(2.0));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(15));
    // a2 = (A+1) - (A-1)*cs - tmp
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(18));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(16));
    f.instruction(&I::End);

    // Normalize by inv_a0 = 1.0 / a0
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(14));
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(18));
    for idx in [11u32, 12, 13, 15, 16] {
        f.instruction(&I::LocalGet(idx));
        f.instruction(&I::LocalGet(18));
        f.instruction(&I::F32Mul);
        f.instruction(&I::LocalSet(idx));
    }

    // Transposed Direct Form II:
    // y = b0 * x + z1
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(17)); // y

    // z1 = b1 * x - a1 * y + z2
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(12));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(15));
    f.instruction(&I::LocalGet(17));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Store(mem(0, 2)));

    // z2 = b2 * x - a2 * y
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(13));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(16));
    f.instruction(&I::LocalGet(17));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Store(mem(4, 2)));

    f.instruction(&I::LocalGet(17));
    f.instruction(&I::End);
    f
}

/// `fn adsr_tick(ptr: i32, gate: f32, atk_ms: f32, dec_ms: f32, sus: f32, rel_ms: f32) -> f32`
/// Layout at `ptr`: `+0: stage (i32: 0=idle,1=atk,2=dec,3=rel)`, `+4: level (f32)`, `+8: prev_gate (f32)`.
pub fn emit_adsr() -> Function {
    // params: 0=ptr, 1=gate, 2=atk_ms, 3=dec_ms, 4=sus, 5=rel_ms
    // locals: 6=stage (i32), 7=level (f32), 8=prev_gate (f32), 9=step (f32), 10=sus_c (f32)
    let mut f = Function::new([(1, ValType::I32), (4, ValType::F32)]);

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(6)); // stage
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(4, 2)));
    f.instruction(&I::LocalSet(7)); // level
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(8)); // prev_gate

    f.instruction(&I::LocalGet(4));
    emit_clamp_const(&mut f, 0.0, 1.0);
    f.instruction(&I::LocalSet(10)); // sus_c

    // Rising edge: gate > 0.5 && prev_gate <= 0.5 -> stage = 1 (attack)
    f.instruction(&I::LocalGet(1));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Gt);
    f.instruction(&I::LocalGet(8));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Le);
    f.instruction(&I::I32And);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::End);

    // Gate off while active (stage == 1 || stage == 2) -> stage = 3 (release)
    f.instruction(&I::LocalGet(1));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Le);
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32And);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::End);

    // Stage 1: Attack (linear 0 -> 1 over atk_ms)
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    // step = 1000.0 * inv_sr / max(atk_ms, 0.1)
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(2));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(7));
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Ge);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalSet(7));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Stage 2: Decay (toward sustain)
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(3));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(9));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(7));
    f.instruction(&I::End);

    // Stage 3: Release (linear/smooth toward 0; idle below 1e-5)
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(3));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(5));
    f.instruction(&f32c(0.5));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::LocalSet(9));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalTee(7));
    f.instruction(&f32c(1e-5));
    f.instruction(&I::F32Le);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(7));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Save state
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Store(mem(4, 2)));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Store(mem(8, 2)));

    f.instruction(&I::LocalGet(7));
    f.instruction(&I::End);
    f
}

/// `fn smooth_tick(ptr: i32, target: f32, time_ms: f32) -> f32`
/// Layout at `ptr`: `+0: value (f32)`, `+4: inited (i32)`.
pub fn emit_smooth(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    // params: 0=ptr, 1=target, 2=time_ms; locals: 3=a, 4=val
    let mut f = Function::new([(2, ValType::F32)]);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Store(mem(4, 2)));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // a = exp(-1000.0 * inv_sr / max(time_ms, 0.05))
    f.instruction(&f32c(-1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(2));
    f.instruction(&f32c(0.05));
    f.instruction(&I::F32Max);
    f.instruction(&I::F32Div);
    f.instruction(&I::Call(fn_exp));
    f.instruction(&I::LocalSet(3));

    // val = target + a * (cur - target)
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(4));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// `fn env_follower_tick(ptr: i32, x: f32, atk_ms: f32, rel_ms: f32) -> f32`
pub fn emit_env_follower(math: &BTreeMap<&'static str, u32>) -> Function {
    let fn_exp = math[pact_spec::abi::math_imports::EXP_F32];
    // params: 0=ptr, 1=x, 2=atk_ms, 3=rel_ms; locals: 4=rect, 5=cur, 6=ms, 7=a
    let mut f = Function::new([(4, ValType::F32)]);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Abs);
    f.instruction(&I::LocalSet(4));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(5));

    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Gt);
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::End);
    f.instruction(&f32c(0.05));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(6));

    f.instruction(&f32c(-1000.0));
    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::F32Div);
    f.instruction(&I::Call(fn_exp));
    f.instruction(&I::LocalSet(7));

    // cur = rect + a * (cur - rect)
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalTee(5));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// Delay / Allpass layout at `ptr`:
/// `+0: write_idx (i32)`, `+4: cap (i32)`, `+8..: buf ([f32; cap])`.
/// `fn delay_write(ptr: i32, x: f32)`
pub fn emit_delay_write() -> Function {
    // params: 0=ptr, 1=x; locals: 2=w, 3=cap
    let mut f = Function::new([(2, ValType::I32)]);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(2));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::LocalTee(3));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // buf[w] = x
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F32Store(mem(8, 2)));

    // w = (w + 1) % cap
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalTee(2));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32GeS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(2));
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::End);
    f
}

/// Fractional linearly-interpolated delay read:
/// `fn delay_read(ptr: i32, delay_samples: f32) -> f32`
/// Note: `delay_samples = 1.0` reads the most recently written sample (`write_idx - 1`).
pub fn emit_delay_read() -> Function {
    // params: 0=ptr, 1=delay; locals: 2=w (i32), 3=cap (i32), 4=i0 (i32), 5=i1 (i32), 6=d (f32), 7=frac (f32), 8=s0 (f32), 9=s1 (f32)
    let mut f = Function::new([(4, ValType::I32), (4, ValType::F32)]);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalSet(2));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::LocalTee(3));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&f32c(0.0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    // Keep the one-sample tap even when cap == 2.
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Sub);
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::F32Min);
    f.instruction(&f32c(1.0));
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(6));

    // i0_off = trunc(d), frac = d - floor(d)
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::F32Floor);
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32TruncF32S);
    f.instruction(&I::LocalSet(4)); // int_delay
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Sub);
    f.instruction(&I::LocalSet(7)); // frac

    // idx0 = w - int_delay; if < 0 { idx0 += cap }
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(4));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(4));
    f.instruction(&I::End);

    // idx1 = idx0 - 1; if < 0 { idx1 += cap }
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(5));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::End);

    // s0 = buf[idx0], s1 = buf[idx1]
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(8));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(8, 2)));
    f.instruction(&I::LocalSet(9));

    // s0 + frac * (s1 - s0)
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::F32Sub);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::End);
    f
}

/// `fn delay_process(ptr: i32, x: f32, delay_samples: f32, fb: f32) -> f32`
pub fn emit_delay_process(fn_read: u32, fn_write: u32) -> Function {
    // params: 0=ptr, 1=x, 2=delay, 3=fb; locals: 4=delayed
    let mut f = Function::new([(1, ValType::F32)]);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::Call(fn_read));
    f.instruction(&I::LocalSet(4));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(3));
    emit_clamp_const(&mut f, -0.995, 0.995);
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::Call(fn_write));

    f.instruction(&I::LocalGet(4));
    f.instruction(&I::End);
    f
}

/// Schroeder allpass diffuser:
/// `fn allpass_tick(ptr: i32, x: f32, delay_samples: f32, gain: f32) -> f32`
pub fn emit_allpass_tick(fn_read: u32, fn_write: u32) -> Function {
    // params: 0=ptr, 1=x, 2=delay, 3=gain; locals: 4=g, 5=delayed, 6=v
    let mut f = Function::new([(3, ValType::F32)]);
    f.instruction(&I::LocalGet(3));
    emit_clamp_const(&mut f, -0.95, 0.95);
    f.instruction(&I::LocalSet(4));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::Call(fn_read));
    f.instruction(&I::LocalSet(5));

    // v = x + g * delayed; write(v); return delayed - g * v
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(6));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::Call(fn_write));

    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Sub);
    f.instruction(&I::End);
    f
}

/// Deterministic xorshift32 white noise in `[-1.0, 1.0]`: `fn noise() -> f32`
pub fn emit_noise() -> Function {
    // locals: 0=s (i32)
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&I::I32Const(header::RNG_STATE as i32));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalTee(0));
    f.instruction(&I::I32Eqz);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0x1234_5678));
    f.instruction(&I::LocalSet(0));
    f.instruction(&I::End);

    // s ^= s << 13; s ^= s >> 17; s ^= s << 5;
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(13));
    f.instruction(&I::I32Shl);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(0));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(17));
    f.instruction(&I::I32ShrU);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(0));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(5));
    f.instruction(&I::I32Shl);
    f.instruction(&I::I32Xor);
    f.instruction(&I::LocalSet(0));

    f.instruction(&I::I32Const(header::RNG_STATE as i32));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Store(mem(0, 2)));

    // Map signed i32 to [-1.0, 1.0]: f32(s) * (1.0 / 2147483648.0)
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&f32c(4.656_613e-10));
    f.instruction(&I::F32Mul);
    f.instruction(&I::End);
    f
}

/// `fn bytes_eq(a: i32, b: i32, len: i32) -> i32`
pub fn emit_bytes_eq() -> Function {
    // params: 0=a, 1=b, 2=len; local 3=i
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));

    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Ne);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(3));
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
    // params: 0=args_ptr, 1=args_len, 2=pat_ptr, 3=pat_len, 4=default
    // locals: 5=i, 6=p, 7=c, 8=neg, 9=has_digit (all i32), 10=val (f32), 11=scale (f32)
    let mut f = Function::new([(5, ValType::I32), (2, ValType::F32)]);

    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    // while i + pat_len <= args_len
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32GtU);
    f.instruction(&I::BrIf(1));

    // Check substring match at args_ptr + i
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::Call(fn_bytes_eq));
    f.instruction(&I::If(BlockType::Empty));
    // p = i + pat_len; skip spaces
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32Const(b' ' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::I32Const(b'\t' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32Eqz);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Must see ':'
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b':' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));

    // Skip whitespace after ':'
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32Const(b' ' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::I32Const(b'\t' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32Or);
    f.instruction(&I::I32Eqz);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Optional '-'
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(8));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'-' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(8));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Parse integer digits
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(10));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(9));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'0' as i32));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32Const(10));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(10));
    f.instruction(&f32c(10.0));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(10));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(9));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // Optional fractional part `.digits`
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32LtU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'.' as i32));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&f32c(0.1));
    f.instruction(&I::LocalSet(11));
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Load8U(mem(0, 0)));
    f.instruction(&I::I32Const(b'0' as i32));
    f.instruction(&I::I32Sub);
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32Const(10));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Add);
    f.instruction(&I::LocalSet(10));
    f.instruction(&I::LocalGet(11));
    f.instruction(&f32c(0.1));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(11));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::LocalSet(9));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::End);

    // If has_digit, return signed val
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::If(BlockType::Result(ValType::F32)));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Neg);
    f.instruction(&I::Else);
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::End);
    f.instruction(&I::Return);
    f.instruction(&I::End);

    f.instruction(&I::End); // ':' match
    f.instruction(&I::End); // p < len
    f.instruction(&I::End); // key match

    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    f.instruction(&I::LocalGet(4)); // default
    f.instruction(&I::End);
    f
}
