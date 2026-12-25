//! NSH initializes ndk-context with the application context. Load classes
//! through that application's loader even on a worker attached by Rust.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use jni::{
    JavaVM,
    objects::{JByteArray, JClass, JObject, JString, JValue},
};
use nx_camera::{
    controller::{CameraStore, Platform},
    ptpip::SocketFactory,
};
use serde_json::{Value, json};
use std::{
    net::{SocketAddr, TcpStream},
    os::fd::{FromRawFd, OwnedFd},
};

pub struct Wifi;

fn with_radio<T>(
    operation: impl FnOnce(&mut jni::JNIEnv<'_>, &JObject<'_>, &JClass<'_>) -> jni::errors::Result<T>,
) -> Result<T> {
    let ctx = ndk_context::android_context();
    // SAFETY: NSH owns these process-lifetime handles. The borrowed global
    // context is never released here. JNI locals die with the attachment.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let application = unsafe { JObject::from_raw(ctx.context().cast()) };
    let result = env.with_local_frame(16, |e| -> jni::errors::Result<T> {
        let loader = e
            .call_method(
                &application,
                "getClassLoader",
                "()Ljava/lang/ClassLoader;",
                &[],
            )?
            .l()?;
        let name = e.new_string("org.znsh.radio.CameraRadio")?;
        let class = JClass::from(
            e.call_method(
                loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&name)],
            )?
            .l()?,
        );
        operation(e, &application, &class)
    });
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.context("Android radio library unavailable")
}

fn invoke(request: &Value) -> Result<Value> {
    let response = with_radio(|e, application, class| {
        let text = e.new_string(request.to_string())?;
        let output = JString::from(
            e.call_static_method(
                class,
                "command",
                "(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(application), JValue::Object(&text)],
            )?
            .l()?,
        );
        let response: String = e.get_string(&output)?.into();
        Ok(response)
    })?;
    let value: Value = serde_json::from_str(&response)?;
    if let Some(error) = value["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(value)
}

struct VideoLease(u64);
impl VideoLease {
    fn allowed(&self) -> bool {
        invoke(&json!({"operation":"directRunning","ticket":self.0}))
            .is_ok_and(|response| response["running"] == true)
    }
}
impl Drop for VideoLease {
    fn drop(&mut self) {
        let _ = invoke(&json!({"operation":"directStop","ticket":self.0}));
    }
}

fn direct_video(id: &str, edge: u32) -> Result<super::direct_video::Direct> {
    let response = invoke(&json!({"operation":"directOpen","id":id}))?;
    let fd: i32 = response["fd"]
        .as_u64()
        .context("Missing video descriptor")?
        .try_into()?;
    // SAFETY: DirectVideo.open transfers a distinct descriptor through detachFd.
    // The USB worker owns it for the entire libusb connection.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let lease = VideoLease(response["ticket"].as_u64().context("Missing USB grant")?);
    let descriptors = STANDARD.decode(
        response["descriptors"]
            .as_str()
            .context("Missing USB descriptors")?,
    )?;
    super::direct_video::Direct::start(fd, descriptors, edge, move || lease.allowed())
}

struct External;
impl nx_camera::live::FrameSource for External {
    fn next_frame(&mut self) -> Result<Option<nx_camera::live::Frame>> {
        let bytes = with_radio(|env, _, class| {
            let data = env
                .call_static_method(class, "externalFrame", "()[B", &[])?
                .l()?;
            if data.is_null() {
                return Ok(None);
            }
            env.convert_byte_array(JByteArray::from(data)).map(Some)
        })?;
        bytes.map(nx_camera::live::Frame::external).transpose()
    }
}
impl Drop for External {
    fn drop(&mut self) {
        let _ = invoke(&json!({"operation":"externalStop"}));
    }
}

struct CameraPipe;
impl CameraPipe {
    fn transfer(value: &Value) -> Result<Value> {
        invoke(value).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "USB connection lost. Check the cable and permissions.",
            )
            .into()
        })
    }
}
impl nx_camera::usb::UsbPipe for CameraPipe {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        Self::transfer(&json!({"operation":"usbWrite","bytes":STANDARD.encode(data)}))?;
        Ok(())
    }
    fn read(&mut self) -> Result<Vec<u8>> {
        let data = Self::transfer(&json!({"operation":"usbRead"}))?;
        Ok(STANDARD.decode(data["bytes"].as_str().context("USB read error")?)?)
    }
    fn interrupt(&mut self) -> Result<Option<Vec<u8>>> {
        let data = Self::transfer(&json!({"operation":"usbEvent"}))?;
        Ok(data["bytes"]
            .as_str()
            .map(|data| STANDARD.decode(data))
            .transpose()?)
    }
}
impl Drop for CameraPipe {
    fn drop(&mut self) {
        let _ = invoke(&json!({"operation":"usbClose"}));
    }
}

impl CameraStore for Wifi {
    fn request(&self, mut data: Value) -> Result<Value> {
        data["operation"] = json!("cameraStore");
        invoke(&data)
    }
}
impl Platform for Wifi {
    fn camera_store(&self) -> Option<&dyn CameraStore> {
        Some(self)
    }
    fn external(
        &self,
        id: &str,
        edge: u32,
    ) -> Result<Box<dyn nx_camera::live::FrameSource + Send>> {
        if id.starts_with("uvc:") {
            return Ok(Box::new(direct_video(id, edge)?));
        }
        invoke(&json!({"operation":"externalStart","id":id,"edge":edge}))?;
        Ok(Box::new(External))
    }
    fn usb(&self, device: u32) -> Result<Box<dyn nx_camera::ptp::Transport + Send>> {
        invoke(&json!({"operation":"usbOpen","device":device}))?;
        Ok(Box::new(nx_camera::usb::Usb::new(CameraPipe)))
    }
    fn conditions(&self) -> Value {
        invoke(&json!({"operation":"conditions"})).unwrap_or(Value::Null)
    }
    fn wifi(&self) -> bool {
        invoke(&json!({"operation":"network"})).is_ok_and(|v| v["wifi"] == true)
    }
    fn interval_service(&self, request: &Value) -> Result<Value> {
        let mut data = request.clone();
        data["operation"] = json!("intervalService");
        invoke(&data)
    }
    fn radio(&self, request: &Value) -> Result<Value> {
        ensure!(
            matches!(
                request["operation"].as_str(),
                Some(
                    "status"
                        | "updates"
                        | "permissions"
                        | "join"
                        | "release"
                        | "discover"
                        | "scan"
                        | "identify"
                        | "clock"
                        | "locate"
                        | "report"
                        | "pickMedia"
                        | "keepMedia"
                        | "storageSettings"
                        | "powerSettings"
                        | "notice"
                        | "recordMemo"
                        | "releaseMemo"
                        | "releaseMedia"
                        | "usbAccess"
                        | "usbList"
                        | "externalList"
                        | "directAccess"
                        | "transfer"
                        | "shooting"
                        | "finished"
                )
            ),
            "Internal operation"
        );
        invoke(request)
    }
}
impl SocketFactory for Wifi {
    fn connect(&self, addr: SocketAddr) -> Result<TcpStream> {
        let response =
            invoke(&json!({"operation":"socket","host":addr.ip().to_string(),"port":addr.port()}))?;
        let fd: i32 = response["fd"]
            .as_u64()
            .context("Camera network unavailable")?
            .try_into()?;
        // SAFETY: ParcelFileDescriptor.detachFd transfers one owned socket to us.
        Ok(unsafe { TcpStream::from_raw_fd(fd) })
    }
}

/// Use the same identity for selecting an offer and for checking its APK.
/// Avoid embedding a different build number in the native library on every release.
pub fn installed_product() -> Option<String> {
    let product = invoke(&json!({"operation":"installedProduct"})).ok()?;
    Some(product.to_string())
}

/// Only use the package manager's local, read-only base APK for range reuse.
pub fn package_path() -> Option<std::path::PathBuf> {
    with_radio(|env, application, _| {
        let path = JString::from(
            env.call_method(
                application,
                "getPackageCodePath",
                "()Ljava/lang/String;",
                &[],
            )?
            .l()?,
        );
        let text: String = env.get_string(&path)?.into();
        Ok(std::path::PathBuf::from(text))
    })
    .ok()
}
pub fn install(path: &std::path::Path, digest: &str, build: u64) -> nx_sync::Result<String> {
    let answer =
        invoke(&json!({"operation":"installRelease","path":path,"build":build,"digest":digest}))
            .map_err(|_| nx_sync::Error::Integrity)?;
    Ok(answer["message"]
        .as_str()
        .ok_or(nx_sync::Error::Unsupported)?
        .to_owned())
}

pub fn decode_still(path: &std::path::Path, edge: u32) -> Result<(std::path::PathBuf, (u32, u32))> {
    let result = invoke(&json!({"operation":"decodeStill","file":path,"edge":edge}))?;
    let dimension = |key: &str| {
        result[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|n| *n > 0)
            .context("Missing source dimensions")
    };
    Ok((
        result["path"]
            .as_str()
            .context("Image decoder unavailable")?
            .into(),
        (dimension("width")?, dimension("height")?),
    ))
}

// Runs on the scanner's HandlerThread. The raw frame stays out of the UI
// engine and camera event history. Only a validated result crosses back.
extern "system" fn symbol(
    env: jni::JNIEnv<'_>,
    _class: JClass<'_>,
    width: jni::sys::jint,
    height: jni::sys::jint,
    data: JByteArray<'_>,
    recovery: jni::sys::jboolean,
) -> jni::sys::jstring {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if env.get_array_length(&data).ok()? > 2_000_000 {
            return None;
        }
        let bytes = env.convert_byte_array(&data).ok()?;
        let parsed = if width == 0 && height == 0 && recovery == 0 {
            nx_sync::camera_tag(&bytes)
        } else {
            nx_sync::scan_luma(
                width.try_into().ok()?,
                height.try_into().ok()?,
                bytes,
                recovery != 0,
            )
        }
        .ok()?;
        Some(env.new_string(parsed.to_string()).ok()?.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or(std::ptr::null_mut())
}

pub fn scan(action: &str) -> String {
    let result = with_radio(|env, app, class| {
        if matches!(action, "recovery" | "camera" | "nfc") {
            env.register_native_methods(
                class,
                &[jni::NativeMethod {
                    name: "readSymbol".into(),
                    sig: "(II[BZ)Ljava/lang/String;".into(),
                    fn_ptr: symbol as *const () as *mut std::ffi::c_void,
                }],
            )?;
        }
        let action = env.new_string(action)?;
        let response = JString::from(
            env.call_static_method(
                class,
                "scanSymbol",
                "(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(app), JValue::Object(&action)],
            )?
            .l()?,
        );
        Ok(String::from(env.get_string(&response)?))
    });
    result.unwrap_or_else(|_| json!({"error":true}).to_string())
}

pub fn session_counts(enabled: bool, clear: bool) -> Option<nx_sync::SessionCounts> {
    let data =
        invoke(&json!({"operation":"sessionHealth","enabled":enabled,"clear":clear})).ok()?;
    serde_json::from_value(data).ok()
}
