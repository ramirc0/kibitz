//! Decoding on the graphics chip.

use std::ptr::{null, null_mut};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use ffmpeg_next::{Error, Packet, codec, ffi, frame};

#[cfg(target_os = "linux")]
const KIND: ffi::AVHWDeviceType = ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI;
#[cfg(target_os = "linux")]
const FORMAT: ffi::AVPixelFormat = ffi::AVPixelFormat::AV_PIX_FMT_VAAPI;

#[cfg(target_os = "macos")]
const KIND: ffi::AVHWDeviceType = ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX;
#[cfg(target_os = "macos")]
const FORMAT: ffi::AVPixelFormat = ffi::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX;

/// Pictures that may wait in a queue or be on screen while the decoder goes on.
const PICTURES_OUTSIDE: i32 = 12;

/// The graphics chip, opened once for all decoders.
struct Device(*mut ffi::AVBufferRef);

// SAFETY: FFmpeg counts references to a device atomically, and lets several decoders share it.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

static DEVICE: LazyLock<Device> = LazyLock::new(|| {
    let mut device = null_mut();
    // SAFETY: a null name opens the first device. On failure the pointer stays null.
    let result = unsafe { ffi::av_hwdevice_ctx_create(&mut device, KIND, null(), null_mut(), 0) };
    if result < 0 {
        log::error!("the graphics chip cannot decode: {}", Error::from(result));
    }
    Device(device)
});

/// Decodes H.264, HEVC or AV1 on the graphics chip.
pub struct Decoder {
    decoder: codec::decoder::Video,
}

impl Decoder {
    /// Opens a decoder for a stream with these parameters.
    pub fn new(parameters: &codec::Parameters) -> Result<Self> {
        if DEVICE.0.is_null() {
            bail!("no hardware decoder");
        }
        // For AV1, FFmpeg would choose libdav1d, which decodes on the CPU.
        let codec = match parameters.id() {
            codec::Id::AV1 => codec::decoder::find_by_name("av1"),
            id => codec::decoder::find(id),
        }
        .with_context(|| format!("no decoder for {:?}", parameters.id()))?;
        let mut context = codec::Context::new_with_codec(codec);
        context.set_parameters(parameters.clone())?;
        // SAFETY: the context is not open yet, and it takes over the new reference to the device.
        unsafe {
            let context = &mut *context.as_mut_ptr();
            context.hw_device_ctx = ffi::av_buffer_ref(DEVICE.0);
            context.get_format = Some(on_the_chip);
            context.extra_hw_frames = PICTURES_OUTSIDE;
        }
        Ok(Self {
            decoder: context.decoder().video()?,
        })
    }

    /// Hands over the next packet.
    pub fn feed(&mut self, packet: &Packet) -> Result<()> {
        Ok(self.decoder.send_packet(packet)?)
    }

    /// The next frame, if the packets so far were enough for one.
    pub fn next_frame(&mut self) -> Result<Option<frame::Video>> {
        let mut decoded = frame::Video::empty();
        match self.decoder.receive_frame(&mut decoded) {
            Ok(()) => Ok(Some(decoded)),
            Err(Error::Other { errno: ffi::EAGAIN }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

/// Chooses the format that leaves pictures on the graphics chip.
unsafe extern "C" fn on_the_chip(
    _: *mut ffi::AVCodecContext,
    mut offered: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    // SAFETY: FFmpeg ends the list with `AV_PIX_FMT_NONE`.
    unsafe {
        while *offered != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            if *offered == FORMAT {
                return FORMAT;
            }
            offered = offered.add(1);
        }
    }
    ffi::AVPixelFormat::AV_PIX_FMT_NONE
}
