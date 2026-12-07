use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct StructureSet {
    pub name: String,
    pub dimension: String,
    pub spacing: i32,
    pub separation: i32,
    pub salt: i32,
    pub triangular: bool,
    pub frequency: f32,
    pub frequency_method: Option<String>,
}

pub fn sets() -> &'static [StructureSet] {
    static SETS: OnceLock<Vec<StructureSet>> = OnceLock::new();
    SETS.get_or_init(|| {
        crate::rows(include_str!("../data/structure-sets-26.3.txt"))
            .map(|mut row| StructureSet {
                name: row.next().unwrap().into(),
                dimension: row.next().unwrap().into(),
                spacing: row.next().unwrap().parse().unwrap(),
                separation: row.next().unwrap().parse().unwrap(),
                salt: row.next().unwrap().parse().unwrap(),
                triangular: row.next().unwrap() == "triangular",
                frequency: row.next().map_or(1.0, |f| f.parse().unwrap()),
                frequency_method: row.next().map(str::to_owned),
            })
            .collect()
    })
}

struct LegacyRandom(u64);
impl LegacyRandom {
    const MULTIPLIER: u64 = 0x5deece66d;
    const MASK: u64 = (1 << 48) - 1;
    fn new(seed: i64) -> Self {
        Self((seed as u64 ^ Self::MULTIPLIER) & Self::MASK)
    }
    fn next31(&mut self) -> i32 {
        self.0 = self.0.wrapping_mul(Self::MULTIPLIER).wrapping_add(11) & Self::MASK;
        (self.0 >> 17) as i32
    }
    fn bounded(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next31())) >> 31) as i32;
        }
        loop {
            let bits = self.next31();
            let val = bits % bound;
            if (bits - val).wrapping_add(bound - 1) >= 0 {
                return val;
            }
        }
    }
}

impl StructureSet {
    pub fn cell_of(&self, x: i32, z: i32) -> (i32, i32) {
        (x.div_euclid(self.spacing), z.div_euclid(self.spacing))
    }
    /// Lower inclusive and upper exclusive corners, in chunk coordinates.
    pub fn candidate_area(&self, (cx, cz): (i32, i32)) -> ((i32, i32), (i32, i32)) {
        let (x, z) = (cx.wrapping_mul(self.spacing), cz.wrapping_mul(self.spacing));
        let size = self.spacing - self.separation;
        ((x, z), (x.wrapping_add(size), z.wrapping_add(size)))
    }
    pub fn candidate(&self, seed: i64, cell: (i32, i32)) -> (i32, i32) {
        let seed = seed
            .wrapping_add(i64::from(cell.0).wrapping_mul(341873128712))
            .wrapping_add(i64::from(cell.1).wrapping_mul(132897987541))
            .wrapping_add(i64::from(self.salt));
        let mut random = LegacyRandom::new(seed);
        let bound = self.spacing - self.separation;
        let mut offset = || {
            let n = random.bounded(bound);
            if self.triangular {
                (n + random.bounded(bound)) / 2
            } else {
                n
            }
        };
        let ((x, z), _) = self.candidate_area(cell);
        (x.wrapping_add(offset()), z.wrapping_add(offset()))
    }
}

/// Guava hashes the eight little-endian seed bytes and reads the first eight digest bytes little-endian.
/// This fixed, single-block SHA-256 needs only its first two output words.
pub fn obfuscate_seed(seed: i64) -> i64 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be,
        0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa,
        0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85,
        0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3,
        0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f,
        0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut w = [0u32; 64];
    let bytes = seed.to_le_bytes();
    w[0] = u32::from_be_bytes(bytes[..4].try_into().unwrap());
    w[1] = u32::from_be_bytes(bytes[4..].try_into().unwrap());
    w[2] = 0x80000000;
    w[15] = 64;
    for i in 16..64 {
        let (x, y) = (w[i - 15], w[i - 2]);
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h]: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    for (k, word) in K.into_iter().zip(w) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let t1 = h.wrapping_add(s1).wrapping_add((e & f) ^ (!e & g)).wrapping_add(k).wrapping_add(word);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
        [a, b, c, d, e, f, g, h] = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    let hi = a.wrapping_add(0x6a09e667);
    let lo = b.wrapping_add(0xbb67ae85);
    ((u64::from(hi) << 32 | u64::from(lo)).swap_bytes()) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejection_advances_the_java_lcg() {
        // With this bound, Java Random(0) rejects its first two next(31) values.
        assert_eq!(LegacyRandom::new(0).bounded(1_073_741_825), 516_548_029);
    }
}
