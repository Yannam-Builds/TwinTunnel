#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod locale;
mod model;
mod pages;
mod shell_demo;
mod shell_pages;
mod transfers;
#[cfg(windows)]
mod tray;
mod ui;

use eframe::egui;
use std::{error::Error, time::Duration};

const TITLE: &str = "TwinTunnel · Native preview";
const WINDOW_SIZE: [f32; 2] = [1240.0, 820.0];

#[derive(Default)]
struct Preview {
    desktop: ui::Desktop,
    demo: model::Demo,
}

impl Preview {
    fn show(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().minimized == Some(true)) {
            return;
        }
        self.demo.tick();
        let actions = self.desktop.show(ctx, &self.demo.state);
        if !actions.is_empty() {
            for action in actions {
                self.demo.apply(action);
            }
            ctx.request_repaint();
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

impl eframe::App for Preview {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.show(ctx);
    }
}

fn icon() -> Result<egui::IconData, Box<dyn Error>> {
    Ok(eframe::icon_data::from_png_bytes(include_bytes!(
        "../../src-tauri/icons/64x64.png"
    ))?)
}

#[cfg(windows)]
fn reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut enabled = 1i32;
    (unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    }) != 0
        && enabled == 0
}

fn window() -> Result<(), Box<dyn Error>> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(WINDOW_SIZE)
            .with_decorations(!cfg!(windows))
            .with_min_inner_size([980.0, 640.0])
            .with_icon(icon()?),
        vsync: true,
        renderer: eframe::Renderer::Glow,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(|_| {
            let mut preview = Preview::default();
            #[cfg(windows)]
            {
                preview.demo.state["reducedMotion"] = serde_json::Value::Bool(reduced_motion());
            }
            Ok(Box::new(preview))
        }),
    )?;
    Ok(())
}

fn smoke() -> Result<(), Box<dyn Error>> {
    let mut preview = Preview::default();
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            WINDOW_SIZE.into(),
        )),
        ..Default::default()
    };
    for _ in 0..4 {
        let output = ctx.run(input.clone(), |ctx| preview.show(ctx));
        if !output.viewport_output[&egui::ViewportId::ROOT]
            .repaint_delay
            .is_zero()
        {
            if ctx
                .tessellate(output.shapes, output.pixels_per_point)
                .is_empty()
            {
                return Err("The preview rendered no primitives".into());
            }
            return Ok(());
        }
    }
    Err("The idle preview kept requesting immediate redraws".into())
}

#[test]
fn headless_preview_draws_then_waits() {
    smoke().unwrap();
}

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
    {
        Some("--smoke") => smoke(),
        Some("--window") => window(),
        #[cfg(windows)]
        Some("--tray") => tray::run(false),
        #[cfg(windows)]
        None => tray::run(true),
        #[cfg(not(windows))]
        None => window(),
        Some(_) => Err("Usage: twintunnel-native-preview [--window | --tray | --smoke]".into()),
    }
}
