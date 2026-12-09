// SPDX-License-Identifier: BSD-3-Clause
// provenance: other-BSD-3-Clause ymfm src/ymfm_fm.ipp src/ymfm_opl.cpp (BSD-3-Clause)
// A port of ymfm (the notice below). See NOTICE and doc/LICENSING.md.

// BSD 3-Clause License
//
// Copyright (c) 2021, Aaron Giles
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this
//    list of conditions and the following disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice,
//    this list of conditions and the following disclaimer in the documentation
//    and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its
//    contributors may be used to endorse or promote products derived from
//    this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
// FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
// DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
// CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
// OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

//! YMF262 (OPL3) FM synthesizer.
//!
//! A Rust port of Aaron Giles' ymfm, commit 81aec25ccbb98f4873a255f7551ac4dadac59b4a
//! (src/ymfm_fm.ipp, src/ymfm_opl.cpp), YMF262 parts only: `fm_engine_base<opl3_registers>`
//! and the `ymf262` chip wrapper. Output is sample-exact with the C++ original.
//!
//! Not ported: timers (the registers are stored, but expiry/status/IRQs are left to the
//! caller), the busy flag, save/restore, debug logging, and all other chips.

const CHANNELS: usize = 18;
const OPERATORS: usize = 36;
const ALL_CHANNELS: u32 = (1 << CHANNELS) - 1;
const REG_MODE: u16 = 0x04;
const WAVEFORM_LENGTH: usize = 0x400;
const EG_QUIET: u32 = 0x380;
const PHASE_STEP_DYNAMIC: u32 = 1;
const NO_OP: u8 = 0xff;

// envelope states (ymfm's envelope_state; EG_DEPRESS = 0 is OPLL-only)
const EG_ATTACK: u8 = 1;
const EG_DECAY: u8 = 2;
const EG_SUSTAIN: u8 = 3;
const EG_RELEASE: u8 = 4;

// keyon sources (ymfm's keyon_type)
const KEYON_NORMAL: u32 = 0;
const KEYON_RHYTHM: u32 = 1;
const KEYON_CSM: u32 = 2;

#[inline(always)]
const fn bitfield(value: u32, start: u32, length: u32) -> u32 {
    (value >> start) & ((1 << length) - 1)
}

#[inline(always)]
fn bit(value: u32, start: u32) -> u32 {
    (value >> start) & 1
}

/// abs(sin) as a 4.8 logarithmic attenuation, for 1/4 phase.
const SIN_TABLE: [u16; 256] = [
    0x859, 0x6c3, 0x607, 0x58b, 0x52e, 0x4e4, 0x4a6, 0x471, 0x443, 0x41a, 0x3f5, 0x3d3, 0x3b5,
    0x398, 0x37e, 0x365, 0x34e, 0x339, 0x324, 0x311, 0x2ff, 0x2ed, 0x2dc, 0x2cd, 0x2bd, 0x2af,
    0x2a0, 0x293, 0x286, 0x279, 0x26d, 0x261, 0x256, 0x24b, 0x240, 0x236, 0x22c, 0x222, 0x218,
    0x20f, 0x206, 0x1fd, 0x1f5, 0x1ec, 0x1e4, 0x1dc, 0x1d4, 0x1cd, 0x1c5, 0x1be, 0x1b7, 0x1b0,
    0x1a9, 0x1a2, 0x19b, 0x195, 0x18f, 0x188, 0x182, 0x17c, 0x177, 0x171, 0x16b, 0x166, 0x160,
    0x15b, 0x155, 0x150, 0x14b, 0x146, 0x141, 0x13c, 0x137, 0x133, 0x12e, 0x129, 0x125, 0x121,
    0x11c, 0x118, 0x114, 0x10f, 0x10b, 0x107, 0x103, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f0, 0x0ec,
    0x0e9, 0x0e5, 0x0e2, 0x0de, 0x0db, 0x0d7, 0x0d4, 0x0d1, 0x0cd, 0x0ca, 0x0c7, 0x0c4, 0x0c1,
    0x0be, 0x0bb, 0x0b8, 0x0b5, 0x0b2, 0x0af, 0x0ac, 0x0a9, 0x0a7, 0x0a4, 0x0a1, 0x09f, 0x09c,
    0x099, 0x097, 0x094, 0x092, 0x08f, 0x08d, 0x08a, 0x088, 0x086, 0x083, 0x081, 0x07f, 0x07d,
    0x07a, 0x078, 0x076, 0x074, 0x072, 0x070, 0x06e, 0x06c, 0x06a, 0x068, 0x066, 0x064, 0x062,
    0x060, 0x05e, 0x05c, 0x05b, 0x059, 0x057, 0x055, 0x053, 0x052, 0x050, 0x04e, 0x04d, 0x04b,
    0x04a, 0x048, 0x046, 0x045, 0x043, 0x042, 0x040, 0x03f, 0x03e, 0x03c, 0x03b, 0x039, 0x038,
    0x037, 0x035, 0x034, 0x033, 0x031, 0x030, 0x02f, 0x02e, 0x02d, 0x02b, 0x02a, 0x029, 0x028,
    0x027, 0x026, 0x025, 0x024, 0x023, 0x022, 0x021, 0x020, 0x01f, 0x01e, 0x01d, 0x01c, 0x01b,
    0x01a, 0x019, 0x018, 0x017, 0x017, 0x016, 0x015, 0x014, 0x014, 0x013, 0x012, 0x011, 0x011,
    0x010, 0x00f, 0x00f, 0x00e, 0x00d, 0x00d, 0x00c, 0x00c, 0x00b, 0x00a, 0x00a, 0x009, 0x009,
    0x008, 0x008, 0x007, 0x007, 0x007, 0x006, 0x006, 0x005, 0x005, 0x005, 0x004, 0x004, 0x004,
    0x003, 0x003, 0x003, 0x002, 0x002, 0x002, 0x002, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001,
    0x001, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000,
];

/// 10-bit power mantissas, with the implicit 0x400 bit added, shifted left by 2 and stored
/// in reverse order (ymfm's `X(a) = ((a | 0x400) << 2)` table, pre-applied).
const POWER_TABLE: [u16; 256] = {
    const RAW: [u16; 256] = [
        0x3fa, 0x3f5, 0x3ef, 0x3ea, 0x3e4, 0x3df, 0x3da, 0x3d4, 0x3cf, 0x3c9, 0x3c4, 0x3bf, 0x3b9,
        0x3b4, 0x3ae, 0x3a9, 0x3a4, 0x39f, 0x399, 0x394, 0x38f, 0x38a, 0x384, 0x37f, 0x37a, 0x375,
        0x370, 0x36a, 0x365, 0x360, 0x35b, 0x356, 0x351, 0x34c, 0x347, 0x342, 0x33d, 0x338, 0x333,
        0x32e, 0x329, 0x324, 0x31f, 0x31a, 0x315, 0x310, 0x30b, 0x306, 0x302, 0x2fd, 0x2f8, 0x2f3,
        0x2ee, 0x2e9, 0x2e5, 0x2e0, 0x2db, 0x2d6, 0x2d2, 0x2cd, 0x2c8, 0x2c4, 0x2bf, 0x2ba, 0x2b5,
        0x2b1, 0x2ac, 0x2a8, 0x2a3, 0x29e, 0x29a, 0x295, 0x291, 0x28c, 0x288, 0x283, 0x27f, 0x27a,
        0x276, 0x271, 0x26d, 0x268, 0x264, 0x25f, 0x25b, 0x257, 0x252, 0x24e, 0x249, 0x245, 0x241,
        0x23c, 0x238, 0x234, 0x230, 0x22b, 0x227, 0x223, 0x21e, 0x21a, 0x216, 0x212, 0x20e, 0x209,
        0x205, 0x201, 0x1fd, 0x1f9, 0x1f5, 0x1f0, 0x1ec, 0x1e8, 0x1e4, 0x1e0, 0x1dc, 0x1d8, 0x1d4,
        0x1d0, 0x1cc, 0x1c8, 0x1c4, 0x1c0, 0x1bc, 0x1b8, 0x1b4, 0x1b0, 0x1ac, 0x1a8, 0x1a4, 0x1a0,
        0x19c, 0x199, 0x195, 0x191, 0x18d, 0x189, 0x185, 0x181, 0x17e, 0x17a, 0x176, 0x172, 0x16f,
        0x16b, 0x167, 0x163, 0x160, 0x15c, 0x158, 0x154, 0x151, 0x14d, 0x149, 0x146, 0x142, 0x13e,
        0x13b, 0x137, 0x134, 0x130, 0x12c, 0x129, 0x125, 0x122, 0x11e, 0x11b, 0x117, 0x114, 0x110,
        0x10c, 0x109, 0x106, 0x102, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f1, 0x0ed, 0x0ea, 0x0e7, 0x0e3,
        0x0e0, 0x0dc, 0x0d9, 0x0d6, 0x0d2, 0x0cf, 0x0cc, 0x0c8, 0x0c5, 0x0c2, 0x0be, 0x0bb, 0x0b8,
        0x0b5, 0x0b1, 0x0ae, 0x0ab, 0x0a8, 0x0a4, 0x0a1, 0x09e, 0x09b, 0x098, 0x094, 0x091, 0x08e,
        0x08b, 0x088, 0x085, 0x082, 0x07e, 0x07b, 0x078, 0x075, 0x072, 0x06f, 0x06c, 0x069, 0x066,
        0x063, 0x060, 0x05d, 0x05a, 0x057, 0x054, 0x051, 0x04e, 0x04b, 0x048, 0x045, 0x042, 0x03f,
        0x03c, 0x039, 0x036, 0x033, 0x030, 0x02d, 0x02a, 0x028, 0x025, 0x022, 0x01f, 0x01c, 0x019,
        0x016, 0x014, 0x011, 0x00e, 0x00b, 0x008, 0x006, 0x003, 0x000,
    ];
    let mut out = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        out[i] = (RAW[i] | 0x400) << 2;
        i += 1;
    }
    out
};

/// Envelope increments: 8 4-bit steps per 6-bit rate.
const INCREMENT_TABLE: [u32; 64] = [
    0x00000000, 0x00000000, 0x10101010, 0x10101010, // 0-3    (0x00-0x03)
    0x10101010, 0x10101010, 0x11101110, 0x11101110, // 4-7    (0x04-0x07)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 8-11   (0x08-0x0B)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 12-15  (0x0C-0x0F)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 16-19  (0x10-0x13)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 20-23  (0x14-0x17)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 24-27  (0x18-0x1B)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 28-31  (0x1C-0x1F)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 32-35  (0x20-0x23)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 36-39  (0x24-0x27)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 40-43  (0x28-0x2B)
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 44-47  (0x2C-0x2F)
    0x11111111, 0x21112111, 0x21212121, 0x22212221, // 48-51  (0x30-0x33)
    0x22222222, 0x42224222, 0x42424242, 0x44424442, // 52-55  (0x34-0x37)
    0x44444444, 0x84448444, 0x84848484, 0x88848884, // 56-59  (0x38-0x3B)
    0x88888888, 0x88888888, 0x88888888, 0x88888888, // 60-63  (0x3C-0x3F)
];

/// Algorithm table for 4-operator channels (ymfm's s_algorithm_ops; OPL3 uses 8-11).
const fn algorithm(
    op2in: u16,
    op3in: u16,
    op4in: u16,
    op1out: u16,
    op2out: u16,
    op3out: u16,
) -> u16 {
    op2in | (op3in << 1) | (op4in << 4) | (op1out << 7) | (op2out << 8) | (op3out << 9)
}
const ALGORITHM_OPS: [u16; 12] = [
    algorithm(1, 2, 3, 0, 0, 0), //  0: O1 -> O2 -> O3 -> O4 -> out (O4)
    algorithm(0, 5, 3, 0, 0, 0), //  1: (O1 + O2) -> O3 -> O4 -> out (O4)
    algorithm(0, 2, 6, 0, 0, 0), //  2: (O1 + (O2 -> O3)) -> O4 -> out (O4)
    algorithm(1, 0, 7, 0, 0, 0), //  3: ((O1 -> O2) + O3) -> O4 -> out (O4)
    algorithm(1, 0, 3, 0, 1, 0), //  4: ((O1 -> O2) + (O3 -> O4)) -> out (O2+O4)
    algorithm(1, 1, 1, 0, 1, 1), //  5: ((O1 -> O2) + (O1 -> O3) + (O1 -> O4)) -> out (O2+O3+O4)
    algorithm(1, 0, 0, 0, 1, 1), //  6: ((O1 -> O2) + O3 + O4) -> out (O2+O3+O4)
    algorithm(0, 0, 0, 1, 1, 1), //  7: (O1 + O2 + O3 + O4) -> out (O1+O2+O3+O4)
    algorithm(1, 2, 3, 0, 0, 0), //  8: O1 -> O2 -> O3 -> O4 -> out (O4)
    algorithm(0, 2, 3, 1, 0, 0), //  9: (O1 + (O2 -> O3 -> O4)) -> out (O1+O4)
    algorithm(1, 0, 3, 0, 1, 0), // 10: ((O1 -> O2) + (O3 -> O4)) -> out (O2+O4)
    algorithm(0, 2, 0, 1, 0, 1), // 11: (O1 + (O2 -> O3) + O4) -> out (O1+O3+O4)
];

const fn abs_sin_attenuation(input: u32) -> u32 {
    let mut input = input;
    // second half of the quarter curve is a mirror image
    if bitfield(input, 8, 1) != 0 {
        input = !input;
    }
    SIN_TABLE[(input & 0xff) as usize] as u32
}

/// The 8 OPL3 waveforms, as 4.8 attenuation with the sign in bit 15.
static WAVEFORMS: [[u16; WAVEFORM_LENGTH]; 8] = {
    let mut wf = [[0u16; WAVEFORM_LENGTH]; 8];
    let mut i = 0;
    while i < WAVEFORM_LENGTH {
        let idx = i as u32;
        wf[0][i] = (abs_sin_attenuation(idx) | (bitfield(idx, 9, 1) << 15)) as u16;
        i += 1;
    }
    let zeroval = wf[0][0];
    let mut i = 0;
    while i < WAVEFORM_LENGTH {
        let idx = i as u32;
        let half = bitfield(idx, 9, 1) != 0;
        wf[1][i] = if half { zeroval } else { wf[0][i] };
        wf[2][i] = wf[0][i] & 0x7fff;
        wf[3][i] = if bitfield(idx, 8, 1) != 0 {
            zeroval
        } else {
            wf[0][i] & 0x7fff
        };
        wf[4][i] = if half {
            zeroval
        } else {
            wf[0][(i * 2) & (WAVEFORM_LENGTH - 1)]
        };
        wf[5][i] = if half {
            zeroval
        } else {
            wf[0][(i * 2) & 0x1ff]
        };
        wf[6][i] = (bitfield(idx, 9, 1) << 15) as u16;
        wf[7][i] = ((if half { idx ^ 0x13ff } else { idx }) << 3) as u16;
        i += 1;
    }
    wf
};

#[inline(always)]
fn attenuation_to_volume(input: u32) -> u32 {
    (POWER_TABLE[(input & 0xff) as usize] as u32) >> (input >> 8)
}

#[inline(always)]
fn attenuation_increment(rate: u32, index: u32) -> u32 {
    bitfield(INCREMENT_TABLE[rate as usize], 4 * index, 4)
}

#[inline(always)]
fn opl_key_scale_atten(block: u32, fnum_4msb: u32) -> u32 {
    const FNUM_TO_ATTEN: [u8; 16] = [
        0, 24, 32, 37, 40, 43, 45, 47, 48, 50, 51, 52, 53, 54, 55, 56,
    ];
    let result = FNUM_TO_ATTEN[fnum_4msb as usize] as i32 - 8 * (block ^ 7) as i32;
    result.max(0) as u32
}

#[inline(always)]
fn effective_rate(rawrate: u32, ksr: u32) -> u8 {
    if rawrate == 0 {
        0
    } else {
        (rawrate + ksr).min(63) as u8
    }
}

#[inline(always)]
fn opl_compute_phase_step(block_freq: u32, multiple: u32, lfo_raw_pm: i32) -> u32 {
    // frequency number as a 12-bit fraction
    let mut fnum = bitfield(block_freq, 0, 10) << 2;
    // PM adjustment (C++ int * uint32 is unsigned, so the shift is logical)
    fnum = fnum.wrapping_add((lfo_raw_pm as u32).wrapping_mul(bitfield(block_freq, 7, 3)) >> 1);
    fnum &= 0xfff;
    let block = bitfield(block_freq, 10, 3);
    let phase_step = (fnum << block) >> 2;
    phase_step.wrapping_mul(multiple) >> 1
}

#[inline(always)]
fn clamp(value: i32, min: i32, max: i32) -> i32 {
    value.clamp(min, max)
}

/// Register file plus the noise/LFO state (ymfm's opl_registers_base<3>).
struct Regs {
    lfo_am_counter: u16,
    lfo_pm_counter: u16,
    noise_lfsr: u32,
    lfo_am: u8,
    data: [u8; 0x200],
}

impl Regs {
    #[inline(always)]
    fn byte(&self, offset: u32, start: u32, count: u32, extra: u32) -> u32 {
        bitfield(self.data[(offset + extra) as usize] as u32, start, count)
    }

    #[inline(always)]
    fn note_select(&self) -> u32 {
        self.byte(0x08, 6, 1, 0)
    }
    #[inline(always)]
    fn lfo_am_depth(&self) -> u32 {
        self.byte(0xbd, 7, 1, 0)
    }
    #[inline(always)]
    fn lfo_pm_depth(&self) -> u32 {
        self.byte(0xbd, 6, 1, 0)
    }
    #[inline(always)]
    fn rhythm_enable(&self) -> bool {
        self.byte(0xbd, 5, 1, 0) != 0
    }
    #[inline(always)]
    fn newflag(&self) -> u32 {
        self.byte(0x105, 0, 1, 0)
    }
    #[inline(always)]
    fn fourop_enable(&self) -> u32 {
        self.byte(0x104, 0, 6, 0)
    }

    #[inline(always)]
    fn ch_block_freq(&self, ch: u32) -> u32 {
        (self.byte(0xb0, 0, 5, ch) << 8) | self.byte(0xa0, 0, 8, ch)
    }
    #[inline(always)]
    fn ch_feedback(&self, ch: u32) -> u32 {
        self.byte(0xc0, 1, 3, ch)
    }
    #[inline(always)]
    fn ch_algorithm(&self, ch: u32) -> u32 {
        self.byte(0xc0, 0, 1, ch) | 8 | (self.byte(0xc3, 0, 1, ch) << 1)
    }
    #[inline(always)]
    fn ch_output_any(&self, ch: u32) -> u32 {
        if self.newflag() != 0 {
            self.byte(0xc0 + ch, 4, 4, 0)
        } else {
            1
        }
    }
    #[inline(always)]
    fn ch_output_0(&self, ch: u32) -> u32 {
        if self.newflag() != 0 {
            self.byte(0xc0 + ch, 4, 1, 0)
        } else {
            1
        }
    }
    #[inline(always)]
    fn ch_output_1(&self, ch: u32) -> u32 {
        if self.newflag() != 0 {
            self.byte(0xc0 + ch, 5, 1, 0)
        } else {
            1
        }
    }

    #[inline(always)]
    fn op_lfo_am_enable(&self, op: u32) -> u32 {
        self.byte(0x20, 7, 1, op)
    }
    #[inline(always)]
    fn op_lfo_pm_enable(&self, op: u32) -> u32 {
        self.byte(0x20, 6, 1, op)
    }
    #[inline(always)]
    fn op_eg_sustain(&self, op: u32) -> u32 {
        self.byte(0x20, 5, 1, op)
    }
    #[inline(always)]
    fn op_ksr(&self, op: u32) -> u32 {
        self.byte(0x20, 4, 1, op)
    }
    #[inline(always)]
    fn op_multiple(&self, op: u32) -> u32 {
        self.byte(0x20, 0, 4, op)
    }
    #[inline(always)]
    fn op_ksl(&self, op: u32) -> u32 {
        let temp = self.byte(0x40, 6, 2, op);
        bit(temp, 1) | (bit(temp, 0) << 1)
    }
    #[inline(always)]
    fn op_total_level(&self, op: u32) -> u32 {
        self.byte(0x40, 0, 6, op)
    }
    #[inline(always)]
    fn op_attack_rate(&self, op: u32) -> u32 {
        self.byte(0x60, 4, 4, op)
    }
    #[inline(always)]
    fn op_decay_rate(&self, op: u32) -> u32 {
        self.byte(0x60, 0, 4, op)
    }
    #[inline(always)]
    fn op_sustain_level(&self, op: u32) -> u32 {
        self.byte(0x80, 4, 4, op)
    }
    #[inline(always)]
    fn op_release_rate(&self, op: u32) -> u32 {
        self.byte(0x80, 0, 4, op)
    }
    #[inline(always)]
    fn op_waveform(&self, op: u32) -> u32 {
        // waveform_enable() is always 1 on OPL3
        self.byte(0xe0, 0, if self.newflag() != 0 { 3 } else { 2 }, op)
    }

    #[inline(always)]
    fn noise_state(&self) -> u32 {
        self.noise_lfsr >> 23
    }

    /// Register write; returns Some((channel, opmask)) for keyon writes
    /// (channel 0xff = rhythm).
    fn write(&mut self, index: u16, data: u8) -> Option<(u32, u32)> {
        let index = index as usize;
        if index == REG_MODE as usize && bit(data as u32, 7) != 0 {
            self.data[index] |= 0x80;
        } else {
            self.data[index] = data;
        }
        let data = data as u32;
        if index == 0xbd {
            let opmask = if bit(data, 5) != 0 {
                bitfield(data, 0, 5)
            } else {
                0
            };
            return Some((0xff, opmask));
        }
        if (index & 0xf0) == 0xb0 {
            let mut channel = (index & 0x0f) as u32;
            if channel < 9 {
                channel += 9 * bit(index as u32, 8);
                let opmask = if bit(data, 5) != 0 { 15 } else { 0 };
                return Some((channel, opmask));
            }
        }
        None
    }

    fn clock_noise_and_lfo(&mut self) -> i32 {
        // 23-bit noise generator for the rhythm section
        self.noise_lfsr <<= 1;
        self.noise_lfsr |= bit(self.noise_lfsr, 23)
            ^ bit(self.noise_lfsr, 9)
            ^ bit(self.noise_lfsr, 8)
            ^ bit(self.noise_lfsr, 1);

        // AM LFO: 210*64 steps
        let am_counter = self.lfo_am_counter as u32;
        self.lfo_am_counter = self.lfo_am_counter.wrapping_add(1);
        if am_counter >= 210 * 64 - 1 {
            self.lfo_am_counter = 0;
        }
        let shift = 9 - 2 * self.lfo_am_depth();
        let tri = if am_counter < 105 * 64 {
            am_counter
        } else {
            210 * 64 + 63 - am_counter
        };
        self.lfo_am = (tri >> shift) as u8;

        // PM LFO: 8192 steps in 8 chunks
        let pm_counter = self.lfo_pm_counter as u32;
        self.lfo_pm_counter = self.lfo_pm_counter.wrapping_add(1);
        const PM_SCALE: [i8; 8] = [8, 4, 0, -4, -8, -4, 0, 4];
        (PM_SCALE[bitfield(pm_counter, 10, 3) as usize] as i32) >> (self.lfo_pm_depth() ^ 1)
    }
}

/// Per-operator data computed in prepare() (ymfm's opdata_cache).
#[derive(Clone, Copy, Default)]
struct OpCache {
    waveform: u8,
    phase_step: u32,
    total_level: u32,
    block_freq: u32,
    multiple: u32,
    eg_sustain: u32,
    eg_rate: [u8; 6],
}

#[derive(Clone, Copy)]
struct Operator {
    choffs: u32,
    opoffs: u32,
    phase: u32,
    env_attenuation: u16,
    env_state: u8,
    key_state: u8,
    keyon_live: u8,
    cache: OpCache,
}

impl Operator {
    fn new(opoffs: u32) -> Self {
        Operator {
            choffs: 0,
            opoffs,
            phase: 0,
            env_attenuation: 0x3ff,
            env_state: EG_RELEASE,
            key_state: 0,
            keyon_live: 0,
            cache: OpCache::default(),
        }
    }

    fn reset(&mut self) {
        self.phase = 0;
        self.env_attenuation = 0x3ff;
        self.env_state = EG_RELEASE;
        self.key_state = 0;
        self.keyon_live = 0;
    }

    #[inline(always)]
    fn phase(&self) -> u32 {
        self.phase >> 10
    }

    fn cache_operator_data(&mut self, regs: &Regs) {
        let choffs = self.choffs;
        let opoffs = self.opoffs;
        let cache = &mut self.cache;
        cache.waveform = (regs.op_waveform(opoffs) % 8) as u8;

        let block_freq = regs.ch_block_freq(choffs);
        cache.block_freq = block_freq;

        let mut keycode = bitfield(block_freq, 10, 3) << 1;
        keycode |= bitfield(block_freq, 9 - regs.note_select(), 1);

        let multiple = regs.op_multiple(opoffs);
        cache.multiple = ((multiple & 0xe) | bit(0xc2aa, multiple)) * 2;
        if cache.multiple == 0 {
            cache.multiple = 1;
        }

        cache.phase_step = if regs.op_lfo_pm_enable(opoffs) == 0 {
            opl_compute_phase_step(cache.block_freq, cache.multiple, 0)
        } else {
            PHASE_STEP_DYNAMIC
        };

        cache.total_level = regs.op_total_level(opoffs) << 3;
        let ksl = regs.op_ksl(opoffs);
        if ksl != 0 {
            cache.total_level +=
                opl_key_scale_atten(bitfield(block_freq, 10, 3), bitfield(block_freq, 6, 4)) << ksl;
        }

        cache.eg_sustain = regs.op_sustain_level(opoffs);
        cache.eg_sustain |= (cache.eg_sustain + 1) & 0x10;
        cache.eg_sustain <<= 5;

        let ksrval = keycode >> (2 * (regs.op_ksr(opoffs) ^ 1));
        let rr = effective_rate(regs.op_release_rate(opoffs) * 4, ksrval);
        cache.eg_rate[EG_ATTACK as usize] = effective_rate(regs.op_attack_rate(opoffs) * 4, ksrval);
        cache.eg_rate[EG_DECAY as usize] = effective_rate(regs.op_decay_rate(opoffs) * 4, ksrval);
        cache.eg_rate[EG_SUSTAIN as usize] = if regs.op_eg_sustain(opoffs) != 0 {
            0
        } else {
            rr
        };
        cache.eg_rate[EG_RELEASE as usize] = rr;
        cache.eg_rate[0] = 0x3f;
    }

    fn prepare(&mut self, regs: &Regs) -> bool {
        self.cache_operator_data(regs);
        self.clock_keystate((self.keyon_live != 0) as u8);
        self.keyon_live &= !(1 << KEYON_CSM);
        self.env_state != EG_RELEASE || (self.env_attenuation as u32) < EG_QUIET
    }

    #[inline(always)]
    fn clock(&mut self, regs: &Regs, env_counter: u32, lfo_raw_pm: i32) {
        if bitfield(env_counter, 0, 2) == 0 {
            self.clock_envelope(env_counter >> 2);
        }
        let mut phase_step = self.cache.phase_step;
        if phase_step == PHASE_STEP_DYNAMIC {
            let pm = if regs.op_lfo_pm_enable(self.opoffs) != 0 {
                lfo_raw_pm
            } else {
                0
            };
            phase_step = opl_compute_phase_step(self.cache.block_freq, self.cache.multiple, pm);
        }
        self.phase = self.phase.wrapping_add(phase_step);
    }

    #[inline(always)]
    fn compute_volume(&self, regs: &Regs, phase: u32, am_offset: u32) -> i32 {
        if self.env_attenuation as u32 > EG_QUIET {
            return 0;
        }
        let sin_attenuation = WAVEFORMS[self.cache.waveform as usize]
            [(phase as usize) & (WAVEFORM_LENGTH - 1)] as u32;
        let env_attenuation = self.envelope_attenuation(regs, am_offset) << 2;
        let result = attenuation_to_volume((sin_attenuation & 0x7fff) + env_attenuation) as i32;
        if bit(sin_attenuation, 15) != 0 {
            -result
        } else {
            result
        }
    }

    #[inline(always)]
    fn keyonoff(&mut self, on: u32, ty: u32) {
        self.keyon_live = (self.keyon_live & !(1 << ty)) | ((bit(on, 0) as u8) << ty);
    }

    fn start_attack(&mut self) {
        if self.env_state == EG_ATTACK {
            return;
        }
        self.env_state = EG_ATTACK;
        self.phase = 0;
        if self.cache.eg_rate[EG_ATTACK as usize] >= 62 {
            self.env_attenuation = 0;
        }
    }

    fn start_release(&mut self) {
        if self.env_state >= EG_RELEASE {
            return;
        }
        self.env_state = EG_RELEASE;
    }

    fn clock_keystate(&mut self, keystate: u8) {
        if (keystate ^ self.key_state) != 0 {
            self.key_state = keystate;
            if keystate != 0 {
                self.start_attack();
            } else {
                self.start_release();
            }
        }
    }

    #[inline(always)]
    fn clock_envelope(&mut self, env_counter: u32) {
        if self.env_state == EG_ATTACK && self.env_attenuation == 0 {
            self.env_state = EG_DECAY;
        }
        if self.env_state == EG_DECAY && self.env_attenuation as u32 >= self.cache.eg_sustain {
            self.env_state = EG_SUSTAIN;
        }

        let rate = self.cache.eg_rate[self.env_state as usize] as u32;
        let rate_shift = rate >> 2;
        let env_counter = env_counter.wrapping_shl(rate_shift);
        if bitfield(env_counter, 0, 11) != 0 {
            return;
        }
        let relevant_bits = bitfield(
            env_counter,
            if rate_shift <= 11 { 11 } else { rate_shift },
            3,
        );
        let increment = attenuation_increment(rate, relevant_bits);

        if self.env_state == EG_ATTACK {
            if rate < 62 {
                // uint16 ~x promotes to int; the product is taken as uint32
                let att = self.env_attenuation as u32;
                let delta = (!att).wrapping_mul(increment) >> 4;
                self.env_attenuation = att.wrapping_add(delta) as u16;
            }
        } else {
            self.env_attenuation = self.env_attenuation.wrapping_add(increment as u16);
            if self.env_attenuation >= 0x400 {
                self.env_attenuation = 0x3ff;
            }
        }
    }

    #[inline(always)]
    fn envelope_attenuation(&self, regs: &Regs, am_offset: u32) -> u32 {
        let mut result = self.env_attenuation as u32;
        if regs.op_lfo_am_enable(self.opoffs) != 0 {
            result += am_offset;
        }
        result += self.cache.total_level;
        result.min(0x3ff)
    }
}

#[derive(Clone, Copy)]
struct Channel {
    choffs: u32,
    feedback: [i16; 2],
    feedback_in: i16,
    ops: [u8; 4],
}

/// YMF262 (OPL3) FM synthesizer, sample-exact with ymfm's `ymf262`.
pub struct Opl3 {
    regs: Regs,
    env_counter: u32,
    active_channels: u32,
    modified_channels: u32,
    prepare_count: u32,
    channels: [Channel; CHANNELS],
    operators: [Operator; OPERATORS],
}

impl Default for Opl3 {
    fn default() -> Self {
        Self::new()
    }
}

impl Opl3 {
    /// Output sample rate: 14_318_180 / 288 (ymfm's sample_rate for the YMF262 at its usual clock).
    pub const RATE: u32 = 49716;

    pub fn new() -> Self {
        let channels = core::array::from_fn(|chnum| Channel {
            choffs: ((chnum % 9) + 0x100 * (chnum / 9)) as u32,
            feedback: [0; 2],
            feedback_in: 0,
            ops: [NO_OP; 4],
        });
        let operators = core::array::from_fn(|opnum| {
            let o = opnum % 18;
            Operator::new((o + 2 * (o / 6) + 0x100 * (opnum / 18)) as u32)
        });
        let mut chip = Opl3 {
            regs: Regs {
                lfo_am_counter: 0,
                lfo_pm_counter: 0,
                noise_lfsr: 1,
                lfo_am: 0,
                data: [0; 0x200],
            },
            env_counter: 0,
            active_channels: ALL_CHANNELS,
            modified_channels: ALL_CHANNELS,
            prepare_count: 0,
            channels,
            operators,
        };
        chip.assign_operators();
        chip.reset();
        chip
    }

    /// Reset, as ymf262::reset (the LFO/noise generators and envelope clock keep running,
    /// as in ymfm).
    pub fn reset(&mut self) {
        self.regs.data = [0; 0x200];
        self.engine_write(REG_MODE, 0);
        for ch in &mut self.channels {
            ch.feedback = [0; 2];
            ch.feedback_in = 0;
        }
        for op in &mut self.operators {
            op.reset();
        }
    }

    /// Write register `reg` (0x000-0x0ff: first bank, via address port 0; 0x100-0x1ff: second
    /// bank, via address port 2) with `data`. Same effect as ymf262 write_address/
    /// write_address_hi + write_data.
    pub fn write(&mut self, reg: u16, data: u8) {
        let mut address = reg & 0x1ff;
        // in compatibility mode the upper address bit is masked, except for register 0x105
        if address & 0x100 != 0 && self.regs.newflag() == 0 && address != 0x105 {
            address &= 0xff;
        }
        self.engine_write(address, data);
    }

    /// Advance one output sample and return it as stereo (left, right), clamped to i16,
    /// combining ymfm's 4 outputs exactly as examples/vgmrender does for the YMF262
    /// (left = output 0, right = output 1).
    pub fn generate(&mut self) -> (i16, i16) {
        self.clock();
        let mut out = [0i32; 2];
        self.output(&mut out);
        (
            clamp(out[0], -32768, 32767) as i16,
            clamp(out[1], -32768, 32767) as i16,
        )
    }

    fn engine_write(&mut self, regnum: u16, data: u8) {
        if regnum == REG_MODE {
            // engine_mode_write: timers are not emulated here
            self.modified_channels = ALL_CHANNELS;
            self.regs.write(REG_MODE, data);
            return;
        }
        self.modified_channels = ALL_CHANNELS;
        if let Some((channel, opmask)) = self.regs.write(regnum, data) {
            if (channel as usize) < CHANNELS {
                self.channel_keyonoff(channel as usize, opmask, KEYON_NORMAL);
            } else if channel == 0xff {
                self.channel_keyonoff(6, if bit(opmask, 4) != 0 { 3 } else { 0 }, KEYON_RHYTHM);
                self.channel_keyonoff(7, bit(opmask, 0) | (bit(opmask, 3) << 1), KEYON_RHYTHM);
                self.channel_keyonoff(8, bit(opmask, 2) | (bit(opmask, 1) << 1), KEYON_RHYTHM);
            }
        }
    }

    fn channel_keyonoff(&mut self, ch: usize, states: u32, ty: u32) {
        let ops = self.channels[ch].ops;
        for (opnum, &op) in ops.iter().enumerate() {
            if op != NO_OP {
                self.operators[op as usize].keyonoff(bit(states, opnum as u32), ty);
            }
        }
    }

    fn assign_operators(&mut self) {
        let fourop = self.regs.fourop_enable();
        const fn list(a: u8, b: u8, c: u8, d: u8) -> [u8; 4] {
            [a, b, c, d]
        }
        let two = |a: u8, b: u8| list(a, b, NO_OP, NO_OP);
        let none = list(NO_OP, NO_OP, NO_OP, NO_OP);
        let pick = |bitn: u32, four: [u8; 4], two: [u8; 4]| {
            if bit(fourop, bitn) != 0 { four } else { two }
        };
        let map: [[u8; 4]; CHANNELS] = [
            pick(0, list(0, 3, 6, 9), two(0, 3)),
            pick(1, list(1, 4, 7, 10), two(1, 4)),
            pick(2, list(2, 5, 8, 11), two(2, 5)),
            pick(0, none, two(6, 9)),
            pick(1, none, two(7, 10)),
            pick(2, none, two(8, 11)),
            two(12, 15),
            two(13, 16),
            two(14, 17),
            pick(3, list(18, 21, 24, 27), two(18, 21)),
            pick(4, list(19, 22, 25, 28), two(19, 22)),
            pick(5, list(20, 23, 26, 29), two(20, 23)),
            pick(3, none, two(24, 27)),
            pick(4, none, two(25, 28)),
            pick(5, none, two(26, 29)),
            two(30, 33),
            two(31, 34),
            two(32, 35),
        ];
        for (chnum, ops) in map.iter().enumerate() {
            let choffs = self.channels[chnum].choffs;
            self.channels[chnum].ops = *ops;
            for &op in ops {
                if op != NO_OP {
                    self.operators[op as usize].choffs = choffs;
                }
            }
        }
    }

    fn clock(&mut self) {
        let do_prepare = if self.modified_channels != 0 {
            true
        } else {
            let count = self.prepare_count;
            self.prepare_count += 1;
            count >= 4096
        };
        if do_prepare {
            self.assign_operators();
            self.active_channels = 0;
            for chnum in 0..CHANNELS {
                let mut active = false;
                for &op in &self.channels[chnum].ops {
                    if op != NO_OP && self.operators[op as usize].prepare(&self.regs) {
                        active = true;
                    }
                }
                if active {
                    self.active_channels |= 1 << chnum;
                }
            }
            self.modified_channels = 0;
            self.prepare_count = 0;
        }

        self.env_counter = self.env_counter.wrapping_add(4);
        let lfo_raw_pm = self.regs.clock_noise_and_lfo();
        let env_counter = self.env_counter;

        for ch in &mut self.channels {
            ch.feedback[0] = ch.feedback[1];
            ch.feedback[1] = ch.feedback_in;
            for &op in &ch.ops {
                if op != NO_OP {
                    self.operators[op as usize].clock(&self.regs, env_counter, lfo_raw_pm);
                }
            }
        }
    }

    fn output(&mut self, out: &mut [i32; 2]) {
        let chanmask = ALL_CHANNELS & self.active_channels;
        if self.regs.rhythm_enable() {
            let op13phase = self.operators[13].phase();
            let op17phase = self.operators[17].phase();
            let phase_select = (bit(op13phase, 2) ^ bit(op13phase, 7))
                | bit(op13phase, 3)
                | (bit(op17phase, 5) ^ bit(op17phase, 3));
            for chnum in 0..CHANNELS {
                if bit(chanmask, chnum as u32) == 0 {
                    continue;
                }
                match chnum {
                    6 => self.output_rhythm_ch6(out),
                    7 => self.output_rhythm_ch7(phase_select, out),
                    8 => self.output_rhythm_ch8(phase_select, out),
                    _ => self.output_channel(chnum, out),
                }
            }
        } else {
            for chnum in 0..CHANNELS {
                if bit(chanmask, chnum as u32) != 0 {
                    self.output_channel(chnum, out);
                }
            }
        }
    }

    #[inline(always)]
    fn output_channel(&mut self, chnum: usize, out: &mut [i32; 2]) {
        if self.channels[chnum].ops[2] != NO_OP {
            self.output_4op(chnum, out);
        } else {
            self.output_2op(chnum, out);
        }
    }

    #[inline(always)]
    fn add_to_output(&self, choffs: u32, out: &mut [i32; 2], value: i32) {
        if self.regs.ch_output_0(choffs) != 0 {
            out[0] += value;
        }
        if self.regs.ch_output_1(choffs) != 0 {
            out[1] += value;
        }
    }

    /// Operator 1 with optional self-feedback; updates the channel's feedback input.
    #[inline(always)]
    fn op1_with_feedback(&mut self, chnum: usize, am_offset: u32) -> i32 {
        let ch = &self.channels[chnum];
        let mut opmod = 0i32;
        let feedback = self.regs.ch_feedback(ch.choffs);
        if feedback != 0 {
            opmod = (ch.feedback[0] as i32 + ch.feedback[1] as i32) >> (10 - feedback);
        }
        let op = &self.operators[ch.ops[0] as usize];
        let value =
            op.compute_volume(&self.regs, op.phase().wrapping_add(opmod as u32), am_offset) as i16;
        self.channels[chnum].feedback_in = value;
        value as i32
    }

    #[inline(always)]
    fn op_volume(&self, op: u8, phase_mod: i32, am_offset: u32) -> i32 {
        let op = &self.operators[op as usize];
        op.compute_volume(
            &self.regs,
            op.phase().wrapping_add(phase_mod as u32),
            am_offset,
        )
    }

    fn output_2op(&mut self, chnum: usize, out: &mut [i32; 2]) {
        let am_offset = self.regs.lfo_am as u32;
        let op1value = self.op1_with_feedback(chnum, am_offset);
        let ch = self.channels[chnum];
        if self.regs.ch_output_any(ch.choffs) == 0 {
            return;
        }
        let result = if bit(self.regs.ch_algorithm(ch.choffs), 0) == 0 {
            self.op_volume(ch.ops[1], op1value >> 1, am_offset)
        } else {
            let r = op1value + self.op_volume(ch.ops[1], 0, am_offset);
            clamp(r, -32768, 32767)
        };
        self.add_to_output(ch.choffs, out, result);
    }

    fn output_4op(&mut self, chnum: usize, out: &mut [i32; 2]) {
        let am_offset = self.regs.lfo_am as u32;
        let op1value = self.op1_with_feedback(chnum, am_offset);
        let ch = self.channels[chnum];
        if self.regs.ch_output_any(ch.choffs) == 0 {
            return;
        }
        let algorithm_ops = ALGORITHM_OPS[self.regs.ch_algorithm(ch.choffs) as usize] as u32;

        let mut opout = [0i16; 8];
        opout[1] = op1value as i16;

        let opmod = opout[bitfield(algorithm_ops, 0, 1) as usize] as i32 >> 1;
        opout[2] = self.op_volume(ch.ops[1], opmod, am_offset) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);

        let opmod = opout[bitfield(algorithm_ops, 1, 3) as usize] as i32 >> 1;
        opout[3] = self.op_volume(ch.ops[2], opmod, am_offset) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);

        let opmod = opout[bitfield(algorithm_ops, 4, 3) as usize] as i32 >> 1;
        let mut result = self.op_volume(ch.ops[3], opmod, am_offset);

        if bit(algorithm_ops, 7) != 0 {
            result = clamp(result + opout[1] as i32, -32768, 32767);
        }
        if bit(algorithm_ops, 8) != 0 {
            result = clamp(result + opout[2] as i32, -32768, 32767);
        }
        if bit(algorithm_ops, 9) != 0 {
            result = clamp(result + opout[3] as i32, -32768, 32767);
        }
        self.add_to_output(ch.choffs, out, result);
    }

    /// Bass drum (channel 6 in rhythm mode).
    fn output_rhythm_ch6(&mut self, out: &mut [i32; 2]) {
        let am_offset = self.regs.lfo_am as u32;
        let opout1 = self.op1_with_feedback(6, am_offset);
        let ch = self.channels[6];
        let opmod = if bit(self.regs.ch_algorithm(ch.choffs), 0) != 0 {
            0
        } else {
            opout1 >> 1
        };
        let result = self.op_volume(ch.ops[1], opmod, am_offset);
        self.add_to_output(ch.choffs, out, result * 2);
    }

    /// High hat and snare drum (channel 7 in rhythm mode).
    fn output_rhythm_ch7(&mut self, phase_select: u32, out: &mut [i32; 2]) {
        let am_offset = self.regs.lfo_am as u32;
        let noise_state = bit(self.regs.noise_state(), 0);
        let ch = self.channels[7];
        let op0 = &self.operators[ch.ops[0] as usize];
        let op1 = &self.operators[ch.ops[1] as usize];

        let phase = (phase_select << 9) | (0xd0 >> (2 * (noise_state ^ phase_select)));
        let mut result = op0.compute_volume(&self.regs, phase, am_offset);

        let op13phase = op0.phase();
        let phase = (0x100 << bit(op13phase, 8)) ^ (noise_state << 8);
        result += op1.compute_volume(&self.regs, phase, am_offset);
        result = clamp(result, -32768, 32767);
        self.add_to_output(ch.choffs, out, result * 2);
    }

    /// Tom tom and top cymbal (channel 8 in rhythm mode).
    fn output_rhythm_ch8(&mut self, phase_select: u32, out: &mut [i32; 2]) {
        let am_offset = self.regs.lfo_am as u32;
        let ch = self.channels[8];
        let op0 = &self.operators[ch.ops[0] as usize];
        let op1 = &self.operators[ch.ops[1] as usize];

        let mut result = op0.compute_volume(&self.regs, op0.phase(), am_offset);
        let phase = 0x100 | (phase_select << 9);
        result += op1.compute_volume(&self.regs, phase, am_offset);
        result = clamp(result, -32768, 32767);
        self.add_to_output(ch.choffs, out, result * 2);
    }
}

#[cfg(test)]
mod tests {
    use super::Opl3;

    /// Fixed write sequence (sample index, register, data) for the checksum test: OPL2-mode
    /// melody with feedback/AM/vibrato, then OPL3 mode with second-bank and 4-op channels,
    /// all waveforms, panning, rhythm mode, note-select and key-offs.
    const SEQ: &[(u32, u16, u8)] = &[
        // channel 0, 2-op FM, feedback 5, OPL2 compatibility mode, WSE
        (0, 0x001, 0x20),
        (0, 0x020, 0xe1),
        (0, 0x023, 0x21),
        (0, 0x040, 0x4f),
        (0, 0x043, 0x00),
        (0, 0x060, 0xf2),
        (0, 0x063, 0xd4),
        (0, 0x080, 0x34),
        (0, 0x083, 0x56),
        (0, 0x0e0, 0x01),
        (0, 0x0e3, 0x02),
        (0, 0x0c0, 0x0a),
        (0, 0x0bd, 0xc0),
        (0, 0x0a0, 0x41),
        (0, 0x0b0, 0x32),
        // channel 1, additive, waveform 3
        (1000, 0x021, 0x02),
        (1000, 0x024, 0x01),
        (1000, 0x041, 0x10),
        (1000, 0x044, 0x08),
        (1000, 0x061, 0xa5),
        (1000, 0x064, 0xc3),
        (1000, 0x081, 0x11),
        (1000, 0x084, 0x2f),
        (1000, 0x0e1, 0x03),
        (1000, 0x0c1, 0x07),
        (1000, 0x0a1, 0x98),
        (1000, 0x0b1, 0x2d),
        (20000, 0x008, 0x40),
        (30000, 0x0b0, 0x12),
        // OPL3 mode, 4-op on channel 0 (ops 0,3,6,9) and channel 9 (second bank)
        (40000, 0x105, 0x01),
        (40000, 0x104, 0x09),
        (40000, 0x0e0, 0x05),
        (40000, 0x0e3, 0x06),
        (40000, 0x028, 0x03),
        (40000, 0x02b, 0x01),
        (40000, 0x048, 0x18),
        (40000, 0x04b, 0x00),
        (40000, 0x068, 0xf3),
        (40000, 0x06b, 0xf3),
        (40000, 0x088, 0x24),
        (40000, 0x08b, 0x24),
        (40000, 0x0e8, 0x07),
        (40000, 0x0eb, 0x04),
        (40000, 0x0c0, 0x1b),
        (40000, 0x0c3, 0x21),
        (40000, 0x0b0, 0x31),
        (40000, 0x120, 0x41),
        (40000, 0x123, 0x22),
        (40000, 0x126, 0x01),
        (40000, 0x129, 0x01),
        (40000, 0x140, 0x12),
        (40000, 0x143, 0x05),
        (40000, 0x146, 0x20),
        (40000, 0x149, 0x00),
        (40000, 0x160, 0xf4),
        (40000, 0x163, 0xb2),
        (40000, 0x166, 0xc1),
        (40000, 0x169, 0x83),
        (40000, 0x180, 0x15),
        (40000, 0x183, 0x37),
        (40000, 0x186, 0x26),
        (40000, 0x189, 0x48),
        (40000, 0x1e0, 0x06),
        (40000, 0x1e3, 0x02),
        (40000, 0x1c0, 0x2d),
        (40000, 0x1c3, 0x31),
        (40000, 0x1a0, 0x57),
        (40000, 0x1b0, 0x2a),
        // rhythm mode: bass drum, snare, tom, cymbal, hi-hat
        (70000, 0x030, 0x01),
        (70000, 0x033, 0x01),
        (70000, 0x050, 0x00),
        (70000, 0x053, 0x00),
        (70000, 0x070, 0xf8),
        (70000, 0x073, 0xf6),
        (70000, 0x090, 0x47),
        (70000, 0x093, 0x47),
        (70000, 0x031, 0x01),
        (70000, 0x034, 0x01),
        (70000, 0x051, 0x00),
        (70000, 0x054, 0x00),
        (70000, 0x071, 0xf8),
        (70000, 0x074, 0xf7),
        (70000, 0x091, 0x58),
        (70000, 0x094, 0x58),
        (70000, 0x032, 0x05),
        (70000, 0x035, 0x01),
        (70000, 0x052, 0x00),
        (70000, 0x055, 0x00),
        (70000, 0x072, 0xf6),
        (70000, 0x075, 0xf6),
        (70000, 0x092, 0x56),
        (70000, 0x095, 0x56),
        (70000, 0x0c6, 0x3e),
        (70000, 0x0c7, 0x30),
        (70000, 0x0c8, 0x30),
        (70000, 0x0a6, 0x57),
        (70000, 0x0b6, 0x0a),
        (70000, 0x0a7, 0xa0),
        (70000, 0x0b7, 0x09),
        (70000, 0x0a8, 0x00),
        (70000, 0x0b8, 0x0b),
        (70000, 0x0bd, 0xff),
        (90000, 0x0bd, 0xe0),
        (100000, 0x0bd, 0xea),
        (110000, 0x104, 0x00),
        (110000, 0x0b0, 0x11),
        (120000, 0x1b0, 0x0a),
        (130000, 0x0bd, 0x00),
        (140000, 0x0b1, 0x0d),
    ];
    const SEQ_SAMPLES: u32 = 200_000;

    fn render(seq: &[(u32, u16, u8)], samples: u32) -> Vec<(i16, i16)> {
        let mut chip = Opl3::new();
        let mut out = Vec::with_capacity(samples as usize);
        let mut wi = 0;
        for i in 0..samples {
            while wi < seq.len() && seq[wi].0 == i {
                chip.write(seq[wi].1, seq[wi].2);
                wi += 1;
            }
            out.push(chip.generate());
        }
        out
    }

    /// FNV-1a over the little-endian i16 L,R stream.
    fn fnv1a(samples: &[(i16, i16)]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for &(l, r) in samples {
            for b in l.to_le_bytes().into_iter().chain(r.to_le_bytes()) {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h
    }

    #[test]
    fn opl3_silent_after_reset() {
        let mut chip = Opl3::new();
        assert!((0..10_000).all(|_| chip.generate() == (0, 0)));
        // a sounding note, then reset: silent again
        let mut chip = Opl3::new();
        for &(_, reg, data) in SEQ.iter().take(15) {
            chip.write(reg, data);
        }
        assert!((0..2_000).any(|_| chip.generate() != (0, 0)));
        chip.reset();
        assert!((0..10_000).all(|_| chip.generate() == (0, 0)));
    }

    #[test]
    fn opl3_two_op_note_frequency() {
        // channel 0: modulator off (TL 63), carrier full, multiple 1, sustained
        let mut chip = Opl3::new();
        chip.write(0x105, 1);
        for (reg, data) in [
            (0x20, 0x21),
            (0x23, 0x21),
            (0x40, 0x3f),
            (0x43, 0x00),
            (0x60, 0xf0),
            (0x63, 0xf0),
            (0x80, 0x00),
            (0x83, 0x00),
            (0xc0, 0x30),
        ] {
            chip.write(reg, data);
        }
        // fnum 0x244 (580), block 4: f = fnum * rate / 2^(20 - block) = ~440 Hz
        chip.write(0xa0, 0x44);
        chip.write(0xb0, 0x20 | (4 << 2) | 0x02);
        let s: Vec<(i16, i16)> = (0..Opl3::RATE).map(|_| chip.generate()).collect();
        let tail = &s[1000..];
        assert!(tail.iter().all(|&(l, r)| l == r));
        let peak = tail.iter().map(|&(l, _)| (l as i32).abs()).max().unwrap();
        assert!(peak > 2000, "peak {peak}");
        // count rising zero crossings over the tail
        let crossings = tail
            .windows(2)
            .filter(|w| w[0].0 < 0 && w[1].0 >= 0)
            .count();
        let secs = tail.len() as f64 / Opl3::RATE as f64;
        let freq = crossings as f64 / secs;
        let expected = 580.0 * Opl3::RATE as f64 / (1u32 << 16) as f64;
        assert!(
            (freq - expected).abs() < 3.0,
            "freq {freq} expected {expected}"
        );
        // right-only panning
        chip.write(0xc0, 0x20);
        let s: Vec<(i16, i16)> = (0..2000).map(|_| chip.generate()).collect();
        assert!(s[10..].iter().all(|&(l, _)| l == 0) && s.iter().any(|&(_, r)| r != 0));
    }

    /// Pins exactness: the expected hash is the C++ ymfm (commit 81aec25) ymf262 output for
    /// the same write sequence, mapped to L/R as examples/vgmrender does.
    #[test]
    fn opl3_matches_ymfm_checksum() {
        let out = render(SEQ, SEQ_SAMPLES);
        assert!(out.iter().filter(|&&s| s != (0, 0)).count() > 100_000);
        assert_eq!(fnv1a(&out), EXPECTED_HASH);
    }
    const EXPECTED_HASH: u64 = 0x669d_032d_6e0d_8fdc;

    /// Dumps SEQ as a reference-driver log: OPL3_DUMP_SEQ=path cargo test -- --ignored
    #[test]
    #[ignore]
    fn opl3_dump_seq_log() {
        let Ok(path) = std::env::var("OPL3_DUMP_SEQ") else {
            return;
        };
        let mut s = format!("{SEQ_SAMPLES}\n");
        for &(t, r, d) in SEQ {
            s += &format!("{t} {r:x} {d:x}\n");
        }
        std::fs::write(path, s).unwrap();
    }

    /// Compares against C++ reference output: OPL3_REF_LOG=log OPL3_REF_RAW=raw cargo test
    /// -- --ignored. The log is "N" then "sample reg(hex) data(hex)" lines; the raw file is
    /// the reference driver's i16 LE L,R pairs.
    #[test]
    #[ignore]
    fn opl3_compare_reference() {
        let (Ok(log), Ok(raw)) = (std::env::var("OPL3_REF_LOG"), std::env::var("OPL3_REF_RAW"))
        else {
            return;
        };
        let text = std::fs::read_to_string(log).unwrap();
        let mut lines = text.lines();
        let total: u32 = lines.next().unwrap().trim().parse().unwrap();
        let seq: Vec<(u32, u16, u8)> = lines
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (
                    f[0].parse().unwrap(),
                    u16::from_str_radix(f[1], 16).unwrap(),
                    u8::from_str_radix(f[2], 16).unwrap(),
                )
            })
            .collect();
        let reference = std::fs::read(raw).unwrap();
        let out = render(&seq, total);
        assert_eq!(reference.len(), out.len() * 4);
        for (i, (&(l, r), c)) in out.iter().zip(reference.chunks(4)).enumerate() {
            let want = (
                i16::from_le_bytes([c[0], c[1]]),
                i16::from_le_bytes([c[2], c[3]]),
            );
            assert_eq!((l, r), want, "sample {i}");
        }
    }
}
