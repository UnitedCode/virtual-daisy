//! Firmware capture and assertions for the Rust host.
use super::{gpio_input, gpio_input::Pin, serial_input, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use virtual_daisy::{
    board::Board,
    machine::{DmaService, I2cRecorder, InstructionPacing, Machine, TimingProfile},
    rtt::Rtt,
};

const DEFAULT_STEPS_PER_MS: u64 = 600_000;
const RENODE_RTT_POLL_MS: u64 = 10;

fn help() -> &'static str {
    "Usage: virtual-daisy emulate --elf firmware.elf --board rev4|rev5|rev7 --out results/capture

Input and capture:
  --duration-ms N                Virtual run length (default 1000)
  --input WAV --resample-input   Replay audio at the guest's configured rate
  --gpio-in CSV                  Apply time_ms,pin,high|low|release actions
  --serial-in CSV                Replay USART1 bytes
  --serial-in-timing MODE        wire (default) or immediate
  --i2c-sink BUS:ADDRESS         Record writes to an external I²C address
  --rtt                         Save SEGGER RTT output
  --qspi IMAGE                  Restore virtual QSPI flash

Assertions (nonzero exit on failure):
  --expect-pin PC7=high          Check a final GPIO pad level (repeatable)
  --expect-register ADDR=VALUE   Check a final aligned 32-bit value (repeatable)
  --expect-rtt TEXT              Find text in the captured RTT output
  --codec NAME                   Require the selected board's codec
  --require-hardware-match      Reject unverified physical equivalence

Advanced: --timing native|renode, --instruction-pacing modeled|one-cycle,
          --dma-service bus|renode, --max-steps N
Smoke test: virtual-daisy demo --board rev5 --out results/demo"
}

fn number(value: &str) -> Result<u32> {
    if let Some(hex) = value.strip_prefix("0x") {
        Ok(u32::from_str_radix(hex, 16)?)
    } else {
        Ok(value.parse()?)
    }
}
pub(super) fn parse_pacing(value: &OsStr) -> Result<InstructionPacing> {
    match value.to_str() {
        Some("modeled") => Ok(InstructionPacing::Modeled),
        Some("one-cycle") => Ok(InstructionPacing::OneCycle),
        _ => Err("instruction pacing must be modeled or one-cycle".into()),
    }
}

pub(super) fn capture_directory(out: &Path) -> Result<PathBuf> {
    fs::create_dir_all(out)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let mut index = 0;
    loop {
        let directory = out.join(format!("{stamp}-{index:02}"));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => index += 1,
            Err(error) => return Err(error.into()),
        }
    }
}
pub fn run(args: &[OsString]) -> Result<()> {
    if args.iter().any(|s| s == "--help" || s == "-h") {
        println!("{}", help());
        return Ok(());
    }
    let demo = args[0] == "demo";
    let mut elf = None;
    let mut board = None;
    let mut codec = None;
    let mut require_hardware = false;
    let mut out = None;
    let mut duration = if demo { 10 } else { 1000 };
    let mut steps = None;
    let mut input = None;
    let mut resample_input = false;
    let mut qspi = None;
    let mut serial_input = None;
    let mut serial_immediate = false;
    let mut recorder = None;
    let mut capture_rtt = false;
    let mut expected_rtt = None;
    let mut gpio_source = None;
    let mut expected_pins = Vec::<(Pin, bool)>::new();
    let mut expected_registers = Vec::new();
    let mut timing = TimingProfile::default();
    let mut pacing = None;
    let mut dma_service = None;
    let mut i = 1;
    while i < args.len() {
        let option = args[i].to_str().ok_or("option must be UTF-8")?;
        i += 1;
        if option == "--resample-input" {
            resample_input = true;
            continue;
        }
        if option == "--rtt" {
            capture_rtt = true;
            continue;
        }
        if option == "--require-hardware-match" {
            require_hardware = true;
            continue;
        }
        let value = args
            .get(i)
            .ok_or_else(|| format!("missing value for {option}\n{}", help()))?;
        i += 1;
        match option {
            "--gpio-in" => gpio_source = Some(PathBuf::from(value)),
            "--expect-pin" => {
                let (pin, level) = value
                    .to_str()
                    .and_then(|v| v.split_once('='))
                    .ok_or("--expect-pin requires PIN=high|low")?;
                expected_pins.push((pin.parse()?, gpio_input::level(level)?));
            }
            "--expect-register" => {
                let (address, expected) = value
                    .to_str()
                    .and_then(|v| v.split_once('='))
                    .ok_or("--expect-register requires ADDRESS=VALUE")?;
                let address = number(address)?;
                if !address.is_multiple_of(4) {
                    return Err("--expect-register requires a word-aligned address".into());
                }
                expected_registers.push((address, number(expected)?));
            }
            "--elf" => elf = Some(PathBuf::from(value)),
            "--board" => {
                board = Some(
                    value
                        .to_str()
                        .ok_or("board must be rev4, rev5 or rev7")?
                        .parse::<Board>()?,
                )
            }
            "--codec" => {
                if codec.is_some() {
                    return Err("Duplicate --codec".into());
                }
                codec = Some(value.to_str().ok_or("--codec requires a name")?);
            }
            "--out" => out = Some(PathBuf::from(value)),
            "--input" => input = Some(PathBuf::from(value)),
            "--qspi" => qspi = Some(PathBuf::from(value)),
            "--expect-rtt" => {
                let text = value
                    .to_str()
                    .filter(|text| !text.is_empty())
                    .ok_or("--expect-rtt requires a non-empty UTF-8 string")?;
                expected_rtt = Some(text);
                capture_rtt = true;
            }
            "--serial-in" => serial_input = Some(PathBuf::from(value)),
            "--serial-in-timing" => {
                serial_immediate = match value.to_str() {
                    Some("wire") => false,
                    Some("immediate") => true,
                    _ => return Err("Serial input timing must be wire or immediate".into()),
                };
            }
            "--i2c-sink" => {
                if recorder.is_some() {
                    return Err("Specify one --i2c-sink endpoint".into());
                }
                let (bus, address) = value
                    .to_str()
                    .and_then(|value| value.split_once(':'))
                    .ok_or("I2C sink requires BUS:ADDRESS_HEX, for example 1:0x3c")?;
                recorder = Some(I2cRecorder::new(
                    bus.parse()?,
                    u8::from_str_radix(address.trim_start_matches("0x"), 16)?,
                )?);
            }
            "--timing" => {
                timing = match value.to_str() {
                    Some("native") => TimingProfile::Native,
                    Some("renode") => TimingProfile::Renode,
                    _ => return Err("timing profile must be native or renode".into()),
                };
            }
            "--instruction-pacing" => pacing = Some(parse_pacing(value)?),
            "--dma-service" => {
                dma_service = Some(match value.to_str() {
                    Some("bus") => DmaService::Bus,
                    Some("renode") => DmaService::Renode,
                    _ => return Err("DMA service must be bus or renode".into()),
                });
            }
            "--duration-ms" => {
                duration = value
                    .to_str()
                    .ok_or("duration must be an integer")?
                    .parse::<u64>()?
            }
            "--max-steps" => {
                steps = Some(
                    value
                        .to_str()
                        .ok_or("step budget must be an integer")?
                        .parse::<u64>()?,
                )
            }
            _ => return Err(format!("unknown option {option}\n{}", help()).into()),
        }
    }
    let board = board.ok_or_else(|| format!("choose --board rev4, rev5 or rev7\n{}", help()))?;
    if let Some(codec) = codec {
        board.validate_codec(codec)?;
    }
    if require_hardware {
        return Err(
            "Hardware equivalence is UNVERIFIED. A physical Seed comparison is required.".into(),
        );
    }
    let out = out.ok_or_else(|| format!("choose an --out directory\n{}", help()))?;
    if !(1..=10_000).contains(&duration) || steps == Some(0) {
        return Err("duration must be 1..10000 ms and the step budget must be nonzero".into());
    }
    let steps = steps.unwrap_or(duration * DEFAULT_STEPS_PER_MS);
    if demo && elf.is_some() {
        return Err("demo supplies its own ARM image; omit --elf".into());
    }
    if demo && input.is_some() {
        return Err("demo checks memory only; use emulate for WAV input".into());
    }
    if demo && (recorder.is_some() || capture_rtt) {
        return Err("Use emulate to attach an I2C sink or capture RTT".into());
    }
    if demo && serial_input.is_some() {
        return Err("Use emulate to replay USART1 input".into());
    }
    if demo
        && (gpio_source.is_some() || !expected_pins.is_empty() || !expected_registers.is_empty())
    {
        return Err("Use emulate for GPIO input and custom assertions".into());
    }
    let gpio_source = gpio_source.map(fs::read_to_string).transpose()?;
    let mut gpio = match &gpio_source {
        Some(csv) => gpio_input::parse(csv, duration)?,
        None => Default::default(),
    };
    if serial_immediate && serial_input.is_none() {
        return Err("--serial-in-timing immediate requires --serial-in actions.csv".into());
    }
    if resample_input && input.is_none() {
        return Err("--resample-input requires --input audio.wav".into());
    }
    let serial_source = serial_input.map(fs::read_to_string).transpose()?;
    let mut incoming = match &serial_source {
        Some(csv) => serial_input::parse(csv, duration)?,
        None => Default::default(),
    };
    let image = if demo {
        demo_image()
    } else {
        fs::read(elf.as_ref().ok_or("emulate requires --elf firmware.elf")?)?
    };
    let mut machine = if demo {
        Machine::from_binary(board, &image)?
    } else {
        Machine::from_elf(board, &image)
            .map_err(|error| format!("Cannot load firmware ELF: {error}"))?
    };
    machine.set_timing_profile(timing)?;
    let pacing = pacing.unwrap_or(timing.instruction_pacing());
    let dma_service = dma_service.unwrap_or(timing.dma_service());
    machine.set_instruction_pacing(pacing)?;
    machine.set_dma_service(dma_service)?;
    if let Some(ref recorder) = recorder {
        machine.attach(Box::new(recorder.clone()));
    }
    let flash_input = qspi.map(fs::read).transpose()?;
    if let Some(bytes) = &flash_input {
        machine.restore_nonvolatile_image(bytes)?;
    }
    let flash_revision = machine.nonvolatile_revision();
    let mut input_image = None;
    let input_rate = if let Some(path) = input {
        let (rate, samples, bytes) = read_input(&path)?;
        if resample_input {
            machine.input_at_rate(&samples, rate)?;
        } else {
            machine.input(&samples)?;
        }
        input_image = Some(bytes);
        Some(rate)
    } else {
        None
    };
    let directory = capture_directory(&out)?;
    let rtt_path = directory.join("firmware.rtt");
    let mut rtt = if capture_rtt || (timing == TimingProfile::Renode && !demo) {
        Rtt::open(&image, &rtt_path)?
    } else {
        None
    };
    if capture_rtt && rtt.is_none() {
        return Err("RTT capture requires the firmware ELF's _SEGGER_RTT symbol".into());
    }
    let capture_rtt = rtt.is_some();
    let mut audio = Vec::new();
    let mut serial = Vec::new();
    let mut failure = None;
    let mut sent = 0;
    let mut gpio_actions = 0;
    let show_progress = std::io::stderr().is_terminal();
    let rtt_poll_ms = match timing {
        TimingProfile::Native => 1,
        TimingProfile::Renode => RENODE_RTT_POLL_MS,
    };
    // Drain output throughout the run so long captures do not retain board FIFOs.
    'capture: for ms in 0..duration {
        while gpio.front().is_some_and(|action| action.time_ms == ms) {
            let action = gpio.pop_front().unwrap();
            let pin = action.pin;
            if let Err(error) = action.apply(&mut machine) {
                failure = Some(format!("GPIO {pin} input at {ms} ms failed. {error}"));
                break 'capture;
            }
            gpio_actions += 1;
        }
        while let Some(&(time, byte)) = incoming.front().filter(|&&(time, _)| time == ms) {
            let queued = if serial_immediate {
                machine.receive_serial_immediate(&[byte])
            } else {
                machine.receive_serial(&[byte])
            };
            if let Err(error) = queued {
                failure = Some(format!("USART1 input at {time} ms failed. {error}"));
                break 'capture;
            }
            incoming.pop_front();
            sent += 1;
        }
        let end = (ms + 1) * 1_000_000;
        let advance = machine
            .run_until(end, steps.saturating_sub(machine.steps()))
            .map_err(|error| error.to_string());
        let logged = rtt
            .as_mut()
            // Draining RTT writes the guest read cursor. Use the same poll
            // cadence as the reference host so firmware sees the same input.
            .filter(|_| {
                (ms + 1).is_multiple_of(rtt_poll_ms) || ms + 1 == duration || advance.is_err()
            })
            .map_or(Ok(()), |log| log.drain(&mut machine))
            .map_err(|error| error.to_string());
        if let Err(error) = advance.and(logged) {
            failure = Some(error);
            break;
        }
        if machine.audio_capture_stats().mixed_sample_rates {
            break;
        }
        audio.extend(machine.take_audio());
        serial.extend(machine.take_serial());
        if show_progress && (ms + 1).is_multiple_of(100) && ms + 1 < duration {
            eprintln!("{} / {duration} virtual ms", ms + 1);
        }
    }
    audio.extend(machine.take_audio());
    serial.extend(machine.take_serial());
    if let Some(marker) = expected_rtt.filter(|_| failure.is_none()) {
        let log = fs::read(&rtt_path)?;
        if !log
            .windows(marker.len())
            .any(|bytes| bytes == marker.as_bytes())
        {
            failure = Some(format!("RTT output never contained {marker:?}"));
        }
    }
    if failure.is_none() && demo && machine.read32(0x20000000)? != 0xda155eed {
        failure = Some("ARM demo did not write its completion marker".to_owned());
    }
    let stats = machine.audio_capture_stats();
    let rate = stats.first_rate;
    if stats.mixed_sample_rates && failure.is_none() {
        failure =
            Some("sample rate changed during capture; use separate runs for each rate".into());
    }
    if let (Some(input), Some(output)) = (input_rate, rate) {
        if failure.is_none() && !resample_input && (f64::from(input) - output.hz()).abs() > 1.0 {
            failure = Some(format!("input is {input} Hz; firmware configured {:.6} Hz. Use --resample-input or provide input at the firmware rate",output.hz()));
        }
    }
    let mut assertions = String::new();
    if failure.is_none() {
        use std::fmt::Write as _;
        for (pin, expected) in expected_pins {
            match pin.read(&mut machine) {
                Ok(actual) => {
                    let level = |high| if high { "high" } else { "low" };
                    writeln!(
                        assertions,
                        "pin {pin}: expected {}, got {}",
                        level(expected),
                        level(actual)
                    )?;
                    if actual != expected {
                        failure.get_or_insert_with(|| format!("GPIO assertion failed for {pin}"));
                    }
                }
                Err(error) => {
                    writeln!(assertions, "pin {pin}: read failed ({error})")?;
                    failure.get_or_insert_with(|| format!("Cannot read GPIO {pin}: {error}"));
                }
            }
        }
        for (address, expected) in expected_registers {
            match machine.read32(address) {
                Ok(actual) => {
                    writeln!(
                        assertions,
                        "register {address:#010x}: expected {expected:#010x}, got {actual:#010x}"
                    )?;
                    if actual != expected {
                        failure.get_or_insert_with(|| {
                            format!("Register assertion failed at {address:#010x}")
                        });
                    }
                }
                Err(error) => {
                    writeln!(
                        assertions,
                        "register {address:#010x}: read failed ({error})"
                    )?;
                    failure.get_or_insert_with(|| {
                        format!("Cannot read register {address:#010x}: {error}")
                    });
                }
            }
        }
    }
    if !assertions.is_empty() {
        fs::write(directory.join("assertions.txt"), assertions)?;
    }
    fs::write(
        directory.join(if demo { "firmware.bin" } else { "firmware.elf" }),
        &image,
    )?;
    let hash = format!("{:x}", Sha256::digest(&image));
    let rate_text = rate.map_or_else(
        || "disabled".to_owned(),
        |r| format!("{}/{} ({:.6} Hz)", r.numerator, r.denominator, r.hz()),
    );
    let mut writes = 0;
    if let Some(recorder) = recorder {
        let (bus, address) = recorder.endpoint();
        let transactions = recorder.take_writes();
        writes = transactions.len();
        let mut trace = std::io::BufWriter::new(fs::File::create(directory.join("i2c.csv"))?);
        writeln!(trace, "bus,address_hex,payload_hex")?;
        for payload in transactions {
            write!(trace, "{bus},{address:02x},")?;
            for byte in payload {
                write!(trace, "{byte:02x}")?;
            }
            writeln!(trace)?;
        }
        trace.flush()?;
    }
    let report=format!("backend=rust\nboard={}\ncodec={}\nfirmware_sha256={hash}\nelapsed_ns={}\nscheduler_steps={}\nfinal_pc=0x{:08x}\ncfsr=0x{:08x}\nhfsr=0x{:08x}\naudio_frames={}\nsample_rate={rate_text}\nserial_bytes={}\nhardware_equivalence=UNVERIFIED\n",board.id(),board.codec(),machine.time_ns(),machine.steps(),machine.registers()[15],machine.read32(0xe000ed28)?,machine.read32(0xe000ed2c)?,audio.len(),serial.len());
    let serial_timing = if serial_immediate {
        "immediate"
    } else {
        "wire"
    };
    let report = format!(
        "sdk_version={}\nstatus={}\naudio_boundary=serial\ntiming={timing}\ninstruction_pacing={pacing}\ndma_service={dma_service}\nstep_budget={steps}\nrtt_capture={capture_rtt}\nrtt_expectation={expected_rtt:?}\ni2c_writes={writes}\nserial_in_bytes={sent}\nserial_in_timing={serial_timing}\ninput_mode={}\ninput_source_hz={}\nsystem_resets={}\nqueued_input_frames={}\naudio_frames_generated={}\nsai_underruns={}\nsai_overruns={}\nmixed_sample_rates={}\n{report}error={}\n",
        env!("CARGO_PKG_VERSION"),
        if failure.is_none() {
            "completed"
        } else {
            "failed"
        },
        if resample_input { "timestamped_linear" } else { "serial_frames" },
        input_rate.map_or_else(|| "none".to_owned(), |r| r.to_string()),
        machine.resets(),machine.queued_input_frames(),
        stats.frames,stats.underruns,stats.overruns,stats.mixed_sample_rates,
        failure.as_deref().unwrap_or("none")
    );
    let report = format!("{report}gpio_input_actions={gpio_actions}\n");
    let frame_time =
        |time: Option<u64>| time.map_or_else(|| "none".to_owned(), |ns| ns.to_string());
    let span = machine.audio_frame_span_ns();
    fs::write(
        directory.join("audio.timing.txt"),
        format!(
            "first_frame_service_ns={}\nlast_frame_service_ns={}\n",
            frame_time(span.map(|(first, _)| first)),
            frame_time(span.map(|(_, last)| last))
        ),
    )?;
    fs::write(directory.join("report.txt"), &report)?;
    if let Some(bytes) = input_image {
        fs::write(directory.join("input.wav"), bytes)?;
    }
    if let Some(bytes) = flash_input {
        fs::write(directory.join("input.vdnor"), bytes)?;
    }
    if let Some(csv) = serial_source {
        fs::write(directory.join("serial-in.csv"), csv)?;
    }
    if let Some(csv) = gpio_source {
        fs::write(directory.join("gpio-in.csv"), csv)?;
    }
    fs::write(directory.join("memory.txt"), machine.memory_report())?;
    if machine.nonvolatile_revision() != flash_revision {
        fs::write(directory.join("qspi.vdnor"), machine.nonvolatile_image())?;
    }
    let mut bytes = fs::File::create(directory.join("serial.csv"))?;
    writeln!(bytes, "at_ns,byte")?;
    for (time, b) in serial {
        writeln!(bytes, "{time},{b:02x}")?;
    }
    if let Some(rate) = rate.filter(|_| !audio.is_empty() && !stats.mixed_sample_rates) {
        let mut wav = hound::WavWriter::create(
            directory.join("audio.wav"),
            hound::WavSpec {
                channels: 2,
                sample_rate: rate.hz().round() as u32,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for frame in audio {
            for sample in frame {
                wav.write_sample(sample)?;
            }
        }
        wav.finalize()?;
    }
    if demo && failure.is_none() {
        println!("ARM memory check passed.");
    }
    println!("{report}Saved {}", directory.display());
    if let Some(error) = failure {
        return Err(format!("{error}; capture saved at {}", directory.display()).into());
    }
    Ok(())
}
fn demo_image() -> Vec<u8> {
    let mut bytes = vec![0; 0x98];
    bytes[..4].copy_from_slice(&0x20010000u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0x08000081u32.to_le_bytes());
    bytes[0x80..0x88].copy_from_slice(&[3, 0x48, 4, 0x49, 1, 0x60, 0xfe, 0xe7]);
    bytes[0x90..0x94].copy_from_slice(&0x20000000u32.to_le_bytes());
    bytes[0x94..0x98].copy_from_slice(&0xda155eedu32.to_le_bytes());
    bytes
}
type InputImage = (u32, Vec<[f32; 2]>, Vec<u8>);
fn read_input(path: &std::path::Path) -> Result<InputImage> {
    if fs::metadata(path)?.len() > 16 * 1024 * 1024 {
        return Err("input WAV exceeds 16 MiB".into());
    }
    let bytes = fs::read(path)?;
    let mut reader = hound::WavReader::new(std::io::Cursor::new(&bytes))?;
    let spec = reader.spec();
    if ![1, 2].contains(&spec.channels) || reader.len() > 2_000_000 {
        return Err("input must be a mono/stereo WAV with at most 2 million samples".into());
    }
    let values: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<std::result::Result<_, _>>()?
        }
    };
    if values.iter().any(|s| !s.is_finite() || s.abs() > 1.) {
        return Err("input samples must be finite and within full scale".into());
    }
    if !values.len().is_multiple_of(usize::from(spec.channels)) {
        return Err("input WAV contains an incomplete stereo frame".into());
    }
    Ok((
        spec.sample_rate,
        values
            .chunks_exact(spec.channels as usize)
            .map(|f| [f[0], f[usize::from(spec.channels == 2)]])
            .collect(),
        bytes,
    ))
}
