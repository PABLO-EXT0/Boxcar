//! The WinRT calls, following Microsoft's `wifi-direct-legacy` sample.

use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use windows::{
    core::{Ref, HSTRING},
    Devices::WiFiDirect::{
        WiFiDirectAdvertisementPublisher, WiFiDirectAdvertisementPublisherStatus as Status,
        WiFiDirectAdvertisementPublisherStatusChangedEventArgs as StatusChanged,
        WiFiDirectConnectionListener, WiFiDirectConnectionRequestedEventArgs as Requested,
        WiFiDirectDevice, WiFiDirectError,
    },
    Foundation::TypedEventHandler,
    Networking::{Connectivity::NetworkInformation, HostNameType},
    Security::Credentials::PasswordCredential,
};

use super::Radio;
use crate::{Credentials, Error};

#[derive(Default)]
pub struct Real {
    running: Option<Running>,
}

struct Running {
    publisher: WiFiDirectAdvertisementPublisher,
    // Held so the network keeps accepting devices.
    _listener: WiFiDirectConnectionListener,
    _devices: Arc<Mutex<Vec<WiFiDirectDevice>>>,
}

impl Radio for Real {
    fn start(&mut self, credentials: &Credentials) -> Result<(), Error> {
        let failed = Arc::new(Mutex::new(None));
        let publisher = publisher(credentials, failed.clone()).map_err(|_| Error::NotCapable)?;
        publisher.Start().map_err(|_| Error::NotCapable)?;
        // Up to 15 seconds.
        for _ in 0..150 {
            match publisher.Status() {
                Ok(Status::Started) => {
                    let devices = Arc::new(Mutex::new(Vec::new()));
                    let Ok(listener) = listener(devices.clone()) else {
                        break;
                    };
                    self.running = Some(Running {
                        publisher,
                        _listener: listener,
                        _devices: devices,
                    });
                    return Ok(());
                }
                Ok(Status::Aborted) => break,
                _ => thread::sleep(Duration::from_millis(100)),
            }
        }
        let _ = publisher.Stop();
        let reason = *failed.lock().unwrap_or_else(|e| e.into_inner());
        Err(match reason {
            Some(WiFiDirectError::RadioNotAvailable) => Error::WifiOff,
            Some(WiFiDirectError::ResourceInUse) => Error::Busy,
            _ => Error::NotCapable,
        })
    }

    fn stop(&mut self) -> Result<(), Error> {
        match self.running.take() {
            Some(running) => running.publisher.Stop().map_err(|_| Error::StopFailed),
            None => Ok(()),
        }
    }

    fn is_up(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| r.publisher.Status() == Ok(Status::Started))
    }

    fn addresses(&self) -> Vec<Ipv4Addr> {
        let Ok(names) = NetworkInformation::GetHostNames() else {
            return Vec::new();
        };
        names
            .into_iter()
            .filter(|name| name.Type() == Ok(HostNameType::Ipv4))
            .filter_map(|name| name.CanonicalName().ok()?.to_string().parse().ok())
            .collect()
    }

    fn pause(&self) {
        thread::sleep(Duration::from_millis(250));
    }
}

fn publisher(
    credentials: &Credentials,
    failed: Arc<Mutex<Option<WiFiDirectError>>>,
) -> windows::core::Result<WiFiDirectAdvertisementPublisher> {
    let publisher = WiFiDirectAdvertisementPublisher::new()?;
    publisher.StatusChanged(&TypedEventHandler::new(
        move |_, args: Ref<'_, StatusChanged>| {
            if let Some(args) = args.as_ref() {
                if args.Status()? == Status::Aborted {
                    *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(args.Error()?);
                }
            }
            Ok(())
        },
    ))?;
    let advertisement = publisher.Advertisement()?;
    advertisement.SetIsAutonomousGroupOwnerEnabled(true)?;
    let legacy = advertisement.LegacySettings()?;
    legacy.SetIsEnabled(true)?;
    legacy.SetSsid(&HSTRING::from(&credentials.ssid))?;
    let passphrase = PasswordCredential::new()?;
    passphrase.SetPassword(&HSTRING::from(&credentials.passphrase))?;
    legacy.SetPassphrase(&passphrase)?;
    Ok(publisher)
}

/// Accepts each device that asks, and holds on to it.
fn listener(
    devices: Arc<Mutex<Vec<WiFiDirectDevice>>>,
) -> windows::core::Result<WiFiDirectConnectionListener> {
    let listener = WiFiDirectConnectionListener::new()?;
    listener.ConnectionRequested(&TypedEventHandler::new(
        move |_, args: Ref<'_, Requested>| {
            if let Some(args) = args.as_ref() {
                let id = args.GetConnectionRequest()?.DeviceInformation()?.Id()?;
                let device = WiFiDirectDevice::FromIdAsync(&id)?.join()?;
                devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(device);
            }
            Ok(())
        },
    ))?;
    Ok(listener)
}
