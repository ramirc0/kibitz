//! Decoded pictures in the memory of the graphics chip, and how GPUI draws them.

use anyhow::Result;
use ffmpeg_next::frame;
use gpui::{Bounds, Pixels, Window, point, size};

use crate::moment::Moment;

/// A decoded picture that never leaves the memory of the graphics chip.
#[derive(Clone)]
pub struct Picture {
    /// The moment it belongs to.
    pub moment: Moment,
    /// Width divided by height.
    aspect: f32,
    surface: surface::Surface,
}

impl Picture {
    /// Takes over a frame from the decoder and waits until the graphics chip has finished it.
    pub fn new(decoded: frame::Video, moment: Moment) -> Result<Self> {
        let aspect = decoded.width() as f32 / decoded.height() as f32;
        Ok(Self { moment, aspect, surface: surface::from_frame(decoded)? })
    }

    /// Draws the picture as large as it fits into `bounds`, in the middle.
    pub fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
        let width = bounds.size.width.min(bounds.size.height * self.aspect);
        let height = width / self.aspect;
        let origin = point(
            bounds.origin.x + (bounds.size.width - width) / 2.0,
            bounds.origin.y + (bounds.size.height - height) / 2.0,
        );
        window.paint_surface(Bounds::new(origin, size(width, height)), surface::for_gpui(self.surface));
    }
}

#[cfg(target_os = "linux")]
mod surface {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use anyhow::Result;
    use ffmpeg_next::{Error, color, ffi, format, frame};
    use gpui::{DmabufNv12, DmabufNv12Plane};

    pub type Surface = DmabufNv12;

    pub fn for_gpui(surface: Surface) -> DmabufNv12 {
        surface
    }

    /// GPUI keeps memory that it imported under an ID, so each export gets a new one.
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    pub fn from_frame(decoded: frame::Video) -> Result<Surface> {
        let mut mapped = frame::Video::empty();
        mapped.set_format(format::Pixel::DRM_PRIME);
        // SAFETY: both frames are valid. Read access makes FFmpeg wait until the picture is finished.
        let result =
            unsafe { ffi::av_hwframe_map(mapped.as_mut_ptr(), decoded.as_ptr(), ffi::AV_HWFRAME_MAP_READ as i32) };
        if result < 0 {
            return Err(Error::from(result).into());
        }
        // SAFETY: a frame from the graphics chip has a frames context, and a mapped one holds a descriptor.
        // Both live as long as `mapped`, which keeps a reference to the decoded frame.
        let (size, planes) = unsafe {
            let memory = &*((*(*decoded.as_ptr()).hw_frames_ctx).data as *const ffi::AVHWFramesContext);
            let shared = &*((*mapped.as_ptr()).data[0] as *const ffi::AVDRMFrameDescriptor);
            let planes = [0, 1].map(|layer| {
                let plane = &shared.layers[layer].planes[0];
                let object = &shared.objects[plane.object_index as usize];
                DmabufNv12Plane {
                    fd: object.fd,
                    offset: plane.offset as u32,
                    pitch: plane.pitch as u32,
                    modifier: object.format_modifier,
                }
            });
            ((memory.width as u32, memory.height as u32), planes)
        };
        Ok(DmabufNv12 {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            size,
            visible: (0, 0, decoded.width(), decoded.height()),
            planes,
            // Twitch's channels use BT.709, and some do not say so.
            bt709: !matches!(decoded.color_space(), color::Space::BT470BG | color::Space::SMPTE170M),
            owner: Arc::new(mapped),
        })
    }
}

#[cfg(target_os = "macos")]
mod surface {
    use std::ptr::NonNull;

    use anyhow::{Context, Result};
    use ffmpeg_next::frame;
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::CVPixelBuffer;

    /// A pixel buffer that a decoder has finished.
    #[derive(Clone)]
    pub struct Surface(CFRetained<CVPixelBuffer>);

    // SAFETY: Core Foundation counts references atomically, and nobody writes to a finished buffer.
    unsafe impl Send for Surface {}
    unsafe impl Sync for Surface {}

    pub fn for_gpui(surface: Surface) -> CFRetained<CVPixelBuffer> {
        surface.0
    }

    pub fn from_frame(decoded: frame::Video) -> Result<Surface> {
        // SAFETY: a frame from VideoToolbox has its pixel buffer in the fourth plane.
        let buffer = unsafe { (*decoded.as_ptr()).data[3] };
        let buffer = NonNull::new(buffer.cast::<CVPixelBuffer>()).context("no pixel buffer")?;
        // SAFETY: the pointer is valid while `decoded` lives, and `retain` takes a reference of its own.
        Ok(Surface(unsafe { CFRetained::retain(buffer) }))
    }
}
