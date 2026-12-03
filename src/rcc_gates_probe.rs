pub const ADDRESS: u32 = 0x2001_9000;
pub const ORIGINAL_WORDS: usize = 12;
pub const WORDS: usize = ORIGINAL_WORDS + 14;
const EXPECTED_ORIGINAL: [u32; ORIGINAL_WORDS] = [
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
    if words.len() != WORDS || !trailing.is_empty() {
        return Err(format!("Invalid RCC gate result size at {ADDRESS:#x}"));
    }
    let expected = EXPECTED_ORIGINAL
        .into_iter()
        .chain([0; WORDS - ORIGINAL_WORDS]);
    for (index, (bytes, expected)) in words.iter().zip(expected).enumerate() {
        let actual = u32::from_le_bytes(*bytes);
        if actual != expected {
            return Err(format!(
                "RCC clock gate guest word {index}: expected {expected:#010x}, got {actual:#010x}"
            ));
        }
    }
    Ok(())
}
