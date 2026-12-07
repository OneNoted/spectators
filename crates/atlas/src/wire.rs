#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Malformed;

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("malformed Minecraft packet")
    }
}
impl std::error::Error for Malformed {}

pub(crate) type Result<T> = std::result::Result<T, Malformed>;
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        self.0.split_off(..n).ok_or(Malformed)
    }
    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn short(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub fn int(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    /// All VarInts consumed by the atlas are nonnegative counts or registry IDs.
    pub fn var(&mut self) -> Result<u32> {
        let mut value = 0;
        for shift in (0..=28).step_by(7) {
            let b = self.byte()?;
            if shift == 28 && b > 7 {
                return Err(Malformed);
            }
            value |= u32::from(b & 127) << shift;
            if b < 128 {
                return Ok(value);
            }
        }
        Err(Malformed)
    }
    /// A VarInt that may be negative, like a chunk coordinate.
    pub fn signed(&mut self) -> Result<i32> {
        let mut value = 0u32;
        for shift in (0..=28).step_by(7) {
            let b = self.byte()?;
            value |= u32::from(b & 127) << shift;
            if b < 128 {
                return Ok(value as i32);
            }
        }
        Err(Malformed)
    }
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.var()?;
        self.take(n as usize)
    }
    pub fn string(&mut self) -> Result<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Malformed)
    }
    pub fn nbt_string(&mut self) -> Result<&'a [u8]> {
        let n = self.short()? as u16;
        self.take(usize::from(n))
    }
    pub fn nbt(&mut self) -> Result<&'a [u8]> {
        let start = self.0;
        match self.byte()? {
            0 => {}
            10 => self.payload(10, 0)?,
            _ => return Err(Malformed),
        }
        Ok(&start[..start.len() - self.0.len()])
    }
    fn payload(&mut self, tag: u8, depth: usize) -> Result<()> {
        if depth > 512 {
            return Err(Malformed);
        }
        match tag {
            1..=6 => {
                self.take([1, 2, 4, 8, 4, 8][usize::from(tag - 1)])?;
            }
            7 | 11 | 12 => {
                let n = usize::try_from(self.int()?).map_err(|_| Malformed)?;
                let width = match tag {
                    11 => 4,
                    12 => 8,
                    _ => 1,
                };
                self.take(n.checked_mul(width).ok_or(Malformed)?)?;
            }
            8 => {
                self.nbt_string()?;
            }
            9 => {
                let item = self.byte()?;
                let n = usize::try_from(self.int()?).map_err(|_| Malformed)?;
                if n > self.0.len() {
                    return Err(Malformed);
                }
                for _ in 0..n {
                    self.payload(item, depth + 1)?;
                }
            }
            10 => loop {
                let field = self.byte()?;
                if field == 0 {
                    break;
                }
                self.nbt_string()?;
                self.payload(field, depth + 1)?;
            },
            _ => return Err(Malformed),
        }
        Ok(())
    }
    /// Find a field in a compound payload. Work directly on borrowed bytes, including names.
    pub fn field(&mut self, name: &[u8]) -> Result<u8> {
        loop {
            let tag = self.byte()?;
            if tag == 0 {
                return Err(Malformed);
            }
            if self.nbt_string()? == name {
                return Ok(tag);
            }
            self.payload(tag, 1)?;
        }
    }
}
