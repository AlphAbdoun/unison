//! Per-thread COM initialisation and MMCSS registration.

use super::WinResultExt;
use crate::backend::{ThreadRole, ThreadScope};
use crate::error::BackendResult;
use windows::core::w;
use windows::Win32::Foundation::{HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};

/// Keeps COM initialised, and for audio threads the MMCSS "Pro Audio" class, until dropped.
#[derive(Debug)]
pub(crate) struct ComScope {
    initialized: bool,
    mmcss: Option<HANDLE>,
}

impl ComScope {
    pub(crate) fn enter(role: ThreadRole) -> BackendResult<Self> {
        // SAFETY: plain COM initialisation for the calling thread, balanced in `drop`.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let initialized = if hr == RPC_E_CHANGED_MODE {
            // The thread already lives in a single-threaded apartment (a UI thread). Core Audio
            // works there too, and that apartment is not ours to uninitialise.
            false
        } else {
            hr.ok().backend()?;
            true
        };

        let mmcss = if role == ThreadRole::Audio {
            let mut task_index = 0_u32;
            // SAFETY: the task name is a static wide string and the index outlives the call.
            unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) }.ok()
        } else {
            None
        };

        Ok(Self { initialized, mmcss })
    }
}

impl ThreadScope for ComScope {}

impl Drop for ComScope {
    fn drop(&mut self) {
        if let Some(handle) = self.mmcss.take() {
            // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx in `enter` on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}
