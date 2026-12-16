//! Link Waspy's scalar call graph into Philoop ABI 1. No generated source
//! parsing. The original heap, data, tables and runtime functions are omitted.
//! Each channel gets its own copy of the functions with globals addressed
//! statically in a private memory range. Memory operations in input code fail.
use anyhow::{bail, ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use wasm_encoder::{
    CodeSection, DataSection, ExportKind, ExportSection, Function, FunctionSection,
    Instruction as I, MemArg, MemorySection, MemoryType, Module, TypeSection, ValType as V,
};
use wasmparser::{
    BlockType, ExternalKind, FuncType, FunctionBody, Operator as Op, Parser, Payload, ValType,
    Validator,
};

const STATE: u32 = 256;
const STRIDE: u32 = 4096;

fn scalar(t: ValType) -> Result<V> {
    match t {
        ValType::I32 => Ok(V::I32),
        ValType::I64 => Ok(V::I64),
        ValType::F64 => Ok(V::F64),
        _ => bail!("non-scalar Waspy type {t:?}"),
    }
}

#[derive(Default)]
struct Guest<'a> {
    types: Vec<FuncType>,
    signatures: Vec<u32>,
    code: Vec<FunctionBody<'a>>,
    globals: Vec<V>,
    initial: Vec<u8>,
    start: Option<u32>,
    tick: Option<u32>,
}

impl<'a> Guest<'a> {
    fn parse(raw: &'a [u8]) -> Result<Self> {
        ensure!(raw.len() <= 2_097_152, "oversized Waspy module");
        Validator::new().validate_all(raw)?;
        let mut guest = Self::default();
        for section in Parser::new(0).parse_all(raw) {
            match section? {
                Payload::TypeSection(s) => {
                    for ty in s.into_iter_err_on_gc_types() {
                        guest.types.push(ty?);
                    }
                }
                Payload::ImportSection(_) => bail!("runtime imports are forbidden"),
                Payload::FunctionSection(s) => {
                    for index in s {
                        guest.signatures.push(index?);
                    }
                }
                Payload::CodeSectionEntry(body) => guest.code.push(body),
                Payload::GlobalSection(s) => {
                    for g in s {
                        let g = g?;
                        let ty = scalar(g.ty.content_type)?;
                        let mut reader = g.init_expr.get_operators_reader();
                        let bits = match reader.read()? {
                            Op::I32Const { value } => value as u32 as u64,
                            Op::I64Const { value } => value as u64,
                            Op::F64Const { value } => value.bits(),
                            _ => bail!("non-constant global initializer"),
                        };
                        ensure!(
                            matches!(reader.read()?, Op::End) && reader.eof(),
                            "extended initializer"
                        );
                        guest.globals.push(ty);
                        guest.initial.extend(bits.to_le_bytes());
                    }
                }
                Payload::StartSection { func, .. } => guest.start = Some(func),
                Payload::ExportSection(s) => {
                    for e in s {
                        let e = e?;
                        if e.kind == ExternalKind::Func && e.name == "tick" {
                            guest.tick = Some(e.index);
                        }
                    }
                }
                _ => (),
            }
        }
        ensure!(
            guest.initial.len() <= STRIDE as usize && guest.code.len() <= 512,
            "Waspy state or code budget exceeded"
        );
        Ok(guest)
    }
    fn signature(&self, index: u32) -> &FuncType {
        &self.types[self.signatures[index as usize] as usize]
    }
    // A dynamic divisor makes Waspy generate a guarded exception
    // allocation plus a guarded heap cleanup. There are no handlers or
    // dynamic objects in this profile. Keep the guards, fail with a guest
    // trap on either runtime path, and never link the allocator. Recognize
    // these two call sites by instruction structure and complete signatures.
    fn trap_sites(&self, index: u32) -> Result<BTreeSet<usize>> {
        let mut traps = BTreeSet::new();
        let ops = self.code[index as usize]
            .get_operators_reader()?
            .into_iter_with_offsets()
            .map(|item| item.map(|(op, pos)| (pos, op)))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for chunk in ops.windows(4) {
            if let [(_, Op::GlobalGet { .. }), (
                _,
                Op::If {
                    blockty: BlockType::Empty,
                },
            ), (at, Op::Call { function_index: i }), (_, Op::End)] = chunk
            {
                let sig = self.signature(*i);
                if sig.params().is_empty() && sig.results().is_empty() {
                    traps.insert(*at);
                }
            }
        }
        for chunk in ops.windows(10) {
            if let [(_, Op::F64Eq), (
                _,
                Op::If {
                    blockty: BlockType::Empty,
                },
            ), (at, Op::Call { function_index: a }), (next, Op::Call { function_index: b }), (_, Op::GlobalGet { .. }), (_, Op::I32Eqz), (
                _,
                Op::If {
                    blockty: BlockType::Empty,
                },
            ), (_, Op::Unreachable), (_, Op::End), _] = chunk
            {
                let (a, b) = (self.signature(*a), self.signature(*b));
                if a.params().is_empty()
                    && a.results() == [ValType::I32]
                    && b.params() == [ValType::I32]
                    && b.results().is_empty()
                {
                    traps.insert(*at);
                    traps.insert(*next);
                }
            }
        }
        Ok(traps)
    }
    fn reachable(
        &self,
        index: u32,
        visited: &mut BTreeSet<u32>,
        stack: &mut Vec<u32>,
    ) -> Result<()> {
        ensure!(
            stack.len() < 24 && !stack.contains(&index),
            "recursive or excessively deep call graph"
        );
        if !visited.insert(index) {
            return Ok(());
        }
        stack.push(index);
        let traps = self.trap_sites(index)?;
        for op in self.code[index as usize]
            .get_operators_reader()?
            .into_iter_with_offsets()
        {
            let (op, pos) = op?;
            if traps.contains(&pos) {
                continue;
            }
            if let Op::Call { function_index } = op {
                self.reachable(function_index, visited, stack)?;
            }
        }
        stack.pop();
        Ok(())
    }

    fn rewrite(
        &self,
        raw: &[u8],
        index: u32,
        base: u32,
        map: &BTreeMap<u32, u32>,
    ) -> Result<Function> {
        let body = &self.code[index as usize];
        let mut locals = Vec::new();
        let mut temp = self.signature(index).params().len() as u32;
        for item in body.get_locals_reader()? {
            let (n, t) = item?;
            temp = temp.checked_add(n).context("local count overflow")?;
            locals.push((n, scalar(t)?));
        }
        ensure!(temp <= 2000, "too many locals");
        locals.extend([(1, V::I32), (1, V::I64), (1, V::F64)]);
        let traps = self.trap_sites(index)?;
        let mut out = Function::new(locals);
        let mut reader = body.get_operators_reader()?;
        while !reader.eof() {
            let pos = reader.original_position();
            let op = reader.read()?;
            match op {
                Op::Call { .. } if traps.contains(&pos) => {
                    out.instruction(&I::Unreachable);
                }
                Op::Call { function_index } => {
                    out.instruction(&I::Call(map[&function_index]));
                }
                Op::GlobalGet { global_index: i } | Op::GlobalSet { global_index: i } => {
                    let mem = address(base + 8 * i);
                    let (slot, load, store) = match self.globals[i as usize] {
                        V::I32 => (temp, I::I32Load(mem), I::I32Store(mem)),
                        V::I64 => (temp + 1, I::I64Load(mem), I::I64Store(mem)),
                        V::F64 => (temp + 2, I::F64Load(mem), I::F64Store(mem)),
                        _ => unreachable!(),
                    };
                    if matches!(op, Op::GlobalSet { .. }) {
                        out.instruction(&I::LocalSet(slot))
                            .instruction(&I::I32Const(0))
                            .instruction(&I::LocalGet(slot))
                            .instruction(&store);
                    } else {
                        out.instruction(&I::I32Const(0)).instruction(&load);
                    }
                }
                Op::If {
                    blockty: BlockType::FuncType(_),
                }
                | Op::Block {
                    blockty: BlockType::FuncType(_),
                }
                | Op::Loop {
                    blockty: BlockType::FuncType(_),
                } => bail!("indexed block signatures are unsupported"),
                Op::Block { .. }
                | Op::If { .. }
                | Op::Loop { .. }
                | Op::Else
                | Op::End
                | Op::Br { .. }
                | Op::BrIf { .. }
                | Op::Return
                | Op::Unreachable
                | Op::Nop
                | Op::Drop
                | Op::Select
                | Op::LocalGet { .. }
                | Op::LocalSet { .. }
                | Op::LocalTee { .. }
                | Op::I32Const { .. }
                | Op::I32Eqz
                | Op::I32Eq
                | Op::I32Ne
                | Op::I32Add
                | Op::I32Sub
                | Op::I32Mul
                | Op::I32GeS
                | Op::I32LeS
                | Op::I32LtS
                | Op::I32GtS
                | Op::I32And
                | Op::I32Or
                | Op::I32Xor // Waspy negates a scalar equality for !=
                | Op::I64Const { .. }
                | Op::I64Eqz
                | Op::I64Eq
                | Op::I64Ne
                | Op::I64Add
                | Op::I64Sub
                | Op::I64GeS
                | Op::I64LeS
                | Op::I64LtS
                | Op::I64GtS
                | Op::I32WrapI64
                | Op::I64ExtendI32S
                | Op::F64ConvertI32S
                | Op::F64ConvertI64S
                | Op::F64Const { .. }
                | Op::F64Neg
                | Op::F64Abs
                | Op::F64Add
                | Op::F64Sub
                | Op::F64Mul
                | Op::F64Div
                | Op::F64Eq
                | Op::F64Ne
                | Op::F64Ge
                | Op::F64Le
                | Op::F64Lt
                | Op::F64Gt => {
                    // These use only local or relative indices. Preserve Waspy's
                    // arithmetic, branching and evaluation order byte for byte.
                    out.raw(raw[pos..reader.original_position()].iter().copied());
                }
                _ => {
                    bail!("non-scalar or unsupported Waspy instruction {op:?} in function {index}")
                }
            }
        }
        Ok(out)
    }
}

fn address(offset: u32) -> MemArg {
    MemArg {
        offset: offset.into(),
        align: 2,
        memory_index: 0,
    }
}

pub fn adapt(raw: &[u8], effect: bool, arity: usize) -> Result<Vec<u8>> {
    let guest = Guest::parse(raw)?;
    let tick = guest.tick.context("missing tick export")?;
    let signature = guest.signature(tick);
    ensure!(
        signature.params() == vec![ValType::F64; arity] && signature.results() == [ValType::F64],
        "expected typed scalar tick signature"
    );
    let mut visited = BTreeSet::new();
    for index in [Some(tick), guest.start].into_iter().flatten() {
        guest.reachable(index, &mut visited, &mut Vec::new())?;
    }
    ensure!(visited.len() <= 64, "too many reachable functions");
    let mut types = TypeSection::new();
    let mut functions = FunctionSection::new();
    let mut code = CodeSection::new();
    let mut data = DataSection::new();
    let mut init = Function::new([]);
    let mut sample = Function::new([(1, V::I64)]);
    for channel in 0..=u32::from(effect) {
        let base = STATE + STRIDE * channel;
        data.active(
            0,
            &wasm_encoder::ConstExpr::i32_const(base as i32),
            guest.initial.iter().copied(),
        );
        let map: BTreeMap<_, _> = visited
            .iter()
            .copied()
            .enumerate()
            .map(|(j, id)| (id, functions.len() + j as u32))
            .collect();
        for &id in &visited {
            let convert =
                |ts: &[ValType]| ts.iter().copied().map(scalar).collect::<Result<Vec<_>>>();
            let sig = guest.signature(id);
            functions.function(types.len());
            types
                .ty()
                .function(convert(sig.params())?, convert(sig.results())?);
            code.function(&guest.rewrite(raw, id, base, &map)?);
        }
        if let Some(start) = guest.start {
            init.instruction(&I::Call(map[&start]));
        }
        sample
            .instruction(&I::LocalGet(0))
            .instruction(&I::F64PromoteF32);
        if effect {
            sample
                .instruction(&I::LocalGet(channel + 1))
                .instruction(&I::F64PromoteF32);
        }
        for i in 0..(arity - 1 - usize::from(effect)) as u32 {
            sample
                .instruction(&I::I32Const(0))
                .instruction(&I::F32Load(address(4 * i)))
                .instruction(&I::F64PromoteF32);
        }
        sample
            .instruction(&I::Call(map[&tick]))
            .instruction(&I::F32DemoteF64)
            .instruction(&I::I32ReinterpretF32)
            .instruction(&I::I64ExtendI32U);
        if channel == 0 {
            sample.instruction(&I::LocalTee(3));
            if !effect {
                sample.instruction(&I::LocalGet(3));
            }
        }
    }
    init.instruction(&I::I32Const(0)).instruction(&I::End);
    sample
        .instruction(&I::I64Const(32))
        .instruction(&I::I64Shl)
        .instruction(&I::I64Or)
        .instruction(&I::End);

    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("philoop_init", ExportKind::Func, functions.len());
    functions.function(types.len());
    types.ty().function([V::I32], [V::I32]);
    code.function(&init);
    exports.export("philoop_tick", ExportKind::Func, functions.len());
    functions.function(types.len());
    types.ty().function([V::F32; 3], [V::I64]);
    code.function(&sample);
    let mut memory = MemorySection::new();
    memory.memory(MemoryType {
        minimum: 2,
        maximum: Some(2),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut module = Module::new();
    module
        .section(&types)
        .section(&functions)
        .section(&memory)
        .section(&exports)
        .section(&code)
        .section(&data);
    let bytes = module.finish();
    Validator::new().validate_all(&bytes)?;
    Ok(bytes)
}

#[test]
fn reject_imports_and_reachable_heap_access() {
    use wasm_encoder::{EntityType, ImportSection};
    let mut types = TypeSection::new();
    types.ty().function([V::F64], [V::F64]);
    let mut module = Module::new();
    module.section(&types);
    let mut imports = ImportSection::new();
    imports.import("env", "read", EntityType::Function(0));
    module.section(&imports);
    assert!(adapt(&module.finish(), false, 1)
        .unwrap_err()
        .to_string()
        .contains("imports"));

    let mut module = Module::new();
    let mut functions = FunctionSection::new();
    functions.function(0);
    let mut memory = MemorySection::new();
    memory.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut exports = ExportSection::new();
    exports.export("tick", ExportKind::Func, 0);
    let mut body = Function::new([]);
    body.instruction(&I::I32Const(1))
        .instruction(&I::MemoryGrow(0))
        .instruction(&I::Drop)
        .instruction(&I::LocalGet(0))
        .instruction(&I::End);
    let mut code = CodeSection::new();
    code.function(&body);
    module
        .section(&types)
        .section(&functions)
        .section(&memory)
        .section(&exports)
        .section(&code);
    assert!(adapt(&module.finish(), false, 1)
        .unwrap_err()
        .to_string()
        .contains("MemoryGrow"));
}
