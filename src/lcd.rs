//! ST7735S 1.8" 128x160 over SPI0 (CE0), DC=GPIO24, RST=GPIO25. GPIO13 is driven high for an
//! optional backlight switch (transistor); the documented wiring puts LED on 3.3 V instead.
//! Red "1.8 TFT SPI V1.1" boards differ in RGB/BGR, inversion and panel
//! offset, so those are env vars (set in the systemd unit if needed).
use crate::ui::{Fb, H, W};
use mipidsi::{
    interface::SpiInterface,
    models::ST7735s,
    options::{ColorInversion, ColorOrder, Orientation, Rotation},
    Builder,
};
use rppal::gpio::{Gpio, OutputPin};
use rppal::hal::Delay;
use rppal::spi::{Bus, Mode, SimpleHalSpiDevice, SlaveSelect, Spi};
use std::error::Error;

type Display =
    mipidsi::Display<SpiInterface<'static, SimpleHalSpiDevice, OutputPin>, ST7735s, OutputPin>;

pub struct Lcd {
    display: Display,
    _backlight: OutputPin,
}

fn env_i(name: &str, def: i32) -> i32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(def)
}
fn env_b(name: &str, def: bool) -> bool {
    std::env::var(name)
        .map(|v| v == "1" || v == "true")
        .unwrap_or(def)
}

impl Lcd {
    pub fn open() -> Result<Self, Box<dyn Error>> {
        let gpio = Gpio::new()?;
        let dc = gpio.get(24)?.into_output();
        let rst = gpio.get(25)?.into_output();
        let mut backlight = gpio.get(13)?.into_output();
        backlight.set_reset_on_drop(false);
        let hz = env_i("LCD_SPI_HZ", 32_000_000) as u32;
        let spi = Spi::new(Bus::Spi0, SlaveSelect::Ss0, hz, Mode::Mode0)?;
        let buf: &'static mut [u8] = Box::leak(vec![0u8; 4096].into_boxed_slice());
        let di = SpiInterface::new(SimpleHalSpiDevice::new(spi), dc, buf);
        let rot = match env_i("LCD_ROTATION", 90) {
            0 => Rotation::Deg0,
            180 => Rotation::Deg180,
            270 => Rotation::Deg270,
            _ => Rotation::Deg90,
        };
        let display = Builder::new(ST7735s, di)
            .reset_pin(rst)
            .display_size(128, 160)
            // The controller has 132x162 pixels of RAM for a 128x160 panel.
            // With 0 here the rotated picture sits 4 px off and the unused
            // RAM shows as a noisy strip at the top; 4 fits the boards tested.
            .display_offset(
                env_i("LCD_OFFSET_X", 4) as u16,
                env_i("LCD_OFFSET_Y", 0) as u16,
            )
            .orientation(Orientation::new().rotate(rot))
            .color_order(if env_b("LCD_BGR", false) {
                ColorOrder::Bgr
            } else {
                ColorOrder::Rgb
            })
            .invert_colors(if env_b("LCD_INVERT", false) {
                ColorInversion::Inverted
            } else {
                ColorInversion::Normal
            })
            .init(&mut Delay::new())
            .map_err(|e| format!("lcd init: {e:?}"))?;
        backlight.set_high();
        Ok(Lcd {
            display,
            _backlight: backlight,
        })
    }

    pub fn flush(&mut self, fb: &Fb) -> Result<(), Box<dyn Error>> {
        self.display
            .set_pixels(0, 0, (W - 1) as u16, (H - 1) as u16, fb.px.iter().copied())
            .map_err(|e| format!("lcd flush: {e:?}"))?;
        Ok(())
    }
}
