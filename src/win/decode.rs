//! Décompression de la vidéo par Windows : par la carte graphique du portable si elle le peut, sinon par le processeur.
use super::gpu::Gpu;
use super::soft::{pack, sample, FRAME};
use anyhow::{anyhow, bail, Context, Result};
use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub struct Decoder {
    mft: IMFTransform,
    /// Garde la carte graphique à disposition du décompresseur.
    _manager: Option<IMFDXGIDeviceManager>,
    /// Taille de l'image décompressée, souvent arrondie à un multiple de 16.
    pub size: (u32, u32),
    count: i64,
    pub by_card: bool,
}

pub enum Image {
    /// Texture de la carte graphique, et sa place dans la série. L'échantillon la garde en vie.
    Card(ID3D11Texture2D, u32, #[allow(dead_code)] IMFSample),
    /// Octets au format NV12 : luminance puis couleurs. `row` : octets par ligne.
    Memory { bytes: Vec<u8>, row: usize },
}

impl Decoder {
    pub fn new(gpu: Option<&Gpu>, w: u32, h: u32) -> Result<Decoder> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER).context("le décompresseur vidéo de Windows est absent")?;
            let a = mft.GetAttributes()?;
            // Chaque image est rendue dès qu'elle est décompressée.
            a.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let mut manager = None;
            if let Some(g) = gpu {
                let mut token = 0;
                let mut m = None;
                MFCreateDXGIDeviceManager(&mut token, &mut m)?;
                let m: IMFDXGIDeviceManager = m.ok_or_else(|| anyhow!("carte graphique indisponible"))?;
                m.ResetDevice(&g.device, token)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize)?;
                manager = Some(m);
            }
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            mft.SetInputType(0, &t, 0)?;
            let mut d = Decoder { mft, by_card: manager.is_some(), _manager: manager, size: (w, h), count: 0 };
            d.choose_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    unsafe fn choose_output(&mut self) -> Result<()> {
        let mut i = 0;
        while let Ok(t) = self.mft.GetOutputAvailableType(0, i) {
            if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                self.mft.SetOutputType(0, &t, 0)?;
                let s = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
                self.size = ((s >> 32) as u32, s as u32);
                return Ok(());
            }
            i += 1;
        }
        bail!("le décompresseur ne propose pas le bon format")
    }

    /// Décompresse une image. Renvoie la plus récente qui soit prête, et son âge : 0 si c'est celle qu'on vient de donner.
    pub fn feed(&mut self, data: &[u8]) -> Result<Option<(Image, usize)>> {
        unsafe {
            let s = sample(data.len(), self.count, |b| b.copy_from_slice(data))?;
            self.count += 1;
            let mut last = None;
            if let Err(e) = self.mft.ProcessInput(0, &s, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e.into());
                }
                last = self.drain()?;
                self.mft.ProcessInput(0, &s, 0)?;
            }
            Ok(self.drain()?.or(last))
        }
    }

    unsafe fn drain(&mut self) -> Result<Option<(Image, usize)>> {
        let mut last = None;
        loop {
            let info = self.mft.GetOutputStreamInfo(0)?;
            let gives = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
            let room = if gives {
                None
            } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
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
                        // Chaque image garde la date qu'on lui a donnée : son numéro.
                        let n = s.GetSampleTime().map(|t| (t + FRAME / 2) / FRAME).unwrap_or(self.count - 1);
                        last = Some((self.open(s)?, (self.count - 1 - n).max(0) as usize));
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(last),
                // La vraie taille n'est connue qu'à la première image.
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.choose_output()?,
                Err(e) => return Err(e.into()),
            }
        }
    }

    unsafe fn open(&self, s: IMFSample) -> Result<Image> {
        let b = s.GetBufferByIndex(0)?;
        if let Ok(d) = b.cast::<IMFDXGIBuffer>() {
            let mut p = std::ptr::null_mut();
            d.GetResource(&ID3D11Texture2D::IID, &mut p)?;
            let t = ID3D11Texture2D::from_raw(p);
            return Ok(Image::Card(t, d.GetSubresourceIndex()?, s));
        }
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let need = w * h * 3 / 2;
        // Lecture à plat : Windows retire lui-même le remplissage de fin de ligne.
        if let Ok(two) = b.cast::<IMF2DBuffer>() {
            let mut bytes = vec![0; two.GetContiguousLength()? as usize];
            two.ContiguousCopyTo(&mut bytes)?;
            if bytes.len() >= need {
                return Ok(Image::Memory { bytes, row: w });
            }
        }
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut n))?;
        let bytes = std::slice::from_raw_parts(p, n as usize).to_vec();
        b.Unlock()?;
        if bytes.len() < need {
            bail!("image décompressée trop petite : {} octets pour {w} × {h}", bytes.len());
        }
        Ok(Image::Memory { bytes, row: w })
    }
}
