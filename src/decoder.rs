//! H.264 / H.265 decoding with FFmpeg. On Windows the GPU decodes
//! (D3D11VA, then DXVA2); the frame is copied back as NV12, which the
//! renderer uploads as is (no RGB conversion or resize on the CPU).

use ffmpeg_sys_next as ff;
use std::ptr;
use std::time::Instant;

const EAGAIN: i32 = 11;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixFmt {
    Nv12,
    Yuv420p,
}

/// A decoded picture, ready to upload.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub fmt: PixFmt,
    pub planes: [Vec<u8>; 3],
    pub pitches: [usize; 3],
    pub full_range: bool,
    pub bt709: bool,
    pub t_recv: Instant,
    pub t_decoded: Instant,
}

impl Frame {
    pub fn empty() -> Frame {
        let now = Instant::now();
        Frame {
            w: 0,
            h: 0,
            fmt: PixFmt::Nv12,
            planes: [Vec::new(), Vec::new(), Vec::new()],
            pitches: [0; 3],
            full_range: false,
            bt709: false,
            t_recv: now,
            t_decoded: now,
        }
    }
}

pub struct Decoder {
    ctx: *mut ff::AVCodecContext,
    hw_dev: *mut ff::AVBufferRef,
    pkt: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    sw: *mut ff::AVFrame,
    pub kind: &'static str,
}

// The decoder is created and used on the video thread only.
unsafe impl Send for Decoder {}

unsafe extern "C" fn pick_format(
    ctx: *mut ff::AVCodecContext,
    fmts: *const ff::AVPixelFormat,
) -> ff::AVPixelFormat {
    unsafe {
        let want = (*ctx).opaque as usize as i32;
        let mut p = fmts;
        let first = *fmts;
        while *p != ff::AVPixelFormat::AV_PIX_FMT_NONE {
            if *p as i32 == want {
                return *p;
            }
            p = p.add(1);
        }
        crate::log!("GPU decoding not offered for this stream, using CPU");
        first
    }
}

impl Decoder {
    /// codec: "h264" or "h265". hw: try GPU decoding (Windows only).
    pub fn new(codec: &str, hw: bool) -> Result<Decoder, String> {
        unsafe {
            let id = if codec == "h265" {
                ff::AVCodecID::AV_CODEC_ID_HEVC
            } else {
                ff::AVCodecID::AV_CODEC_ID_H264
            };
            let c = ff::avcodec_find_decoder(id);
            if c.is_null() {
                return Err(format!("FFmpeg has no {codec} decoder"));
            }
            let ctx = ff::avcodec_alloc_context3(c);
            if ctx.is_null() {
                return Err("out of memory".into());
            }
            let mut dec = Decoder {
                ctx,
                hw_dev: ptr::null_mut(),
                pkt: ff::av_packet_alloc(),
                frame: ff::av_frame_alloc(),
                sw: ff::av_frame_alloc(),
                kind: "software",
            };
            (*ctx).flags |= ff::AV_CODEC_FLAG_LOW_DELAY as i32;
            if hw && cfg!(windows) {
                let kinds = [
                    (ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA, ff::AVPixelFormat::AV_PIX_FMT_D3D11, "d3d11va"),
                    (ff::AVHWDeviceType::AV_HWDEVICE_TYPE_DXVA2, ff::AVPixelFormat::AV_PIX_FMT_DXVA2_VLD, "dxva2"),
                ];
                for (ty, fmt, name) in kinds {
                    let mut dev = ptr::null_mut();
                    if ff::av_hwdevice_ctx_create(&mut dev, ty, ptr::null(), ptr::null_mut(), 0) == 0 {
                        dec.hw_dev = dev;
                        (*ctx).hw_device_ctx = ff::av_buffer_ref(dev);
                        (*ctx).opaque = fmt as i32 as usize as *mut _;
                        (*ctx).get_format = Some(pick_format);
                        dec.kind = name;
                        break;
                    }
                    crate::log!("GPU decoding ({name}) unavailable");
                }
            }
            if dec.hw_dev.is_null() {
                // frame threading adds frames of delay; slices don't
                (*ctx).thread_type = ff::FF_THREAD_SLICE;
                (*ctx).thread_count = 0;
            }
            if ff::avcodec_open2(ctx, c, ptr::null_mut()) < 0 {
                return Err(format!("could not open the {codec} decoder"));
            }
            crate::log!("Video decoding: {}", dec.kind);
            Ok(dec)
        }
    }

    /// Decodes one packet. For every finished picture, fills `out` (reusing
    /// its buffers) and calls `emit`.
    pub fn decode(
        &mut self,
        data: &[u8],
        t_recv: Instant,
        mut take: impl FnMut() -> Frame,
        mut emit: impl FnMut(Frame),
    ) -> Result<(), String> {
        unsafe {
            if ff::av_new_packet(self.pkt, data.len() as i32) < 0 {
                return Err("out of memory".into());
            }
            ptr::copy_nonoverlapping(data.as_ptr(), (*self.pkt).data, data.len());
            let r = ff::avcodec_send_packet(self.ctx, self.pkt);
            ff::av_packet_unref(self.pkt);
            if r < 0 && r != ff::AVERROR(EAGAIN) {
                return Err(format!("decode error {r}"));
            }
            loop {
                let r = ff::avcodec_receive_frame(self.ctx, self.frame);
                if r == ff::AVERROR(EAGAIN) || r == ff::AVERROR_EOF {
                    return Ok(());
                }
                if r < 0 {
                    return Err(format!("decode error {r}"));
                }
                let mut src = self.frame;
                let hw_fmt = (*self.frame).format;
                if hw_fmt == ff::AVPixelFormat::AV_PIX_FMT_D3D11 as i32
                    || hw_fmt == ff::AVPixelFormat::AV_PIX_FMT_DXVA2_VLD as i32
                {
                    if ff::av_hwframe_transfer_data(self.sw, self.frame, 0) < 0 {
                        ff::av_frame_unref(self.frame);
                        return Err("could not copy the frame from the GPU".into());
                    }
                    src = self.sw;
                }
                let mut f = take();
                let ok = fill(&mut f, src);
                f.t_recv = t_recv;
                f.t_decoded = Instant::now();
                ff::av_frame_unref(self.sw);
                ff::av_frame_unref(self.frame);
                match ok {
                    Ok(()) => emit(f),
                    Err(e) => return Err(e),
                }
            }
        }
    }
}

unsafe fn fill(f: &mut Frame, src: *const ff::AVFrame) -> Result<(), String> {
    unsafe {
        let s = &*src;
        let (w, h) = (s.width as u32, s.height as u32);
        let fmt = s.format;
        let (pf, nplanes) = if fmt == ff::AVPixelFormat::AV_PIX_FMT_NV12 as i32 {
            (PixFmt::Nv12, 2)
        } else if fmt == ff::AVPixelFormat::AV_PIX_FMT_YUV420P as i32
            || fmt == ff::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32
        {
            (PixFmt::Yuv420p, 3)
        } else {
            return Err(format!("unsupported picture format {fmt} (10-bit video? use h264)"));
        };
        f.w = w;
        f.h = h;
        f.fmt = pf;
        f.full_range = s.color_range == ff::AVColorRange::AVCOL_RANGE_JPEG
            || fmt == ff::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32;
        f.bt709 = s.colorspace == ff::AVColorSpace::AVCOL_SPC_BT709;
        let ch = (h as usize).div_ceil(2);
        for i in 0..3 {
            if i >= nplanes {
                f.planes[i].clear();
                f.pitches[i] = 0;
                continue;
            }
            let pitch = s.linesize[i];
            if pitch <= 0 {
                return Err("unexpected frame layout".into());
            }
            let rows = if i == 0 { h as usize } else { ch };
            let len = pitch as usize * rows;
            let plane = &mut f.planes[i];
            plane.clear();
            plane.extend_from_slice(std::slice::from_raw_parts(s.data[i], len));
            f.pitches[i] = pitch as usize;
        }
        Ok(())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            ff::av_frame_free(&mut self.frame);
            ff::av_frame_free(&mut self.sw);
            ff::av_packet_free(&mut self.pkt);
            ff::avcodec_free_context(&mut self.ctx);
            if !self.hw_dev.is_null() {
                ff::av_buffer_unref(&mut self.hw_dev);
            }
        }
    }
}
