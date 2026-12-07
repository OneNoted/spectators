use spectators_atlas::blocks::Blocks;

pub fn state(name: &str) -> u32 {
    let blocks = Blocks::get();
    blocks.first_state(blocks.index(name).unwrap())
}
pub fn var(out: &mut Vec<u8>, mut n: u32) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
pub fn single(n: u32) -> Vec<u8> {
    let mut out = vec![0];
    var(&mut out, n);
    out
}
pub fn packed(bits: u8, effective: u8, palette: &[u32], indices: &[u32]) -> Vec<u8> {
    let mut out = vec![bits];
    if !palette.is_empty() {
        var(&mut out, palette.len() as u32);
        for &v in palette {
            var(&mut out, v);
        }
    }
    for group in indices.chunks(64 / usize::from(effective)) {
        let word = group.iter().enumerate().fold(0, |w, (i, v)| w | (u64::from(*v) << (i * usize::from(effective))));
        out.extend_from_slice(&word.to_be_bytes());
    }
    out
}
pub fn section(out: &mut Vec<u8>, non_air: u16, fluid: u16, states: &[u8], biomes: &[u8]) {
    out.extend_from_slice(&non_air.to_be_bytes());
    out.extend_from_slice(&fluid.to_be_bytes());
    out.extend_from_slice(states);
    out.extend_from_slice(biomes);
}
pub fn packet(sections: &[u8], entities: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&(-2i32).to_be_bytes());
    body.extend_from_slice(&(-3i32).to_be_bytes());
    body.push(0);
    var(&mut body, sections.len() as u32);
    body.extend_from_slice(sections);
    body.extend_from_slice(entities);
    body
}
