#![cfg_attr(
    all(windows, feature = "desktop", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#[cfg(any(feature = "desktop", test))]
mod batch;
mod cli;
#[cfg(any(feature = "desktop", test))]
mod update;
mod worker;
use rtmp_check::logbook;

#[cfg(feature = "desktop")]
#[derive(Default)]
struct ActiveCheck(std::sync::Mutex<Option<(u32, tokio::sync::oneshot::Sender<()>)>>);

#[cfg(feature = "desktop")]
impl ActiveCheck {
    fn stop(&self, id: Option<u32>) -> bool {
        let mut slot = self.0.lock().unwrap();
        if let Some((_, cancel)) = slot.take_if(|(current, _)| id.is_none_or(|id| id == *current)) {
            let _ = cancel.send(());
            return true;
        }
        false
    }
}

#[cfg(feature = "desktop")]
#[tauri::command]
fn cancel_check(id: u32, active: tauri::State<'_, ActiveCheck>) -> bool {
    active.stop(Some(id))
}

#[cfg(feature = "desktop")]
#[tauri::command]
async fn check(
    id: u32,
    request: worker::Request,
    state: tauri::State<'_, update::Updater>,
    active: tauri::State<'_, ActiveCheck>,
) -> Result<serde_json::Value, &'static str> {
    let _busy = state.busy.try_lock().map_err(|_| "UPDATE_BUSY")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    *active.0.lock().unwrap() = Some((id, tx));
    let result = worker::launch(request, rx).await;
    active.0.lock().unwrap().take();
    if let Err(code) = &result {
        logbook::event(code, None)
    } else {
        logbook::event("CHECK_RETURNED", None)
    }
    result
}
#[cfg(feature = "desktop")]
#[tauri::command]
fn logs() -> Result<String, ()> {
    logbook::recent()
}
#[cfg(feature = "desktop")]
#[tauri::command]
fn ui_error(kind: String) {
    logbook::event(
        match kind.as_str() {
            "check" => "UI_CHECK_ERROR",
            "export" => "UI_EXPORT_ERROR",
            "promise" => "UI_PROMISE_ERROR",
            _ => "UI_ERROR",
        },
        None,
    )
}
#[cfg(feature = "desktop")]
#[tauri::command]
fn export_report(app: tauri::AppHandle, data: String) -> Result<(), ()> {
    use std::io::Write;
    use tauri::Manager;
    let path = app
        .path()
        .download_dir()
        .map_err(|_| ())?
        .join(format!("rtmp-{:016x}.json", rand::random::<u64>()));
    std::fs::File::create_new(path)
        .and_then(|mut f| f.write_all(data.as_bytes()))
        .map_err(|_| ())
}
fn main() {
    logbook::install();
    let arg = std::env::args_os().nth(1);
    if arg.as_deref() == Some(std::ffi::OsStr::new("--diagnostic-worker")) {
        std::process::exit(worker::run())
    }
    if arg.is_some() || !cfg!(feature = "desktop") {
        #[cfg(all(windows, feature = "desktop", not(debug_assertions)))]
        unsafe {
            #[link(name = "kernel32")]
            extern "system" {
                fn AttachConsole(process_id: u32) -> i32;
                fn GetStdHandle(which: u32) -> *mut std::ffi::c_void;
            }
            // Preserve redirected handles when launched by scripts.
            if GetStdHandle(-11i32 as u32).is_null() {
                AttachConsole(u32::MAX);
            }
        }
        cli::main()
    }
    #[cfg(feature = "desktop")]
    desktop()
}
#[cfg(feature = "desktop")]
fn desktop() {
    use tauri::Manager;
    logbook::event("DESKTOP_START", None);
    tauri::Builder::default()
        .manage(update::Updater::default())
        .manage(batch::Active::default())
        .manage(ActiveCheck::default())
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
            ) {
                window.state::<ActiveCheck>().stop(None);
            }
        })
        .invoke_handler(tauri::generate_handler![
            check,
            cancel_check,
            batch::preview_http,
            batch::run_http,
            batch::cancel_http,
            export_report,
            logs,
            ui_error,
            update::desktop::update_info,
            update::desktop::check_update,
            update::desktop::update_progress,
            update::desktop::install_update
        ])
        .run(tauri::generate_context!())
        .expect("RTMP Check startup failed")
}
