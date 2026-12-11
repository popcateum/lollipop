// The SCM starts service_main on its own thread and delivers STOP/SHUTDOWN here.
use anyhow::{anyhow, Context, Result};
use lollipop_node_manager::ManagerClient;
use std::{ffi::OsString, path::PathBuf, sync::OnceLock, time::Duration};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

const NAME: &str = "LollipopNodeManager";
static PATHS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
define_windows_service!(ffi_service_main, service_main);

pub fn dispatch(root: PathBuf, binaries: PathBuf) -> Result<()> {
    PATHS
        .set((root, binaries))
        .map_err(|_| anyhow!("SCM already initialized"))?;
    service_dispatcher::start(NAME, ffi_service_main)?;
    Ok(())
}

fn service_main(_: Vec<OsString>) {
    let (signal, mut stop) = tokio::sync::watch::channel(false);
    let Ok(handle) = service_control_handler::register(NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = signal.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let report = |state, code, checkpoint| {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: ServiceExitCode::Win32(code),
            checkpoint,
            wait_hint: if checkpoint > 0 {
                Duration::from_secs(120)
            } else {
                Duration::ZERO
            },
            process_id: None,
        })
    };
    let mut run = || -> Result<()> {
        let (root, bins) = PATHS.get().context("missing service paths")?;
        report(ServiceState::StartPending, 0, 1)?;
        let runtime = tokio::runtime::Runtime::new()?;
        runtime.block_on(async {
            let mut supervisor =
                tokio::spawn(lollipop_node_manager::serve(root.clone(), bins.clone()));
            let client = ManagerClient::new(root.clone(), std::env::current_exe()?, bins.clone());
            report(ServiceState::Running, 0, 0)?;
            tokio::select! {
                result = &mut supervisor => result??,
                _ = stop.changed() => {
                    report(ServiceState::StopPending, 0, 1)?;
                    // An immediate STOP may arrive before serve() binds the local pipe.
                    for _ in 0..30 {
                        if supervisor.is_finished() || client.shutdown().await.is_ok() { break; }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    supervisor.await??;
                }
            };
            Ok(())
        })
    };
    let result = run();
    let _ = report(ServiceState::Stopped, if result.is_ok() { 0 } else { 1 }, 0);
}
