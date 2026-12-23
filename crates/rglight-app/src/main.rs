// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod areas;
mod emergency;
mod floor;
mod database;
mod database_window;
mod quick;
mod display;
mod groups;
mod history;
mod obstructions;
mod openings;
mod plan;
mod polar;
mod project;
mod results;
mod report;
mod room;
mod selection;
mod site;
mod snap;
mod underlay;
mod standards;
mod sunlight;
mod year;
mod view3d;

fn main() -> eframe::Result<()> {
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("RGLight")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 500.0])
            .with_drag_and_drop(true)
            .with_icon(app_icon()),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "RGLight",
        options,
        Box::new(move |_cc| {
            let mut app = app::RGLightApp::with_files(files);
            app.database.mirror = true;
            Ok(Box::new(app))
        }),
    )
}

/// The window and taskbar icon (the same drawing as the installers use).
fn app_icon() -> eframe::egui::IconData {
    let decoder = png::Decoder::new(std::io::Cursor::new(
        include_bytes!("../../../assets/icon/png/rglight-256.png").as_slice(),
    ));
    let mut reader = decoder.read_info().expect("bundled icon is a valid PNG");
    let mut rgba = vec![0; reader.output_buffer_size().expect("icon size")];
    let info = reader.next_frame(&mut rgba).expect("bundled icon decodes");
    rgba.truncate(info.buffer_size());
    eframe::egui::IconData { rgba, width: info.width, height: info.height }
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
