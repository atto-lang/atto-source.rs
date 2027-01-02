//! Numbers that are random but the same in every run.
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, count: usize) -> usize {
        (self.next() >> 11) as usize % count
    }
    pub fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }
}
