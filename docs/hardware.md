# Hardware — M5StickC Plus2

Sources checked (2026-12-16):
- M5Stack docs page: <https://docs.m5stack.com/en/core/M5StickC%20PLUS2>
- Schematic v0.5: <https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/512/Sch_M5StickC_Plus2_v0.5.pdf>. Its text layer confirms net names HOLD/GPIO4, SDA/IO21, SCL/IO22, GPIO5/13/14/15 to the LCD connector, GPIO19 to LED/IR, GPIO0 to the mic.

| Function | Pin | Notes |
|---|---|---|
| SoC | ESP32‑PICO‑V3‑02 | classic ESP32, dual-core LX6 240 MHz, 8 MB flash, 2 MB PSRAM (quad) |
| LCD ST7789V2 135×240 | MOSI G15, SCLK G13, DC G14, RST G12, CS G5, BL G27 | backlight PWM on G27 |
| Button A (front) | G37 | input only, active-low |
| Button B (side) | G39 | input only, active-low |
| Button C / PWR (WAKE) | G35 | input only, active-low |
| HOLD (power latch) | G4 | drive HIGH at boot; LOW powers off (battery only) |
| Buzzer (passive) | G2 | LEDC PWM |
| Red LED + IR emitter | G19 | shared pin |
| I²C (MPU6886, BM8563) | SDA G21, SCL G22 | |
| Battery voltage | G38 (ADC) | ×2 divider |
| Mic SPM1423 | CLK G0, DATA G34 | unused |
| Grove | G32 (yellow), G33 (white) | unused |

All pins match the project spec. Differences and notes:
- **No AXP192 PMIC** on the Plus2 (it was removed in this revision). Power is latched by HOLD (G4).
- **Power off behaviour**: holding PWR for more than 6 s on battery cuts power in hardware. **With USB connected, the 6 s hold only blanks the display and sleeps; it does not cut power.** Driving HOLD low likewise only powers off when running on battery.
- Power on: hold PWR for more than 2 s, or an RTC (BM8563) IRQ.
- G0 is the strapping/boot pin and also the mic clock. Do not drive it at boot.
- The USB-serial bridge is a CH9102F; DTR/RTS do auto-reset into the bootloader, so `espflash` needs no button presses.

## Observed behaviour (firmware bring-up, 2026-12-16)

- **A crash/reset loop drops the USB serial port.** Every reset releases HOLD (G4), which momentarily cuts the system rail that also powers the CH9102 bridge, so `/dev/ttyACM0` re-enumerates every few seconds. If the port keeps vanishing, suspect a boot loop.
- Battery ADC (G38, 11 dB, ×2 divider) reads ~3.81 V at ~50 %; good enough for a 5-step indicator.
- The display needs inversion (`INVON`) and RAM offsets x=52/y=40 (x=53 when rotated 180°).
- MPU6886 answers `WHO_AM_I = 0x19`. At rest on the desk during bring-up it read **ax ≈ −1 g, ay ≈ 0**, so the axis-to-orientation mapping still needs checking by turning the stick upright. Until then, rotation defaults to *Normal* and *Auto* is opt-in in Settings.
- **Backlight (G27) needs low-frequency PWM.** At 5 kHz the pin toggled correctly (measured 45 % duty by sampling the pad), but the backlight driver stayed dark. Steady high and **256 Hz** both light the panel. Confirmed by eye on 2026-12-16.
- **Wi‑Fi modem power-save (`PowerSaveMode::Minimum`) broke unicast receive** on the home network: every TCP connect timed out. It is disabled; the panic feed hold needs low latency anyway.
- **smoltcp sends at most one ARP request per second per interface.** Parallel TCP probes to unknown hosts starve, so the /24 sweep uses 2 workers with 3 s timeouts and runs only when saved machines and mDNS found nothing. Any probe to a host not yet in the ARP cache needs ≥ ~1.5 s (ARP + SYN retry); 400–800 ms timeouts missed the real laser.
