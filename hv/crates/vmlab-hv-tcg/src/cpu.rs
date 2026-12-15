use crate::{Interpreter, Memory, Result, Value};
use std::collections::BTreeMap;
use vmlab_hv_tcg_ir::{Expr, Function, Location, Op, Target, Type};

const TRACE_CACHE_LIMIT: usize = 8_000_000;
const VARIANTS_PER_PC: u8 = 4;
const RETRY_INTERVAL: u8 = 16;

// A fixed table bounds the cost even for PCs whose traces never fit.
// Aliasing restarts training, never suppresses another PC's first recording.
#[derive(Clone, Copy, Default)]
struct Training {
    pc: u64,
    misses: u8,
}

impl Training {
    fn defer(&mut self, pc: u64) -> bool {
        if self.pc != pc {
            self.pc = pc;
            self.misses = 0;
        }
        // Allow four variants, then retry once per sixteen misses.
        if self.misses == VARIANTS_PER_PC + RETRY_INTERVAL - 1 {
            self.misses = VARIANTS_PER_PC;
            return false;
        }
        self.misses += 1;
        self.misses > VARIANTS_PER_PC
    }
}

/// The most host heap the trace cache of one hart keeps, as the cache counts
/// it ([`Riscv64::trace_cache_bytes`]). The count of units above does not
/// bound memory: one unit is some hundred bytes, and a guest chooses how many
/// entry PCs it runs through.
pub const TRACE_CACHE_BYTES: usize = 32 << 20;

/// What the cache holds, in the units the recorder's heuristics use and in
/// bytes of host heap. Both are bounded.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Cost {
    units: usize,
    bytes: usize,
}

impl Cost {
    fn of(trace: &crate::trace::Trace) -> Self {
        Self {
            units: trace.cache_units(),
            bytes: trace.cache_bytes(),
        }
    }

    fn sum(variants: &[crate::trace::Trace]) -> Self {
        variants
            .iter()
            .map(Self::of)
            .fold(Self::default(), |sum, cost| sum.plus(cost))
    }

    fn plus(self, other: Self) -> Self {
        Self {
            units: self.units + other.units,
            bytes: self.bytes + other.bytes,
        }
    }

    fn minus(self, other: Self) -> Self {
        Self {
            units: self.units - other.units,
            bytes: self.bytes - other.bytes,
        }
    }

    fn fits(self) -> bool {
        self.units <= TRACE_CACHE_LIMIT && self.bytes <= TRACE_CACHE_BYTES
    }
}

#[derive(Debug)]
pub struct TraceProfile {
    pub pc: u64,
    pub calls: u32,
    pub instructions: u32,
    pub operations: usize,
    pub guards: usize,
    pub inputs: usize,
    pub outputs: usize,
}

fn general_names() -> &'static std::collections::BTreeSet<String> {
    static NAMES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    NAMES.get_or_init(|| (1..32).map(|i| format!("zx{i}")).collect())
}

fn dynamic_names() -> &'static std::collections::BTreeSet<String> {
    static NAMES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        [
            "znextPC",
            "zmcycle",
            "zminstret",
            "zmtime",
            "zminstret_increment",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain(general_names().iter().cloned())
        .chain((0..32).map(|i| format!("zf{i}")))
        .collect()
    })
}

#[derive(Default, Debug)]
pub struct SpecializationStats {
    pub recordings: u64,
    pub training_steps: u64,
    pub hits: u64,
    pub trace_runs: u64,
    pub exits: u64,
    pub misses: u64,
    pub scalars: u64,
    pub evictions: u64,
    pub max_trace: Option<(u64, usize, [usize; 4])>,
    pub stop_reasons: BTreeMap<String, u64>,
}

/// A CSR number is 12 bits. A wider one would lose its high bits and name
/// another CSR.
fn csr_index(csr: u16) -> Result<()> {
    if csr >= 1 << 12 {
        return Err(crate::Error::Type("CSR index outside 0..4096".into()));
    }
    Ok(())
}

fn step_function() -> &'static Function {
    static FUNCTION: std::sync::OnceLock<Function> = std::sync::OnceLock::new();
    FUNCTION.get_or_init(|| Function {
        name: "__vmlab_step".into(),
        args: vec![("step".into(), Type::Integer(None))],
        result: Type::Bool,
        locals: BTreeMap::new(),
        code: vec![
            Op::Call(
                Location::Id("return".into()),
                Target::Function("ztry_step".into()),
                vec![Expr::Id("step".into()), Expr::Bool(false)],
            ),
            Op::Call(
                Location::Id("tick".into()),
                Target::Function("ztick_clock".into()),
                vec![Expr::Unit],
            ),
            Op::Return,
        ],
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privilege {
    User,
    Supervisor,
    Machine,
}

/// One hart owns its architectural state and reservation. RAM sharing belongs
/// to the Memory implementation; no CPU state is stored in process globals.
///
/// An execution error from [`Self::step`], [`Self::run`] or [`Self::run_until_store`]
/// stops the hart. Guest traps handled by the model are successful steps.
/// Completed instructions still count in `steps`. The failing instruction may
/// have changed registers, memory or devices. There is no rollback and the
/// PC and clock may reflect partial execution. Inspect the state for diagnosis,
/// then discard the hart unless you can restore a consistent state.
/// Execution returns [`crate::Error::HartFailed`] until [`Self::set_pc`].
pub struct Riscv64<M> {
    pub interpreter: Interpreter<'static, M>,
    pub steps: u64,
    pub specialize: bool,
    pub specialization_stats: SpecializationStats,
    failed: bool,
    traces: BTreeMap<u64, Vec<crate::trace::Trace>>,
    cache: Cost,
    cache_clock: u64,
    training: [Training; 256],
}

impl<M: Memory> Riscv64<M> {
    /// The host heap bytes the trace cache of this hart holds, as the cache
    /// counts them. Never more than [`TRACE_CACHE_BYTES`].
    pub fn trace_cache_bytes(&self) -> usize {
        self.cache.bytes
    }

    pub fn trace_profile(&self) -> Vec<TraceProfile> {
        let mut profiles: Vec<_> = self
            .traces
            .iter()
            .flat_map(|(pc, traces)| traces.iter().map(|trace| trace.profile(*pc)))
            .collect();
        profiles.sort_by_key(|profile| std::cmp::Reverse(profile.calls));
        profiles
    }

    pub fn new(memory: M) -> Result<Self> {
        let mut interpreter = Interpreter::new(vmlab_hv_tcg_riscv64::model(), memory);
        interpreter.initialize()?;
        interpreter.call("zinitializze_registers", vec![Value::Unit])?;
        interpreter.call("zreset", vec![Value::Unit])?;
        Ok(Self {
            interpreter,
            steps: 0,
            specialize: false,
            specialization_stats: SpecializationStats::default(),
            failed: false,
            traces: BTreeMap::new(),
            cache: Cost::default(),
            cache_clock: 0,
            training: [Training::default(); 256],
        })
    }
    pub fn pc(&self) -> Result<u64> {
        self.interpreter.globals["zPC"].u64()
    }
    /// Set both PCs and allow execution again. After an error the caller
    /// must first repair all other state, including any external effects.
    pub fn set_pc(&mut self, pc: u64) {
        self.failed = false;
        self.interpreter
            .globals
            .insert("zPC".into(), Value::bits(64, pc));
        self.interpreter
            .globals
            .insert("znextPC".into(), Value::bits(64, pc));
    }
    pub fn gpr(&self, register: u8) -> Result<u64> {
        if register == 0 {
            return Ok(0);
        }
        self.interpreter
            .globals
            .get(&format!("zx{register}"))
            .ok_or_else(|| crate::Error::Type("GPR index outside 0..32".into()))?
            .u64()
    }
    pub fn set_gpr(&mut self, register: u8, value: u64) -> Result<()> {
        if register >= 32 {
            return Err(crate::Error::Type("GPR index outside 0..32".into()));
        }
        if register != 0 {
            self.interpreter
                .globals
                .insert(format!("zx{register}"), Value::bits(64, value));
        }
        Ok(())
    }
    pub fn set_privilege(&mut self, privilege: Privilege) {
        self.interpreter.globals.insert(
            "zcur_privilege".into(),
            Value::Enum(
                match privilege {
                    Privilege::User => "zUser",
                    Privilege::Supervisor => "zSupervisor",
                    Privilege::Machine => "zMachine",
                }
                .into(),
            ),
        );
    }
    pub fn read_csr(&mut self, csr: u16) -> Result<u64> {
        csr_index(csr)?;
        self.interpreter
            .call("zread_CSR", vec![Value::bits(12, csr)])?
            .u64()
    }
    pub fn write_csr(&mut self, csr: u16, value: u64) -> Result<()> {
        csr_index(csr)?;
        self.interpreter.call(
            "zwrite_CSR",
            vec![Value::bits(12, csr), Value::bits(64, value)],
        )?;
        Ok(())
    }
    /// Executes fetch, translation, decode, semantics and trap entry from Sail.
    /// Returns true if the hart is waiting rather than advancing its PC.
    /// On error the hart stops as described on [`Riscv64`].
    pub fn step(&mut self) -> Result<bool> {
        if self.failed {
            return Err(crate::Error::HartFailed);
        }
        self.step_inner().inspect_err(|_| self.failed = true)
    }

    fn step_inner(&mut self) -> Result<bool> {
        if self.specialize {
            let pc_slot = self.interpreter.globals.slot("zPC");
            self.interpreter.globals.begin_native();
            let result = self.specialized_run(1, pc_slot);
            self.interpreter.globals.end_native();
            return result.map(|(_, waiting)| waiting);
        }
        self.interpret_step()
    }

    fn interpret_step(&mut self) -> Result<bool> {
        self.interpreter.fetch_address = None;
        self.interpreter.arm_step_budget();
        let waiting = self
            .interpreter
            .call(
                "ztry_step",
                vec![Value::int(self.steps), Value::Bool(false)],
            )?
            .boolean()?;
        self.interpreter.call("ztick_clock", vec![Value::Unit])?;
        self.steps += 1;
        Ok(waiting)
    }

    /// Run up to `limit` guest instructions, stopping if the hart waits.
    /// On error the hart stops as described on [`Riscv64`].
    pub fn run(&mut self, limit: u64) -> Result<(u64, bool)> {
        if self.failed {
            return Err(crate::Error::HartFailed);
        }
        if self.specialize {
            self.interpreter.globals.begin_native();
        }
        let result = self.run_inner(limit);
        if self.specialize {
            self.interpreter.globals.end_native();
        }
        result.inspect_err(|_| self.failed = true)
    }

    fn run_inner(&mut self, limit: u64) -> Result<(u64, bool)> {
        let start = self.steps;
        let pc_slot = self
            .specialize
            .then(|| self.interpreter.globals.slot("zPC"))
            .flatten();
        while self.steps - start < limit {
            let waiting = if self.specialize {
                self.specialized_run((limit - (self.steps - start)).min(256) as u32, pc_slot)?
                    .1
            } else {
                self.step_inner()?
            };
            if waiting || self.interpreter.watch_hit {
                return Ok((self.steps - start, waiting));
            }
        }
        Ok((self.steps - start, false))
    }

    /// Stop after the guest instruction that stores across `address`. The
    /// watched byte is not read, so this also preserves MMIO access ordering.
    /// On error the hart stops as described on [`Riscv64`].
    pub fn run_until_store(&mut self, limit: u64, address: u64) -> Result<(u64, bool)> {
        self.interpreter.watch_store = Some(address);
        self.interpreter.watch_hit = false;
        let result = self.run(limit);
        self.interpreter.watch_store = None;
        self.interpreter.watch_hit = false;
        result
    }

    fn specialized_run(&mut self, limit: u32, pc_slot: Option<usize>) -> Result<(u32, bool)> {
        // A trace runs up to `limit` instructions and may fall back to the
        // interpreter in any of them. Recording arms the budget per step itself.
        let budget = self
            .interpreter
            .step_operation_budget
            .saturating_mul(u64::from(limit.max(1)));
        self.interpreter.arm_operation_budget(budget);
        let pc = match pc_slot.and_then(|slot| self.interpreter.globals.native_slot(slot)) {
            Some((vmlab_hv_tcg_ir::native::ScalarType::Bits(64), raw)) => raw as u64,
            Some(_) => return Err(crate::Error::Type("native PC is not Bits(64)".into())),
            None => self.pc()?,
        };
        let slot = (pc >> 1) as u8 as usize;
        self.cache_clock = self
            .cache_clock
            .checked_add(1)
            .expect("trace cache clock exhausted");
        if let Some(trace) = self
            .traces
            .get_mut(&pc)
            .and_then(|variants| variants.last_mut())
            && !trace.promote(limit)
        {
            let before = Cost::of(trace);
            let outcome = trace.run_step(&mut self.interpreter, self.steps, limit);
            trace.last_used = self.cache_clock;
            let after = Cost::of(trace);
            if before != after {
                // The total still holds this trace at its cost before the run.
                let variants = self.traces.remove(&pc).expect("cached variants");
                self.cache = self
                    .cache
                    .minus(Cost::sum(&variants).plus(before).minus(after));
                self.cache_variants(pc, variants);
            }
            if !matches!(outcome, Ok(crate::trace::Outcome::Miss)) {
                self.training[slot].misses = 0;
                return self
                    .account_outcome(outcome)
                    .map(|result| result.expect("matched trace"));
            }
        }
        let args = vec![Value::int(self.steps)];
        let mut variants = self.traces.remove(&pc).unwrap_or_default();
        let mut unbounded_globals = std::collections::BTreeSet::new();
        for trace in &variants {
            unbounded_globals.extend(trace.unbounded_globals().iter().cloned());
            unbounded_globals.extend(trace.failed_ranges(&self.interpreter));
        }
        self.cache = self.cache.minus(Cost::sum(&variants));
        let mut promotion = None;
        for index in (0..variants.len()).rev() {
            if variants[index].promote(limit)
                && variants[index].matches_entry(&self.interpreter, &args)
            {
                promotion = Some(index);
                break;
            }
            let outcome = variants[index].run(&mut self.interpreter, &args, limit);
            if !matches!(outcome, Ok(crate::trace::Outcome::Miss)) {
                let mut matched = variants.remove(index);
                matched.last_used = self.cache_clock;
                variants.push(matched);
                self.cache_variants(pc, std::mem::take(&mut variants));
            }
            if let Some(result) = self.account_outcome(outcome)? {
                self.training[slot].misses = 0;
                return Ok(result);
            }
        }
        if promotion.is_none() && self.training[slot].defer(pc) {
            self.cache_variants(pc, variants);
            self.interpreter.globals.end_native();
            let result = self.interpret_step();
            self.interpreter.globals.begin_native();
            return result.map(|waiting| (1, waiting));
        }
        let training_limit = if let Some(index) = promotion {
            variants[index].promotion_limit(limit)
        } else {
            limit.min(32)
        };
        let dynamic_globals = self
            .interpreter
            .globals
            .keys()
            .filter(|name| name.starts_with("zrvfi_") || dynamic_names().contains(name.as_str()))
            .cloned()
            .collect();
        let options = crate::record::Options {
            dynamic_globals,
            pc: Some(pc),
            step_argument: Some(0),
            narrow_ram_inputs: true,
            stop_at_control_flow: promotion.is_none(),
            unbounded_globals,
            small_integer_globals: general_names().clone(),
        };
        let recording = crate::trace::Trace::record_block(
            &mut self.interpreter,
            step_function(),
            args,
            options,
            training_limit,
        );
        if recording.is_err() {
            self.steps += u64::from(self.interpreter.trace_completed);
        }
        let (mut trace, value, steps) = recording?;
        if crate::trace::TRACE_PC.is_some_and(|filter| filter.matches(pc)) {
            trace.dump();
        }
        self.specialization_stats.recordings += 1;
        self.specialization_stats.training_steps += u64::from(steps);
        self.specialization_stats.scalars += trace.scalar_count() as u64;
        if let Some(reason) = trace.stop_reason() {
            *self
                .specialization_stats
                .stop_reasons
                .entry(reason.into())
                .or_default() += 1;
        }
        trace.last_used = self.cache_clock;
        if let Some(index) = promotion {
            variants.remove(index);
        } else if variants.len() == usize::from(VARIANTS_PER_PC) {
            variants.remove(0);
            self.specialization_stats.evictions += 1;
        }
        variants.push(trace);
        self.cache_variants(pc, variants);
        self.steps += u64::from(steps);
        Ok((steps, value.boolean()?))
    }

    fn cache_variants(&mut self, pc: u64, mut variants: Vec<crate::trace::Trace>) {
        for trace in &variants {
            if self
                .specialization_stats
                .max_trace
                .as_ref()
                .is_none_or(|(_, size, _)| *size < trace.cache_units())
            {
                self.specialization_stats.max_trace =
                    Some((pc, trace.cache_units(), trace.cache_breakdown()));
            }
        }
        variants.retain(|trace| Cost::of(trace).fits());
        if variants.is_empty() {
            return;
        }
        // Every variant left fits alone, so this stops with one or more.
        let mut cost = Cost::sum(&variants);
        while !cost.fits() {
            cost = cost.minus(Cost::of(&variants.remove(0)));
            self.specialization_stats.evictions += 1;
        }
        while !self.traces.is_empty()
            && (self.traces.len() >= 4096 || !self.cache.plus(cost).fits())
        {
            let oldest = *self
                .traces
                .iter()
                .min_by_key(|(_, variants)| {
                    variants.last().map(|trace| trace.last_used).unwrap_or(0)
                })
                .expect("nonempty cache")
                .0;
            let evicted = self.traces.remove(&oldest).expect("cached trace");
            self.cache = self.cache.minus(Cost::sum(&evicted));
            self.specialization_stats.evictions += evicted.len() as u64;
        }
        self.cache = self.cache.plus(cost);
        self.traces.insert(pc, variants);
    }

    fn account_outcome(
        &mut self,
        outcome: Result<crate::trace::Outcome>,
    ) -> Result<Option<(u32, bool)>> {
        if outcome.is_err() {
            self.steps += u64::from(self.interpreter.trace_completed);
        }
        match outcome? {
            crate::trace::Outcome::Returned(value, steps) => {
                self.specialization_stats.trace_runs += 1;
                self.specialization_stats.hits += u64::from(steps);
                self.steps += u64::from(steps);
                Ok(Some((steps, value.boolean()?)))
            }
            crate::trace::Outcome::Resumed(value, steps) => {
                self.specialization_stats.trace_runs += 1;
                self.specialization_stats.hits += u64::from(steps - 1);
                self.specialization_stats.exits += 1;
                self.steps += u64::from(steps);
                Ok(Some((steps, value.boolean()?)))
            }
            crate::trace::Outcome::Miss => {
                self.specialization_stats.misses += 1;
                Ok(None)
            }
        }
    }
}
