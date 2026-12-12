use log::{info, warn};
use std::ffi::c_void;
use std::ptr;

type AAudioResult = i32;

const AAUDIO_OK: AAudioResult = 0;
const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
const AAUDIO_PERFORMANCE_MODE_NONE: i32 = 10;
const AAUDIO_USAGE_MEDIA: i32 = 1;
const AAUDIO_CONTENT_TYPE_MUSIC: i32 = 2;

#[repr(C)]
struct AAudioStreamBuilder {
    _private: [u8; 0],
}

#[repr(C)]
struct AAudioStream {
    _private: [u8; 0],
}

#[link(name = "aaudio")]
unsafe extern "C" {
    fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> AAudioResult;
    fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
    fn AAudioStreamBuilder_setSampleRate(builder: *mut AAudioStreamBuilder, sample_rate: i32);
    fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, channel_count: i32);
    fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
    fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
    fn AAudioStreamBuilder_setUsage(builder: *mut AAudioStreamBuilder, usage: i32);
    fn AAudioStreamBuilder_setContentType(builder: *mut AAudioStreamBuilder, content_type: i32);
    fn AAudioStreamBuilder_openStream(
        builder: *mut AAudioStreamBuilder,
        stream: *mut *mut AAudioStream,
    ) -> AAudioResult;
    fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> AAudioResult;

    fn AAudioStream_requestStart(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_requestStop(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_close(stream: *mut AAudioStream) -> AAudioResult;
    fn AAudioStream_write(
        stream: *mut AAudioStream,
        buffer: *const c_void,
        num_frames: i32,
        timeout_nanoseconds: i64,
    ) -> AAudioResult;
    fn AAudioStream_getSampleRate(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_getChannelCount(stream: *mut AAudioStream) -> i32;
    fn AAudioStream_getFormat(stream: *mut AAudioStream) -> i32;
}

pub struct AAudioOutput {
    stream: *mut AAudioStream,
    channels: i32,
}

// SAFETY: `AAudioOutput` owns its `AAudioStream*` exclusively and is never shared concurrently across threads.
unsafe impl Send for AAudioOutput {}

impl AAudioOutput {
    pub fn open_stereo_f32(sample_rate: i32) -> Option<Self> {
        let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
        let rc = unsafe { AAudio_createStreamBuilder(&mut builder) };
        if rc != AAUDIO_OK || builder.is_null() {
            warn!("AAudio_createStreamBuilder failed: {rc}");
            return None;
        }

        unsafe {
            AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
            AAudioStreamBuilder_setSampleRate(builder, sample_rate);
            AAudioStreamBuilder_setChannelCount(builder, 2);
            AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_FLOAT);
            AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_NONE);
            AAudioStreamBuilder_setUsage(builder, AAUDIO_USAGE_MEDIA);
            AAudioStreamBuilder_setContentType(builder, AAUDIO_CONTENT_TYPE_MUSIC);
        }

        let mut stream: *mut AAudioStream = ptr::null_mut();
        let open_rc = unsafe { AAudioStreamBuilder_openStream(builder, &mut stream) };
        unsafe {
            AAudioStreamBuilder_delete(builder);
        }
        if open_rc != AAUDIO_OK || stream.is_null() {
            warn!("AAudioStreamBuilder_openStream failed: {open_rc}");
            return None;
        }

        let actual_rate = unsafe { AAudioStream_getSampleRate(stream) };
        let actual_ch = unsafe { AAudioStream_getChannelCount(stream) };
        let actual_fmt = unsafe { AAudioStream_getFormat(stream) };

        let start_rc = unsafe { AAudioStream_requestStart(stream) };
        if start_rc != AAUDIO_OK {
            warn!("AAudioStream_requestStart failed: {start_rc}");
            unsafe {
                AAudioStream_close(stream);
            }
            return None;
        }

        info!(
            "AAudio speaker stream started: requested={}Hz, actual={}Hz, ch={}, fmt={}",
            sample_rate, actual_rate, actual_ch, actual_fmt
        );

        Some(Self {
            stream,
            channels: actual_ch,
        })
    }

    /// Writes interleaved stereo f32 frames to the TV speaker stream, blocking up to `timeout_ns`
    /// to pace playback cleanly to the hardware audio clock. Returns `Err(code)` on disconnect/error.
    pub fn write_interleaved_f32(&mut self, interleaved: &[f32]) -> Result<usize, AAudioResult> {
        if self.channels != 2 || interleaved.len() < 2 {
            return Ok(0);
        }
        let total_frames = interleaved.len() / 2;
        let mut written_frames = 0usize;
        let timeout_ns: i64 = 100_000_000; // 100 ms per chunk

        while written_frames < total_frames {
            let rem = (total_frames - written_frames) as i32;
            let ptr = unsafe { interleaved.as_ptr().add(written_frames * 2) };
            let res = unsafe {
                AAudioStream_write(self.stream, ptr as *const c_void, rem, timeout_ns)
            };
            if res < 0 {
                return Err(res);
            }
            if res == 0 {
                break;
            }
            written_frames += res as usize;
        }
        Ok(written_frames)
    }
}

impl Drop for AAudioOutput {
    fn drop(&mut self) {
        if !self.stream.is_null() {
            unsafe {
                AAudioStream_requestStop(self.stream);
                AAudioStream_close(self.stream);
            }
            self.stream = ptr::null_mut();
            info!("AAudio speaker stream closed");
        }
    }
}
