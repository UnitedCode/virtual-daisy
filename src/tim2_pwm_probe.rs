pub const ADDRESS: u32 = 0x2001_9000;
pub const WORDS: usize = 7;

pub fn check(data: &[u8]) -> Result<(), String> {
    if data.len() != WORDS * 4 {
        return Err(format!("Invalid TIM2 PWM result size at {ADDRESS:#x}"));
    }
    let expected = [0x3257_4d50u32, 1, 0, 2, 1, 0, 2];
    let (words, _) = data.as_chunks::<4>();
    for (index, (expected, &bytes)) in expected.into_iter().zip(words).enumerate() {
        let actual = u32::from_le_bytes(bytes);
        if actual != expected {
            return Err(format!(
                "TIM2 PWM guest word {index}: expected {expected:#x}, got {actual:#x}"
            ));
        }
    }
    Ok(())
}
