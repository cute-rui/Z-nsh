//! NSH initializes ndk-context with the application context. Load classes
//! through that application's loader even on a worker attached by Rust.
use anyhow::{Context, Result, ensure};
use jni::{
    JavaVM,
    objects::{JClass, JObject, JString, JValue},
};
use nx_camera::{controller::Platform, ptpip::SocketFactory};
use serde_json::{Value, json};
use std::{
    net::{SocketAddr, TcpStream},
    os::fd::FromRawFd,
};

pub struct Wifi;

fn invoke(request: &Value) -> Result<Value> {
    let ctx = ndk_context::android_context();
    // SAFETY: NSH owns these process-lifetime handles. The borrowed global
    // context is never released here. JNI locals die with the attachment.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let application = unsafe { JObject::from_raw(ctx.context().cast()) };
    let result = env.with_local_frame(16, |e| -> jni::errors::Result<String> {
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
        let text = e.new_string(request.to_string())?;
        let output = JString::from(
            e.call_static_method(
                &class,
                "command",
                "(Landroid/content/Context;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&application), JValue::Object(&text)],
            )?
            .l()?,
        );
        let response: String = e.get_string(&output)?.into();
        Ok(response)
    });
    if result.is_err() {
        let _ = env.exception_clear();
    }
    let value: Value = serde_json::from_str(&result.context("Android radio library unavailable")?)?;
    if let Some(error) = value["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(value)
}

impl Platform for Wifi {
    fn wifi(&self) -> bool {
        invoke(&json!({"operation":"network"})).is_ok_and(|v| v["wifi"] == true)
    }
    fn radio(&self, request: &Value) -> Result<Value> {
        ensure!(request["operation"] != "socket", "Internal operation");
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
