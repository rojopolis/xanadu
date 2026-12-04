//! The Xanadu knob on a Pico 2: a Grayhill 62A optical encoder (5 V push-pull quadrature,
//! one state change per detent, 16 detents a turn) and its push switch, presented to the
//! Pi as a USB HID dial with one button. On Linux that's an input device with REL_DIAL
//! (one step per detent, clockwise positive) and BTN_0, which xanadu-knob reads.
//!
//! Wiring (RP2350 GPIOs are 5 V tolerant while the Pico is powered, so the encoder's
//! outputs connect directly):
//!     encoder pin 6 (+5 V)  -> VBUS (pin 40)        encoder pin 1 (GND) -> GND (pin 38)
//!     encoder pin 5 (A)     -> GP2  (pin 4)         encoder pin 4 (B)   -> GP3 (pin 5)
//!     encoder pin 3 (switch)-> GP4  (pin 6)         encoder pin 2       -> GND (pin 8)
//!
//! The encoder inputs are pulled down so they sit still with no encoder fitted.
//!
//! Firmware updates without touching the Pico: writing the byte 0xB0 to its HID output
//! report (e.g. to /dev/hidrawN) reboots it into the USB bootloader, where it shows up as
//! the RP2350 drive to copy a new UF2 onto (see flash.sh).

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use embassy_executor::Spawner;
use embassy_futures::join::join4;
use embassy_rp::bind_interrupts;
use embassy_rp::block::ImageDef;
use embassy_rp::gpio::{Input, Pull};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_time::{Duration, Instant, Ticker, Timer};
use embassy_usb::class::hid::{Config as HidConfig, HidBootProtocol, HidReaderWriter, HidSubclass, State};
use embassy_usb::{Builder, Config};
use panic_halt as _;
use static_cell::StaticCell;

/// Tells the RP2350 boot ROM this is a plain secure-mode executable.
#[link_section = ".start_block"]
#[used]
pub static IMAGE_DEF: ImageDef = ImageDef::secure_exe();

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

/// A dial (Generic Desktop / Dial, relative, -127..127) and one button, in a multi-axis
/// controller collection (so Linux maps them to REL_DIAL and BTN_0, not to a mouse).
/// Input report: [dial: i8, buttons: u8]. Output report: [command: u8] (0xB0: bootloader).
const REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x08, // Usage (Multi-axis Controller)
    0xA1, 0x01, // Collection (Application)
    0x09, 0x37, //   Usage (Dial)
    0x15, 0x81, //   Logical Minimum (-127)
    0x25, 0x7F, //   Logical Maximum (127)
    0x75, 0x08, //   Report Size (8)
    0x95, 0x01, //   Report Count (1)
    0x81, 0x06, //   Input (Data, Variable, Relative)
    0x05, 0x09, //   Usage Page (Button)
    0x19, 0x01, //   Usage Minimum (1)
    0x29, 0x01, //   Usage Maximum (1)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x01, //   Report Count (1)
    0x81, 0x02, //   Input (Data, Variable, Absolute)
    0x75, 0x07, //   Report Size (7)
    0x95, 0x01, //   Report Count (1)
    0x81, 0x03, //   Input (Constant): padding
    0x06, 0x00, 0xFF, // Usage Page (Vendor 0xFF00)
    0x09, 0x01, //   Usage (1): command
    0x15, 0x00, //   Logical Minimum (0)
    0x26, 0xFF, 0x00, // Logical Maximum (255)
    0x75, 0x08, //   Report Size (8)
    0x95, 0x01, //   Report Count (1)
    0x91, 0x02, //   Output (Data, Variable, Absolute)
    0xC0,       // End Collection
];

static STEPS: AtomicI32 = AtomicI32::new(0); // detents turned, not yet reported
static PRESSED: AtomicBool = AtomicBool::new(false); // debounced switch

const BOOTLOADER: u8 = 0xB0; // output report command: reboot into the USB bootloader

/// Firmware version, as the USB bcdDevice (0x0102 = 1.2). The appliance compares it with
/// the firmware it ships and updates the knob when they differ: bump it with every change.
pub const FIRMWARE: u16 = 0x0102;

const DEBOUNCE: Duration = Duration::from_millis(12); // datasheet: < 4 ms make, < 10 ms break

/// Quadrature step for a change of state; state = A << 1 | B. Clockwise runs
/// 00 -> 10 -> 11 -> 01 -> 00 (datasheet truth table); skipped states count for nothing.
fn step(prev: u8, cur: u8) -> i32 {
    match (prev, cur) {
        (0b00, 0b10) | (0b10, 0b11) | (0b11, 0b01) | (0b01, 0b00) => 1,
        (0b10, 0b00) | (0b11, 0b10) | (0b01, 0b11) | (0b00, 0b01) => -1,
        _ => 0,
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());

    // The encoder drives both levels itself (push-pull, overriding the weak pull-downs,
    // which only stop the inputs floating with no encoder fitted; pull-downs, not pull-ups,
    // as the pins see 5 V). The switch is a dry contact to ground.
    let a = Input::new(p.PIN_2, Pull::Down);
    let b = Input::new(p.PIN_3, Pull::Down);
    let switch = Input::new(p.PIN_4, Pull::Up);

    let driver = Driver::new(p.USB, Irqs);
    let mut config = Config::new(0x1209, 0x0001); // pid.codes test IDs (private use)
    config.manufacturer = Some("Xanadu");
    config.product = Some("Xanadu Knob");
    config.serial_number = Some("1");
    config.device_release = FIRMWARE;
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static HID_STATE: StaticCell<State> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 256]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );
    let hid = HidConfig {
        report_descriptor: REPORT_DESCRIPTOR,
        request_handler: None,
        poll_ms: 2,
        max_packet_size: 8,
        hid_subclass: HidSubclass::No,
        hid_boot_protocol: HidBootProtocol::None,
    };
    let (mut reader, mut writer) = HidReaderWriter::<_, 8, 8>::new(&mut builder, HID_STATE.init(State::new()), hid).split();
    let mut usb = builder.build();

    // Sample the encoder and switch every 250 µs: far faster than the knob turns
    // (100 RPM max = 27 states/s) and simpler than juggling edge interrupts on three pins.
    let sample = async {
        let mut ticker = Ticker::every(Duration::from_micros(250));
        let mut state = (a.is_high() as u8) << 1 | b.is_high() as u8;
        let mut raw = switch.is_low();
        let mut since = Instant::now();
        loop {
            ticker.next().await;
            let cur = (a.is_high() as u8) << 1 | b.is_high() as u8;
            if cur != state {
                STEPS.fetch_add(step(state, cur), Ordering::Relaxed);
                state = cur;
            }
            let now_pressed = switch.is_low();
            if now_pressed != raw {
                raw = now_pressed;
                since = Instant::now();
            } else if raw != PRESSED.load(Ordering::Relaxed) && since.elapsed() >= DEBOUNCE {
                PRESSED.store(raw, Ordering::Relaxed);
            }
        }
    };

    // Report whenever something changed.
    let report = async {
        let mut sent_pressed = false;
        loop {
            Timer::after_millis(2).await;
            let pressed = PRESSED.load(Ordering::Relaxed);
            let steps = STEPS.load(Ordering::Relaxed);
            if steps == 0 && pressed == sent_pressed {
                continue;
            }
            let dial = steps.clamp(-127, 127);
            if writer.write(&[dial as i8 as u8, pressed as u8]).await.is_ok() {
                STEPS.fetch_sub(dial, Ordering::Relaxed);
                sent_pressed = pressed;
            }
        }
    };

    // Commands from the host: just the one, for firmware updates.
    let commands = async {
        let mut buf = [0u8; 8];
        loop {
            if let Ok(n) = reader.read(&mut buf).await {
                if n >= 1 && buf[0] == BOOTLOADER {
                    Timer::after_millis(50).await;
                    embassy_rp::rom_data::reset_to_usb_boot(0, 0);
                }
            }
        }
    };

    join4(usb.run(), sample, report, commands).await;
}
