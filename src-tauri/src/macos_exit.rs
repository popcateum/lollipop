//! Tao 0.37 has applicationWillTerminate but no applicationShouldTerminate.
//! Supply the missing delegate method so Dock Quit, Cmd+Q and logout wait for
//! the same confirmation/cleanup as the UI. Remove when upstream supports it:
//! https://github.com/tauri-apps/tauri/issues/12978
use crate::{lifecycle, Desktop};
use anyhow::{Context, Result};
use objc2::{
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel, MainThreadMarker,
};
use objc2_app_kit::NSApplication;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use tauri::{AppHandle, Manager};

static APP: OnceLock<AppHandle> = OnceLock::new();
static PENDING: AtomicBool = AtomicBool::new(false);

unsafe extern "C-unwind" fn should_terminate(
    _this: *mut AnyObject,
    _selector: Sel,
    _sender: *mut AnyObject,
) -> usize {
    // NSApplicationTerminateReply uses NSUInteger on supported 64-bit Macs.
    let Some(app) = APP.get() else { return 1 }; // NSTerminateNow
    if app
        .state::<Desktop>()
        .lifecycle
        .allow_exit
        .load(Ordering::Acquire)
    {
        return 1;
    }
    if !PENDING.swap(true, Ordering::AcqRel) {
        let app = app.clone();
        // Queue from a worker so AppKit receives NSTerminateLater before any
        // confirmation result can call replyToApplicationShouldTerminate:.
        tauri::async_runtime::spawn(async move {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || lifecycle::request_exit(&handle));
        });
    }
    2 // NSTerminateLater
}

pub fn install(app: &AppHandle) -> Result<()> {
    let mtm =
        MainThreadMarker::new().context("macOS 종료 처리는 메인 스레드에서 등록해야 합니다")?;
    let nsapp = NSApplication::sharedApplication(mtm);
    let delegate = nsapp.delegate().context("macOS 앱 delegate가 없습니다")?;
    let delegate_object: &AnyObject = (*delegate).as_ref();
    let class = delegate_object.class();
    APP.set(app.clone())
        .map_err(|_| anyhow::anyhow!("macOS 종료 처리 중복 등록"))?;
    let selector = sel!(applicationShouldTerminate:);
    anyhow::ensure!(
        class.instance_method(selector).is_none(),
        "macOS 종료 delegate가 변경되어 호환성 확인이 필요합니다"
    );
    // Only add a missing method; never replace another delegate implementation.
    // The callback ABI is NSUInteger(id, SEL, id), encoded as Q@:@ on 64-bit Macs.
    let added = unsafe {
        objc2::ffi::class_addMethod(
            class as *const AnyClass as *mut AnyClass,
            selector,
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
                Imp,
            >(should_terminate),
            c"Q@:@".as_ptr(),
        )
    };
    anyhow::ensure!(
        added.as_bool(),
        "macOS 종료 delegate가 변경되어 호환성 확인이 필요합니다"
    );
    Ok(())
}

pub fn cancel(app: &AppHandle) {
    let _ = app.run_on_main_thread(|| {
        if PENDING.swap(false, Ordering::AcqRel) {
            NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
                .replyToApplicationShouldTerminate(false);
        }
    });
}

pub fn finish(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if PENDING.swap(false, Ordering::AcqRel) {
            NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
                .replyToApplicationShouldTerminate(true);
        } else {
            handle.exit(0);
        }
    });
}
