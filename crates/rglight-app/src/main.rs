// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod areas;
mod groups;
mod history;
mod openings;
mod plan;
mod polar;
mod project;
mod results;
mod report;
mod room;
mod selection;
mod snap;
mod standards;
mod view3d;

fn main() -> eframe::Result<()> {
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("RGLight")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 500.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "RGLight",
        options,
        Box::new(move |_cc| Ok(Box::new(app::RGLightApp::with_files(files)))),
    )
}

/// Use each platform's native graphics API: DirectX 12 on Windows, Metal on
/// macOS, Vulkan (then OpenGL) on Linux. Some Windows Vulkan drivers are
/// unstable, so Vulkan is not the default there. Setting `WGPU_BACKEND`
/// (`dx12`, `vulkan`, `metal`, `gl`) overrides this choice.
fn wgpu_options() -> eframe::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuSetup, wgpu::Backends};
    let mut options = eframe::WgpuConfiguration::default();
    if std::env::var_os("WGPU_BACKEND").is_none()
        && let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup
    {
        setup.instance_descriptor.backends = if cfg!(windows) {
            Backends::DX12
        } else if cfg!(target_os = "macos") {
            Backends::METAL
        } else {
            Backends::VULKAN | Backends::GL
        };
    }
    options
}
