use super::routes;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io,
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use voiceduck_core::{AudioBackend, Id, Levels, Profile, Session};
use windows::{
    Win32::{
        Foundation::S_FALSE,
        Media::Audio::{
            AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2,
            IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
            MMDeviceEnumerator, eRender,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::{GUID, Interface, Owned, PWSTR, Result},
};

const CONTEXT: GUID = GUID::from_u128(0x877b92b9_361f_4645_ac1c_18a3ee1b1783);

pub struct Apartment(PhantomData<*mut ()>);
impl Apartment {
    pub fn enter() -> io::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(io::Error::other)?;
        Ok(Self(PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn executable(pid: u32) -> Option<String> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    let name = path[..len as usize]
        .rsplit(|&c| c == 92 || c == 47)
        .next()?;
    String::from_utf16(name).ok().filter(|s| !s.is_empty())
}

/// Consume a COM-allocated ID without putting paths in the journal.
unsafe fn fingerprint<const N: usize>(raw: PWSTR) -> Option<[u8; N]> {
    if raw.is_null() {
        return None;
    }
    let id = unsafe { raw.as_wide() };
    let mut hash = Sha256::new();
    for c in id {
        hash.update(c.to_le_bytes());
    }
    let nonempty = !id.is_empty();
    unsafe { CoTaskMemFree(Some(raw.as_ptr().cast())) };
    nonempty.then(|| hash.finalize()[..N].try_into().unwrap())
}

struct Live {
    app: String,
    profile: Profile,
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
}
impl Live {
    fn read(&self) -> Result<Levels> {
        unsafe {
            Ok(Levels {
                volume: self.volume.GetMasterVolume()?,
                muted: self.volume.GetMute()?.as_bool(),
            })
        }
    }

    fn write(&self, mut expected: Levels, target: Levels) -> io::Result<bool> {
        let before = expected;
        // Set attenuation before unmuting, or mute before resetting the scalar.
        // A second read also guards against edits between the two COM calls.
        for mute in [target.muted, !target.muted] {
            let needed = if mute {
                expected.muted != target.muted
            } else {
                expected.volume != target.volume
            };
            if !needed {
                continue;
            }
            if self.read().map_err(io::Error::other)? != expected {
                if expected == before {
                    return Ok(false);
                }
                return Err(io::Error::other("mixer changed during a partial write"));
            }
            if mute {
                unsafe {
                    self.volume
                        .SetMute(target.muted, &CONTEXT)
                        .map_err(io::Error::other)?;
                }
                expected.muted = target.muted;
            } else {
                unsafe {
                    self.volume
                        .SetMasterVolume(target.volume, &CONTEXT)
                        .map_err(io::Error::other)?;
                }
                expected.volume = target.volume;
            }
        }
        Ok(true)
    }
}

pub struct Wasapi {
    pub devices: IMMDeviceEnumerator,
    pub refresh: Arc<AtomicBool>,
    last_scan: Option<Instant>,
    live: HashMap<Id, Live>,
    expired: HashSet<Id>,
}

impl Wasapi {
    pub fn new() -> io::Result<Self> {
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(io::Error::other)?;
        Ok(Self {
            devices,
            refresh: Arc::default(),
            last_scan: None,
            live: HashMap::new(),
            expired: HashSet::new(),
        })
    }
    fn add(
        &mut self,
        control: IAudioSessionControl2,
        endpoint: u64,
        profile: Profile,
    ) -> Result<()> {
        unsafe {
            if control.IsSystemSoundsSession() != S_FALSE {
                return Ok(());
            }
            let Some(raw) = fingerprint(control.GetSessionInstanceIdentifier()?) else {
                return Ok(());
            };
            let id = Id {
                endpoint,
                instance: u128::from_le_bytes(raw),
            };
            if control.GetState()? == AudioSessionStateExpired {
                self.expired.insert(id);
                return Ok(());
            }
            let Some(app) = executable(control.GetProcessId()?) else {
                return Ok(());
            };
            let volume = control.cast()?;
            self.live.insert(
                id,
                Live {
                    app,
                    profile,
                    control,
                    volume,
                },
            );
        }
        Ok(())
    }

    fn scan_endpoint(&mut self, device: IMMDevice) -> Result<()> {
        let Some(raw) = (unsafe { fingerprint(device.GetId()?) }) else {
            return Ok(());
        };
        let endpoint = u64::from_le_bytes(raw);
        let profile = routes::profile(&device);
        unsafe {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let entries = manager.GetSessionEnumerator()?;
            for n in 0..entries.GetCount()? {
                if let Ok(control) = entries.GetSession(n).and_then(|s| s.cast()) {
                    let _ = self.add(control, endpoint, profile);
                }
            }
        }
        Ok(())
    }

    fn scan(&mut self) -> Result<()> {
        let devices = unsafe {
            self.devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?
        };
        let count = unsafe { devices.GetCount()? };
        self.live.clear();
        for n in 0..count {
            if let Ok(device) = unsafe { devices.Item(n) } {
                // An unplugged endpoint must not hide the remaining outputs.
                let _ = self.scan_endpoint(device);
            }
        }
        self.last_scan = Some(Instant::now());
        Ok(())
    }
}

impl AudioBackend for Wasapi {
    fn sessions(&mut self) -> io::Result<Vec<Session>> {
        self.expired.clear();
        self.live.retain(|id, s| {
            if unsafe { s.control.GetState() }.is_ok_and(|state| state == AudioSessionStateExpired)
            {
                self.expired.insert(*id);
                return false;
            }
            true
        });
        if self.refresh.swap(false, Ordering::AcqRel)
            || self
                .last_scan
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(200))
        {
            self.scan().map_err(io::Error::other)?;
        }
        Ok(self
            .live
            .iter()
            .filter_map(|(&id, s)| {
                Some(Session {
                    id,
                    app: s.app.clone(),
                    profile: s.profile,
                    levels: s.read().ok()?,
                })
            })
            .collect())
    }
    fn compare_write(&mut self, id: Id, expected: Levels, target: Levels) -> io::Result<bool> {
        self.live
            .get(&id)
            .ok_or_else(|| io::Error::other("session unavailable"))?
            .write(expected, target)
    }
    fn expired(&self, id: Id) -> bool {
        self.expired.contains(&id)
    }
}
