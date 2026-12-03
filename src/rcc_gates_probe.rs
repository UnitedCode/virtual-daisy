pub const ADDRESS: u32 = 0x2001_9000;
pub const EXPECTED: [u32; 12] = [
    0,
    0,
    0x0001_0000,
    0x0001_0000,
    1,
    0,
    1,
    0,
    0,
    1,
    0x0001_0002,
    0x5243_4347,
];

pub fn check(data: &[u8]) -> Result<(), String> {
    let (words, trailing) = data.as_chunks::<4>();
    if words.len() != EXPECTED.len() || !trailing.is_empty() {
        return Err(format!("Invalid RCC gate result size at {ADDRESS:#x}"));
    }
    for (index, (bytes, expected)) in words.iter().zip(EXPECTED).enumerate() {
        let actual = u32::from_le_bytes(*bytes);
        if actual != expected {
            return Err(format!(
                "RCC AHB4/APB4 guest word {index}: expected {expected:#010x}, got {actual:#010x}"
            ));
        }
    }
    Ok(())
}
