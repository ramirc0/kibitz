//! Decoding on the graphics chip, or on the CPU where that is faster or the only way.

use std::ptr::{null, null_mut};
use std::slice;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use ffmpeg_next::error::ENOSYS;
use ffmpeg_next::{Error, Packet, codec, color, ffi, format, frame};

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
        log::warn!("no chip decodes, so the CPU does: {}", Error::from(result));
    }
    Device(device)
});

/// Whether the CPU decodes this stream better.
///
/// The chip of an M1 needs 98 ms for the 60 pictures of a segment in 360p, and its CPU 27 ms. It cannot decode AV1.
#[cfg(target_os = "macos")]
fn suits_the_cpu(parameters: &codec::Parameters) -> bool {
    // SAFETY: the parameters are valid.
    let height = unsafe { (*parameters.as_ptr()).height };
    height <= 360 || parameters.id() == codec::Id::AV1
}

#[cfg(target_os = "linux")]
fn suits_the_cpu(_: &codec::Parameters) -> bool {
    std::env::var_os("DECODE_ON_CPU").is_some()
}

/// Decodes H.264, HEVC or AV1.
pub struct Decoder {
    decoder: codec::decoder::Video,
    /// The stream that it was opened for.
    parameters: codec::Parameters,
    /// Memory of the graphics chip for pictures that the CPU decodes.
    memory: Option<Memory>,
}

impl Decoder {
    /// Opens a decoder for a stream with these parameters. It runs on the CPU if no chip can decode.
    pub fn new(parameters: &codec::Parameters) -> Result<Self> {
        let on_the_cpu = DEVICE.0.is_null() || suits_the_cpu(parameters);
        if on_the_cpu { Self::on_the_cpu(parameters) } else { Self::on_the_chip(parameters) }
    }

    /// Opens a decoder that runs on the graphics chip, for a stream with these parameters.
    pub fn on_the_chip(parameters: &codec::Parameters) -> Result<Self> {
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
            context.get_format = Some(choose_the_chip);
            context.extra_hw_frames = PICTURES_OUTSIDE;
        }
        Ok(Self { decoder: context.decoder().video()?, parameters: parameters.clone(), memory: None })
    }

    /// Opens a decoder that runs on the CPU, for a stream with these parameters.
    pub fn on_the_cpu(parameters: &codec::Parameters) -> Result<Self> {
        let codec = codec::decoder::find(parameters.id()).with_context(|| format!("no {:?}", parameters.id()))?;
        let mut context = codec::Context::new_with_codec(codec);
        context.set_parameters(parameters.clone())?;
        // Zero stands for all threads that make sense.
        // SAFETY: the parameters are valid.
        let is_small = unsafe { (*parameters.as_ptr()).height } <= 360;
        context.set_threading(codec::threading::Config::count(if is_small { 4 } else { 0 }));
        Ok(Self { decoder: context.decoder().video()?, parameters: parameters.clone(), memory: None })
    }

    /// Whether it can go on with a stream that has these parameters.
    pub fn suits(&self, parameters: &codec::Parameters) -> bool {
        have_one_format(&self.parameters, parameters)
    }

    /// Hands over the next packet.
    pub fn feed(&mut self, packet: &Packet) -> Result<()> {
        let mut fed = self.decoder.send_packet(packet);
        if fed == Err(Error::Other { errno: ENOSYS }) {
            // FFmpeg's decoder of AV1 for the chip cannot use the CPU instead, as those of the other codecs do.
            *self = Self::on_the_cpu(&self.parameters)?;
            fed = self.decoder.send_packet(packet);
        }
        Ok(fed?)
    }

    /// Says that no more packets follow, so that the frames that wait for them come out.
    pub fn finish(&mut self) -> Result<()> {
        Ok(self.decoder.send_eof()?)
    }

    /// The next frame, if the packets so far were enough for one.
    pub fn next_frame(&mut self) -> Result<Option<frame::Video>> {
        let mut decoded = frame::Video::empty();
        match self.decoder.receive_frame(&mut decoded) {
            Ok(()) => {
                // Twitch's channels use BT.709, and some do not say so.
                if decoded.color_space() == color::Space::Unspecified {
                    decoded.set_color_space(color::Space::BT709);
                }
                Ok(Some(decoded))
            }
            Err(Error::Other { errno: ffi::EAGAIN } | Error::Eof) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Moves a frame to the graphics chip, unless it is there already or no chip can take it.
    pub fn move_to_the_chip(&mut self, decoded: frame::Video) -> Result<frame::Video> {
        let can_move = matches!(decoded.format(), format::Pixel::YUV420P | format::Pixel::YUVJ420P);
        if DEVICE.0.is_null() || !can_move {
            return Ok(decoded);
        }
        let size = (decoded.width(), decoded.height());
        if self.memory.as_ref().is_none_or(|memory| memory.size != size) {
            self.memory = Some(Memory::new(size)?);
        }
        let memory = self.memory.as_ref().context("no memory on the graphics chip")?;
        let source = interleaved(&decoded);
        let mut moved = frame::Video::empty();
        // SAFETY: all frames are valid, and the context of the memory is ready.
        unsafe {
            check(ffi::av_hwframe_get_buffer(memory.frames, moved.as_mut_ptr(), 0))?;
            check(ffi::av_hwframe_transfer_data(moved.as_mut_ptr(), source.as_ptr(), 0))?;
            check(ffi::av_frame_copy_props(moved.as_mut_ptr(), decoded.as_ptr()))?;
        }
        Ok(moved)
    }
}

fn check(result: i32) -> Result<()> {
    if result < 0 { Err(Error::from(result).into()) } else { Ok(()) }
}

/// Whether one decoder can decode both streams, one after the other.
pub fn have_one_format(one: &codec::Parameters, other: &codec::Parameters) -> bool {
    one.id() == other.id() && head(one) == head(other)
}

/// What MP4 keeps apart from the packets, and a decoder needs first. MPEG-TS has it in the packets, behind start codes.
fn head(parameters: &codec::Parameters) -> &[u8] {
    // SAFETY: the parameters are valid, and FFmpeg says how long the data is.
    let head = unsafe {
        let parameters = &*parameters.as_ptr();
        if parameters.extradata.is_null() {
            &[]
        } else {
            slice::from_raw_parts(parameters.extradata, parameters.extradata_size as usize)
        }
    };
    if head.first() == Some(&0) { &[] } else { head }
}

/// Memory of the graphics chip for pictures of one size.
struct Memory {
    size: (u32, u32),
    frames: *mut ffi::AVBufferRef,
}

impl Memory {
    fn new(size: (u32, u32)) -> Result<Self> {
        // SAFETY: there is a device, or no frame would move. A new context may be filled in until it is ready.
        unsafe {
            let memory = Self { size, frames: ffi::av_hwframe_ctx_alloc(DEVICE.0) };
            if memory.frames.is_null() {
                bail!("no memory on the graphics chip");
            }
            let context = &mut *(*memory.frames).data.cast::<ffi::AVHWFramesContext>();
            context.format = FORMAT;
            context.sw_format = ffi::AVPixelFormat::AV_PIX_FMT_NV12;
            (context.width, context.height) = (size.0 as i32, size.1 as i32);
            check(ffi::av_hwframe_ctx_init(memory.frames))?;
            Ok(memory)
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: this is the only owner of the reference. Frames hold their own ones.
        unsafe { ffi::av_buffer_unref(&mut self.frames) }
    }
}

/// Puts the two planes of color into one, as graphics chips want them.
fn interleaved(decoded: &frame::Video) -> frame::Video {
    let (width, height) = (decoded.width() as usize, decoded.height() as usize);
    let mut picture = frame::Video::new(format::Pixel::NV12, decoded.width(), decoded.height());
    let stride = picture.stride(0);
    for (to, from) in picture.data_mut(0).chunks_mut(stride).zip(decoded.data(0).chunks(decoded.stride(0))).take(height)
    {
        to[..width].copy_from_slice(&from[..width]);
    }
    let stride = picture.stride(1);
    let blue = decoded.data(1).chunks(decoded.stride(1));
    let red = decoded.data(2).chunks(decoded.stride(2));
    for (to, (blue, red)) in picture.data_mut(1).chunks_mut(stride).zip(blue.zip(red)).take(height.div_ceil(2)) {
        for (pair, (blue, red)) in
            to.as_chunks_mut::<2>().0.iter_mut().zip(blue.iter().zip(red)).take(width.div_ceil(2))
        {
            pair.copy_from_slice(&[*blue, *red]);
        }
    }
    picture
}

/// Chooses the format that leaves pictures on the graphics chip. A chip that cannot decode them is not on offer, and the
/// last format is the one for the CPU.
unsafe extern "C" fn choose_the_chip(
    _: *mut ffi::AVCodecContext,
    mut offered: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let mut last = ffi::AVPixelFormat::AV_PIX_FMT_NONE;
    // SAFETY: FFmpeg ends the list with `AV_PIX_FMT_NONE`.
    unsafe {
        while *offered != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            last = *offered;
            if last == FORMAT {
                break;
            }
            offered = offered.add(1);
        }
    }
    last
}
