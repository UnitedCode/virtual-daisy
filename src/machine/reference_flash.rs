//! Cached Thumb blocks are checked before execution by the reference engine.
//! The interpreter still retires one instruction at a time from that view.
use crate::memory::SystemMemory;
use std::collections::{btree_map::Entry, BTreeMap};
use zmu_cortex_m::{
    core::{instruction::Instruction, register::Reg, thumb::ThumbCode},
    decoder::{decode_thumb, is_thumb32},
};

const ARM_PAGE_SIZE: u32 = 1024;

#[derive(Default)]
pub(super) struct ReferenceFlash {
    active: Option<Block>,
    plans: BTreeMap<u32, Plan>,
}

struct Block {
    start: u32,
    next: u32,
    quantum: u64,
    words: Vec<u16>,
    publish_on_end: bool,
}

#[derive(Default)]
struct Plan {
    ends: Vec<u32>,
    translated_lengths: Vec<usize>,
}

impl Block {
    fn end(&self) -> u32 {
        self.start + 2 * self.words.len() as u32
    }
}

impl ReferenceFlash {
    pub(super) fn at_boundary(&self, quantum: u64) -> bool {
        self.active
            .as_ref()
            .is_none_or(|block| block.quantum != quantum || block.next >= block.end())
    }

    pub(super) fn instruction(&mut self, pc: u32, quantum: u64) -> Option<(u16, Option<u16>)> {
        let block = self.active.as_mut()?;
        if block.next != pc || block.quantum != quantum || pc >= block.end() {
            return None;
        }
        let index = ((pc - block.start) / 2) as usize;
        let first = block.words[index];
        let second = if is_thumb32(first) {
            block.words.get(index + 1).copied()
        } else {
            None
        };
        block.next += if is_thumb32(first) { 4 } else { 2 };
        Some((first, second))
    }

    pub(super) fn extent(
        &mut self,
        memory: &mut SystemMemory,
        pc: u32,
        budget: usize,
    ) -> Result<u32, &'static str> {
        Ok(self.plan(memory, pc)?.extent(budget, false))
    }

    pub(super) fn install(
        &mut self,
        memory: &mut SystemMemory,
        start: u32,
        extent: u32,
        quantum: u64,
        first: u16,
    ) -> Result<(), &'static str> {
        let words = (start..start + extent)
            .step_by(2)
            .map(|address| {
                memory
                    .decode_instruction(address, 2)
                    .map(|word| word as u16)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.active = Some(Block {
            start,
            next: start + if is_thumb32(first) { 4 } else { 2 },
            quantum,
            words,
            publish_on_end: false,
        });
        Ok(())
    }

    pub(super) fn interrupt_block(
        &mut self,
        memory: &mut SystemMemory,
        pc: u32,
        budget: usize,
    ) -> bool {
        let Some(block) = self.active.take() else {
            return false;
        };
        if let Some(plan) = self.plans.get_mut(&block.start) {
            if let Ok(index) = plan.ends.binary_search(&(block.end() - block.start)) {
                plan.translated_lengths.retain(|&count| count != index + 1);
            }
        }
        // An interrupted load invalidates its translation. The replacement is
        // prepared with the remaining budget before the bus wait is consumed.
        if let Ok(plan) = self.plan(memory, pc) {
            let _ = plan.extent(budget, true);
        }
        true
    }

    pub(super) fn abandon_block(&mut self) {
        self.active = None;
    }

    pub(super) fn invalidate_translations(&mut self) {
        self.plans.clear();
    }

    pub(super) fn publish_on_retirement(&mut self, publish: bool) -> bool {
        let Some(block) = &mut self.active else {
            return publish;
        };
        block.publish_on_end |= publish;
        block.next >= block.end() && std::mem::take(&mut block.publish_on_end)
    }

    fn plan(&mut self, memory: &mut SystemMemory, address: u32) -> Result<&mut Plan, &'static str> {
        match self.plans.entry(address) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let mut plan = Plan::default();
                let mut pc = address;
                loop {
                    let first = memory.decode_instruction(pc, 2)? as u16;
                    pc += 2;
                    let code = if is_thumb32(first) {
                        let second = memory.decode_instruction(pc, 2)?;
                        pc += 2;
                        ThumbCode::from((u32::from(first) << 16) | second)
                    } else {
                        ThumbCode::from(first)
                    };
                    plan.ends.push(pc - address);
                    if pc / ARM_PAGE_SIZE != address / ARM_PAGE_SIZE
                        || ends_block(decode_thumb(code))
                    {
                        break;
                    }
                }
                Ok(entry.insert(plan))
            }
        }
    }
}

impl Plan {
    fn extent(&mut self, budget: usize, regenerate: bool) -> u32 {
        let budget = budget.clamp(1, self.ends.len());
        let ready = self
            .translated_lengths
            .partition_point(|&count| count <= budget);
        let count = if !regenerate && ready != 0 {
            self.translated_lengths[ready - 1]
        } else {
            if let Err(index) = self.translated_lengths.binary_search(&budget) {
                self.translated_lengths.insert(index, budget);
            }
            budget
        };
        self.ends[count - 1]
    }
}

fn ends_block(instruction: Instruction) -> bool {
    match instruction {
        Instruction::B_t13 { .. }
        | Instruction::B_t24 { .. }
        | Instruction::BL { .. }
        | Instruction::BLX { .. }
        | Instruction::BX { .. }
        | Instruction::CBZ { .. }
        | Instruction::CBNZ { .. }
        | Instruction::TBB { .. }
        | Instruction::TBH { .. }
        | Instruction::WFI { .. }
        | Instruction::WFE { .. }
        | Instruction::CPS { .. }
        | Instruction::MSR_reg { .. }
        | Instruction::DMB
        | Instruction::DSB
        | Instruction::ISB
        | Instruction::SVC { .. }
        | Instruction::UDF { .. }
        | Instruction::BKPT { .. } => true,
        Instruction::POP { registers, .. } => registers.contains(&Reg::PC),
        Instruction::LDM { params, .. } | Instruction::LDMDB { params } => {
            params.registers.contains(&Reg::PC)
        }
        Instruction::LDR_reg { params, .. } => params.rt == Reg::PC,
        Instruction::LDR_imm { params, .. } => params.rt == Reg::PC,
        Instruction::LDR_lit { params, .. } => params.rt == Reg::PC,
        Instruction::MOV_reg { params, .. } => params.rd == Reg::PC,
        Instruction::ADD_reg { params, .. } => params.rd == Reg::PC,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_translation_respects_the_arm_page_and_retry_budget() {
        let mut memory = SystemMemory::default();
        let start = 0x0800_03f8;
        for halfword in 0..6 {
            memory.load_flash(start + halfword * 2, 2, 0xbf00).unwrap(); // NOP
        }
        let mut flash = ReferenceFlash::default();
        assert_eq!(flash.extent(&mut memory, start, 12).unwrap(), 8);
        flash.install(&mut memory, start, 8, 0, 0xbf00).unwrap();
        assert_eq!(flash.instruction(start + 2, 0), Some((0xbf00, None)));
        assert!(!flash.at_boundary(0));

        let stalled_pc = start + 2;
        assert!(flash.interrupt_block(&mut memory, stalled_pc, 2));
        assert!(flash.at_boundary(0));
        assert_eq!(flash.extent(&mut memory, stalled_pc, 12).unwrap(), 4);
        assert_eq!(flash.extent(&mut memory, start, 12).unwrap(), 8);
    }
}
