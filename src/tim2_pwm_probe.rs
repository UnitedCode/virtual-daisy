pub const ADDRESS: u32 = 0x2001_9000;
pub const WORDS: usize = 7;

pub fn check(data: &[u8], toggle: bool) -> Result<(), String> {
    let (mode, expected) = if toggle {
        ("toggle", [0x3254_4f47u32, 1, 0, 0, 0, 1, 1])
    } else {
        ("PWM", [0x3257_4d50u32, 1, 0, 2, 1, 0, 2])
    };
    if data.len() != WORDS * 4 {
        return Err(format!("Invalid TIM2 {mode} result size at {ADDRESS:#x}"));
    }
    let (words, _) = data.as_chunks::<4>();
    for (index, (expected, &bytes)) in expected.into_iter().zip(words).enumerate() {
        let actual = u32::from_le_bytes(bytes);
        if actual != expected {
            return Err(format!(
                "TIM2 {mode} guest word {index}: expected {expected:#x}, got {actual:#x}"
            ));
        }
    }
    Ok(())
}
