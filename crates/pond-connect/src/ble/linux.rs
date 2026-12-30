//! The BlueZ peripheral (`pond-setup-channel.md`, "Per OS"): bluer serves the setup service and
//! the advertisement over D-Bus, and [`router`] gives each central's writes to one session.
//!
//! No agent, no pairable or discoverable change: the advertisement's own `Discoverable` writes
//! the LE flags, and no characteristic asks for encryption, so a phone never sees a pairing prompt.

mod classic;
mod rfkill;
mod router;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use bluer::adv::{
    Advertisement as LeAdvertisement, AdvertisementHandle, Type as AdvertisementType,
};
use bluer::gatt::local::{
    Application, ApplicationHandle, Characteristic, CharacteristicNotifier, CharacteristicNotify,
    CharacteristicNotifyMethod, CharacteristicWrite, CharacteristicWriteMethod, ReqError, Service,
};
use bluer::{Adapter, Address, DeviceEvent, DeviceProperty, ErrorKind, InternalErrorKind, Uuid};
use futures::future::{BoxFuture, Shared};
use futures::{FutureExt, StreamExt};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::peripheral::{Advertisement, BleError, BlePeripheral, PeripheralStatus};
use super::{RX_CHARACTERISTIC_UUID, SERVICE_UUID, TX_CHARACTERISTIC_UUID};
use crate::setup_channel::SetupChannel;
use classic::ClassicListener;
use router::{Notifier, NotifierStopped, Radio, Refusal, Router};

/// How often the peripheral checks that bluetoothd still holds its registration.
const HEALTH_INTERVAL: Duration = Duration::from_secs(10);
/// Refused advertisements in a row before the adapter is power-cycled. On the Jetson a controller
/// stuck answering `Busy` reached D-Bus only as "Failed to register advertisement", and only a
/// power cycle cleared it.
const REFUSALS_BEFORE_RESET: u32 = 3;
/// A controller that a power cycle does not cure is left alone this long before the next one.
const RESET_COOLDOWN: Duration = Duration::from_secs(30 * 60);
/// A controller that takes a phone's connection stops advertising. The Jetson's can fail to report
/// that connection, and BlueZ then goes on calling the advertisement active while nothing is on the air.
/// Registering it again this often ends the silence.
const ADVERTISEMENT_REFRESH: Duration = Duration::from_secs(60);
const RESET_OFF_TIME: Duration = Duration::from_secs(2);
const BLUEZ_BUS_NAME: &str = "org.bluez";
const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";

const NOT_STARTED: &str = "the BLE peripheral has not been started";
const BLUETOOTHD_DOWN: &str = "bluetoothd is not running (sudo systemctl start bluetooth)";
const NO_ADAPTER: &str = "this host has no Bluetooth adapter";
const POWERED_OFF: &str = "the Bluetooth adapter is powered off";
const NO_LE_PERIPHERAL: &str = "this Bluetooth adapter cannot advertise over LE";

pub fn platform() -> Arc<dyn BlePeripheral> {
    Arc::new(BluezPeripheral::new())
}

/// `start` succeeds even when the radio is not up yet: the advertising controller starts a
/// peripheral only once, and this one keeps trying every [`HEALTH_INTERVAL`] (bluetoothd late at
/// boot, an rfkill lifted, a restart), so `status` and `advertise` say why until it heals.
pub struct BluezPeripheral {
    shared: Arc<SharedState>,
}

struct SharedState {
    status: Mutex<PeripheralStatus>,
    control: AsyncMutex<Control>,
}

#[derive(Default)]
struct Control {
    channel: Option<Arc<SetupChannel>>,
    /// What the server last asked for; re-applied when the radio comes back, because the server
    /// only asks again when its own decision changes.
    wanted: Option<Advertisement>,
    live: Option<Live>,
    reason: Option<String>,
    bus: Option<zbus::Connection>,
    /// The adapter is powered on at most once per process, so a deliberate power-off (Matter's
    /// raw-HCI commissioning takes the adapter down) is never fought.
    power_attempted: bool,
    /// Advertisements BlueZ refused since the last one it took.
    refusals: u32,
    last_reset: Option<Instant>,
    supervisor: Option<JoinHandle<()>>,
}

/// Everything registered with one bluetoothd; dropping it unregisters both.
struct Live {
    adapter: Adapter,
    owner: String,
    router: Arc<Router<BluezRadio>>,
    advertising: Option<Advertising>,
    /// `None` when bluetoothd refused it; BLE serves alone then.
    _classic: Option<ClassicListener>,
    _app: ApplicationHandle,
    _session: bluer::Session,
}

struct Advertising {
    advertisement: Advertisement,
    since: Instant,
    _handle: AdvertisementHandle,
}

impl BluezPeripheral {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(SharedState {
                status: Mutex::new(PeripheralStatus::Off),
                control: AsyncMutex::new(Control::default()),
            }),
        }
    }
}

impl Default for BluezPeripheral {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl BlePeripheral for BluezPeripheral {
    async fn start(&self, channel: Arc<SetupChannel>) -> Result<(), BleError> {
        let mut control = self.shared.control.lock().await;
        if control.channel.is_none() {
            control.channel = Some(channel);
            if let Err(reason) = bring_up(&mut control).await {
                control.reason = Some(reason);
            }
            control.supervisor = Some(supervise(Arc::downgrade(&self.shared)));
        }
        self.shared.publish(&control);
        Ok(())
    }

    async fn advertise(&self, advertisement: Option<Advertisement>) -> Result<(), BleError> {
        let mut control = self.shared.control.lock().await;
        control.wanted = advertisement;
        let reason = unavailable_reason(&control);
        let Control { live, wanted, .. } = &mut *control;
        let result = match live {
            Some(live) => sync_advertising(live, wanted.as_ref()).await,
            None if wanted.is_none() => Ok(()),
            None => Err(BleError::Unavailable(reason)),
        };
        after_advertising(&mut control, &result).await;
        self.shared.publish(&control);
        result
    }

    async fn shutdown(&self) {
        let mut control = self.shared.control.lock().await;
        if let Some(supervisor) = control.supervisor.take() {
            supervisor.abort();
        }
        if let Some(live) = control.live.take() {
            live.router.shutdown();
        }
        control.channel = None;
        control.wanted = None;
        control.reason = None;
        self.shared.publish(&control);
    }

    fn status(&self) -> PeripheralStatus {
        self.shared
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl SharedState {
    /// One health check: a registration that bluetoothd lost is dropped, and a missing one is
    /// retried, so a restarted bluetoothd or a re-enabled adapter heals without a pond restart.
    async fn tick(&self) {
        let mut control = self.control.lock().await;
        if control.channel.is_none() {
            return;
        }
        if let Some(live) = &control.live {
            let bus = control.bus.clone();
            match still_registered(bus.as_ref(), live).await {
                Ok(()) => {
                    self.refresh(&mut control).await;
                    return;
                }
                Err(reason) => {
                    if let Some(live) = control.live.take() {
                        live.router.shutdown();
                    }
                    control.reason = Some(reason);
                    self.publish(&control);
                }
            }
        }
        match bring_up(&mut control).await {
            Ok(()) => {
                let Control { live, wanted, .. } = &mut *control;
                let restored = match live {
                    Some(live) => Some(sync_advertising(live, wanted.as_ref()).await),
                    None => None,
                };
                if let Some(result) = restored {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "could not restore the setup channel's advertisement");
                    }
                    after_advertising(&mut control, &result).await;
                }
            }
            Err(reason) => control.reason = Some(reason),
        }
        self.publish(&control);
    }

    /// Puts the wanted advertisement back on the air, unless a phone is using the channel: one that
    /// has stood long enough to have stopped unseen, or one that BlueZ refused last time.
    async fn refresh(&self, control: &mut Control) {
        let session_open = control
            .channel
            .as_ref()
            .is_some_and(|channel| channel.is_session_open());
        let Control { live, wanted, .. } = &mut *control;
        let (Some(live), Some(wanted)) = (live.as_mut(), wanted.as_ref()) else {
            return;
        };
        let since = live.advertising.as_ref().map(|on_air| on_air.since);
        if session_open || !refresh_due(since, Instant::now()) {
            return;
        }
        let result = if since.is_some() {
            live.advertising = None;
            put_on_air(live, wanted).await
        } else {
            sync_advertising(live, Some(wanted)).await
        };
        match &result {
            Ok(()) => tracing::debug!(
                kind = "ble_advertisement_refreshed",
                "put the setup channel's advertisement back on the air"
            ),
            Err(error) => {
                tracing::warn!(kind = "ble_refresh_failed", %error, "could not refresh the setup channel's advertisement");
            }
        }
        after_advertising(control, &result).await;
        self.publish(control);
    }

    fn publish(&self, control: &Control) {
        let next = match (&control.channel, &control.live) {
            (None, _) => PeripheralStatus::Off,
            (Some(_), Some(live)) if live.advertising.is_some() => PeripheralStatus::Advertising,
            (Some(_), Some(_)) => PeripheralStatus::Serving,
            (Some(_), None) => PeripheralStatus::Unavailable {
                reason: unavailable_reason(control),
            },
        };
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if *status == next {
            return;
        }
        match &next {
            PeripheralStatus::Unavailable { reason } => {
                tracing::warn!(kind = "ble_unavailable", %reason, "the BLE setup channel is unavailable");
            }
            PeripheralStatus::Serving => {
                tracing::info!(kind = "ble_serving", "the BLE setup channel is serving");
            }
            PeripheralStatus::Advertising => {
                tracing::info!(
                    kind = "ble_advertising",
                    "the BLE setup channel is advertising"
                );
            }
            PeripheralStatus::Off => {
                tracing::info!(kind = "ble_off", "the BLE setup channel is off")
            }
        }
        *status = next;
    }
}

fn unavailable_reason(control: &Control) -> String {
    control
        .reason
        .clone()
        .unwrap_or_else(|| NOT_STARTED.to_string())
}

fn supervise(shared: Weak<SharedState>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(HEALTH_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticks.tick().await;
        loop {
            ticks.tick().await;
            let Some(shared) = shared.upgrade() else {
                return;
            };
            shared.tick().await;
        }
    })
}

/// Registers the setup service with bluetoothd's default adapter. `Err` is the reason the
/// household reads.
async fn bring_up(control: &mut Control) -> Result<(), String> {
    let Some(channel) = control.channel.clone() else {
        return Err(NOT_STARTED.to_string());
    };
    if let Some(block) = rfkill::blocked(Path::new(rfkill::SYSFS_RFKILL), "bluetooth") {
        return Err(block.reason("bluetooth"));
    }
    let bus = system_bus(control).await?;
    let owner = bluez_owner(&bus).await?;
    let session = bluer::Session::new()
        .await
        .map_err(|error| format!("cannot reach BlueZ over D-Bus: {error}"))?;
    let adapter = session
        .default_adapter()
        .await
        .map_err(|error| bluez_reason(&error))?;
    let powered = adapter
        .is_powered()
        .await
        .map_err(|error| bluez_reason(&error))?;
    let first_look = !control.power_attempted;
    control.power_attempted = true;
    if !powered {
        if !first_look {
            return Err(POWERED_OFF.to_string());
        }
        adapter
            .set_powered(true)
            .await
            .map_err(|error| format!("{POWERED_OFF}, and powering it on failed: {error}"))?;
        tracing::info!(
            adapter = adapter.name(),
            "powered the Bluetooth adapter on for the setup channel"
        );
    }
    if first_look {
        if let Err(error) = adapter.set_discoverable_timeout(0).await {
            tracing::warn!(adapter = adapter.name(), %error, "failed to set discoverable timeout");
        }
        if let Err(error) = adapter.set_discoverable(true).await {
            tracing::warn!(adapter = adapter.name(), %error, "failed to enable Bluetooth discovery");
        }
        if let Err(error) = adapter.set_pairable(true).await {
            tracing::warn!(adapter = adapter.name(), %error, "failed to enable Bluetooth pairing");
        }
    }
    match adapter.supported_advertising_instances().await {
        Ok(instances) if instances > 0 => {}
        _ => return Err(NO_LE_PERIPHERAL.to_string()),
    }
    let router = Router::new(
        channel.clone(),
        Arc::new(BluezRadio {
            adapter: adapter.clone(),
        }),
    );
    let app = adapter
        .serve_gatt_application(application(router.clone()))
        .await
        .map_err(|error| format!("BlueZ refused the setup service: {error}"))?;
    tracing::info!(
        adapter = adapter.name(),
        "registered the setup channel's GATT service"
    );
    let classic = match ClassicListener::start(&session, channel).await {
        Ok(listener) => Some(listener),
        Err(error) => {
            tracing::warn!(kind = "classic_unavailable", %error, "the setup channel is not served over classic Bluetooth");
            None
        }
    };
    control.reason = None;
    control.live = Some(Live {
        adapter,
        owner,
        router,
        advertising: None,
        _classic: classic,
        _app: app,
        _session: session,
    });
    Ok(())
}

/// `Err` when bluetoothd restarted (it forgets every registration) or the adapter went down.
async fn still_registered(bus: Option<&zbus::Connection>, live: &Live) -> Result<(), String> {
    let Some(bus) = bus else {
        return Err("lost the D-Bus system bus".to_string());
    };
    let owner = bluez_owner(bus).await?;
    if owner != live.owner {
        return Err("bluetoothd restarted; registering the setup service again".to_string());
    }
    match live.adapter.is_powered().await {
        Ok(true) => Ok(()),
        Ok(false) => Err(
            match rfkill::blocked(Path::new(rfkill::SYSFS_RFKILL), "bluetooth") {
                Some(block) => block.reason("bluetooth"),
                None => POWERED_OFF.to_string(),
            },
        ),
        Err(error) => Err(bluez_reason(&error)),
    }
}

async fn system_bus(control: &mut Control) -> Result<zbus::Connection, String> {
    if let Some(bus) = &control.bus {
        return Ok(bus.clone());
    }
    let bus = zbus::Connection::system()
        .await
        .map_err(|error| format!("cannot reach the D-Bus system bus: {error}"))?;
    control.bus = Some(bus.clone());
    Ok(bus)
}

/// bluetoothd's unique bus name: it changes when bluetoothd restarts.
async fn bluez_owner(bus: &zbus::Connection) -> Result<String, String> {
    let dbus = zbus::fdo::DBusProxy::new(bus)
        .await
        .map_err(|error| format!("cannot ask D-Bus about bluetoothd: {error}"))?;
    let name = zbus::names::BusName::try_from(BLUEZ_BUS_NAME)
        .map_err(|error| format!("cannot ask D-Bus about bluetoothd: {error}"))?;
    match dbus.get_name_owner(name).await {
        Ok(owner) => Ok(owner.to_string()),
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => Err(BLUETOOTHD_DOWN.to_string()),
        Err(error) => Err(format!("cannot ask D-Bus about bluetoothd: {error}")),
    }
}

fn bluez_reason(error: &bluer::Error) -> String {
    match &error.kind {
        ErrorKind::NotFound => NO_ADAPTER.to_string(),
        ErrorKind::Internal(InternalErrorKind::DBus(name)) if name == SERVICE_UNKNOWN => {
            BLUETOOTHD_DOWN.to_string()
        }
        _ => format!("BlueZ failed: {error}"),
    }
}

/// The spec's advertisement and nothing else. The UUID carries the card's id; `LocalName` only
/// labels it, since BlueZ 5.64 puts it in a scan response the Jetson sends empty. Never
/// `Includes: ["local-name"]`, which would add the adapter's own name. `Discoverable` writes the
/// LE flags into this advertisement without making the adapter discoverable.
fn le_advertisement(advertisement: &Advertisement) -> LeAdvertisement {
    LeAdvertisement {
        advertisement_type: AdvertisementType::Peripheral,
        service_uuids: BTreeSet::from([Uuid::from_u128(advertisement.service_uuid())]),
        discoverable: Some(true),
        local_name: Some(advertisement.local_name()),
        ..Default::default()
    }
}

/// Counts refusals, and power-cycles the adapter once they persist. The next health check then
/// registers everything again.
async fn after_advertising(control: &mut Control, result: &Result<(), BleError>) {
    match result {
        Ok(()) => control.refusals = 0,
        Err(BleError::Unavailable(_)) => {}
        Err(BleError::Failed(_)) => {
            control.refusals += 1;
            if !reset_due(control.refusals, control.last_reset, Instant::now()) {
                return;
            }
            let Some(live) = &control.live else {
                return;
            };
            match adapter_is_idle(&live.adapter).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::debug!("the adapter is in use; not power-cycling it");
                    return;
                }
                Err(error) => {
                    tracing::debug!(%error, "could not tell whether the adapter is in use");
                    return;
                }
            }
            let refusals = std::mem::take(&mut control.refusals);
            control.last_reset = Some(Instant::now());
            tracing::warn!(
                kind = "ble_adapter_reset",
                refusals,
                "BlueZ kept refusing the setup channel's advertisement; power-cycling the Bluetooth adapter"
            );
            let cycled = power_cycle(&live.adapter).await;
            if let Some(live) = control.live.take() {
                live.router.shutdown();
            }
            control.reason = Some(match cycled {
                Ok(()) => "power-cycled the Bluetooth adapter after it kept refusing to advertise; registering again".to_string(),
                Err(error) => format!("power-cycling the Bluetooth adapter failed: {error}"),
            });
        }
    }
}

/// `since` is when it went on the air, `None` when it is not there.
fn refresh_due(since: Option<Instant>, now: Instant) -> bool {
    since.is_none_or(|since| now.duration_since(since) >= ADVERTISEMENT_REFRESH)
}

fn reset_due(refusals: u32, last_reset: Option<Instant>, now: Instant) -> bool {
    refusals >= REFUSALS_BEFORE_RESET
        && last_reset.is_none_or(|at| now.duration_since(at) >= RESET_COOLDOWN)
}

/// Powered, with no device connected and nothing else advertising: a power cycle would cut
/// nobody off, and an adapter Matter has taken down is never powered off here.
async fn adapter_is_idle(adapter: &Adapter) -> bluer::Result<bool> {
    if !adapter.is_powered().await? || adapter.active_advertising_instances().await? > 0 {
        return Ok(false);
    }
    for address in adapter.device_addresses().await? {
        if adapter.device(address)?.is_connected().await? {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn power_cycle(adapter: &Adapter) -> bluer::Result<()> {
    adapter.set_powered(false).await?;
    tokio::time::sleep(RESET_OFF_TIME).await;
    adapter.set_powered(true).await
}

/// Re-registers only when what is wanted changed, so the server's periodic call costs nothing.
async fn sync_advertising(live: &mut Live, wanted: Option<&Advertisement>) -> Result<(), BleError> {
    let Some(wanted) = wanted else {
        live.advertising = None;
        return Ok(());
    };
    if live
        .advertising
        .as_ref()
        .is_some_and(|current| current.advertisement == *wanted)
    {
        return Ok(());
    }
    live.advertising = None;
    put_on_air(live, wanted).await?;
    tracing::info!(
        service_uuid = %Uuid::from_u128(wanted.service_uuid()),
        local_name = %wanted.local_name(),
        "advertising the setup channel"
    );
    // The adapter's own name is what a phone shows when it pairs over classic Bluetooth.
    let name = wanted.local_name();
    match live.adapter.set_alias(name.clone()).await {
        Ok(()) => {
            tracing::info!(kind = "bluetooth_name_set", name = %name, "the adapter takes the pond's name")
        }
        Err(error) => {
            tracing::warn!(kind = "bluetooth_name_failed", name = %name, %error, "the adapter kept its old name")
        }
    }
    Ok(())
}

async fn put_on_air(live: &mut Live, wanted: &Advertisement) -> Result<(), BleError> {
    let handle = live
        .adapter
        .advertise(le_advertisement(wanted))
        .await
        .map_err(|error| BleError::Failed(format!("BlueZ refused the advertisement: {error}")))?;
    live.advertising = Some(Advertising {
        advertisement: wanted.clone(),
        since: Instant::now(),
        _handle: handle,
    });
    Ok(())
}

fn application(router: Arc<Router<BluezRadio>>) -> Application {
    let writes = router.clone();
    let subscriptions = router;
    Application {
        services: vec![Service {
            uuid: Uuid::from_u128(SERVICE_UUID),
            primary: true,
            characteristics: vec![
                Characteristic {
                    uuid: Uuid::from_u128(RX_CHARACTERISTIC_UUID),
                    write: Some(CharacteristicWrite {
                        write: true,
                        method: CharacteristicWriteMethod::Fun(Box::new(move |value, request| {
                            let router = writes.clone();
                            async move {
                                // Every chunk fits one write, so a long (offset) write is a client bug.
                                if request.offset != 0 {
                                    return Err(ReqError::InvalidOffset);
                                }
                                router
                                    .on_write(request.device_address, request.mtu, &value)
                                    .await
                                    .map_err(att_error)
                            }
                            .boxed()
                        })),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Characteristic {
                    uuid: Uuid::from_u128(TX_CHARACTERISTIC_UUID),
                    notify: Some(CharacteristicNotify {
                        notify: true,
                        method: CharacteristicNotifyMethod::Fun(Box::new(move |notifier| {
                            subscriptions.on_subscribe(Arc::new(BluezNotifier::new(notifier)));
                            async {}.boxed()
                        })),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// Write Not Permitted (0x03) for a second central: CoreBluetooth can answer it too, so both OSes
/// refuse alike; never an authorization error, which would make the phone's OS start pairing.
fn att_error(refusal: Refusal) -> ReqError {
    match refusal {
        Refusal::Busy => ReqError::NotPermitted,
        Refusal::Ended => ReqError::Failed,
    }
}

/// Notifications go out as `Value` changes, which BlueZ caps at ATT_MTU - 3 per device, at or
/// above the session's own chunk limit. bluer's socket path would cap them two bytes lower, below what an
/// ATT_MTU of 23 needs.
struct BluezNotifier {
    notifier: AsyncMutex<CharacteristicNotifier>,
    stopped: Shared<BoxFuture<'static, ()>>,
}

impl BluezNotifier {
    fn new(notifier: CharacteristicNotifier) -> Self {
        Self {
            stopped: notifier.stopped().boxed().shared(),
            notifier: AsyncMutex::new(notifier),
        }
    }
}

#[async_trait]
impl Notifier for BluezNotifier {
    async fn notify(&self, chunk: &[u8]) -> Result<(), NotifierStopped> {
        self.notifier
            .lock()
            .await
            .notify(chunk.to_vec())
            .await
            .map_err(|_| NotifierStopped)
    }

    async fn stopped(&self) {
        self.stopped.clone().await;
    }
}

struct BluezRadio {
    adapter: Adapter,
}

#[async_trait]
impl Radio for BluezRadio {
    type Central = Address;

    async fn link_lost(&self, address: Address) {
        let Ok(device) = self.adapter.device(address) else {
            return;
        };
        // Subscribed before the first read, so a drop in between is not missed.
        let events = match device.events().await {
            Ok(events) => events,
            Err(error) => {
                tracing::debug!(%error, "cannot watch the phone's link; treating it as gone");
                return;
            }
        };
        if !device.is_connected().await.unwrap_or(false) {
            return;
        }
        futures::pin_mut!(events);
        while let Some(DeviceEvent::PropertyChanged(property)) = events.next().await {
            if matches!(property, DeviceProperty::Connected(false)) {
                return;
            }
        }
    }

    async fn disconnect(&self, address: Address) {
        let result = match self.adapter.device(address) {
            Ok(device) => device.disconnect().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::debug!(%error, "could not drop the phone's link after its session ended");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pond_core::network::domain::discriminator::Discriminator;

    /// Flags (3) and a complete list of one 128-bit UUID (18); a legacy PDU carries 31.
    const ADV_DATA_LEN: usize = 3 + 18;
    const LEGACY_PDU_LEN: usize = 31;

    #[test]
    fn the_advertisement_is_the_uuid_and_the_name_and_nothing_else() {
        let advertisement = Advertisement::card(Discriminator::new(0xc1cd));
        let le = le_advertisement(&advertisement);
        assert_eq!(le.advertisement_type, AdvertisementType::Peripheral);
        assert_eq!(
            le.service_uuids,
            BTreeSet::from([Uuid::parse_str("185b51bd-e038-4b6c-99b0-4e2379ddc1cd").unwrap()])
        );
        assert_eq!(le.local_name.as_deref(), Some("Pond c1cd"));
        assert_eq!(le.discoverable, Some(true));
        assert!(
            le.system_includes.is_empty(),
            "an include would add the adapter's own name"
        );
        assert!(le.manufacturer_data.is_empty() && le.service_data.is_empty());
        assert!(le.solicit_uuids.is_empty() && le.advertising_data.is_empty());
        assert_eq!((le.appearance, le.tx_power), (None, None));
    }

    #[test]
    fn the_id_fits_the_advertising_pdu_and_the_name_only_the_scan_response() {
        let advertisement = Advertisement::card(Discriminator::new(0xffff));
        assert!(ADV_DATA_LEN <= LEGACY_PDU_LEN);
        let name = advertisement.local_name();
        assert!(
            ADV_DATA_LEN + 2 + name.len() > LEGACY_PDU_LEN,
            "if the name ever fits beside the UUID, the spec can say so"
        );
        assert!(2 + name.len() <= LEGACY_PDU_LEN);
    }

    #[test]
    fn a_standing_advertisement_is_refreshed_once_a_minute() {
        let since = Instant::now();
        assert!(!refresh_due(Some(since), since + ADVERTISEMENT_REFRESH / 2));
        assert!(refresh_due(Some(since), since + ADVERTISEMENT_REFRESH));
        assert!(
            refresh_due(None, since),
            "one BlueZ refused is tried again at the next check"
        );
    }

    #[test]
    fn the_adapter_is_reset_after_three_refusals_and_then_not_for_half_an_hour() {
        let now = Instant::now();
        assert!(!reset_due(REFUSALS_BEFORE_RESET - 1, None, now));
        assert!(reset_due(REFUSALS_BEFORE_RESET, None, now));
        let recent = Some(now);
        let later = now + RESET_COOLDOWN;
        assert!(!reset_due(
            REFUSALS_BEFORE_RESET,
            recent,
            now + RESET_COOLDOWN / 2
        ));
        assert!(reset_due(REFUSALS_BEFORE_RESET, recent, later));
    }

    #[test]
    fn a_second_central_gets_write_not_permitted_never_an_authorization_error() {
        assert_eq!(att_error(Refusal::Busy), ReqError::NotPermitted);
        assert_eq!(att_error(Refusal::Ended), ReqError::Failed);
    }

    #[test]
    fn bluez_errors_read_as_what_the_household_can_fix() {
        let error = |kind| bluer::Error {
            kind,
            message: String::new(),
        };
        assert_eq!(bluez_reason(&error(ErrorKind::NotFound)), NO_ADAPTER);
        assert_eq!(
            bluez_reason(&error(ErrorKind::Internal(InternalErrorKind::DBus(
                SERVICE_UNKNOWN.to_string()
            )))),
            BLUETOOTHD_DOWN
        );
        assert!(bluez_reason(&error(ErrorKind::NotReady)).starts_with("BlueZ failed"));
    }

    /// Skipped where bluetoothd runs, so a unit test never registers on a real adapter; the box
    /// (no system bus) and CI (no bluetoothd) both run it.
    #[tokio::test]
    async fn start_succeeds_without_a_radio_and_the_status_says_why() {
        if Path::new("/run/dbus/system_bus_socket").exists()
            && std::process::Command::new("busctl")
                .args(["--system", "status", BLUEZ_BUS_NAME])
                .output()
                .is_ok_and(|out| out.status.success())
        {
            return;
        }
        let peripheral = BluezPeripheral::new();
        let pond = crate::test_support::test_pond();
        assert!(peripheral.start(Arc::new(pond.channel)).await.is_ok());
        let status = peripheral.status();
        assert!(
            matches!(&status, PeripheralStatus::Unavailable { reason } if !reason.is_empty()),
            "{status:?}"
        );
        let advertisement = Advertisement::card(Discriminator::new(0x7f3a));
        assert!(matches!(
            peripheral.advertise(Some(advertisement)).await,
            Err(BleError::Unavailable(_))
        ));
        peripheral.shutdown().await;
        assert_eq!(peripheral.status(), PeripheralStatus::Off);
    }

    #[tokio::test]
    async fn an_unstarted_peripheral_is_off_and_refuses_to_advertise() {
        let peripheral = BluezPeripheral::new();
        assert_eq!(peripheral.status(), PeripheralStatus::Off);
        let advertisement = Advertisement::card(Discriminator::new(0xc1cd));
        assert!(matches!(
            peripheral.advertise(Some(advertisement)).await,
            Err(BleError::Unavailable(_))
        ));
        assert!(peripheral.advertise(None).await.is_ok());
        peripheral.shutdown().await;
        assert_eq!(peripheral.status(), PeripheralStatus::Off);
    }
}
