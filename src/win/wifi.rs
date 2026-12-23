//! Mode « flux multimédia » du Wi-Fi : la carte cesse de s'endormir et de chercher d'autres réseaux pendant une séance,
//! ce qui évite des à-coups réguliers. Windows remet les réglages d'origine dès que la poignée est fermée.
use windows::core::{s, w, GUID};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::{wlan_intf_opcode_background_scan_enabled, wlan_intf_opcode_media_streaming_mode, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Void = *const core::ffi::c_void;
type Open = unsafe extern "system" fn(u32, Void, *mut u32, *mut HANDLE) -> u32;
type List = unsafe extern "system" fn(HANDLE, Void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
type Set = unsafe extern "system" fn(HANDLE, *const GUID, WLAN_INTF_OPCODE, u32, Void, Void) -> u32;
type Close = unsafe extern "system" fn(HANDLE, Void) -> u32;
type Free = unsafe extern "system" fn(Void);

/// Actif tant qu'on le garde.
pub struct Smooth {
    handle: HANDLE,
    close: Close,
}

impl Smooth {
    /// `None` sur un PC sans Wi-Fi. Chargé à la demande : tous les Windows n'ont pas cette bibliothèque.
    pub fn start() -> Option<Smooth> {
        unsafe {
            let lib = LoadLibraryExW(w!("wlanapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let open: Open = std::mem::transmute(GetProcAddress(lib, s!("WlanOpenHandle"))?);
            let list: List = std::mem::transmute(GetProcAddress(lib, s!("WlanEnumInterfaces"))?);
            let set: Set = std::mem::transmute(GetProcAddress(lib, s!("WlanSetInterface"))?);
            let close: Close = std::mem::transmute(GetProcAddress(lib, s!("WlanCloseHandle"))?);
            let free: Free = std::mem::transmute(GetProcAddress(lib, s!("WlanFreeMemory"))?);
            let (mut version, mut handle) = (0, HANDLE::default());
            if open(2, std::ptr::null(), &mut version, &mut handle) != 0 {
                return None;
            }
            let me = Smooth { handle, close };
            let mut all = std::ptr::null_mut();
            if list(handle, std::ptr::null(), &mut all) != 0 || all.is_null() {
                return None;
            }
            let cards = std::slice::from_raw_parts((*all).InterfaceInfo.as_ptr(), (*all).dwNumberOfItems as usize);
            let mut count = 0;
            for c in cards {
                let put = |what, on: i32| set(handle, &c.InterfaceGuid, what, 4, &on as *const i32 as Void, std::ptr::null()) == 0;
                count += put(wlan_intf_opcode_media_streaming_mode, 1) as u32;
                put(wlan_intf_opcode_background_scan_enabled, 0);
            }
            free(all as Void);
            crate::journal!("Wi-Fi en mode flux multimédia : {count} carte(s) sur {}", cards.len());
            (count > 0).then_some(me)
        }
    }
}

impl Drop for Smooth {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle, std::ptr::null());
        }
    }
}
