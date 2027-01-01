//! Which way the viewer draws: with Vulkan, or over X11 with shared memory (`x11.rs`).
//!
//! Outside of WSL it is Vulkan. In WSL it depends on the device that Vulkan has, and
//! when Vulkan fails later, the window stays and is drawn the other way from then on.

use crate::{Cursor, Frame, Options, Surface, menu::Picture, render, x11};
use anyhow::{Context, Result};
use vmlab_hv_display::{FrameFlags, SurfaceKind};
use winit::window::Window;

/// What the user asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Draw {
    #[default]
    Auto,
    Vulkan,
    X11,
}

impl std::str::FromStr for Draw {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "auto" | "" => Ok(Self::Auto),
            "vulkan" => Ok(Self::Vulkan),
            "x11" => Ok(Self::X11),
            _ => anyhow::bail!("the way to draw is auto, vulkan or x11, not {text:?}"),
        }
    }
}

/// The way that was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Vulkan,
    /// The window is one of X11, so the other way can take over.
    VulkanOnX11,
    X11,
}

impl Way {
    /// Chooses before there is a window, because the window must be one of X11 for the
    /// way without Vulkan. `display` finds an X server, and `device` the Vulkan device:
    /// its name, and whether it is only the processor.
    fn choose(
        asked: Draw,
        is_wsl: bool,
        display: impl FnOnce() -> Result<()>,
        device: impl FnOnce() -> Result<(String, bool)>,
    ) -> Result<(Self, String)> {
        Ok(match asked {
            Draw::Vulkan => (Self::Vulkan, "it was asked for".into()),
            Draw::X11 => {
                display()?;
                (Self::X11, "it was asked for".into())
            }
            Draw::Auto if !is_wsl => (Self::Vulkan, "this is not WSL".into()),
            Draw::Auto => match (display(), device()) {
                (Err(error), _) => (Self::Vulkan, format!("{error:#}")),
                (_, Ok((name, false))) => (Self::VulkanOnX11, format!("its device is {name}")),
                (_, Ok((name, true))) => (
                    Self::X11,
                    format!("Vulkan has only the processor as its device, {name}"),
                ),
                (_, Err(error)) => (Self::X11, format!("Vulkan failed: {error:#}")),
            },
        })
    }

    /// Chooses, and says so.
    pub fn find(options: &Options) -> Result<Self> {
        let (asked, is_wsl) = (options.draw, options.wslg);
        let (way, why) = Self::choose(asked, is_wsl, x11::is_there, render::device)?;
        // `vmlab app run` shows this in the user's terminal, between the lines of the
        // program. There it is said only when there was something to choose.
        if options.app_control.is_none() || is_wsl || asked != Draw::Auto {
            eprintln!("vmlab-hv-viewer: drawing {}: {why}", way.name());
        }
        Ok(way)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Vulkan => "with Vulkan",
            Self::VulkanOnX11 => "with Vulkan in an X11 window",
            Self::X11 => "over X11 with shared memory",
        }
    }

    /// Whether the window must be one of X11.
    pub fn needs_x11(self) -> bool {
        self != Self::Vulkan
    }
}

enum Drawer {
    Vulkan(Box<render::Renderer>),
    X11(Box<x11::Renderer>),
}

pub(crate) struct Renderer {
    drawer: Drawer,
    /// X11 can take over from Vulkan.
    has_spare: bool,
    /// For the drawer that takes over.
    overlay: Option<Picture>,
    is_occluded: bool,
}

impl Renderer {
    pub fn new(window: &Window, dmabuf: bool, way: Way) -> Result<Self> {
        let mut renderer = Self {
            drawer: match way {
                Way::X11 => Drawer::X11(Box::new(x11::Renderer::new(window)?)),
                Way::Vulkan => Drawer::Vulkan(Box::new(render::Renderer::new(window, dmabuf)?)),
                Way::VulkanOnX11 => match render::Renderer::new(window, dmabuf) {
                    Ok(vulkan) => Drawer::Vulkan(Box::new(vulkan)),
                    Err(error) => Self::spare(window, &error)?,
                },
            },
            has_spare: way == Way::VulkanOnX11,
            overlay: None,
            is_occluded: false,
        };
        renderer.has_spare &= matches!(renderer.drawer, Drawer::Vulkan(_));
        Ok(renderer)
    }

    fn spare(window: &Window, error: &anyhow::Error) -> Result<Drawer> {
        eprintln!(
            "vmlab-hv-viewer: drawing {} from now on: Vulkan failed: {error:#}",
            Way::X11.name()
        );
        let x11 = x11::Renderer::new(window).context("drawing without Vulkan")?;
        Ok(Drawer::X11(Box::new(x11)))
    }

    pub fn dmabuf(&self) -> bool {
        match &self.drawer {
            Drawer::Vulkan(vulkan) => vulkan.dmabuf(),
            Drawer::X11(_) => false,
        }
    }

    pub fn resize(&mut self) {
        // The other way sees the size of the window itself.
        if let Drawer::Vulkan(vulkan) = &mut self.drawer {
            vulkan.resize();
        }
    }

    pub fn reset_display(&mut self) {
        match &mut self.drawer {
            Drawer::Vulkan(vulkan) => vulkan.reset_display(),
            Drawer::X11(x11) => x11.reset_display(),
        }
    }

    /// Shows this over the guest from the next picture on.
    pub fn set_overlay(&mut self, picture: Option<Picture>) {
        self.overlay.clone_from(&picture);
        match &mut self.drawer {
            Drawer::Vulkan(vulkan) => vulkan.set_overlay(picture),
            Drawer::X11(x11) => x11.set_overlay(picture),
        }
    }

    pub fn occluded(&mut self, occluded: bool) {
        self.is_occluded = occluded;
        match &mut self.drawer {
            Drawer::Vulkan(vulkan) => vulkan.occluded(occluded),
            Drawer::X11(x11) => x11.occluded(occluded),
        }
    }

    /// Shows a frame of the surface, or without a frame draws the window again. The
    /// frame may be released when this returns, also with an error.
    pub fn present(
        &mut self,
        window: &Window,
        surface: Option<&Surface>,
        frame: Option<&Frame>,
        cursor: &Cursor,
    ) -> Result<()> {
        let vulkan = match &mut self.drawer {
            Drawer::Vulkan(vulkan) => vulkan,
            Drawer::X11(x11) => return x11.present(window, surface, frame, cursor),
        };
        let result = vulkan.present(window, surface, frame, cursor);
        // A dma-buf has no pixels here. The server sends shared memory after this error.
        let is_dmabuf = surface.is_some_and(|surface| surface.kind == SurfaceKind::Dmabuf);
        match result {
            Err(error) if self.has_spare && !is_dmabuf => {
                self.has_spare = false;
                self.drawer = Self::spare(window, &error)?;
                self.set_overlay(self.overlay.clone());
                self.occluded(self.is_occluded);
                let whole = surface.map(|surface| Frame {
                    surface: surface.id,
                    buffer: 0,
                    seq: 0,
                    flags: FrameFlags::default(),
                    damage: vec![render::whole((surface.width, surface.height))],
                });
                self.present(window, surface, whole.as_ref(), cursor)
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_depends_on_wsl_and_on_the_device() {
        type Device = fn() -> Result<(String, bool)>;
        let card: Device = || Ok(("a card".into(), false));
        let processor: Device = || Ok(("llvmpipe".into(), true));
        let broken: Device = || anyhow::bail!("no driver");
        let unasked: Device = || unreachable!("Vulkan was asked");
        for (asked, is_wsl, has_display, device, way, why) in [
            // A Linux desktop, also one whose Vulkan is slow: as ever.
            (Draw::Auto, false, true, unasked, Some(Way::Vulkan), "WSL"),
            (Draw::Auto, true, true, card, Some(Way::VulkanOnX11), "card"),
            (Draw::Auto, true, true, processor, Some(Way::X11), "llvm"),
            (Draw::Auto, true, true, broken, Some(Way::X11), "no driver"),
            (Draw::Auto, true, false, card, Some(Way::Vulkan), "no X"),
            (Draw::Vulkan, true, true, unasked, Some(Way::Vulkan), "ask"),
            (Draw::X11, false, true, unasked, Some(Way::X11), "asked"),
            (Draw::X11, true, false, unasked, None, ""),
        ] {
            let display = || match has_display {
                true => Ok(()),
                false => anyhow::bail!("no X"),
            };
            let chosen = Way::choose(asked, is_wsl, display, device).ok();
            assert_eq!(chosen.as_ref().map(|(way, _)| *way), way, "{asked:?}");
            assert!(chosen.is_none_or(|(_, said)| said.contains(why)), "{why}");
        }
    }
}
