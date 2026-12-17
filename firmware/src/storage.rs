//! Persistent records on a dedicated flash partition (`fpstore`, see
//! `partitions.csv`) using sequential-storage's key/value map. Values are
//! postcard-encoded records from `app::records`; each carries a version and
//! is reset to defaults on mismatch.

use core::ops::Range;

use app::records::{KnownMachines, MACHINES_VERSION, SETTINGS_VERSION, Settings, WIFI_VERSION, WifiCreds};
use defmt::{info, warn};
use embassy_embedded_hal::adapter::BlockingAsync;
use esp_storage::FlashStorage;
use sequential_storage::{cache::NoCache, map};
use serde::{Serialize, de::DeserializeOwned};

/// Must match `partitions.csv`.
pub const RANGE: Range<u32> = 0x40_0000..0x42_0000;

const K_SETTINGS: u8 = 1;
const K_WIFI: u8 = 2;
const K_MACHINES: u8 = 3;

pub struct Store {
    flash: BlockingAsync<FlashStorage<'static>>,
}

impl Store {
    pub fn new(flash: esp_hal::peripherals::FLASH<'static>) -> Self {
        Self { flash: BlockingAsync::new(FlashStorage::new(flash)) }
    }

    async fn get<T: DeserializeOwned>(&mut self, key: u8) -> Option<T> {
        let mut buf = [0u8; 768];
        match map::fetch_item::<u8, &[u8], _>(&mut self.flash, RANGE, &mut NoCache::new(), &mut buf, &key).await {
            Ok(Some(bytes)) => postcard::from_bytes(bytes).ok(),
            Ok(None) => None,
            Err(_) => {
                warn!("storage: read error for key {}", key);
                None
            }
        }
    }

    async fn put<T: Serialize>(&mut self, key: u8, v: &T) {
        let mut enc = [0u8; 700];
        let Ok(bytes) = postcard::to_slice(v, &mut enc) else {
            warn!("storage: encode failed for key {}", key);
            return;
        };
        let mut buf = [0u8; 768];
        let bytes: &[u8] = bytes;
        if map::store_item(&mut self.flash, RANGE, &mut NoCache::new(), &mut buf, &key, &bytes).await.is_err() {
            warn!("storage: write failed for key {}", key);
        }
    }

    pub async fn settings(&mut self) -> Settings {
        match self.get::<Settings>(K_SETTINGS).await {
            Some(s) if s.version == SETTINGS_VERSION => s,
            _ => Settings::default(),
        }
    }

    pub async fn wifi(&mut self) -> Option<WifiCreds> {
        self.get::<WifiCreds>(K_WIFI).await.filter(|w| w.version == WIFI_VERSION)
    }

    pub async fn machines(&mut self) -> KnownMachines {
        match self.get::<KnownMachines>(K_MACHINES).await {
            Some(k) if k.version == MACHINES_VERSION => k,
            _ => KnownMachines::new(),
        }
    }

    pub async fn save_settings(&mut self, s: &Settings) {
        self.put(K_SETTINGS, s).await
    }
    pub async fn save_wifi(&mut self, w: &WifiCreds) {
        self.put(K_WIFI, w).await
    }
    pub async fn save_machines(&mut self, k: &KnownMachines) {
        self.put(K_MACHINES, k).await
    }

    /// Factory reset: erase the whole partition.
    pub async fn wipe(&mut self) {
        match sequential_storage::erase_all(&mut self.flash, RANGE).await {
            Ok(()) => info!("storage: wiped"),
            Err(_) => warn!("storage: wipe failed"),
        }
    }
}
