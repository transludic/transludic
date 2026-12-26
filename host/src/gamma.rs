//! The display's gamma ramp (`Host::set_gamma`; winapi's user32/gamma.rs decides which program's ramp is
//! in force): a table a display looks each channel's level up in as it scans the finished frame
//! out. The frame itself keeps its levels.
// provenance: clean (Microsoft's documentation of SetDeviceGammaRamp's ramp format)

/// A ramp as programs give it: 256 WORDs each for red, green and blue.
pub type Ramp = [u16; 768];

/// What each 8-bit level of red, of green and of blue shows as: a `Ramp`'s high bytes
/// (SetDeviceGammaRamp: "The values in each table are stored in the most significant bits").
/// Never the table that leaves every level as it is: that is no table, and costs nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lut([u8; 768]);

impl Lut {
    /// `ramp`'s table, or None if it changes no 8-bit level.
    pub fn new(ramp: &Ramp) -> Option<Lut> {
        let lut = ramp.map(|v| v.to_be_bytes()[0]);
        let same = lut.iter().enumerate().all(|(i, &v)| v == i as u8); // (each channel's own 0..=255)
        (!same).then_some(Lut(lut))
    }

    /// Red's 256 levels, then green's and blue's.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// The RGBA pixels `rgba` as the display shows them, in place.
    pub fn apply(&self, rgba: &mut [u8]) {
        let (red, rest) = self.0.split_at(256);
        let (green, blue) = rest.split_at(256);
        for px in rgba.chunks_exact_mut(4) {
            for (v, table) in px.iter_mut().zip([red, green, blue]) {
                *v = table.get(usize::from(*v)).copied().unwrap_or(*v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(f: impl Fn(usize, usize) -> u16) -> Ramp {
        std::array::from_fn(|i| f(i / 256, i % 256))
    }

    /// Both common spellings of the identity ramp (level << 8, and level * 257) and any other
    /// that differs only below 8 bits are no table.
    #[test]
    fn a_ramp_that_changes_no_level_is_none() {
        assert_eq!(Lut::new(&ramp(|_, i| (i as u16) << 8)), None);
        assert_eq!(Lut::new(&ramp(|_, i| i as u16 * 257)), None);
        assert_eq!(Lut::new(&ramp(|_, i| (i as u16) << 8 | 0x7f)), None);
        // One level of one channel is enough for one.
        let mut r = ramp(|_, i| (i as u16) << 8);
        r[700] = 0;
        assert!(Lut::new(&r).is_some());
    }

    #[test]
    fn each_channel_has_its_own_table_and_alpha_stays() {
        let lut = Lut::new(&ramp(|c, i| match c {
            0 => (255 - i as u16) << 8,
            1 => (i as u16) << 7,
            _ => (i as u16) << 8,
        }))
        .unwrap();
        let mut px = [0, 0, 0, 7, 255, 255, 255, 255, 10, 20, 30, 40];
        lut.apply(&mut px);
        assert_eq!(px, [255, 0, 0, 7, 0, 127, 255, 255, 245, 10, 30, 40]);
    }
}
