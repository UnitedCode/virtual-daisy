//! Host-driven GPIO actions and end-of-run pin checks.
use std::{collections::VecDeque, str::FromStr};
use virtual_daisy::machine::{Error, Machine};

use super::Result;

#[derive(Clone, Copy)]
pub struct Pin {
    port: u8,
    number: u8,
}

impl FromStr for Pin {
    type Err = &'static str;

    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        const INVALID: &str = "expected a GPIO name such as PA0 or PC7";
        let [b'P', port @ b'A'..=b'K', digits @ ..] = text.as_bytes() else {
            return Err(INVALID);
        };
        let number = std::str::from_utf8(digits)
            .ok()
            .and_then(|digits| digits.parse::<u8>().ok())
            .filter(|&number| number < 16)
            .ok_or(INVALID)?;
        Ok(Self {
            port: port - b'A',
            number,
        })
    }
}

impl std::fmt::Display for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "P{}{}", char::from(b'A' + self.port), self.number)
    }
}

impl Pin {
    pub fn read(self, machine: &mut Machine) -> std::result::Result<bool, Error> {
        let idr = 0x5802_0010 + u32::from(self.port) * 0x400;
        Ok(machine.read32(idr)? & (1 << self.number) != 0)
    }
}

pub struct Action {
    pub time_ms: u64,
    pub pin: Pin,
    pub level: Option<bool>,
}

impl Action {
    pub fn apply(self, machine: &mut Machine) -> std::result::Result<(), Error> {
        match self.level {
            Some(level) => machine.drive_pin(self.pin.port, self.pin.number, level),
            None => machine.release_pin(self.pin.port, self.pin.number),
        }
    }
}

pub fn level(value: &str) -> Result<bool> {
    match value {
        "high" => Ok(true),
        "low" => Ok(false),
        _ => Err("expected high or low".into()),
    }
}

pub fn parse(csv: &str, duration_ms: u64) -> Result<VecDeque<Action>> {
    let mut actions = VecDeque::<Action>::new();
    for (index, line) in csv.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parse_action = || -> Result<Action> {
            let mut fields = line.split(',').map(str::trim);
            let time_ms = fields.next().ok_or("expected time_ms,pin,level")?.parse()?;
            let pin = fields.next().ok_or("missing pin")?.parse()?;
            let value = fields.next().ok_or("missing level")?;
            if fields.next().is_some() {
                return Err("expected time_ms,pin,level".into());
            }
            if time_ms >= duration_ms {
                return Err("GPIO action is at or after the capture end".into());
            }
            if actions
                .back()
                .is_some_and(|previous| previous.time_ms > time_ms)
            {
                return Err("GPIO actions must be in time order".into());
            }
            Ok(Action {
                time_ms,
                pin,
                level: if value == "release" {
                    None
                } else {
                    Some(level(value)?)
                },
            })
        };
        actions.push_back(
            parse_action().map_err(|error| format!("GPIO script line {}: {error}", index + 1))?,
        );
    }
    Ok(actions)
}
