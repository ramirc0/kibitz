//! Decoded pictures, and how GPUI draws them.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Error, ffi, frame};
use gpui::{Bounds, Pixels, Window, point, size};
use image::RgbaImage;

use crate::moment::Moment;
use crate::segment::Facts;

/// A decoded picture. It never leaves the memory of the graphics chip, if it is there.
#[derive(Clone)]
pub struct Picture {
    /// The moment it belongs to.
    pub moment: Moment,
    /// In which form its stream was sent.
    pub facts: Arc<Facts>,
    /// Width divided by height.
    aspect: f32,
    surface: surface::Surface,
}

impl Picture {
    /// Takes over a frame from the decoder and waits until the graphics chip has finished it.
    pub fn new(decoded: frame::Video, moment: Moment, facts: Arc<Facts>) -> Result<Self> {
        let aspect = decoded.width() as f32 / decoded.height() as f32;
        Ok(Self { moment, facts, aspect, surface: surface::from_frame(decoded)? })
    }

    /// Draws the picture as large as it fits into `bounds`, in the middle.
    pub fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
        let width = bounds.size.width.min(bounds.size.height * self.aspect);
        let height = width / self.aspect;
        let origin = point(
            bounds.origin.x + (bounds.size.width - width) / 2.0,
            bounds.origin.y + (bounds.size.height - height) / 2.0,
        );
        self.surface.paint(Bounds::new(origin, size(width, height)), window);
    }
}

/// A frame from the memory of the CPU as an image of this size, with four bytes for each pixel in the order of `format`.
///
/// # Errors
///
/// Fails if FFmpeg cannot convert the frame.
pub fn image_of(decoded: &frame::Video, (width, height): (u32, u32), format: Pixel) -> Result<RgbaImage> {
    let mut converted = frame::Video::empty();
    converted.set_format(format);
    converted.set_width(width);
    converted.set_height(height);
    // SAFETY: both frames are valid, and nobody else has the context.
    let result = unsafe {
        let mut context = ffi::sws_alloc_context();
        if context.is_null() {
            bail!("no memory for an image");
        }
        let result = ffi::sws_scale_frame(context, converted.as_mut_ptr(), decoded.as_ptr());
        ffi::sws_free_context(&mut context);
        result
    };
    if result < 0 {
        return Err(Error::from(result).into());
    }
    let rows = converted.data(0).chunks(converted.stride(0)).take(height as usize);
    let pixels: Vec<&[u8]> = rows.map(|row| &row[..width as usize * 4]).collect();
    RgbaImage::from_raw(width, height, pixels.concat()).context("no whole image")
}

#[cfg(target_os = "linux")]
mod surface {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use anyhow::Result;
    use ffmpeg_next::format::Pixel;
    use ffmpeg_next::{Error, color, ffi, frame};
    use gpui::{Bounds, Corners, DmabufNv12, DmabufNv12Plane, Pixels, RenderImage, Window};
    use image::Frame;

    use super::image_of;

    #[derive(Clone)]
    pub enum Surface {
        OnTheChip(DmabufNv12),
        /// Without a chip that decodes or takes pictures.
        Image(Arc<RenderImage>),
    }

    impl Surface {
        pub fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
            match self {
                Self::OnTheChip(memory) => window.paint_surface(bounds, memory),
                Self::Image(image) => {
                    if let Err(error) = window.paint_image(bounds, bounds, Corners::default(), image, 0, false) {
                        log::error!("cannot draw a picture: {error:#}");
                    }
                }
            }
        }
    }

    pub fn from_frame(decoded: frame::Video) -> Result<Surface> {
        if decoded.format() == Pixel::VAAPI {
            return shared(&decoded).map(Surface::OnTheChip);
        }
        let image = image_of(&decoded, (decoded.width(), decoded.height()), Pixel::BGRA)?;
        Ok(Surface::Image(Arc::new(RenderImage::new([Frame::new(image)]))))
    }

    /// GPUI keeps memory that it imported under an ID, so each export gets a new one.
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    /// The memory of a frame on the graphics chip.
    fn shared(decoded: &frame::Video) -> Result<DmabufNv12> {
        let mut mapped = frame::Video::empty();
        mapped.set_format(Pixel::DRM_PRIME);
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
            bt709: !matches!(decoded.color_space(), color::Space::BT470BG | color::Space::SMPTE170M),
            owner: Arc::new(mapped),
        })
    }
}

#[cfg(target_os = "macos")]
mod surface {
    use std::cell::RefCell;
    use std::ptr::{NonNull, null_mut};

    use anyhow::{Context, Result, bail};
    use ffmpeg_next::{color, frame};
    use gpui::{Bounds, Pixels, Window};
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
    use objc2_core_video::{
        CVAttachmentMode, CVPixelBuffer, CVPixelBufferPool, kCVImageBufferColorPrimaries_ITU_R_709_2,
        kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_601_4,
        kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVImageBufferYCbCrMatrixKey, kCVPixelBufferHeightKey,
        kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
        kCVPixelBufferWidthKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    };
    use objc2_video_toolbox::{
        VTPixelTransferSession, VTSessionSetProperty, kVTPixelTransferPropertyKey_DestinationColorPrimaries,
        kVTPixelTransferPropertyKey_DestinationTransferFunction, kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
    };

    /// A pixel buffer that is finished.
    #[derive(Clone)]
    pub struct Surface(pub CFRetained<CVPixelBuffer>);

    // SAFETY: Core Foundation counts references atomically, and nobody writes to a finished buffer.
    unsafe impl Send for Surface {}
    unsafe impl Sync for Surface {}

    impl Surface {
        pub fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
            window.paint_surface(bounds, self.0);
        }
    }

    thread_local! {
        /// Each thread that decodes plays one stream, so the size rarely changes.
        static CONVERTER: RefCell<Option<Converter>> = const { RefCell::new(None) };
    }

    pub fn from_frame(decoded: frame::Video) -> Result<Surface> {
        // SAFETY: a frame from VideoToolbox has its pixel buffer in the fourth plane.
        let buffer = unsafe { (*decoded.as_ptr()).data[3] };
        let buffer = NonNull::new(buffer.cast::<CVPixelBuffer>()).context("no pixel buffer")?;
        // SAFETY: the pointer is valid while `decoded` lives.
        let buffer = unsafe { buffer.as_ref() };
        // SAFETY: the names of the matrices are constants, and the attachment has the type that its key asks for.
        unsafe {
            let matrix = match decoded.color_space() {
                color::Space::BT470BG | color::Space::SMPTE170M => kCVImageBufferYCbCrMatrix_ITU_R_601_4,
                _ => kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            };
            buffer.set_attachment(kCVImageBufferYCbCrMatrixKey, matrix, CVAttachmentMode::ShouldPropagate);
        }
        let size = (decoded.width(), decoded.height());
        CONVERTER.with_borrow_mut(|converter| {
            if converter.as_ref().is_none_or(|converter| converter.size != size) {
                *converter = Some(Converter::new(size)?);
            }
            converter.as_ref().context("no converter")?.convert(buffer).map(Surface)
        })
    }

    /// Turns pictures into the only kind that GPUI draws on a Mac: BT.601 in the full range.
    struct Converter {
        size: (u32, u32),
        session: CFRetained<VTPixelTransferSession>,
        pool: CFRetained<CVPixelBufferPool>,
    }

    impl Converter {
        fn new(size: (u32, u32)) -> Result<Self> {
            let mut session = null_mut();
            // SAFETY: the pointer is valid, and on success it holds a session that belongs to the caller.
            let session = unsafe {
                check(VTPixelTransferSession::create(None, NonNull::from(&mut session)))?;
                CFRetained::from_raw(NonNull::new(session).context("no converter")?)
            };
            // SAFETY: each value has the type that its key asks for.
            unsafe {
                for (key, value) in [
                    (kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4),
                    (kVTPixelTransferPropertyKey_DestinationColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2),
                    (
                        kVTPixelTransferPropertyKey_DestinationTransferFunction,
                        kCVImageBufferTransferFunction_ITU_R_709_2,
                    ),
                ] {
                    check(VTSessionSetProperty(&session, key, Some(value)))?;
                }
            }
            Ok(Self { size, session, pool: pool(size)? })
        }

        fn convert(&self, source: &CVPixelBuffer) -> Result<CFRetained<CVPixelBuffer>> {
            let mut converted = null_mut();
            // SAFETY: the pointer is valid, and on success it holds a buffer that belongs to the caller.
            unsafe {
                check(CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut converted)))?;
                let converted = CFRetained::from_raw(NonNull::new(converted).context("no pixel buffer")?);
                check(self.session.transfer_image(source, &converted))?;
                Ok(converted)
            }
        }
    }

    impl Drop for Converter {
        fn drop(&mut self) {
            // SAFETY: nobody else uses the session.
            unsafe { self.session.invalidate() }
        }
    }

    /// Memory that Metal can read, used again once a picture is gone.
    fn pool((width, height): (u32, u32)) -> Result<CFRetained<CVPixelBufferPool>> {
        let number = |number: u32| CFNumber::new_i64(i64::from(number));
        let format = number(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let (width, height) = (number(width), number(height));
        let shared = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: the keys are constants.
        let keys = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            ]
        };
        let values: [&CFType; 5] =
            [format.as_ref(), width.as_ref(), height.as_ref(), shared.as_ref(), CFBoolean::new(true).as_ref()];
        let attributes = CFDictionary::from_slices(&keys, &values);
        let mut pool = null_mut();
        // SAFETY: the attributes have the types that their keys ask for.
        // On success, the pointer holds a pool that belongs to the caller.
        unsafe {
            check(CVPixelBufferPool::create(None, None, Some(attributes.as_opaque()), NonNull::from(&mut pool)))?;
            Ok(CFRetained::from_raw(NonNull::new(pool).context("no memory for pictures")?))
        }
    }

    fn check(status: i32) -> Result<()> {
        if status == 0 { Ok(()) } else { bail!("cannot convert a picture: {status}") }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::decoder::Decoder;
    use crate::segment::Segment;

    #[test]
    fn a_computer_without_a_video_chip_shows_pictures() {
        let bytes = include_bytes!("../tests/files/red.ts").to_vec();
        let segment = Segment::read(bytes, Moment(0), 6.0).expect("a segment");
        let (video, facts) = (&segment.video, Arc::new(segment.facts()));
        let mut decoder = Decoder::on_the_cpu(&video.parameters).expect("a decoder");
        let decoded = video.packets.iter().find_map(|packet| {
            decoder.feed(packet).expect("a packet");
            decoder.next_frame().expect("a frame")
        });
        let picture = Picture::new(decoded.expect("a frame"), Moment(0), facts).expect("a picture");
        let surface::Surface::Image(image) = picture.surface else { panic!("a frame on the chip") };
        // The clip shows #c02020.
        let pixel = &image.as_bytes(0).expect("an image")[..4];
        assert!(pixel.iter().zip([32, 32, 192, 255]).all(|(is, should)| is.abs_diff(should) <= 3), "{pixel:?}");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetPixelFormatType,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    };

    use super::*;
    use crate::decoder::Decoder;
    use crate::segment::Segment;

    /// Brightness, blue and red of the first pixel.
    fn first_pixel(buffer: &CVPixelBuffer) -> [u8; 3] {
        // SAFETY: the buffer is locked while it is read, and both planes have at least two bytes.
        unsafe {
            assert_eq!(CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly), 0);
            let plane = |plane| CVPixelBufferGetBaseAddressOfPlane(buffer, plane).cast::<u8>();
            let pixel = [*plane(0), *plane(1), *plane(1).add(1)];
            CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
            pixel
        }
    }

    #[test]
    fn gpui_can_draw_what_the_decoders_deliver() {
        let bytes = include_bytes!("../tests/files/red.ts").to_vec();
        let segment = Segment::read(bytes, Moment(0), 6.0).expect("a segment");
        let (video, facts) = (&segment.video, Arc::new(segment.facts()));
        // The clip shows #c02020. These are its values in BT.601 with the full range.
        let red = [80, 101, 208];
        for open in [Decoder::on_the_chip, Decoder::on_the_cpu] {
            let mut decoder = open(&video.parameters).expect("a decoder");
            let mut drawable = 0;
            for packet in &video.packets {
                decoder.feed(packet).expect("a packet");
                while let Some(decoded) = decoder.next_frame().expect("a frame") {
                    let moved = decoder.move_to_the_chip(decoded).expect("a frame on the chip");
                    let picture = Picture::new(moved, Moment(0), facts.clone()).expect("a picture");
                    let buffer = picture.surface.0;
                    let format = CVPixelBufferGetPixelFormatType(&buffer);
                    assert_eq!(format, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
                    let pixel = first_pixel(&buffer);
                    assert!(pixel.iter().zip(red).all(|(is, should)| is.abs_diff(should) <= 3), "{pixel:?}");
                    drawable += 1;
                }
            }
            assert!(drawable > 0);
        }
    }
}
