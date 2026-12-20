//! Deterministic pure-math host imports (`"openplug_math"`).
//! Uses `libm` so transcendental functions produce identical bits on Windows,
//! macOS, and Linux across x86_64 and ARM64.
use crate::wt;
use anyhow::Result;
use openplug_spec::abi::math_imports as m;
use wasmtime::Linker;

pub(crate) fn register<T: 'static>(linker: &mut Linker<T>) -> Result<()> {
    let ctx = "failed to register openplug_math import";
    wt(
        linker.func_wrap(m::MODULE, m::SIN_F32, |x: f32| libm::sinf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::COS_F32, |x: f32| libm::cosf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::TAN_F32, |x: f32| libm::tanf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::TANH_F32, |x: f32| libm::tanhf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::EXP_F32, |x: f32| libm::expf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::EXP2_F32, |x: f32| libm::exp2f(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::LN_F32, |x: f32| libm::logf(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::LOG2_F32, |x: f32| libm::log2f(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::POW_F32, |x: f32, y: f32| libm::powf(x, y)),
        ctx,
    )?;

    wt(
        linker.func_wrap(m::MODULE, m::SIN_F64, |x: f64| libm::sin(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::COS_F64, |x: f64| libm::cos(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::TAN_F64, |x: f64| libm::tan(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::TANH_F64, |x: f64| libm::tanh(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::EXP_F64, |x: f64| libm::exp(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::LN_F64, |x: f64| libm::log(x)),
        ctx,
    )?;
    wt(
        linker.func_wrap(m::MODULE, m::POW_F64, |x: f64, y: f64| libm::pow(x, y)),
        ctx,
    )?;
    Ok(())
}

pub(crate) fn is_allowed_import(module: &str, name: &str) -> bool {
    module == m::MODULE
        && matches!(
            name,
            m::SIN_F32
                | m::COS_F32
                | m::TAN_F32
                | m::TANH_F32
                | m::EXP_F32
                | m::EXP2_F32
                | m::LN_F32
                | m::LOG2_F32
                | m::POW_F32
                | m::SIN_F64
                | m::COS_F64
                | m::TAN_F64
                | m::TANH_F64
                | m::EXP_F64
                | m::LN_F64
                | m::POW_F64
        )
}
