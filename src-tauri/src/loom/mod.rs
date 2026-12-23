//! Standalone causal runtime. No global initialization or IPC registration.

pub mod cold_strata;
pub mod interference;
pub mod ir;
pub mod native_render;
pub mod observation;
pub mod radix_scheduler;
pub mod render_ir;
#[cfg(test)]
pub mod scheduler;
#[cfg(test)]
pub mod sim_runtime;
#[cfg(test)]
pub mod slots;
pub mod state_machine;
pub mod stream_pages;
pub mod witness;

// The speculative scheduler and execution slots are exercised together only
// by the research harness. Desktop streams use ObservationEngine directly.
#[cfg(test)]
use ir::{ConsumerId, Put, WorldId};
#[cfg(test)]
use std::{io, path::Path};

#[cfg(test)]
pub struct LoomRuntime<T = Vec<u8>> {
    pub scheduler: scheduler::Scheduler,
    pub observation: observation::ObservationEngine,
    pub witnesses: witness::WitnessStore<(String, String), witness::closed_vfs::CertifiedResult<T>>,
    pub slots: slots::SlotPool,
}

#[cfg(test)]
impl<T> LoomRuntime<T> {
    pub fn new(slot_root: &Path, capacity: usize) -> io::Result<Self> {
        Ok(Self {
            scheduler: Default::default(),
            observation: Default::default(),
            witnesses: Default::default(),
            slots: slots::SlotPool::new(slot_root, capacity)?,
        })
    }

    pub fn put(&mut self, put: Put) -> Option<Vec<ConsumerId>> {
        let world = put.world.clone();
        let key = put.key.clone();
        let consumers = self.observation.put(put)?;
        self.scheduler.invalidate(&world, &key);
        Some(consumers)
    }

    pub fn unobserve(&mut self, world: &WorldId, consumer: &ConsumerId) {
        if self.observation.remove(world, consumer).is_some() {
            self.scheduler
                .erase_demand(world, |query| self.observation.interested(world, query));
        }
    }
}

#[cfg(test)]
mod tests;
