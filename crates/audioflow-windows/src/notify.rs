//! Device change notifications (IMMNotificationClient).
//!
//! A dedicated MTA thread registers the callback and keeps it alive. Every
//! endpoint event (added, removed, state or default change) bumps a counter the
//! engine supervisor polls, so plug/unplug is handled immediately instead of on
//! the next periodic re-enumeration.

use audioflow_i18n::trf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{implement, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    EDataFlow, ERole, IMMNotificationClient, IMMNotificationClient_Impl, DEVICE_STATE,
};

use crate::com::{enumerator, ComGuard};

#[implement(IMMNotificationClient)]
struct Client {
    epoch: Arc<AtomicU64>,
}

impl Client {
    fn bump(&self) -> windows::core::Result<()> {
        self.epoch.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.bump()
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        self.bump()
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        self.bump()
    }
    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.bump()
    }
    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        // Property changes are very frequent (volume, etc.) and irrelevant here.
        Ok(())
    }
}

pub struct DeviceNotifier {
    pub epoch: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DeviceNotifier {
    pub fn start() -> Self {
        let epoch = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (e, s) = (epoch.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("audioflow-device-notify".into())
            .spawn(move || {
                let _com = ComGuard::new();
                let Ok(en) = enumerator() else { return };
                let client: IMMNotificationClient = Client { epoch: e }.into();
                // SAFETY: valid enumerator and client; unregistered before both drop.
                if let Err(err) = unsafe { en.RegisterEndpointNotificationCallback(&client) } {
                    tracing::warn!(
                        "{}",
                        trf!("notificaciones de dispositivos no disponibles: {err}")
                    );
                    return;
                }
                while !s.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                // SAFETY: same objects that were registered above.
                let _ = unsafe { en.UnregisterEndpointNotificationCallback(&client) };
            })
            .ok();
        Self {
            epoch,
            stop,
            thread,
        }
    }
}

impl Drop for DeviceNotifier {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
