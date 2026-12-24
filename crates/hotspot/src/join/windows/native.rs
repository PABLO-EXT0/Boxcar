//! The Native Wifi and IP Helper calls.

use std::{
    ffi::c_void,
    net::Ipv4Addr,
    ptr, slice,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use windows::{
    core::{GUID, PCWSTR},
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, HANDLE},
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
                GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
            WiFi::*,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKET_ADDRESS},
    },
};

use super::{Interface, Link, Wlan};
use crate::Error;

/// How long Windows may take to connect.
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Real {
    session: Option<Session>,
}

/// What a notification said about one interface.
enum Note {
    Completed {
        id: u128,
        ssid: Vec<u8>,
        temporary: bool,
        reason: u32,
    },
    Started(u128),
    Disconnected(u128),
}

/// An open handle. While `notes` is set, it is listening.
struct Session {
    handle: HANDLE,
    notes: Option<Receiver<Note>>,
    /// What the callback writes to; freed after it is unregistered.
    sender: *mut Sender<Note>,
    id: u128,
    ended: bool,
}

// The handle may be used from any thread, and `sender` is only touched by the
// callback, through a shared reference, until the drop that unregisters it.
unsafe impl Send for Session {}

impl Session {
    fn open() -> Result<Self, Error> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: both pointers are to locals that outlive the call.
        let code = unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) };
        if code != 0 {
            return Err(failure(code, Error::NoWifi));
        }
        Ok(Self {
            handle,
            notes: None,
            sender: ptr::null_mut(),
            id: 0,
            ended: false,
        })
    }

    fn listen(&mut self) -> Result<(), Error> {
        let (sender, notes) = mpsc::channel();
        self.sender = Box::into_raw(Box::new(sender));
        // Only the ACM source: the others need location permission.
        // SAFETY: `sender` stays valid until `drop` has unregistered.
        let code = unsafe {
            WlanRegisterNotification(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                false,
                Some(notified),
                Some(self.sender.cast_const().cast()),
                None,
                None,
            )
        };
        if code != 0 {
            return Err(failure(code, Error::JoinFailed));
        }
        self.notes = Some(notes);
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: unregistering returns only once no callback is running, so
        // the sender can then be freed.
        unsafe {
            if self.notes.is_some() {
                WlanRegisterNotification(
                    self.handle,
                    WLAN_NOTIFICATION_SOURCE_NONE,
                    false,
                    None,
                    None,
                    None,
                    None,
                );
            }
            WlanCloseHandle(self.handle, None);
            if !self.sender.is_null() {
                drop(Box::from_raw(self.sender));
            }
        }
    }
}

/// Called by Windows on its own thread.
unsafe extern "system" fn notified(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    // SAFETY: Windows passes a valid notification, and `context` is the sender
    // given at registration.
    let (Some(data), Some(sender)) =
        (unsafe { (data.as_ref(), context.cast::<Sender<Note>>().as_ref()) })
    else {
        return;
    };
    if data.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
        return;
    }
    let id = data.InterfaceGuid.to_u128();
    let code = data.NotificationCode as i32;
    let note = if code == wlan_notification_acm_connection_start.0 {
        Note::Started(id)
    } else if code == wlan_notification_acm_disconnected.0 {
        Note::Disconnected(id)
    } else if code == wlan_notification_acm_connection_complete.0
        && !data.pData.is_null()
        && data.dwDataSize as usize >= size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
    {
        // SAFETY: this notification's data is this structure, of checked size.
        let about = unsafe { &*data.pData.cast::<WLAN_CONNECTION_NOTIFICATION_DATA>() };
        let length = (about.dot11Ssid.uSSIDLength as usize).min(32);
        Note::Completed {
            id,
            ssid: about.dot11Ssid.ucSSID[..length].to_vec(),
            temporary: about.wlanConnectionMode == wlan_connection_mode_temporary_profile,
            reason: about.wlanReasonCode,
        }
    } else {
        return;
    };
    let _ = sender.send(note);
}

impl Wlan for Real {
    fn interfaces(&mut self) -> Result<Vec<Interface>, Error> {
        let session = Session::open()?;
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
        // SAFETY: `list` receives memory that is freed below.
        let code = unsafe { WlanEnumInterfaces(session.handle, None, &mut list) };
        if code != 0 || list.is_null() {
            return Err(failure(code, Error::NoWifi));
        }
        // SAFETY: the list holds `dwNumberOfItems` entries after its header.
        let cards = unsafe {
            slice::from_raw_parts(
                ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
                (*list).dwNumberOfItems as usize,
            )
        };
        let cards = cards
            .iter()
            .map(|card| Interface {
                id: card.InterfaceGuid.to_u128(),
                connected: card.isState == wlan_interface_state_connected,
                radio_on: radio_on(session.handle, &card.InterfaceGuid),
            })
            .collect();
        // SAFETY: allocated by `WlanEnumInterfaces` and not used after this.
        unsafe { WlanFreeMemory(list.cast()) };
        Ok(cards)
    }

    fn connect(&mut self, id: u128, ssid: &[u8], profile: &str) -> Result<(), Error> {
        self.session = None;
        let mut session = Session::open()?;
        session.id = id;
        session.listen()?;
        let mut text: Vec<u16> = profile.encode_utf16().chain([0]).collect();
        let parameters = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_temporary_profile,
            strProfile: PCWSTR(text.as_ptr()),
            pDot11Ssid: ptr::null_mut(),
            pDesiredBssidList: ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        let guid = GUID::from_u128(id);
        // SAFETY: the parameters and the text they point to outlive the call.
        let code = unsafe { WlanConnect(session.handle, &guid, &parameters, None) };
        // It holds the password.
        text.fill(0);
        if code != 0 {
            return Err(failure(code, Error::JoinFailed));
        }
        let deadline = Instant::now() + TIMEOUT;
        let Some(notes) = &session.notes else {
            return Err(Error::JoinFailed);
        };
        let reason = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match notes.recv_timeout(left) {
                Ok(Note::Completed {
                    id: card,
                    ssid: name,
                    temporary: true,
                    reason,
                }) if card == id && name == ssid => break Some(reason),
                Ok(_) => {}
                Err(_) => break None,
            }
        };
        match reason {
            Some(WLAN_REASON_CODE_SUCCESS) => {
                self.session = Some(session);
                Ok(())
            }
            Some(WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE) => Err(Error::NoSuchNetwork),
            Some(WLAN_REASON_CODE_MSMSEC_MIN..=WLAN_REASON_CODE_MSMSEC_MAX) => {
                Err(Error::WrongPassword)
            }
            Some(_) => Err(Error::JoinFailed),
            None => {
                // Still trying: stop it.
                // SAFETY: the handle and GUID are valid.
                unsafe { WlanDisconnect(session.handle, &guid, None) };
                Err(Error::JoinFailed)
            }
        }
    }

    fn still_ours(&mut self) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if let Some(notes) = &session.notes {
            for note in notes.try_iter() {
                session.ended |= match note {
                    Note::Started(id) | Note::Disconnected(id) => id == session.id,
                    Note::Completed { .. } => false,
                };
            }
        }
        !session.ended
    }

    fn disconnect(&mut self, id: u128) {
        if let Some(session) = self.session.take() {
            // SAFETY: the handle and GUID are valid.
            unsafe { WlanDisconnect(session.handle, &GUID::from_u128(id), None) };
        }
    }

    fn link(&mut self, id: u128) -> Option<Link> {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024u32;
        for _ in 0..3 {
            // Of `u64`, so that the structures in it are aligned.
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: the buffer is at least `size` bytes.
            let code = unsafe {
                GetAdaptersAddresses(u32::from(AF_INET.0), flags, None, Some(first), &mut size)
            };
            if code == ERROR_BUFFER_OVERFLOW.0 {
                continue;
            }
            if code != 0 {
                return None;
            }
            // SAFETY: on success the buffer holds a linked list that points
            // only into itself, and it lives until this function returns.
            return unsafe { find(first, id) };
        }
        None
    }

    fn pause(&self) {
        thread::sleep(Duration::from_millis(250));
    }
}

/// # Safety
/// `adapter` is null or a list filled in by `GetAdaptersAddresses`.
unsafe fn find(mut adapter: *const IP_ADAPTER_ADDRESSES_LH, id: u128) -> Option<Link> {
    let g = GUID::from_u128(id);
    let d = g.data4;
    let wanted = format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    );
    // SAFETY (all of it): the caller's list is valid.
    unsafe {
        while let Some(a) = adapter.as_ref() {
            adapter = a.Next;
            let name = a.AdapterName.to_string().unwrap_or_default();
            if !name.eq_ignore_ascii_case(&wanted) || a.OperStatus != IfOperStatusUp {
                continue;
            }
            let mut unicast = a.FirstUnicastAddress;
            while let Some(u) = unicast.as_ref() {
                unicast = u.Next;
                // 169.254 means that no address was given.
                if let Some(local) = ipv4(&u.Address).filter(|a| !a.is_link_local()) {
                    return Some(Link {
                        local,
                        dhcp: ipv4(&a.Dhcpv4Server),
                        gateway: a
                            .FirstGatewayAddress
                            .as_ref()
                            .and_then(|g| ipv4(&g.Address)),
                    });
                }
            }
        }
    }
    None
}

/// # Safety
/// `address` points to a socket address of the length it says, or is null.
unsafe fn ipv4(address: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if (address.iSockaddrLength as usize) < size_of::<SOCKADDR_IN>() {
        return None;
    }
    // SAFETY: long enough, and the family is checked before the address.
    let socket = unsafe { address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref() }?;
    if socket.sin_family != AF_INET {
        return None;
    }
    // SAFETY: every bit pattern of the union is a valid `u32`.
    let bits = unsafe { socket.sin_addr.S_un.S_addr };
    Some(Ipv4Addr::from(bits.to_ne_bytes()))
}

fn radio_on(handle: HANDLE, id: &GUID) -> bool {
    let (mut size, mut data) = (0u32, ptr::null_mut::<c_void>());
    // SAFETY: `data` receives memory that is freed below.
    let code = unsafe {
        WlanQueryInterface(
            handle,
            id,
            wlan_intf_opcode_radio_state,
            None,
            &mut size,
            &mut data,
            None,
        )
    };
    if code != 0 || data.is_null() {
        // Unknown: connecting will say.
        return true;
    }
    let mut on = true;
    if size as usize >= size_of::<WLAN_RADIO_STATE>() {
        // SAFETY: checked size, and this opcode returns this structure.
        let state = unsafe { &*data.cast::<WLAN_RADIO_STATE>() };
        let count = (state.dwNumberOfPhys as usize).min(state.PhyRadioState.len());
        on = count == 0
            || state.PhyRadioState[..count].iter().any(|phy| {
                phy.dot11SoftwareRadioState != dot11_radio_state_off
                    && phy.dot11HardwareRadioState != dot11_radio_state_off
            });
    }
    // SAFETY: allocated by `WlanQueryInterface` and not used after this.
    unsafe { WlanFreeMemory(data) };
    on
}

fn failure(code: u32, otherwise: Error) -> Error {
    if code == ERROR_ACCESS_DENIED.0 {
        Error::JoinNotAllowed
    } else {
        otherwise
    }
}
