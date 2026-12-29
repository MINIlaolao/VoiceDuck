use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use voiceduck_core::{DeviceObserver, Profile};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IAudioClient, IMMDevice, IMMDeviceEnumerator,
            IMMNotificationClient, IMMNotificationClient_Impl, eAll, eRender,
        },
        System::Com::{
            CLSCTX_ALL, CoTaskMemFree, STGM_READ,
            StructuredStorage::{PropVariantClear, PropVariantToString},
        },
    },
    core::{GUID, PCWSTR, Result, implement},
};

// A callback only invalidates the snapshot. Never enumerate or release devices
// on a thread owned by the audio service.
#[implement(IMMNotificationClient)]
struct Changes(Arc<AtomicBool>);
impl Changes_Impl {
    fn mark(&self) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
}
impl IMMNotificationClient_Impl for Changes_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.mark()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.mark()
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.mark()
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender || flow == eAll {
            self.mark()?;
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        self.mark()
    }
}

pub struct Routes {
    devices: IMMDeviceEnumerator,
    listener: IMMNotificationClient,
    changed: Arc<AtomicBool>,
    pub refresh: Arc<AtomicBool>,
}
impl Routes {
    pub fn attach(devices: &IMMDeviceEnumerator) -> io::Result<Self> {
        let changed = Arc::new(AtomicBool::new(false));
        let listener: IMMNotificationClient = Changes(changed.clone()).into();
        unsafe { devices.RegisterEndpointNotificationCallback(&listener) }
            .map_err(io::Error::other)?;
        Ok(Self {
            devices: devices.clone(),
            listener,
            changed,
            refresh: Arc::new(AtomicBool::new(true)),
        })
    }
}
impl DeviceObserver for Routes {
    fn changed(&mut self) -> bool {
        let changed = self.changed.swap(false, Ordering::AcqRel);
        if changed {
            self.refresh.store(true, Ordering::Release);
        }
        changed
    }
}
impl Drop for Routes {
    fn drop(&mut self) {
        let _ = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.listener)
        };
    }
}

fn property(device: &IMMDevice, key: PROPERTYKEY) -> Result<String> {
    let mut buf = [0u16; 1024];
    unsafe {
        let mut value = device.OpenPropertyStore(STGM_READ)?.GetValue(&key)?;
        let conversion = PropVariantToString(&value, &mut buf);
        PropVariantClear(&mut value)?;
        conversion?;
    }
    let end = buf.iter().position(|&v| v == 0).unwrap_or(buf.len());
    Ok(String::from_utf16_lossy(&buf[..end]))
}

fn classify(path: &str, channels: Option<u16>) -> Profile {
    let path = path.to_ascii_uppercase();
    if !path.contains("BTH") && !path.contains("BLUETOOTH") {
        return Profile::Other;
    }
    if path.contains("BTHHF") || path.contains("0000111E-") || path.contains("0000111F-") {
        return Profile::HandsFree;
    }
    if channels == Some(1) {
        return Profile::HandsFree;
    }
    if path.contains("0000110B-") || path.contains("BTHA2DP") || channels.is_some_and(|c| c >= 2) {
        return Profile::Stereo;
    }
    Profile::Bluetooth
}

pub fn profile(device: &IMMDevice) -> Profile {
    // Probe service and PnP identifiers, never a friendly name or model.
    let mut ids = String::new();
    for (property_set, pid) in [
        (0xb3f8fa53_0004_438e_9003_51a46e139bfc, 39), // driver service path, when exposed
        (0x4340a6c5_93fa_4706_972c_7b648008a5a7, 8),  // device parent
        (0xa45c254e_df1c_4efd_8020_67d146a850e0, 24), // bus enumerator
        (0x78c34fc8_104a_4aca_9ea4_524d52996e57, 256), // device instance
    ] {
        if let Ok(value) = property(
            device,
            PROPERTYKEY {
                fmtid: GUID::from_u128(property_set),
                pid,
            },
        ) {
            ids.push_str(&value);
            ids.push(' ');
        }
    }
    let profile = classify(&ids, None);
    if profile == Profile::Other {
        return profile;
    }
    // Query the render mix format only. No stream is initialized or started.
    let channels = unsafe {
        device
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .and_then(|c| c.GetMixFormat())
            .ok()
            .filter(|p| !p.is_null())
            .map(|format| {
                let channels = (*format).nChannels;
                CoTaskMemFree(Some(format.cast()));
                channels
            })
    };
    classify(&ids, channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_and_channel_hints() {
        assert_eq!(classify(r"BTHENUM\{0000110b-0000}", None), Profile::Stereo);
        assert_eq!(classify(r"BTHHFENUM\endpoint", Some(2)), Profile::HandsFree);
        assert_eq!(classify("Bluetooth", Some(1)), Profile::HandsFree);
        assert_eq!(classify("BTHENUM", Some(2)), Profile::Stereo);
        assert_eq!(classify("BTHENUM", None), Profile::Bluetooth);
        assert_eq!(classify("USB", Some(1)), Profile::Other);
    }
}
