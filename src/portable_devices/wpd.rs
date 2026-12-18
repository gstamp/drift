#![cfg_attr(test, allow(dead_code))]
//! The Windows Portable Devices backend.
//!
//! Every session initializes its own COM multithreaded apartment and opens
//! its own device connection, so sessions can live on the listing worker or
//! on a file-operation job thread without sharing interface pointers.

use super::{
    DeviceCaps, PortableBackend, PortableDevice, PortableEntry, PortableError, PortableErrorKind,
    PortableItemRef, PortableRead, PortableSession, PortableWrite, StorageAccess, StorageInfo,
    LISTING_CHUNK,
};
use std::ptr;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::{implement, Interface, GUID, HRESULT, PCWSTR, PROPVARIANT, PWSTR};
use windows::Win32::Devices::PortableDevices::{
    IPortableDevice, IPortableDeviceContent, IPortableDeviceDataStream,
    IPortableDeviceKeyCollection, IPortableDeviceManager, IPortableDevicePropVariantCollection,
    IPortableDeviceProperties, IPortableDevicePropertiesBulk,
    IPortableDevicePropertiesBulkCallback, IPortableDevicePropertiesBulkCallback_Impl,
    IPortableDeviceResources, IPortableDeviceValues, IPortableDeviceValuesCollection,
    PortableDevice, PortableDeviceKeyCollection, PortableDeviceManager,
    PortableDevicePropVariantCollection, PortableDeviceValues, E_WPD_DEVICE_IS_HUNG,
    E_WPD_DEVICE_NOT_OPEN, PORTABLE_DEVICE_DELETE_NO_RECURSION,
    PORTABLE_DEVICE_DELETE_WITH_RECURSION, WPD_CLIENT_DESIRED_ACCESS, WPD_CLIENT_MAJOR_VERSION,
    WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME, WPD_CLIENT_REVISION, WPD_CLIENT_SHARE_MODE,
    WPD_COMMAND_OBJECT_MANAGEMENT_DELETE_OBJECTS, WPD_COMMAND_OBJECT_MANAGEMENT_MOVE_OBJECTS,
    WPD_CONTENT_TYPE_AUDIO, WPD_CONTENT_TYPE_DOCUMENT, WPD_CONTENT_TYPE_FOLDER,
    WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_CONTENT_TYPE_GENERIC_FILE, WPD_CONTENT_TYPE_IMAGE,
    WPD_CONTENT_TYPE_VIDEO, WPD_FUNCTIONAL_CATEGORY_STORAGE, WPD_FUNCTIONAL_OBJECT_CATEGORY,
    WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_FORMAT, WPD_OBJECT_FORMAT_EXIF,
    WPD_OBJECT_FORMAT_MP3, WPD_OBJECT_FORMAT_MP4, WPD_OBJECT_FORMAT_PNG,
    WPD_OBJECT_FORMAT_PROPERTIES_ONLY, WPD_OBJECT_FORMAT_UNSPECIFIED, WPD_OBJECT_ID,
    WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_PARENT_ID, WPD_OBJECT_SIZE,
    WPD_OPTION_OBJECT_MANAGEMENT_RECURSIVE_DELETE_SUPPORTED, WPD_RESOURCE_DEFAULT,
    WPD_RESOURCE_THUMBNAIL, WPD_STORAGE_ACCESS_CAPABILITY,
    WPD_STORAGE_ACCESS_CAPABILITY_READ_ONLY_WITHOUT_OBJECT_DELETION,
    WPD_STORAGE_ACCESS_CAPABILITY_READ_ONLY_WITH_OBJECT_DELETION, WPD_STORAGE_CAPACITY,
    WPD_STORAGE_FREE_SPACE_IN_BYTES, WPD_STORAGE_MAX_OBJECT_SIZE,
};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, IStream,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STGC_DEFAULT, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

/// Bulk property reads report progress in pieces; a device that sends
/// nothing for this long is treated as gone.
const BULK_TIMEOUT: Duration = Duration::from_secs(60);
/// Transfers use at least this much per call. MTP throughput grows with the
/// transfer size well past the driver's advertised optimum.
const MIN_TRANSFER_CHUNK: usize = 1024 * 1024;
const MAX_TRANSFER_CHUNK: usize = 4 * 1024 * 1024;

/// COM for the current thread. Holds a matching `CoUninitialize` only when
/// this call initialized COM.
pub struct ComApartment {
    initialized: bool,
}

/// `RPC_E_CHANGED_MODE`: the thread already has a single-threaded apartment,
/// as GPUI's UI thread does after `OleInitialize`. WPD works there too.
const RPC_E_CHANGED_MODE: HRESULT = HRESULT(0x8001_0106_u32 as i32);

impl ComApartment {
    pub fn initialize() -> Result<Self, PortableError> {
        // SAFETY: CoInitializeEx takes no pointers. RPC_E_CHANGED_MODE is handled below, so this thread's existing apartment is never uninitialized.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { initialized: false });
        }
        result
            .ok()
            .map(|_| Self { initialized: true })
            .map_err(|error| {
                PortableError::other(format!(
                    "Could not initialize Windows device access: {error}"
                ))
            })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: initialized is true only when this apartment's CoInitializeEx succeeded, so this balances that call on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn pwsz(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

unsafe fn take_string(value: PWSTR) -> String {
    if value.0.is_null() {
        return String::new();
    }
    let result = value.to_string().unwrap_or_default();
    CoTaskMemFree(Some(value.0.cast()));
    result
}

/// Map a COM failure to the kinds Drift reacts to.
fn wpd_error(error: windows::core::Error, context: &str) -> PortableError {
    let code = error.code();
    let kind = match code.0 as u32 {
        // ERROR_GEN_FAILURE, ERROR_NOT_READY, ERROR_DEVICE_NOT_CONNECTED,
        // ERROR_DEVICE_REMOVED, ERROR_SEM_TIMEOUT, RPC_E_DISCONNECTED,
        // ERROR_NO_SUCH_DEVICE, ERROR_BAD_COMMAND.
        0x8007_001F | 0x8007_0015 | 0x8007_048F | 0x8007_0651 | 0x8007_0079 | 0x8001_0108
        | 0x8007_01B1 | 0x8007_0016 => PortableErrorKind::Disconnected,
        _ if code == E_WPD_DEVICE_IS_HUNG || code == E_WPD_DEVICE_NOT_OPEN => {
            PortableErrorKind::Disconnected
        }
        0x8007_0005 | 0x8007_0013 => PortableErrorKind::AccessDenied,
        0x8000_4001 | 0x8007_0032 | 0x8007_0078 => PortableErrorKind::NotSupported,
        0x8007_0002 | 0x8007_0003 | 0x8007_1126 => PortableErrorKind::NotFound,
        0x8007_0070 | 0x8007_0027 => PortableErrorKind::Full,
        0x8007_04C7 => PortableErrorKind::Cancelled,
        _ => PortableErrorKind::Other,
    };
    let message = match kind {
        PortableErrorKind::Disconnected => {
            "The device was disconnected or stopped responding".to_string()
        }
        PortableErrorKind::AccessDenied => {
            format!("{context}: access was denied. Unlock the device and allow file access")
        }
        PortableErrorKind::Full => format!("{context}: there is not enough space on the device"),
        _ => format!("{context}: {}", error.message()),
    };
    PortableError::new(kind, message)
}

fn com<T>(result: windows::core::Result<T>, context: &str) -> Result<T, PortableError> {
    result.map_err(|error| wpd_error(error, context))
}

fn manager() -> windows::core::Result<IPortableDeviceManager> {
    // SAFETY: CoCreateInstance takes the class and interface constants and returns an owned COM interface, which the caller checks.
    unsafe { CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) }
}

fn named_property(
    manager: &IPortableDeviceManager,
    device_id: &str,
    read: impl FnOnce(&IPortableDeviceManager, PCWSTR, PWSTR, *mut u32) -> windows::core::Result<()>,
) -> Option<String> {
    let device_id = pwsz(device_id);
    let mut buffer = vec![0u16; 512];
    let mut length = buffer.len() as u32;
    let result = read(
        manager,
        PCWSTR(device_id.as_ptr()),
        PWSTR::from_raw(buffer.as_mut_ptr()),
        &mut length,
    );
    result.ok()?;
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..end]).trim().to_string();
    (!value.is_empty()).then_some(value)
}

pub fn discover_devices() -> Result<Vec<PortableDevice>, PortableError> {
    let manager = com(manager(), "Could not start device discovery")?;
    com(
        // SAFETY: manager is the live IPortableDeviceManager from manager() above. RefreshDeviceList takes no pointers.
        unsafe { manager.RefreshDeviceList() },
        "Could not refresh portable devices",
    )?;
    let mut count = 0u32;
    com(
        // SAFETY: manager is live. A null list pointer asks only for the count, and count is a live out-parameter.
        unsafe { manager.GetDevices(ptr::null_mut(), &mut count) },
        "Could not enumerate portable devices",
    )?;
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > 1024 {
        return Err(PortableError::other(
            "Windows reported an unreasonable number of portable devices",
        ));
    }
    let mut ids = vec![PWSTR::null(); count as usize];
    com(
        // SAFETY: ids has count PWSTR slots sized from the count reported above, and the call writes no more than that.
        unsafe { manager.GetDevices(ids.as_mut_ptr(), &mut count) },
        "Could not enumerate portable devices",
    )?;

    let mut devices = Vec::with_capacity(count as usize);
    for id in ids.into_iter().take(count as usize) {
        // SAFETY: id is a COM-allocated PWSTR from GetDevices. take_string frees it exactly once.
        let device_id = unsafe { take_string(id) };
        if device_id.is_empty() {
            continue;
        }
        // SAFETY: manager is live, and the closure passes the buffer and length through unchanged. named_property owns the 512-unit buffer.
        let name = named_property(&manager, &device_id, |manager, id, buffer, length| unsafe {
            manager.GetDeviceFriendlyName(id, buffer, length)
        })
        .or_else(|| {
            // SAFETY: manager is live, and the closure passes the buffer and length through unchanged. named_property owns the 512-unit buffer.
            named_property(&manager, &device_id, |manager, id, buffer, length| unsafe {
                manager.GetDeviceDescription(id, buffer, length)
            })
        })
        .unwrap_or_else(|| "Portable device".into());
        let manufacturer =
            // SAFETY: manager is live, and the closure passes the buffer and length through unchanged. named_property owns the 512-unit buffer.
            named_property(&manager, &device_id, |manager, id, buffer, length| unsafe {
                manager.GetDeviceManufacturer(id, buffer, length)
            });
        devices.push(PortableDevice {
            id: device_id,
            name,
            manufacturer,
            kind: super::DeviceKind::Portable,
        });
    }
    Ok(devices)
}

struct DeviceConnection(IPortableDevice);

impl Drop for DeviceConnection {
    fn drop(&mut self) {
        // SAFETY: self.0 is the open device handle, closed once when the connection drops. Drop cannot report an error, so the result is ignored.
        let _ = unsafe { self.0.Close() };
    }
}

fn client_values(access: u32) -> windows::core::Result<IPortableDeviceValues> {
    let client: IPortableDeviceValues =
        // SAFETY: CoCreateInstance returns an owned values interface, which the ? operator checks.
        unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) }?;
    let client_name = pwsz("Drift");
    // SAFETY: client is the interface just created, and the values are set from NUL-terminated buffers that live for these calls. Each call is checked with ?.
    unsafe {
        client.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, access)?;
        client.SetUnsignedIntegerValue(
            &WPD_CLIENT_SHARE_MODE,
            FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0,
        )?;
        client.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(client_name.as_ptr()))?;
        client.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 0)?;
        client.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 2)?;
        client.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0)?;
    }
    Ok(client)
}

/// Open read-write, falling back to read-only for devices (cameras) that
/// refuse write access.
fn connect(device_id: &str) -> Result<DeviceConnection, PortableError> {
    let device_id = pwsz(device_id);
    let mut last_error = None;
    for access in [GENERIC_READ.0 | GENERIC_WRITE.0, GENERIC_READ.0] {
        let device: IPortableDevice = com(
            // SAFETY: CoCreateInstance returns an owned device interface, which com() checks.
            unsafe { CoCreateInstance(&PortableDevice, None, CLSCTX_INPROC_SERVER) },
            "Could not start device access",
        )?;
        let client = com(client_values(access), "Could not start device access")?;
        // SAFETY: device is live, device_id is NUL-terminated for the call, and client was built above. The connection is kept only on success.
        match unsafe { device.Open(PCWSTR(device_id.as_ptr()), &client) } {
            Ok(()) => return Ok(DeviceConnection(device)),
            Err(error) => last_error = Some(error),
        }
    }
    Err(wpd_error(
        last_error.unwrap_or_else(windows::core::Error::empty),
        "Could not open the device",
    ))
}

fn key_collection(keys: &[PROPERTYKEY]) -> windows::core::Result<IPortableDeviceKeyCollection> {
    let collection: IPortableDeviceKeyCollection =
        // SAFETY: CoCreateInstance returns an owned key collection, which the ? operator checks.
        unsafe { CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER) }?;
    for key in keys {
        // SAFETY: collection is live, and key is a reference into the input slice.
        unsafe { collection.Add(key)? };
    }
    Ok(collection)
}

const LISTING_KEYS: [PROPERTYKEY; 6] = [
    WPD_OBJECT_ID,
    WPD_OBJECT_NAME,
    WPD_OBJECT_CONTENT_TYPE,
    WPD_OBJECT_SIZE,
    WPD_FUNCTIONAL_OBJECT_CATEGORY,
    WPD_OBJECT_DATE_MODIFIED,
];

/// A `VT_LPWSTR` PROPVARIANT, the form WPD expects for object IDs.
fn lpwstr_variant(value: &str) -> PROPVARIANT {
    let wide = pwsz(value);
    // SAFETY: buffer is COM-allocated, sized for wide.len() UTF-16 units, and is checked for null before it is written.
    unsafe {
        let buffer = CoTaskMemAlloc(wide.len() * 2).cast::<u16>();
        if buffer.is_null() {
            return PROPVARIANT::new();
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len());
        let mut raw: windows::core::imp::PROPVARIANT = std::mem::zeroed();
        raw.Anonymous.Anonymous.vt = 31; // VT_LPWSTR
        raw.Anonymous.Anonymous.Anonymous.pwszVal = buffer;
        PROPVARIANT::from_raw(raw)
    }
}

fn object_id_collection(
    ids: &[String],
) -> Result<IPortableDevicePropVariantCollection, PortableError> {
    let collection: IPortableDevicePropVariantCollection = com(
        // SAFETY: CoCreateInstance returns an owned collection interface, which com() checks.
        unsafe {
            CoCreateInstance(
                &PortableDevicePropVariantCollection,
                None,
                CLSCTX_INPROC_SERVER,
            )
        },
        "Could not prepare the request",
    )?;
    for id in ids {
        let value = lpwstr_variant(id);
        com(
            // SAFETY: collection is live, and value is a live PROPVARIANT that outlives the call.
            unsafe { collection.Add(&value) },
            "Could not prepare the request",
        )?;
    }
    Ok(collection)
}

/// Convert an OLE automation date in local time to a `SystemTime`.
fn ole_date_to_system_time(date: f64) -> Option<SystemTime> {
    if !date.is_finite() || date <= 0.0 {
        return None;
    }
    // Days since 1899-12-30, local wall-clock time.
    let total_seconds = ((date - 25_569.0) * 86_400.0).round() as i64;
    let days = total_seconds.div_euclid(86_400);
    let seconds_of_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let local = windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: year as u16,
        wMonth: month as u16,
        wDayOfWeek: 0,
        wDay: day as u16,
        wHour: (seconds_of_day / 3600) as u16,
        wMinute: (seconds_of_day / 60 % 60) as u16,
        wSecond: (seconds_of_day % 60) as u16,
        wMilliseconds: 0,
    };
    let mut utc = local;
    // SAFETY: local is a valid SYSTEMTIME. A null pointer selects the local zone, and utc is a live out-parameter.
    let converted = unsafe {
        windows_sys::Win32::System::Time::TzSpecificLocalTimeToSystemTime(
            ptr::null(),
            &local,
            &mut utc,
        )
    };
    if converted == 0 {
        utc = local;
    }
    let days = days_from_civil(
        i64::from(utc.wYear),
        i64::from(utc.wMonth),
        i64::from(utc.wDay),
    );
    let seconds = days * 86_400
        + i64::from(utc.wHour) * 3600
        + i64::from(utc.wMinute) * 60
        + i64::from(utc.wSecond);
    u64::try_from(seconds)
        .ok()
        .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds))
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn variant_date(value: &PROPVARIANT) -> Option<f64> {
    let raw = value.as_raw();
    // SAFETY: value.as_raw() is a valid PROPVARIANT for this call. Only the vt tag is read before the date field.
    unsafe { (raw.Anonymous.Anonymous.vt == 7).then_some(raw.Anonymous.Anonymous.Anonymous.date) }
}

/// One listing row from an object's property values. `object_id` is used
/// when the values do not carry `WPD_OBJECT_ID`.
fn entry_from_values(
    values: &IPortableDeviceValues,
    object_id: Option<String>,
) -> Option<PortableEntry> {
    let object_id = match object_id {
        Some(id) => id,
        // SAFETY: values is a live IPortableDeviceValues, and the returned PWSTR is freed by take_string.
        None => unsafe { values.GetStringValue(&WPD_OBJECT_ID) }
            // SAFETY: values is a live IPortableDeviceValues, and the returned PWSTR is freed by take_string.
            .map(|value| unsafe { take_string(value) })
            .ok()?,
    };
    if object_id.is_empty() {
        return None;
    }
    // SAFETY: values is a live IPortableDeviceValues, and the returned PWSTR is freed by take_string.
    let name = unsafe { values.GetStringValue(&WPD_OBJECT_NAME) }
        // SAFETY: values is a live IPortableDeviceValues, and the returned PWSTR is freed by take_string.
        .map(|value| unsafe { take_string(value) })
        .unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    // SAFETY: values is live, and the getter returns a plain GUID value.
    let content_type = unsafe { values.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE) }.ok();
    // SAFETY: values is live, and the getter returns a plain GUID value.
    let functional_category = unsafe { values.GetGuidValue(&WPD_FUNCTIONAL_OBJECT_CATEGORY) }.ok();
    let is_storage = functional_category == Some(WPD_FUNCTIONAL_CATEGORY_STORAGE);
    let is_folder = is_storage
        || content_type.is_some_and(|kind| {
            kind == WPD_CONTENT_TYPE_FOLDER || kind == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT
        });
    let kind = match content_type {
        Some(kind) if kind == WPD_CONTENT_TYPE_IMAGE => "Image File",
        Some(kind) if kind == WPD_CONTENT_TYPE_AUDIO => "Audio File",
        Some(kind) if kind == WPD_CONTENT_TYPE_VIDEO => "Video File",
        Some(kind) if kind == WPD_CONTENT_TYPE_DOCUMENT => "Document",
        _ if is_storage => "Device Storage",
        _ if is_folder => "Folder",
        _ => "File",
    };
    // SAFETY: values is live, and the getter returns a plain value.
    let size = unsafe { values.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE) }.ok();
    // SAFETY: values is live, and the getter returns a plain value.
    let modified = unsafe { values.GetValue(&WPD_OBJECT_DATE_MODIFIED) }
        .ok()
        .as_ref()
        .and_then(variant_date)
        .and_then(ole_date_to_system_time);
    Some(PortableEntry {
        object_id,
        name,
        is_folder,
        size,
        kind: kind.into(),
        modified,
    })
}

enum BulkEvent {
    Rows(Vec<PortableEntry>),
    End(HRESULT),
}

#[implement(IPortableDevicePropertiesBulkCallback)]
struct BulkCallback(Mutex<mpsc::Sender<BulkEvent>>);

#[allow(non_snake_case)]
impl IPortableDevicePropertiesBulkCallback_Impl for BulkCallback_Impl {
    fn OnStart(&self, _context: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnProgress(
        &self,
        _context: *const GUID,
        results: Option<&IPortableDeviceValuesCollection>,
    ) -> windows::core::Result<()> {
        let Some(results) = results else {
            return Ok(());
        };
        let mut count = 0u32;
        // SAFETY: results is live, and count is a live u32 out-parameter.
        unsafe { results.GetCount(&mut count as *mut u32 as *const u32)? };
        let mut rows = Vec::with_capacity(count as usize);
        for index in 0..count {
            // SAFETY: results is live, and index is below the count read above.
            if let Ok(values) = unsafe { results.GetAt(index) } {
                if let Some(entry) = entry_from_values(&values, None) {
                    rows.push(entry);
                }
            }
        }
        if let Ok(sender) = self.0.lock() {
            let _ = sender.send(BulkEvent::Rows(rows));
        }
        Ok(())
    }

    fn OnEnd(&self, _context: *const GUID, status: HRESULT) -> windows::core::Result<()> {
        if let Ok(sender) = self.0.lock() {
            let _ = sender.send(BulkEvent::End(status));
        }
        Ok(())
    }
}

pub struct WpdBackend;

impl PortableBackend for WpdBackend {
    fn discover(&self) -> Result<Vec<PortableDevice>, PortableError> {
        let _apartment = ComApartment::initialize()?;
        discover_devices()
    }

    fn open(&self, device_id: &str) -> Result<Box<dyn PortableSession>, PortableError> {
        let apartment = ComApartment::initialize()?;
        let connection = connect(device_id)?;
        let content = com(
            // SAFETY: connection.0 is the device interface from connect() above, and it is checked with com().
            unsafe { connection.0.Content() },
            "Could not open the device",
        )?;
        // SAFETY: properties was obtained from content above, and the ? operator checks the result.
        let properties = com(unsafe { content.Properties() }, "Could not open the device")?;
        Ok(Box::new(WpdSession {
            content,
            properties,
            caps: None,
            connection,
            _apartment: apartment,
        }))
    }
}

/// Fields drop in order: interfaces, then the connection (which closes the
/// device), then the COM apartment.
struct WpdSession {
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    caps: Option<DeviceCaps>,
    connection: DeviceConnection,
    _apartment: ComApartment,
}

impl WpdSession {
    fn child_ids(&self, parent: &str) -> Result<Vec<String>, PortableError> {
        let parent = pwsz(parent);
        let enumerator = com(
            // SAFETY: self.content is the live content interface. parent is NUL-terminated for the call, and the enumerator it returns is owned and checked.
            unsafe { self.content.EnumObjects(0, PCWSTR(parent.as_ptr()), None) },
            "Could not list the folder",
        )?;
        let mut ids = Vec::new();
        loop {
            let mut batch = vec![PWSTR::null(); 256];
            let mut fetched = 0u32;
            // SAFETY: enumerator is live. batch has 256 slots whose count is passed, and fetched is a live out-parameter.
            let status = unsafe { enumerator.Next(&mut batch, &mut fetched) };
            if status.0 < 0 {
                return Err(wpd_error(status.into(), "Could not list the folder"));
            }
            if fetched == 0 {
                break;
            }
            ids.extend(
                batch
                    .into_iter()
                    .take(fetched as usize)
                    // SAFETY: each id is a COM-allocated PWSTR written by Next above. take_string frees it once, and only the first fetched entries are taken.
                    .map(|id| unsafe { take_string(id) })
                    .filter(|id| !id.is_empty()),
            );
        }
        Ok(ids)
    }

    /// One `GetObjectPropList` round trip for the whole folder where the
    /// driver supports it. Returns false when bulk reads are unavailable and
    /// nothing was delivered.
    fn list_bulk(
        &self,
        ids: &[String],
        keys: &IPortableDeviceKeyCollection,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<bool, PortableError> {
        let Ok(bulk) = self.properties.cast::<IPortableDevicePropertiesBulk>() else {
            return Ok(false);
        };
        let collection = object_id_collection(ids)?;
        let (sender, receiver) = mpsc::channel();
        let callback: IPortableDevicePropertiesBulkCallback =
            BulkCallback(Mutex::new(sender)).into();
        let Ok(context) =
            // SAFETY: collection and keys are live for the call. callback is a local that outlives the operation: this function returns only after End, or after Cancel on timeout.
            (unsafe { bulk.QueueGetValuesByObjectList(&collection, keys, &callback) })
        else {
            return Ok(false);
        };
        // SAFETY: bulk is live, and context is the cookie QueueGetValuesByObjectList returned.
        if unsafe { bulk.Start(&context) }.is_err() {
            return Ok(false);
        }
        let mut delivered = false;
        let mut pending = Vec::new();
        loop {
            match receiver.recv_timeout(BULK_TIMEOUT) {
                Ok(BulkEvent::Rows(rows)) => {
                    pending.extend(rows);
                    while pending.len() >= LISTING_CHUNK {
                        let rest = pending.split_off(LISTING_CHUNK);
                        on_chunk(std::mem::replace(&mut pending, rest));
                        delivered = true;
                    }
                }
                Ok(BulkEvent::End(status)) => {
                    if !pending.is_empty() {
                        on_chunk(std::mem::take(&mut pending));
                        delivered = true;
                    }
                    if status.is_ok() {
                        return Ok(true);
                    }
                    if delivered {
                        return Err(wpd_error(status.into(), "Could not list the folder"));
                    }
                    return Ok(false);
                }
                Err(_) => {
                    // SAFETY: bulk is live, and context is the cookie from the queue call above, which Cancel accepts.
                    let _ = unsafe { bulk.Cancel(&context) };
                    return Err(PortableError::disconnected());
                }
            }
        }
    }

    fn list_each(
        &self,
        ids: &[String],
        keys: &IPortableDeviceKeyCollection,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<(), PortableError> {
        let mut pending = Vec::new();
        for id in ids {
            let wide = pwsz(id);
            // SAFETY: self.properties is live. wide is NUL-terminated and lives for the call, and keys is passed unchanged.
            match unsafe { self.properties.GetValues(PCWSTR(wide.as_ptr()), keys) } {
                Ok(values) => {
                    if let Some(entry) = entry_from_values(&values, Some(id.clone())) {
                        pending.push(entry);
                    }
                }
                Err(error) => {
                    let error = wpd_error(error, "Could not read an item");
                    if error.kind == PortableErrorKind::Disconnected {
                        return Err(error);
                    }
                }
            }
            if pending.len() >= LISTING_CHUNK {
                on_chunk(std::mem::take(&mut pending));
            }
        }
        if !pending.is_empty() {
            on_chunk(pending);
        }
        Ok(())
    }

    fn values() -> Result<IPortableDeviceValues, PortableError> {
        com(
            // SAFETY: CoCreateInstance returns an owned values interface, which com() checks.
            unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) },
            "Could not prepare the request",
        )
    }
}

impl PortableSession for WpdSession {
    fn list(
        &mut self,
        parent: &str,
        on_chunk: &mut dyn FnMut(Vec<PortableEntry>),
    ) -> Result<(), PortableError> {
        let ids = self.child_ids(parent)?;
        if ids.is_empty() {
            return Ok(());
        }
        let keys = com(
            key_collection(&LISTING_KEYS),
            "Could not prepare the request",
        )?;
        if self.list_bulk(&ids, &keys, on_chunk)? {
            return Ok(());
        }
        self.list_each(&ids, &keys, on_chunk)
    }

    fn storage_info(&mut self, storage_object_id: &str) -> Result<StorageInfo, PortableError> {
        let keys = com(
            key_collection(&[
                WPD_STORAGE_ACCESS_CAPABILITY,
                WPD_STORAGE_CAPACITY,
                WPD_STORAGE_FREE_SPACE_IN_BYTES,
                WPD_STORAGE_MAX_OBJECT_SIZE,
            ]),
            "Could not prepare the request",
        )?;
        let id = pwsz(storage_object_id);
        let values = com(
            // SAFETY: self.properties is live. id is NUL-terminated for the call, and keys lives for the call.
            unsafe { self.properties.GetValues(PCWSTR(id.as_ptr()), &keys) },
            "Could not read the storage",
        )?;
        // SAFETY: values is the live interface returned by GetValues above.
        let access = match unsafe { values.GetUnsignedIntegerValue(&WPD_STORAGE_ACCESS_CAPABILITY) }
        {
            Ok(value)
                if value as i32
                    == WPD_STORAGE_ACCESS_CAPABILITY_READ_ONLY_WITHOUT_OBJECT_DELETION.0 =>
            {
                StorageAccess::ReadOnly
            }
            Ok(value)
                if value as i32
                    == WPD_STORAGE_ACCESS_CAPABILITY_READ_ONLY_WITH_OBJECT_DELETION.0 =>
            {
                StorageAccess::ReadOnlyWithDelete
            }
            _ => StorageAccess::ReadWrite,
        };
        // SAFETY: values is live for as long as the closure is used, and key is a reference to a PROPERTYKEY.
        let read = |key: &PROPERTYKEY| unsafe { values.GetUnsignedLargeIntegerValue(key) }.ok();
        Ok(StorageInfo {
            access,
            capacity: read(&WPD_STORAGE_CAPACITY),
            free_bytes: read(&WPD_STORAGE_FREE_SPACE_IN_BYTES),
            max_object_size: read(&WPD_STORAGE_MAX_OBJECT_SIZE).filter(|size| *size > 0),
        })
    }

    fn caps(&mut self) -> DeviceCaps {
        if let Some(caps) = self.caps {
            return caps;
        }
        let mut caps = DeviceCaps::default();
        // SAFETY: self.connection.0 is the live device interface. Capabilities returns an owned interface.
        if let Ok(capabilities) = unsafe { self.connection.0.Capabilities() } {
            // SAFETY: capabilities is the live interface from above.
            if let Ok(commands) = unsafe { capabilities.GetSupportedCommands() } {
                let mut count = 0u32;
                // SAFETY: commands is live, and count is a live u32 out-parameter.
                if unsafe { commands.GetCount(&mut count as *mut u32 as *const u32) }.is_ok() {
                    for index in 0..count {
                        let mut key = PROPERTYKEY::default();
                        // SAFETY: commands is live, index is below the count above, and key is a live PROPERTYKEY out-parameter.
                        if unsafe {
                            commands
                                .GetAt(index, &mut key as *mut PROPERTYKEY as *const PROPERTYKEY)
                        }
                        .is_ok()
                            && key == WPD_COMMAND_OBJECT_MANAGEMENT_MOVE_OBJECTS
                        {
                            caps.move_objects = true;
                        }
                    }
                }
            }
            // SAFETY: capabilities is live. The returned options interface is checked before use.
            if let Ok(options) = unsafe {
                capabilities.GetCommandOptions(&WPD_COMMAND_OBJECT_MANAGEMENT_DELETE_OBJECTS)
            } {
                // SAFETY: options is live, and the key is a WPD constant that GetBoolValue reads.
                caps.recursive_delete = unsafe {
                    options.GetBoolValue(&WPD_OPTION_OBJECT_MANAGEMENT_RECURSIVE_DELETE_SUPPORTED)
                }
                .is_ok_and(|value| value.as_bool());
            }
        }
        self.caps = Some(caps);
        caps
    }

    fn read(&mut self, object_id: &str) -> Result<Box<dyn PortableRead + '_>, PortableError> {
        let resources: IPortableDeviceResources = com(
            // SAFETY: self.content is live, and Transfer returns an owned resources interface, which com() checks.
            unsafe { self.content.Transfer() },
            "Could not read the file",
        )?;
        let id = pwsz(object_id);
        let mut stream = None;
        let mut optimal = 0u32;
        com(
            // SAFETY: resources is live. id is NUL-terminated for the call, and stream and optimal are live out-parameters.
            unsafe {
                resources.GetStream(
                    PCWSTR(id.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut optimal,
                    &mut stream,
                )
            },
            "Could not read the file",
        )?;
        let stream =
            stream.ok_or_else(|| PortableError::other("Windows returned no data stream"))?;
        Ok(Box::new(WpdReader {
            stream,
            chunk: (optimal as usize).clamp(MIN_TRANSFER_CHUNK, MAX_TRANSFER_CHUNK),
        }))
    }

    fn create_file(
        &mut self,
        parent: &str,
        name: &str,
        size: u64,
    ) -> Result<Box<dyn PortableWrite + '_>, PortableError> {
        let values = Self::values()?;
        let parent_w = pwsz(parent);
        let name_w = pwsz(name);
        let format = format_for(name);
        com(
            // SAFETY: values is live. The parent and name buffers are NUL-terminated and live for these calls, and each Set call is checked with ?.
            (|| unsafe {
                values.SetStringValue(&WPD_OBJECT_PARENT_ID, PCWSTR(parent_w.as_ptr()))?;
                values.SetStringValue(&WPD_OBJECT_NAME, PCWSTR(name_w.as_ptr()))?;
                values.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, PCWSTR(name_w.as_ptr()))?;
                values.SetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE, size)?;
                values.SetGuidValue(&WPD_OBJECT_FORMAT, &format)?;
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE)
            })(),
            "Could not prepare the file",
        )?;
        let mut stream = None;
        let mut optimal = 0u32;
        com(
            // SAFETY: self.content is live. values is the prepared interface, and stream and optimal are live out-parameters.
            unsafe {
                self.content.CreateObjectWithPropertiesAndData(
                    &values,
                    &mut stream,
                    &mut optimal,
                    ptr::null_mut(),
                )
            },
            &format!("Could not create {name}"),
        )?;
        let stream =
            stream.ok_or_else(|| PortableError::other("Windows returned no data stream"))?;
        Ok(Box::new(WpdWriter {
            stream,
            chunk: (optimal as usize).clamp(MIN_TRANSFER_CHUNK, MAX_TRANSFER_CHUNK),
        }))
    }

    fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, PortableError> {
        let values = Self::values()?;
        let parent_w = pwsz(parent);
        let name_w = pwsz(name);
        com(
            // SAFETY: values is live. The parent and name buffers are NUL-terminated and live for these calls, and each Set call is checked with ?.
            (|| unsafe {
                values.SetStringValue(&WPD_OBJECT_PARENT_ID, PCWSTR(parent_w.as_ptr()))?;
                values.SetStringValue(&WPD_OBJECT_NAME, PCWSTR(name_w.as_ptr()))?;
                values.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, PCWSTR(name_w.as_ptr()))?;
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER)?;
                values.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_PROPERTIES_ONLY)
            })(),
            "Could not prepare the folder",
        )?;
        let mut id = PWSTR::null();
        com(
            // SAFETY: self.content is live, values is the prepared interface, and id is a live PWSTR out-parameter that take_string frees.
            unsafe {
                self.content
                    .CreateObjectWithPropertiesOnly(&values, &mut id)
            },
            &format!("Could not create {name}"),
        )?;
        // SAFETY: id was written by CreateObjectWithPropertiesOnly above and is COM-allocated. take_string frees it once.
        Ok(unsafe { take_string(id) })
    }

    fn delete(&mut self, object_id: &str, recursive: bool) -> Result<(), PortableError> {
        let collection = object_id_collection(&[object_id.to_string()])?;
        let options = if recursive {
            PORTABLE_DEVICE_DELETE_WITH_RECURSION
        } else {
            PORTABLE_DEVICE_DELETE_NO_RECURSION
        };
        com(
            // SAFETY: self.content is live. collection is live, and the options value is a plain u32.
            unsafe {
                self.content
                    .Delete(options.0 as u32, &collection, ptr::null_mut())
            },
            "Could not delete the item",
        )
    }

    fn rename(&mut self, object_id: &str, name: &str) -> Result<String, PortableError> {
        let id = pwsz(object_id);
        let name_w = pwsz(name);
        // Android exposes the file name as ORIGINAL_FILE_NAME; other devices
        // only accept NAME.
        let mut last = None;
        for key in [WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_NAME] {
            let values = Self::values()?;
            com(
                // SAFETY: values is live, key is a live PROPERTYKEY from the array, and name_w is NUL-terminated for the call.
                unsafe { values.SetStringValue(&key, PCWSTR(name_w.as_ptr())) },
                "Could not prepare the rename",
            )?;
            // SAFETY: self.properties is live, id is NUL-terminated for the call, and values is live.
            match unsafe { self.properties.SetValues(PCWSTR(id.as_ptr()), &values) } {
                // SAFETY: results is the interface SetValues returned, and key is a live PROPERTYKEY.
                Ok(results) => match unsafe { results.GetErrorValue(&key) } {
                    Ok(status) if status.is_err() => {
                        last = Some(wpd_error(status.into(), "Could not rename the item"))
                    }
                    _ => return Ok(object_id.to_string()),
                },
                Err(error) => last = Some(wpd_error(error, "Could not rename the item")),
            }
        }
        Err(last.unwrap_or_else(|| PortableError::other("Could not rename the item")))
    }

    fn move_object(&mut self, object_id: &str, destination: &str) -> Result<String, PortableError> {
        let collection = object_id_collection(&[object_id.to_string()])?;
        let destination = pwsz(destination);
        com(
            // SAFETY: self.content is live. collection is the object list built above, and destination is NUL-terminated for the call.
            unsafe {
                self.content
                    .Move(&collection, PCWSTR(destination.as_ptr()), ptr::null_mut())
            },
            "Could not move the item",
        )?;
        // WPD object IDs survive a move.
        Ok(object_id.to_string())
    }
}

fn format_for(name: &str) -> GUID {
    let extension = std::path::Path::new(name)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" => WPD_OBJECT_FORMAT_EXIF,
        "png" => WPD_OBJECT_FORMAT_PNG,
        "mp4" | "m4v" => WPD_OBJECT_FORMAT_MP4,
        "mp3" => WPD_OBJECT_FORMAT_MP3,
        _ => WPD_OBJECT_FORMAT_UNSPECIFIED,
    }
}

struct WpdReader {
    stream: IStream,
    chunk: usize,
}

impl PortableRead for WpdReader {
    fn read_chunk(&mut self, buffer: &mut [u8]) -> Result<usize, PortableError> {
        let mut read = 0u32;
        // SAFETY: self.stream is live. buffer is a live slice whose length is passed, and read is a live out-parameter.
        unsafe {
            self.stream
                .Read(
                    buffer.as_mut_ptr().cast(),
                    buffer.len().min(u32::MAX as usize) as u32,
                    Some(&mut read),
                )
                .ok()
                .map_err(|error| wpd_error(error, "Could not read the file"))?;
        }
        Ok(read as usize)
    }

    fn chunk_size(&self) -> usize {
        self.chunk
    }
}

struct WpdWriter {
    stream: IStream,
    chunk: usize,
}

impl PortableWrite for WpdWriter {
    fn write_chunk(&mut self, mut data: &[u8]) -> Result<(), PortableError> {
        while !data.is_empty() {
            let mut written = 0u32;
            // SAFETY: self.stream is live. data is a live slice whose length is passed, and written is a live out-parameter.
            unsafe {
                self.stream
                    .Write(
                        data.as_ptr().cast(),
                        data.len().min(u32::MAX as usize) as u32,
                        Some(&mut written),
                    )
                    .ok()
                    .map_err(|error| wpd_error(error, "Could not write the file"))?;
            }
            if written == 0 {
                return Err(PortableError::other("The device accepted no data"));
            }
            data = &data[written as usize..];
        }
        Ok(())
    }

    fn chunk_size(&self) -> usize {
        self.chunk
    }

    fn commit(self: Box<Self>) -> Result<String, PortableError> {
        com(
            // SAFETY: self.stream is live, and Commit takes a plain flag.
            unsafe { self.stream.Commit(STGC_DEFAULT) },
            "Could not finish the file",
        )?;
        let data_stream: IPortableDeviceDataStream =
            com(self.stream.cast(), "Could not finish the file")?;
        let id = com(
            // SAFETY: data_stream is the interface cast from self.stream above and is live.
            unsafe { data_stream.GetObjectID() },
            "Could not finish the file",
        )?;
        // SAFETY: id was returned by GetObjectID and is COM-allocated. take_string frees it once.
        Ok(unsafe { take_string(id) })
    }

    fn revert(self: Box<Self>) {
        // SAFETY: self.stream is live, and Revert takes no pointers. The result is ignored because drop cannot report an error.
        let _ = unsafe { self.stream.Revert() };
    }
}

/// Read a bounded preview resource for a portable object.
pub fn read_preview_bytes(
    target: &PortableItemRef,
    max_bytes: usize,
    prefer_thumbnail: bool,
) -> Result<(Vec<u8>, bool), PortableError> {
    let _apartment = ComApartment::initialize()?;
    let connection = connect(&target.device_id)?;
    let content: IPortableDeviceContent =
        // SAFETY: connection.0 is the live device interface from connect() above.
        unsafe { connection.0.Content() }.map_err(windows_error)?;
    let resources: IPortableDeviceResources =
        // SAFETY: content is live from the call above, and Transfer returns an owned interface.
        unsafe { content.Transfer() }.map_err(windows_error)?;
    let object_id = pwsz(&target.object_id);

    if prefer_thumbnail {
        if let Ok((bytes, false)) = read_resource(
            &resources,
            PCWSTR(object_id.as_ptr()),
            &WPD_RESOURCE_THUMBNAIL,
            max_bytes,
        ) {
            if !bytes.is_empty() {
                return Ok((bytes, false));
            }
        }
    }

    read_resource(
        &resources,
        PCWSTR(object_id.as_ptr()),
        &WPD_RESOURCE_DEFAULT,
        max_bytes,
    )
    .map_err(|error| {
        PortableError::other(format!(
            "Could not read {} from {}: {error}",
            target.name, target.device_name
        ))
    })
}

/// A Windows call failed. The message is the Windows error text, as before.
fn windows_error(error: windows::core::Error) -> PortableError {
    PortableError::other(error.to_string())
}

fn read_resource(
    resources: &IPortableDeviceResources,
    object_id: PCWSTR,
    resource: &PROPERTYKEY,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), PortableError> {
    let mut stream = None;
    let mut optimal_buffer_size = 0;
    // SAFETY: resources is live. object_id is NUL-terminated for the call, resource is a live PROPERTYKEY, and stream and optimal_buffer_size are live out-parameters.
    unsafe {
        resources
            .GetStream(
                object_id,
                resource,
                STGM_READ.0,
                &mut optimal_buffer_size,
                &mut stream,
            )
            .map_err(windows_error)?;
    }
    let stream =
        stream.ok_or_else(|| PortableError::other("Windows returned no resource stream"))?;
    read_stream_limited(&stream, max_bytes)
}

fn read_stream_limited(
    stream: &IStream,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), PortableError> {
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let remaining = max_bytes.saturating_sub(bytes.len());
        let request_len = buffer.len().min(remaining.saturating_add(1)).max(1);
        let mut read = 0u32;
        // SAFETY: stream is the live IStream from GetStream above. buffer is a live slice, and request_len is passed as its usable length.
        unsafe {
            stream
                .Read(
                    buffer.as_mut_ptr().cast(),
                    request_len as u32,
                    Some(&mut read),
                )
                .ok()
                .map_err(windows_error)?;
        }
        let received = (read as usize).min(request_len);
        if received == 0 {
            return Ok((bytes, false));
        }
        let accepted = received.min(remaining);
        bytes.extend_from_slice(&buffer[..accepted]);
        if accepted < received {
            return Ok((bytes, true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{civil_from_days, days_from_civil};

    /// GPUI's UI thread is a single-threaded apartment. Device access from
    /// it (staging a drag for another app) must not fail on COM setup.
    #[test]
    fn device_access_starts_on_a_single_threaded_apartment() {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        std::thread::spawn(|| {
            // SAFETY: CoInitializeEx takes no pointers. The result is checked by the assertion below, and only a success is balanced.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .unwrap();
            let apartment = super::ComApartment::initialize();
            assert!(apartment.is_ok());
            drop(apartment);
            // The thread's own apartment is still there to release.
            // SAFETY: This CoUninitialize balances the CoInitializeEx on this spawned thread, which the assertion above confirmed.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }

    #[test]
    fn civil_day_conversions_round_trip() {
        for days in [-1, 0, 1, 18_000, 19_723, 20_000, 60_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
    }

    /// Exercise real discovery and storage enumeration without making
    /// ordinary CI depend on an attached phone.
    #[test]
    #[ignore = "requires an attached, unlocked Android MTP device"]
    fn reads_storage_listing_from_attached_wpd_device() {
        use super::super::PortableBackend;
        std::thread::spawn(|| {
            let backend = super::WpdBackend;
            let devices = backend.discover().expect("WPD discovery should succeed");
            let device = devices
                .first()
                .expect("a WPD device must be attached for this integration test");
            let mut session = backend.open(&device.id).expect("device should open");
            let mut entries = Vec::new();
            session
                .list("DEVICE", &mut |chunk| entries.extend(chunk))
                .expect("WPD root enumeration failed");
            assert!(
                entries.iter().any(|entry| entry.is_folder),
                "the device root should expose at least one browsable storage object"
            );
            let storage = &entries[0];
            let info = session
                .storage_info(&storage.object_id)
                .expect("storage info");
            eprintln!("{} {:?} {:?}", storage.name, info, session.caps());
        })
        .join()
        .expect("WPD integration test worker should not panic");
    }

    /// Round-trip create, read, rename and delete in `Download/DriftTest`.
    /// Opt in with `DRIFT_WPD_WRITE_TEST=1`; it changes the attached phone.
    #[test]
    #[ignore = "writes to an attached Android MTP device"]
    fn writes_reads_renames_and_deletes_on_attached_wpd_device() {
        use super::super::{PortableBackend, PortableSession};
        if std::env::var("DRIFT_WPD_WRITE_TEST").as_deref() != Ok("1") {
            eprintln!("set DRIFT_WPD_WRITE_TEST=1 to run");
            return;
        }
        std::thread::spawn(|| {
            let backend = super::WpdBackend;
            let device = backend.discover().unwrap().into_iter().next().unwrap();
            let mut session = backend.open(&device.id).unwrap();
            let find = |session: &mut Box<dyn PortableSession>, parent: &str, name: &str| {
                let mut found = None;
                session
                    .list(parent, &mut |chunk| {
                        if let Some(entry) = chunk.into_iter().find(|entry| entry.name == name) {
                            found = Some(entry.object_id);
                        }
                    })
                    .unwrap();
                found
            };
            let mut storages = Vec::new();
            session
                .list("DEVICE", &mut |chunk| storages.extend(chunk))
                .unwrap();
            let storage = storages[0].object_id.clone();
            let download = find(&mut session, &storage, "Download").expect("Download folder");
            let folder = match find(&mut session, &download, "DriftTest") {
                Some(id) => id,
                None => session.create_folder(&download, "DriftTest").unwrap(),
            };
            let payload: Vec<u8> = (0..3_000_000u32).map(|index| (index % 251) as u8).collect();
            let started = std::time::Instant::now();
            let mut writer = session
                .create_file(&folder, "drift-roundtrip.bin", payload.len() as u64)
                .unwrap();
            for chunk in payload.chunks(writer.chunk_size()) {
                writer.write_chunk(chunk).unwrap();
            }
            let id = writer.commit().unwrap();
            eprintln!("wrote {} bytes in {:?}", payload.len(), started.elapsed());
            let started = std::time::Instant::now();
            let mut reader = session.read(&id).unwrap();
            let mut buffer = vec![0u8; reader.chunk_size()];
            let mut read_back = Vec::new();
            loop {
                let count = reader.read_chunk(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                read_back.extend_from_slice(&buffer[..count]);
            }
            drop(reader);
            eprintln!("read {} bytes in {:?}", read_back.len(), started.elapsed());
            assert_eq!(read_back, payload);
            session.rename(&id, "drift-renamed.bin").unwrap();
            assert!(find(&mut session, &folder, "drift-renamed.bin").is_some());
            session.delete(&id, false).unwrap();
            assert!(find(&mut session, &folder, "drift-renamed.bin").is_none());
        })
        .join()
        .unwrap();
    }
}
