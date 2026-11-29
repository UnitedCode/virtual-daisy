//! Extract USART1 actions from a Renode UART-only scenario.
use super::Result;
use std::collections::VecDeque;

pub fn parse(csv: &str, duration_ms: u64) -> Result<VecDeque<(u64, u8)>> {
    let mut events = VecDeque::new();
    for (line_number, line) in csv.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split(',').collect();
        let event = || -> Result<(u64, u8)> {
            let [step, "uart", "usart1", byte] = fields.as_slice() else {
                return Err("expected step,uart,usart1,byte".into());
            };
            let time = step
                .parse::<u64>()?
                .checked_mul(10)
                .ok_or("UART step timestamp overflow")?;
            if time >= duration_ms {
                return Err("UART action is at or after the capture end".into());
            }
            if events.back().is_some_and(|&(previous, _)| time < previous) {
                return Err("UART steps must be in increasing time order".into());
            }
            Ok((time, byte.parse()?))
        };
        events.push_back(
            event().map_err(|error| format!("UART script line {}: {error}", line_number + 1))?,
        );
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_steps_keep_adjacent_byte_order_and_convert_to_milliseconds() {
        let input = "5,uart,usart1,144\r\n5,uart,usart1,57\r\n6,uart,usart1,127";
        assert_eq!(parse(input, 100).unwrap(), [(50, 144), (50, 57), (60, 127)]);
        assert!(parse("7,uart,usart1,1\n6,uart,usart1,2", 100).is_err());
        assert!(parse("8,uart,usart1,256", 100).is_err());
        assert!(parse("10,uart,usart1,64", 100).is_err());
    }
}
