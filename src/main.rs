#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use rtmp_check::{builtin, diagnose, Options};
#[tauri::command]
async fn check(
    url: String,
    test: Option<String>,
    input: Option<String>,
    original: bool,
    confirmed: bool,
) -> serde_json::Value {
    let options = Options {
        push_url: url,
        test_url: test,
        input,
        allow_push_original: original,
        yes: confirmed,
        ..Default::default()
    };
    diagnose(options, &builtin()).await
}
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
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![check, export_report])
        .run(tauri::generate_context!())
        .expect("RTMP Check startup failed")
}
