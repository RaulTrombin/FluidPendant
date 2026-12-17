//! M5StickC Plus2 pin map (checked against M5Stack docs + schematic v0.5,
//! see docs/hardware.md). One group per owning task.

ariel_os::hal::define_peripherals!(PowerPeripherals {
    // HOLD: high keeps the board powered, low powers off (battery only).
    hold: GPIO4,
});

ariel_os::hal::define_peripherals!(DisplayPeripherals {
    spi: SPI2,
    dma: DMA_SPI2,
    mosi: GPIO15,
    sclk: GPIO13,
    dc: GPIO14,
    rst: GPIO12,
    cs: GPIO5,
});

ariel_os::hal::define_peripherals!(ButtonPeripherals {
    // All input-only pins with external pull-ups, active low.
    a: GPIO37,
    b: GPIO39,
    pwr: GPIO35,
});

ariel_os::hal::define_peripherals!(OutputPeripherals {
    ledc: LEDC,
    backlight: GPIO27,
    buzzer: GPIO2,
    led: GPIO19,
    adc: ADC1,
    bat: GPIO38,
});

ariel_os::hal::define_peripherals!(StoragePeripherals { flash: FLASH });

ariel_os::hal::define_peripherals!(ImuPeripherals { i2c: I2C0, sda: GPIO21, scl: GPIO22 });

ariel_os::hal::define_peripherals!(ConsolePeripherals { uart: UART0, rx: GPIO3 });
