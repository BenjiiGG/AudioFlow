//! Endpoint enumeration via IMMDeviceEnumerator + IPropertyStore.

use std::collections::HashMap;

use audioflow_engine::backend::{
    DeviceFormat, Direction, EndpointInfo, EndpointState, SampleFormat,
};
use audioflow_engine::devices::classify;
use windows::core::Interface;
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
};
use windows::Win32::Media::Audio::{
    eAll, eCapture, eCommunications, eConsole, eRender, EDataFlow, IAudioClient, IMMDevice,
    IMMEndpoint, DEVICE_STATE, DEVICE_STATEMASK_ALL, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
    DEVICE_STATE_UNPLUGGED, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL, STGM_READ};

use crate::com::{enumerator, prop_string, take_pwstr, ComGuard};

/// Parses a WAVEFORMATEX(-TENSIBLE) returned by GetMixFormat.
///
/// # Safety
/// `p` must point to a valid WAVEFORMATEX; if its tag is WAVE_FORMAT_EXTENSIBLE
/// and `cbSize >= 22`, it must be a full WAVEFORMATEXTENSIBLE.
pub unsafe fn parse_format(p: *const WAVEFORMATEX) -> DeviceFormat {
    // SAFETY: caller guarantees validity; the struct is packed so read unaligned.
    let wf = unsafe { std::ptr::read_unaligned(p) };
    let tag = wf.wFormatTag as u32;
    let bits = wf.wBitsPerSample;
    let pcm_by_bits = |valid: u16| match (bits, valid) {
        (16, _) => SampleFormat::I16,
        (24, _) => SampleFormat::I24,
        (32, _) => SampleFormat::I32,
        _ => SampleFormat::Other,
    };
    let format = if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
        SampleFormat::F32
    } else if tag == WAVE_FORMAT_PCM {
        pcm_by_bits(bits)
    } else if tag == WAVE_FORMAT_EXTENSIBLE && wf.cbSize >= 22 {
        // SAFETY: tag + cbSize say this is a WAVEFORMATEXTENSIBLE.
        let ext = unsafe { std::ptr::read_unaligned(p as *const WAVEFORMATEXTENSIBLE) };
        let sub = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
            SampleFormat::F32
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
            // SAFETY: union of three u16 views; any is valid to read.
            pcm_by_bits(unsafe { ext.Samples.wValidBitsPerSample })
        } else {
            SampleFormat::Other
        }
    } else {
        SampleFormat::Other
    };
    DeviceFormat {
        sample_rate: wf.nSamplesPerSec,
        channels: wf.nChannels,
        format,
        bits,
    }
}

fn mix_format(dev: &IMMDevice) -> Option<DeviceFormat> {
    // SAFETY: valid device; the mix format pointer is CoTaskMem-owned and freed here.
    unsafe {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
        let p = client.GetMixFormat().ok()?;
        if p.is_null() {
            return None;
        }
        let f = parse_format(p);
        CoTaskMemFree(Some(p as *const _));
        Some(f)
    }
}

fn default_id(
    en: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
    flow: EDataFlow,
    role: windows::Win32::Media::Audio::ERole,
) -> Option<String> {
    // SAFETY: valid enumerator; GetId returns an owned CoTaskMem string.
    unsafe {
        en.GetDefaultAudioEndpoint(flow, role)
            .ok()
            .and_then(|d| d.GetId().ok())
            .map(|p| take_pwstr(p))
    }
}

/// Lists every audio endpoint (all states). `cache` keeps mix formats per
/// endpoint ID so periodic refreshes do not re-activate every device.
pub fn list_endpoints(
    cache: &mut HashMap<String, Option<DeviceFormat>>,
) -> windows::core::Result<Vec<EndpointInfo>> {
    let _com = ComGuard::new();
    let en = enumerator()?;
    let defaults = [
        default_id(&en, eRender, eConsole),
        default_id(&en, eCapture, eConsole),
    ];
    let comms = [
        default_id(&en, eRender, eCommunications),
        default_id(&en, eCapture, eCommunications),
    ];
    let mut out = Vec::new();
    // SAFETY: standard enumeration over a valid collection.
    unsafe {
        let coll = en.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        for i in 0..coll.GetCount()? {
            let Ok(dev) = coll.Item(i) else { continue };
            let Ok(id) = dev.GetId().map(|p| take_pwstr(p)) else {
                continue;
            };
            let state = match dev.GetState() {
                Ok(s) if s == DEVICE_STATE_ACTIVE => EndpointState::Active,
                Ok(s) if s == DEVICE_STATE_DISABLED => EndpointState::Disabled,
                Ok(s) if s == DEVICE_STATE_UNPLUGGED => EndpointState::Unplugged,
                _ => EndpointState::NotPresent,
            };
            let flow = dev.cast::<IMMEndpoint>().and_then(|e| e.GetDataFlow());
            let direction = match flow {
                Ok(f) if f == eRender => Direction::Render,
                Ok(f) if f == eCapture => Direction::Capture,
                _ => continue,
            };
            let (name, description, interface_name) = match dev.OpenPropertyStore(STGM_READ) {
                Ok(store) => (
                    prop_string(&store, &PKEY_Device_FriendlyName),
                    prop_string(&store, &PKEY_Device_DeviceDesc),
                    prop_string(&store, &PKEY_DeviceInterface_FriendlyName),
                ),
                Err(_) => (id.clone(), String::new(), String::new()),
            };
            let mix = if state == EndpointState::Active {
                match cache.get(&id) {
                    Some(Some(f)) => Some(*f),
                    _ => {
                        let f = mix_format(&dev);
                        cache.insert(id.clone(), f);
                        f
                    }
                }
            } else {
                cache.remove(&id);
                None
            };
            let (kind, vendor) = classify(&interface_name, &name);
            let slot = if direction == Direction::Render { 0 } else { 1 };
            out.push(EndpointInfo {
                is_default: defaults[slot].as_deref() == Some(id.as_str()),
                is_default_communications: comms[slot].as_deref() == Some(id.as_str()),
                id,
                name,
                description,
                interface_name,
                direction,
                state,
                kind,
                vendor,
                mix_format: mix,
            });
        }
    }
    out.sort_by(|a, b| {
        (a.direction == Direction::Capture, &a.name)
            .cmp(&(b.direction == Direction::Capture, &b.name))
    });
    Ok(out)
}
