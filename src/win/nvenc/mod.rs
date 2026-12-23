//! Compression par la puce vidéo des cartes NVIDIA (NVENC). Elle est séparée de celle qui calcule les jeux.
#[allow(warnings)]
#[rustfmt::skip]
mod sys;

use super::source::{Encoder, Planes};
use anyhow::{anyhow, bail, Result};
use std::ffi::{c_void, CStr};
use std::rc::Rc;
use sys::*;
use windows::core::{s, Interface, GUID};
#[cfg(not(test))]
use windows::core::w;
use windows::Win32::System::LibraryLoader::GetProcAddress;
#[cfg(not(test))]
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// Numéro de version que NVIDIA demande au début de chaque structure.
const fn ver(n: u32) -> u32 {
    NVENCAPI_VERSION | (n << 16) | (0x7 << 28)
}
const LARGE: u32 = 1 << 31;

const H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
const HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
/// Réglage de qualité moyen : au-delà, l'image change peu et la carte travaille plus.
const P3: GUID = GUID::from_u128(0x36850110_3a07_441f_94d5_3670631f91f6);

pub struct Nvenc {
    f: NV_ENCODE_API_FUNCTION_LIST,
    enc: *mut c_void,
    out: NV_ENC_OUTPUT_PTR,
    input: NV_ENC_REGISTERED_PTR,
    init: Box<NV_ENC_INITIALIZE_PARAMS>,
    config: Box<NV_ENC_CONFIG>,
    count: u32,
    planes: Rc<Planes>,
}

fn functions() -> Result<NV_ENCODE_API_FUNCTION_LIST> {
    unsafe {
        #[cfg(not(test))]
        let lib = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| anyhow!("pas de pilote NVIDIA"))?;
        // Essais : un faux pilote, qui vérifie tout ce qu'on lui envoie.
        #[cfg(test)]
        let lib = {
            let path = super::wide(&std::env::var("ECHO_FAUX_NVIDIA").map_err(|_| anyhow!("pas de pilote NVIDIA"))?);
            windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::PCWSTR(path.as_ptr()))?
        };
        let max = GetProcAddress(lib, s!("NvEncodeAPIGetMaxSupportedVersion")).ok_or_else(|| anyhow!("pilote NVIDIA incomplet"))?;
        let make = GetProcAddress(lib, s!("NvEncodeAPICreateInstance")).ok_or_else(|| anyhow!("pilote NVIDIA incomplet"))?;
        let max: unsafe extern "C" fn(*mut u32) -> NVENCSTATUS = std::mem::transmute(max);
        let make: unsafe extern "C" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS = std::mem::transmute(make);
        let mut v = 0;
        if max(&mut v) != NVENCSTATUS::NV_ENC_SUCCESS || v < (NVENCAPI_MAJOR_VERSION << 4 | NVENCAPI_MINOR_VERSION) {
            bail!("pilote NVIDIA trop ancien : mettez-le à jour");
        }
        let mut f = NV_ENCODE_API_FUNCTION_LIST { version: ver(2), ..Default::default() };
        match make(&mut f) {
            NVENCSTATUS::NV_ENC_SUCCESS => Ok(f),
            e => bail!("compression NVIDIA indisponible (code {})", e.0),
        }
    }
}

/// Appelle une fonction de NVIDIA et transforme son code en erreur lisible.
macro_rules! nv {
    ($self:ident, $name:ident, $($arg:expr),*) => {{
        let f = $self.f.$name.ok_or_else(|| anyhow!(concat!(stringify!($name), " absente")))?;
        let r = f($self.enc, $($arg),*);
        if r == NVENCSTATUS::NV_ENC_SUCCESS { Ok(()) } else { Err($self.error(stringify!($name), r)) }
    }};
}

impl Nvenc {
    /// `planes` : l'image convertie, en une seule texture NV12.
    pub fn new(device: &impl Interface, planes: Rc<Planes>, bits: u32) -> Result<Nvenc> {
        let f = functions()?;
        let mut me = Nvenc { f, enc: std::ptr::null_mut(), out: std::ptr::null_mut(), input: std::ptr::null_mut(), init: Default::default(), config: Default::default(), count: 0, planes };
        unsafe {
            let mut open = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS { version: ver(1), deviceType: NV_ENC_DEVICE_TYPE::NV_ENC_DEVICE_TYPE_DIRECTX, device: device.as_raw(), apiVersion: NVENCAPI_VERSION, ..Default::default() };
            let start = me.f.nvEncOpenEncodeSessionEx.ok_or_else(|| anyhow!("ouverture absente"))?;
            let r = start(&mut open, &mut me.enc);
            if r != NVENCSTATUS::NV_ENC_SUCCESS {
                // Même refusée, une séance peut avoir été réservée : elle est rendue plus bas (Drop).
                bail!("compression NVIDIA refusée (code {})", r.0);
            }
            me.configure(bits)?;
            let mut b = NV_ENC_CREATE_BITSTREAM_BUFFER { version: ver(1), ..Default::default() };
            nv!(me, nvEncCreateBitstreamBuffer, &mut b)?;
            me.out = b.bitstreamBuffer;
            let mut r = NV_ENC_REGISTER_RESOURCE {
                version: ver(4),
                resourceType: NV_ENC_INPUT_RESOURCE_TYPE::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
                width: me.planes.w,
                height: me.planes.h,
                resourceToRegister: me.planes.y.as_raw(),
                bufferFormat: NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_NV12,
                bufferUsage: NV_ENC_BUFFER_USAGE::NV_ENC_INPUT_IMAGE,
                ..Default::default()
            };
            nv!(me, nvEncRegisterResource, &mut r)?;
            me.input = r.registeredResource;
        }
        Ok(me)
    }

    fn error(&self, what: &str, code: NVENCSTATUS) -> anyhow::Error {
        let more = unsafe {
            self.f.nvEncGetLastErrorString.map(|g| g(self.enc)).filter(|p| !p.is_null()).map(|p| CStr::from_ptr(p).to_string_lossy().into_owned()).unwrap_or_default()
        };
        anyhow!("compression NVIDIA : {what}, code {} {more}", code.0)
    }

    unsafe fn configure(&mut self, bits: u32) -> Result<()> {
        let mut preset: Box<NV_ENC_PRESET_CONFIG> = Default::default();
        preset.version = ver(4) | LARGE;
        preset.presetCfg.version = ver(8) | LARGE;
        let tuning = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
        nv!(self, nvEncGetEncodePresetConfigEx, H264, P3, tuning, &mut *preset)?;
        *self.config = preset.presetCfg;
        let c = &mut *self.config;
        c.version = ver(8) | LARGE;
        c.profileGUID = HIGH;
        // Une image complète seulement quand on la demande : aucune ne vient grossir le débit d'un coup.
        c.gopLength = NVENC_INFINITE_GOPLENGTH;
        c.frameIntervalP = 1;
        let rc = &mut c.rcParams;
        rc.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_CBR;
        rc.set_zeroReorderDelay(1);
        rc.set_enableLookahead(0);
        rc.lowDelayKeyFrameScale = 1;
        rate(rc, bits);
        let h = &mut c.encodeCodecConfig.h264Config;
        h.idrPeriod = NVENC_INFINITE_GOPLENGTH;
        h.set_repeatSPSPPS(1);
        h.chromaFormatIDC = 1;
        // Une seule image de référence : le portable n'a aucune raison d'en retenir avant d'afficher.
        h.maxNumRefFrames = 1;
        let v = &mut h.h264VUIParameters;
        v.bitstreamRestrictionFlag = 1;
        v.videoSignalTypePresentFlag = 1;
        v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
        v.videoFullRangeFlag = 0;
        v.colourDescriptionPresentFlag = 1;
        v.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        v.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
        v.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_BT709;

        let (w, h) = (self.planes.w, self.planes.h);
        *self.init = NV_ENC_INITIALIZE_PARAMS {
            version: ver(6) | LARGE,
            encodeGUID: H264,
            presetGUID: P3,
            encodeWidth: w,
            encodeHeight: h,
            darWidth: w,
            darHeight: h,
            maxEncodeWidth: w,
            maxEncodeHeight: h,
            frameRateNum: 60,
            frameRateDen: 1,
            enablePTD: 1,
            encodeConfig: &mut *self.config,
            tuningInfo: tuning,
            ..Default::default()
        };
        nv!(self, nvEncInitializeEncoder, &mut *self.init)
    }
}

/// Débit visé. Une seule image peut peser jusqu'à quatre fois la moyenne : une fenêtre qui s'ouvre reste nette.
fn rate(rc: &mut NV_ENC_RC_PARAMS, bits: u32) {
    rc.averageBitRate = bits;
    rc.maxBitRate = bits;
    rc.vbvBufferSize = bits / 60 * 4;
    rc.vbvInitialDelay = rc.vbvBufferSize;
}

impl Encoder for Nvenc {
    fn encode(&mut self, complete: bool) -> Result<Vec<u8>> {
        unsafe {
            let mut map = NV_ENC_MAP_INPUT_RESOURCE { version: ver(4), registeredResource: self.input, ..Default::default() };
            nv!(self, nvEncMapInputResource, &mut map)?;
            let mut p = NV_ENC_PIC_PARAMS {
                version: ver(6) | LARGE,
                inputWidth: self.planes.w,
                inputHeight: self.planes.h,
                inputBuffer: map.mappedResource,
                bufferFmt: map.mappedBufferFmt,
                outputBitstream: self.out,
                pictureStruct: NV_ENC_PIC_STRUCT::NV_ENC_PIC_STRUCT_FRAME,
                frameIdx: self.count,
                inputTimeStamp: self.count as u64,
                encodePicFlags: if complete { (NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_FORCEIDR.0 | NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS.0) as u32 } else { 0 },
                ..Default::default()
            };
            self.count = self.count.wrapping_add(1);
            let done = nv!(self, nvEncEncodePicture, &mut p);
            let data = done.and_then(|_| {
                let mut l = NV_ENC_LOCK_BITSTREAM { version: ver(1) | LARGE, outputBitstream: self.out, ..Default::default() };
                nv!(self, nvEncLockBitstream, &mut l)?;
                let data = std::slice::from_raw_parts(l.bitstreamBufferPtr as *const u8, l.bitstreamSizeInBytes as usize).to_vec();
                nv!(self, nvEncUnlockBitstream, self.out)?;
                Ok(data)
            });
            // Rendue dans tous les cas : une texture gardée bloquerait l'image suivante.
            let _ = nv!(self, nvEncUnmapInputResource, map.mappedResource);
            data
        }
    }

    fn set_rate(&mut self, bits: u32) -> Result<()> {
        unsafe {
            rate(&mut self.config.rcParams, bits);
            self.init.encodeConfig = &mut *self.config;
            // Simple copie d'octets : cette structure ne possède rien.
            let mut r = NV_ENC_RECONFIGURE_PARAMS { version: ver(1) | LARGE, reInitEncodeParams: std::ptr::read(&*self.init), ..Default::default() };
            nv!(self, nvEncReconfigureEncoder, &mut r)
        }
    }

    fn name(&self) -> String {
        "carte NVIDIA".into()
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        if self.enc.is_null() {
            return;
        }
        unsafe {
            if !self.input.is_null() {
                self.f.nvEncUnregisterResource.map(|f| f(self.enc, self.input));
            }
            if !self.out.is_null() {
                self.f.nvEncDestroyBitstreamBuffer.map(|f| f(self.enc, self.out));
            }
            self.f.nvEncDestroyEncoder.map(|f| f(self.enc));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::gpu::Gpu;

    /// Contre le faux pilote NVIDIA (.github/essai/nvidia), qui refuse toute demande que le vrai refuserait.
    #[test]
    fn speaks_nvidia() {
        if std::env::var_os("ECHO_FAUX_NVIDIA").is_none() {
            return println!("faux pilote NVIDIA absent : rien à vérifier");
        }
        let (gpu, _) = Gpu::for_view().unwrap();
        for (w, h) in [(1920, 1080), (1366, 768)] {
            let planes = match Planes::joined(&gpu, w, h) {
                Ok(p) => Rc::new(p),
                Err(e) => return println!("NV12 impossible sur {} : {e:#}", gpu.name),
            };
            let mut e = Nvenc::new(&gpu.device, planes, 20_000_000).unwrap();
            for (n, complete) in [true, false, false, true, false].into_iter().enumerate() {
                assert_eq!(e.encode(complete).unwrap(), [b'F', b'A', b'U', b'X', complete as u8, n as u8]);
                if n == 2 {
                    e.set_rate(9_000_000).unwrap();
                }
            }
        }
    }
}
