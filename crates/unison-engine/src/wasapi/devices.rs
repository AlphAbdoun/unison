//! Endpoint enumeration and classification.

use super::WinResultExt;
use crate::error::{BackendError, BackendResult};
use crate::model::{DeviceId, DeviceInfo, DeviceState, Flow, FormFactor, StreamFormat, Transport};
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eAll, eCapture, eRender, EDataFlow, ERole, IAudioClient, IConnector, IDeviceTopology,
    IMMDevice, IMMDeviceEnumerator, IMMEndpoint, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor,
    DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

pub(super) fn enumerator() -> BackendResult<IMMDeviceEnumerator> {
    // SAFETY: standard COM activation on an initialised thread.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.backend()
}

pub(super) fn open(id: &DeviceId) -> BackendResult<IMMDevice> {
    let enumerator = enumerator()?;
    // SAFETY: the HSTRING outlives the call.
    unsafe { enumerator.GetDevice(&HSTRING::from(id.as_str())) }.backend()
}

pub(super) fn default_endpoint(flow: EDataFlow, role: ERole) -> BackendResult<Option<DeviceId>> {
    let enumerator = enumerator()?;
    // SAFETY: COM call on an initialised thread.
    match unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) } {
        Ok(device) => Ok(Some(device_id(&device)?)),
        Err(e) if e.code() == super::E_NOTFOUND => Ok(None),
        Err(e) => Err(super::map_error(&e)),
    }
}

pub(super) fn list() -> BackendResult<Vec<DeviceInfo>> {
    let enumerator = enumerator()?;
    let default_render = default_endpoint(eRender, windows::Win32::Media::Audio::eConsole)?;
    let default_capture = default_endpoint(eCapture, windows::Win32::Media::Audio::eConsole)?;
    let mask =
        DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0);
    // SAFETY: COM calls on an initialised thread; the collection is reference counted.
    let collection = unsafe { enumerator.EnumAudioEndpoints(eAll, mask) }.backend()?;
    let count = unsafe { collection.GetCount() }.backend()?;

    let mut devices = Vec::with_capacity(count as usize);
    for index in 0..count {
        // SAFETY: index is within the collection bounds.
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        if let Ok(info) = describe(&device, default_render.as_ref(), default_capture.as_ref()) {
            devices.push(info);
        }
    }
    devices.sort_by(|a, b| a.flow.cmp(&b.flow).then_with(|| a.label().cmp(&b.label())));
    Ok(devices)
}

fn describe(
    device: &IMMDevice,
    default_render: Option<&DeviceId>,
    default_capture: Option<&DeviceId>,
) -> BackendResult<DeviceInfo> {
    let id = device_id(device)?;
    // SAFETY: COM calls on an initialised thread.
    let state = unsafe { device.GetState() }.backend()?;
    let endpoint: IMMEndpoint = device.cast().backend()?;
    let flow = if unsafe { endpoint.GetDataFlow() }.backend()? == eCapture {
        Flow::Capture
    } else {
        Flow::Render
    };

    let store = unsafe { device.OpenPropertyStore(STGM_READ) }.backend()?;
    let name = read_string(&store, &PKEY_Device_DeviceDesc)
        .or_else(|| read_string(&store, &PKEY_Device_FriendlyName))
        .unwrap_or_else(|| "Audio device".into());
    let adapter = read_string(&store, &PKEY_DeviceInterface_FriendlyName).unwrap_or_default();
    let form_factor = read_u32(&store, &PKEY_AudioEndpoint_FormFactor).map_or(
        if flow == Flow::Capture {
            FormFactor::Microphone
        } else {
            FormFactor::Other
        },
        form_factor,
    );

    let bus = connected_bus(device).unwrap_or_default();
    let (transport, hands_free) = classify(&bus, form_factor, &name, &adapter);

    let format = if state == DEVICE_STATE_ACTIVE {
        mix_format(device).ok()
    } else {
        None
    };

    let is_default = match flow {
        Flow::Render => default_render == Some(&id),
        Flow::Capture => default_capture == Some(&id),
    };

    Ok(DeviceInfo {
        id,
        name,
        adapter,
        flow,
        transport,
        form_factor,
        state: map_state(state),
        is_default,
        is_hands_free: hands_free,
        format,
    })
}

pub(super) fn device_id(device: &IMMDevice) -> BackendResult<DeviceId> {
    // SAFETY: GetId returns a CoTaskMem string that is freed right after copying.
    unsafe {
        let raw: PWSTR = device.GetId().backend()?;
        let id = raw
            .to_string()
            .map_err(|e| BackendError::other(e.to_string()));
        CoTaskMemFree(Some(raw.0 as *const _));
        id.map(DeviceId)
    }
}

fn mix_format(device: &IMMDevice) -> BackendResult<StreamFormat> {
    // SAFETY: the mix format pointer is valid until freed with CoTaskMemFree.
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).backend()?;
        let format = client.GetMixFormat().backend()?;
        let result = StreamFormat {
            sample_rate: (*format).nSamplesPerSec,
            channels: (*format).nChannels,
        };
        CoTaskMemFree(Some(format as *const _));
        Ok(result)
    }
}

/// Device interface path of the hardware filter behind the endpoint, such as
/// `\\?\BTHENUM#{...}` or `\\?\USB#VID_...`. Its first segment names the bus enumerator.
fn connected_bus(device: &IMMDevice) -> BackendResult<String> {
    // SAFETY: COM calls on an initialised thread; the returned string is freed after copying.
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).backend()?;
        let connector: IConnector = topology.GetConnector(0).backend()?;
        let raw = connector.GetDeviceIdConnectedTo().backend()?;
        let path = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(path)
    }
}

/// Classifies an endpoint from the enumerator in its hardware path, its form factor and, as a
/// last resort, its names.
pub(crate) fn classify(
    bus: &str,
    form_factor: FormFactor,
    name: &str,
    adapter: &str,
) -> (Transport, bool) {
    let upper = bus.trim_start_matches(r"\\?\").to_ascii_uppercase();
    let words = format!("{name} {adapter}").to_ascii_lowercase();
    let hands_free = upper.starts_with("BTHHFENUM") || words.contains("hands-free");

    let transport = if upper.starts_with("BTHHFENUM") || upper.starts_with("BTHENUM") {
        Transport::Bluetooth
    } else if upper.starts_with("BTHLE") {
        Transport::BluetoothLe
    } else if upper.starts_with("USB") {
        Transport::Usb
    } else if upper.starts_with("ROOT") || upper.starts_with("SWD") {
        Transport::Virtual
    } else if form_factor == FormFactor::Display {
        Transport::Hdmi
    } else if upper.starts_with("HDAUDIO")
        || upper.starts_with("INTELAUDIO")
        || upper.starts_with("ACPI")
        || upper.starts_with("PCI")
    {
        Transport::Wired
    } else if words.contains("bluetooth") || hands_free {
        Transport::Bluetooth
    } else if words.contains("usb") {
        Transport::Usb
    } else if words.contains("virtual") || words.contains("cable") {
        Transport::Virtual
    } else {
        Transport::Unknown
    };
    (transport, hands_free)
}

fn form_factor(value: u32) -> FormFactor {
    match value {
        1 => FormFactor::Speakers,
        2 => FormFactor::LineOut,
        3 => FormFactor::Headphones,
        4 => FormFactor::Microphone,
        5 | 6 => FormFactor::Headset,
        7 | 8 => FormFactor::Digital,
        9 => FormFactor::Display,
        _ => FormFactor::Other,
    }
}

fn map_state(state: DEVICE_STATE) -> DeviceState {
    if state == DEVICE_STATE_ACTIVE {
        DeviceState::Active
    } else if state == DEVICE_STATE_DISABLED {
        DeviceState::Disabled
    } else if state == DEVICE_STATE_UNPLUGGED {
        DeviceState::Unplugged
    } else {
        DeviceState::NotPresent
    }
}

fn read_string(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: the PROPVARIANT is owned and released by its Drop; the converted string is
    // CoTaskMem and freed after copying.
    unsafe {
        let value = store.GetValue(key).ok()?;
        let raw = PropVariantToStringAlloc(&value).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        text.filter(|t| !t.is_empty())
    }
}

fn read_u32(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<u32> {
    // SAFETY: as in `read_string`.
    unsafe {
        let value = store.GetValue(key).ok()?;
        u32::try_from(&value).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_buses() {
        let a2dp = r"\\?\BTHENUM#{0000110b-0000-1000-8000-00805f9b34fb}_VID&0001004c";
        assert_eq!(
            classify(a2dp, FormFactor::Headphones, "Headphones", "WH-1000XM4"),
            (Transport::Bluetooth, false)
        );
        let hfp = r"\\?\BTHHFENUM#BthHFPAudio#8&2a3b";
        assert_eq!(
            classify(hfp, FormFactor::Headset, "Headset", "WH-1000XM4 Hands-Free"),
            (Transport::Bluetooth, true)
        );
        let usb = r"\\?\USB#VID_0B0E&PID_245D&MI_00#7&1b2c";
        assert_eq!(
            classify(usb, FormFactor::Headset, "Headset Earphone", "Jabra").0,
            Transport::Usb
        );
        let jack = r"\\?\HDAUDIO#FUNC_01&VEN_10EC&DEV_0257";
        assert_eq!(
            classify(
                jack,
                FormFactor::Headphones,
                "Headphones",
                "Realtek(R) Audio"
            )
            .0,
            Transport::Wired
        );
        assert_eq!(
            classify(jack, FormFactor::Display, "LG HDR 4K", "NVIDIA").0,
            Transport::Hdmi
        );
        let cable = r"\\?\ROOT#MEDIA#0000";
        assert_eq!(
            classify(cable, FormFactor::Speakers, "CABLE Input", "VB-Audio").0,
            Transport::Virtual
        );
        assert_eq!(
            classify(
                "",
                FormFactor::Headphones,
                "Headphones",
                "Bluetooth headset"
            )
            .0,
            Transport::Bluetooth
        );
    }
}
