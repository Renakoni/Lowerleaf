#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod count;
mod editor;
mod i18n;
#[cfg(windows)]
use i18n::Text;
mod platform;
mod project;
mod tex;
mod typeset;

#[cfg(test)]
mod compile_acceptance;
#[cfg(test)]
mod mapping_tests;

#[cfg(windows)]
fn software(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    options.renderer = eframe::Renderer::Wgpu;
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, surface| {
        adapters
            .iter()
            .find(|adapter| {
                adapter.get_info().device_type == wgpu::DeviceType::Cpu
                    && surface.is_none_or(|s| adapter.is_surface_supported(s))
            })
            .cloned()
            .ok_or_else(|| Text::NoSoftwareDevice.get().to_owned())
    }));
    options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(setup);
    options
}

fn main() -> eframe::Result<()> {
    #[cfg(target_os = "macos")]
    platform::macos::initialize();
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    #[cfg(windows)]
    let projects = file.as_deref() == Some(std::path::Path::new("--overleaf"));
    #[cfg(not(windows))]
    let projects = false;
    // The window and graphics context can start while TeX Live locates the fonts.
    std::thread::spawn(app::fonts);
    let icon = image::load_from_memory(include_bytes!("../assets/lowerleaf.ico"))
        .expect("bundled icon")
        .into_rgba8();
    let options = eframe::NativeOptions {
        // With both backends enabled, eframe defaults to wgpu.
        renderer: eframe::Renderer::Glow,
        // On Wayland a blocking buffer swap can stall the next input or preview
        // until the compositor's next frame. Keep X11's normal swap interval.
        #[cfg(target_os = "linux")]
        vsync: !["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty())),
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(if projects {
                [840., 560.]
            } else {
                [1400., 840.]
            })
            .with_icon(eframe::egui::IconData {
                width: icon.width(),
                height: icon.height(),
                rgba: icon.into_raw(),
            })
            .with_min_inner_size([740., 480.])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    let prefs = app::Preferences::load();
    let run = |options| {
        let entry = file.clone().map(|path| {
            if path.as_os_str() == "--template" {
                let mut args = std::env::args_os()
                    .skip(2)
                    .map(|arg| arg.to_string_lossy().into_owned());
                return app::Next::Template(args.next().unwrap_or_default(), args.next());
            }
            #[cfg(windows)]
            if projects {
                return app::Next::Projects;
            }
            app::App::open_action(path)
        });
        let launch = app::App::launch(entry, prefs.clone());
        eframe::run_native(
            "Lowerleaf",
            options,
            Box::new(move |cc| Ok(Box::new(launch(cc)))),
        )
    };
    #[cfg(windows)]
    if !prefs.hardware_acceleration {
        let result = run(software(options.clone()));
        if !matches!(result, Err(eframe::Error::Wgpu(_)))
            || rfd::MessageDialog::new()
                .set_title("Lowerleaf")
                .set_description(Text::HardwarePrompt.get())
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                != rfd::MessageDialogResult::Yes
        {
            return result;
        }
    }
    run(options)
}
