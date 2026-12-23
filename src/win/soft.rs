//! Compression par le processeur, avec le compresseur de Windows. Sert de secours sans carte NVIDIA, et aux essais.
use super::gpu::Gpu;
use super::source::{Encoder, Planes};
use anyhow::{anyhow, Context, Result};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;

pub struct Soft {
    ctx: ID3D11DeviceContext,
    planes: Rc<Planes>,
    /// Copies lisibles par le processeur.
    y: ID3D11Texture2D,
    uv: ID3D11Texture2D,
    mft: IMFTransform,
    api: ICodecAPI,
    count: i64,
}

/// Durée d'une image à 60 par seconde, en unités de 100 ns.
pub const FRAME: i64 = 166_667;

pub fn pack(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

fn video_type(sub: &windows::core::GUID, w: u32, h: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(60, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

/// Met des octets dans un échantillon de Windows.
pub fn sample(size: usize, at: i64, fill: impl FnOnce(&mut [u8])) -> Result<IMFSample> {
    unsafe {
        let b = MFCreateMemoryBuffer(size as u32)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        fill(std::slice::from_raw_parts_mut(p, size));
        b.Unlock()?;
        b.SetCurrentLength(size as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(at * FRAME)?;
        s.SetSampleDuration(FRAME)?;
        Ok(s)
    }
}

impl Soft {
    pub fn new(gpu: &Gpu, planes: Rc<Planes>, bits: u32) -> Result<Soft> {
        let (w, h) = (planes.w, planes.h);
        let read = |w, h, f| gpu.texture(w, h, f, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let (y, uv) = (read(w, h, DXGI_FORMAT_R8_UNORM)?, read(w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM)?);
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER).context("le compresseur vidéo de Windows est absent")?;
            let api: ICodecAPI = mft.cast()?;
            // Avant le choix des formats : une image donnée, une image rendue.
            api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true))?;
            let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
            let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(u32::MAX));
            let out = video_type(&MFVideoFormat_H264, w, h)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bits)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            mft.SetOutputType(0, &out, 0).context("taille refusée par le compresseur de Windows")?;
            mft.SetInputType(0, &video_type(&MFVideoFormat_NV12, w, h)?, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Soft { ctx: gpu.ctx.clone(), planes, y, uv, mft, api, count: 0 })
        }
    }

    /// Recopie une texture ligne par ligne, sans le remplissage de fin de ligne.
    fn copy(&self, t: &ID3D11Texture2D, row: usize, to: &mut [u8]) {
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if self.ctx.Map(t, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_ok() {
                for (i, line) in to.chunks_exact_mut(row).enumerate() {
                    line.copy_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(i * m.RowPitch as usize), row));
                }
                self.ctx.Unmap(t, 0);
            }
        }
    }
}

impl Encoder for Soft {
    fn encode(&mut self, complete: bool) -> Result<Vec<u8>> {
        let (w, h) = (self.planes.w as usize, self.planes.h as usize);
        unsafe {
            self.ctx.CopyResource(&self.y, &self.planes.y);
            self.ctx.CopyResource(&self.uv, self.planes.uv.as_ref().ok_or_else(|| anyhow!("couleurs absentes"))?);
            if complete {
                let _ = self.api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
            let s = sample(w * h * 3 / 2, self.count, |b| {
                let (y, uv) = b.split_at_mut(w * h);
                self.copy(&self.y, w, y);
                self.copy(&self.uv, w, uv);
            })?;
            self.count += 1;
            self.mft.ProcessInput(0, &s, 0)?;
            let mut all = vec![];
            loop {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let gives = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                let room = if gives {
                    None
                } else {
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max((w * h) as u32))?)?;
                    Some(s)
                };
                let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(room), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut out, &mut status);
                let [o] = out;
                let got = ManuallyDrop::into_inner(o.pSample);
                drop(ManuallyDrop::into_inner(o.pEvents));
                match r {
                    Ok(()) => {
                        if let Some(s) = got {
                            let b = s.ConvertToContiguousBuffer()?;
                            let (mut p, mut n) = (std::ptr::null_mut(), 0);
                            b.Lock(&mut p, None, Some(&mut n))?;
                            all.extend_from_slice(std::slice::from_raw_parts(p, n as usize));
                            b.Unlock()?;
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(all)
        }
    }

    fn set_rate(&mut self, bits: u32) -> Result<()> {
        unsafe { Ok(self.api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bits))?) }
    }

    fn name(&self) -> String {
        "processeur".into()
    }
}
