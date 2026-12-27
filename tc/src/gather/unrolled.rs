//! Computed jumps into unrolled loops (Duff's device).
//!
//! Hand-written blitters jump into the middle of an unrolled loop to run the last n of its
//! identical units:
//!   lea ecx, [ecx+ecx*4] ; neg ecx ; lea ecx, [end + ecx*2] ; ... ; jmp ecx
//! The target is computed, so nothing else finds the units' starts.

use super::Traverse;

impl<'a> Traverse<'a> {
    /// Queue the starts of the units of an unrolled loop that ends at `end` (the code address a
    /// block computed a jump from), returning how many. The unit is the shortest period, 2 to 256
    /// bytes, with which the bytes before `end` repeat at least 4 times; a run of one repeated
    /// byte (padding) isn't a loop.
    pub fn scan_unrolled_loop(
        &mut self,
        end: u32,
        case_state64: Option<&super::block::EdgeState>,
    ) -> usize {
        if !self.seen_unrolled.insert(end) {
            return 0;
        }
        let code = self.module.code_memory();
        let unit_eq = |a: u32, b: u32, len: u32| {
            code.contains(&b)
                && (0..len).all(|i| self.mem.read::<u8>(a + i) == self.mem.read::<u8>(b + i))
        };
        for unit in 2..=256u32 {
            let Some(first) = end.checked_sub(unit).filter(|a| code.contains(a)) else {
                break;
            };
            // A run of one repeated byte is padding, not a loop.
            if (first..end).all(|a| self.mem.read::<u8>(a) == self.mem.read::<u8>(first)) {
                continue;
            }
            // Identical units counted back from the end.
            let mut count = 1;
            while let Some(prev) = end.checked_sub(unit * (count + 1)) {
                if !unit_eq(end - unit * count, prev, unit) {
                    break;
                }
                count += 1;
            }
            if count >= 4 && code.contains(&(end - unit * count)) {
                for i in 0..=count {
                    // Reached by the computed jump only.
                    let target = end - unit * i;
                    self.taken.name(target);
                    if let Some(st) = case_state64 {
                        self.merge_edge_state64(target, st);
                    } else {
                        self.mark_entry_edge(target);
                    }
                    self.queue.enqueue(self.module.local_addr(target));
                }
                return count as usize + 1;
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use crate::gather::{Gather, Traverse};
    use crate::{Module, State, WindowsModule};

    /// An unrolled loop's end recorded by scan_unrolled_loop doesn't stop a later scan of a
    /// jump table at the same address.
    #[test]
    fn unrolled_end_does_not_hide_a_table() {
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            code_memory: 0x1000..0x3000,
            ..Default::default()
        });
        state.mem.reserve("code".into(), 0x1000, 0x2000);
        // Two case bodies (mov eax, 1; ret), and the table at 0x1800 pointing at them.
        let body = [0xb8, 1, 0, 0, 0, 0xc3];
        state.mem.write_bytes(0x1100, &body);
        state.mem.write_bytes(0x1200, &body);
        state.mem.write::<u32>(0x1800, 0x1100);
        state.mem.write::<u32>(0x1804, 0x1200);
        let gather = Gather::default();
        let mut t = Traverse::new(&mut state, &gather);
        assert_eq!(t.scan_unrolled_loop(0x1800, None), 0);
        assert_eq!(t.scan_unrolled_loop(0x1800, None), 0);
        assert_eq!(t.scan_jump_table(0x1800, Some(2)), 2);
    }
}
