//! Device change notifications through `IMMNotificationClient`.

use super::WinResultExt;
use crate::backend::{DeviceEvent, DeviceWatch};
use crate::error::BackendResult;
use windows::core::{implement, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, DEVICE_STATE,
};

type Notify = Box<dyn Fn(DeviceEvent) + Send + Sync>;

#[implement(IMMNotificationClient)]
struct Notifier {
    notify: Notify,
}

impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        (self.notify)(DeviceEvent::Changed);
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.notify)(DeviceEvent::Changed);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.notify)(DeviceEvent::Changed);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            (self.notify)(DeviceEvent::DefaultOutputChanged);
        } else {
            (self.notify)(DeviceEvent::Changed);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Registration of a notification client, undone on drop.
pub(super) struct Watch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

// SAFETY: the enumerator is created in the multithreaded apartment and MMDevice objects are
// free-threaded, so the registration may be released from another thread.
unsafe impl Send for Watch {}

impl Watch {
    pub(super) fn register(notify: Notify) -> BackendResult<Self> {
        let enumerator = super::devices::enumerator()?;
        let client: IMMNotificationClient = Notifier { notify }.into();
        // SAFETY: the client stays alive as long as the registration, both owned by `Watch`.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.backend()?;
        Ok(Self { enumerator, client })
    }
}

impl DeviceWatch for Watch {}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: unregisters the exact client registered in `register`.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}
