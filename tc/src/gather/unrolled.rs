//! Computed jumps into unrolled loops (Duff's device).
//!
//! Hand-written blitters jump into the middle of an unrolled loop to run the last n of its
//! identical units:
//!   lea ecx, [ecx+ecx*4] ; neg ecx ; lea ecx, [end + ecx*2] ; ... ; jmp ecx
//! The target is computed, so nothing else finds the units' starts.

use super::Traverse;

impl<'a> Traverse<'a> {
    /// Queue the starts of the units of an unrolled loop that ends at `end` (the code address a
    /// block computed a jump from), returning how many. The unit is the shortest period, 2 to 64
    /// bytes, with which the bytes before `end` repeat at least 4 times.
    pub fn scan_unrolled_loop(&mut self, end: u32) -> usize {
        if !self.seen_tables.insert(end) {
            return 0;
        }
        let code = self.module.code_memory();
        let unit_eq = |a: u32, b: u32, len: u32| {
            code.contains(&b) && (0..len).all(|i| self.mem.read::<u8>(a + i) == self.mem.read::<u8>(b + i))
        };
        for unit in 2..=64u32 {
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
                    self.queue.enqueue(self.module.local_addr(end - unit * i));
                }
                return count as usize + 1;
            }
        }
        0
    }
}
