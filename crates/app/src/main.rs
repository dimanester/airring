//! AirRing: a Wi-Fi analyzer that draws the airspace as a ring (GUI entry
//! point).
//!
//! ```text
//! airring.exe                    watch the Wi-Fi airspace
//! airring.exe --cli [options]    headless scan (airring-engine's CLI)
//! ```
//!
//! This is the M0 skeleton: an empty window with the app icon. The channel
//! ring, the access point table, the signal history and the scan loop
//! arrive in later milestones (see SPEC.md).
//!
//! `--cli` is routed to `airring_engine::run_cli` before any window is
//! created; everything else starts the GUI.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod console;
mod icon_art;

use std::sync::Arc;

use eframe::egui;

const HELP: &str = "AirRing - a Wi-Fi analyzer that draws the airspace as a ring

usage: airring.exe                     watch the Wi-Fi airspace
       airring.exe --cli ...           headless scan; airring.exe --cli --help";

/// GPU setup, as in RingScan: a 2D view needs no discrete GPU, so prefer the
/// low-power adapter and ask wgpu's allocator for small memory blocks.
/// `WGPU_POWER_PREF` still overrides the adapter choice. On Windows only
/// the DX12 backend is compiled in; DX12 falls back to the WARP software
/// adapter on machines without a usable GPU.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
    use eframe::wgpu;
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let base = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..base(adapter)
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

fn main() -> eframe::Result {
    let raw: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if raw.iter().any(|a| a == "--cli") {
        let console = console::attach();
        let code = airring_engine::run_cli(&raw);
        console.finish();
        std::process::exit(code);
    }
    if raw
        .iter()
        .any(|a| matches!(a.as_str(), "--help" | "-h" | "/?"))
    {
        let console = console::attach();
        println!("{HELP}");
        console.finish();
        return Ok(());
    }
    if let Some(a) = raw.first() {
        let console = console::attach();
        eprintln!("airring: unexpected argument {a}\n\n{HELP}");
        console.finish();
        std::process::exit(2);
    }
    let icon = egui::IconData {
        rgba: icon_art::render(64),
        width: 64,
        height: 64,
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("AirRing")
        .with_app_id("AirRing")
        .with_inner_size([1360.0, 840.0])
        .with_min_inner_size([820.0, 560.0])
        .with_icon(Arc::new(icon));
    let native = eframe::NativeOptions {
        viewport,
        multisampling: 4,
        centered: true,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    let result = eframe::run_native("AirRing", native, Box::new(|_cc| Ok(Box::new(Skeleton))));
    if let Err(e) = &result {
        // A GUI-subsystem program has no visible stderr: say it in a box
        // (e.g. no usable Direct3D 12 adapter, not even WARP).
        fatal_message(&format!("AirRing could not start:\n\n{e}"));
    }
    result
}

/// The M0 placeholder window.
struct Skeleton;

impl eframe::App for Skeleton {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.heading(format!("AirRing {}", env!("CARGO_PKG_VERSION")));
            });
        });
    }
}

/// Shows a modal error message box (Windows) or prints to stderr.
fn fatal_message(text: &str) {
    eprintln!("airring: {text}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("AirRing"));
        // SAFETY: NUL-terminated UTF-16 strings, no owner window.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            )
        };
    }
}
