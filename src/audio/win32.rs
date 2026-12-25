//! Windows audio endpoints: MMDevice API for listing, `IPolicyConfig` for
//! changing the default device.

use super::{AudioController, AudioDeviceInfo, AudioFlow};
use anyhow::{Context, Result};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    STGM_READ,
};
use windows::core::{GUID, PCWSTR, PWSTR};

/// `PolicyConfigClient` coclass.
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[allow(non_snake_case)]
mod policy {
    use windows::Win32::Media::Audio::ERole;
    use windows::core::{HRESULT, PCWSTR};

    /// Undocumented `IPolicyConfig` (Windows 7 – current; same IID on
    /// Windows 10 RS1+ and 11). Only `SetDefaultEndpoint` is called; the slot
    /// order is taken from EarTrumpet's `IPolicyConfigWin7`. The unused methods
    /// only reserve their vtable slots.
    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn Unused1(&self) -> HRESULT;
        fn Unused2(&self) -> HRESULT;
        fn Unused3(&self) -> HRESULT;
        fn Unused4(&self) -> HRESULT;
        fn Unused5(&self) -> HRESULT;
        fn Unused6(&self) -> HRESULT;
        fn Unused7(&self) -> HRESULT;
        fn Unused8(&self) -> HRESULT;
        fn GetPropertyValue(
            &self,
            id: PCWSTR,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            id: PCWSTR,
            key: *const core::ffi::c_void,
            value: *mut core::ffi::c_void,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }

    /// # Safety
    /// `id` must be a valid NUL-terminated endpoint id.
    pub unsafe fn set_default_endpoint(p: &IPolicyConfig, id: PCWSTR, role: ERole) -> HRESULT {
        unsafe { p.SetDefaultEndpoint(id, role) }
    }
}
use policy::IPolicyConfig;

/// Initialise COM on this thread (STA, matching winit's UI thread). Already
/// initialised, in either mode, is fine.
pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn data_flow(flow: AudioFlow) -> EDataFlow {
    match flow {
        AudioFlow::Output => eRender,
        AudioFlow::Input => eCapture,
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    com_init();
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .context("creating MMDeviceEnumerator")
}

fn device_id(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p: PWSTR = d.GetId()?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s?)
    }
}

fn friendly_name(d: &IMMDevice) -> String {
    unsafe {
        d.OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
}

/// Active endpoints of `flow`, with the current default marked.
pub fn list(flow: AudioFlow) -> Result<Vec<AudioDeviceInfo>> {
    let e = enumerator()?;
    let default = default_id(&e, flow);
    let mut out = Vec::new();
    unsafe {
        let coll = e.EnumAudioEndpoints(data_flow(flow), DEVICE_STATE_ACTIVE)?;
        for i in 0..coll.GetCount()? {
            let d = coll.Item(i)?;
            let id = device_id(&d)?;
            out.push(AudioDeviceInfo {
                is_default: default.as_deref() == Some(id.as_str()),
                name: friendly_name(&d),
                id,
                flow,
            });
        }
    }
    Ok(out)
}

fn default_id(e: &IMMDeviceEnumerator, flow: AudioFlow) -> Option<String> {
    role_default(e, flow, eConsole)
}

fn role_default(e: &IMMDeviceEnumerator, flow: AudioFlow, role: ERole) -> Option<String> {
    unsafe { e.GetDefaultAudioEndpoint(data_flow(flow), role) }
        .ok()
        .and_then(|d| device_id(&d).ok())
}

/// Default endpoint ids of `flow` for (console, multimedia, communications).
pub fn role_defaults(flow: AudioFlow) -> Result<[Option<String>; 3]> {
    let e = enumerator()?;
    Ok([eConsole, eMultimedia, eCommunications].map(|r| role_default(&e, flow, r)))
}

/// Current default endpoint id of `flow` (console role).
pub fn current_default(flow: AudioFlow) -> Result<Option<String>> {
    Ok(default_id(&enumerator()?, flow))
}

/// Make `id` the default device of its flow for all roles.
pub fn set_default(id: &str) -> Result<()> {
    set_roles([Some(id); 3])
}

fn set_roles(ids: [Option<&str>; 3]) -> Result<()> {
    com_init();
    let policy: IPolicyConfig =
        unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
            .context("creating PolicyConfigClient")?;
    let mut errors = Vec::new();
    for (role, id) in [eConsole, eMultimedia, eCommunications]
        .into_iter()
        .zip(ids)
    {
        let Some(id) = id else { continue };
        let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
        if let Err(e) =
            unsafe { policy::set_default_endpoint(&policy, PCWSTR(wide.as_ptr()), role) }.ok()
        {
            errors.push(format!(
                "setting default audio device (role {}): {e}",
                role.0
            ));
        }
    }
    anyhow::ensure!(errors.is_empty(), "{}", errors.join("; "));
    Ok(())
}

/// The real Windows backend.
#[derive(Default, Clone, Copy)]
pub struct Win32Audio;

impl AudioController for Win32Audio {
    fn defaults(&mut self, flow: AudioFlow) -> Result<[Option<String>; 3]> {
        role_defaults(flow)
    }

    fn restore_defaults(&mut self, _: AudioFlow, ids: &[Option<String>; 3]) -> Result<()> {
        set_roles(ids.each_ref().map(|id| id.as_deref()))
    }
    fn list(&mut self, flow: AudioFlow) -> Result<Vec<AudioDeviceInfo>> {
        list(flow)
    }

    fn set_default(&mut self, _flow: AudioFlow, id: &str) -> Result<()> {
        set_default(id)
    }
}
