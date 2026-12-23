// Faux pilote de compression NVIDIA, compilé avec le vrai fichier de définitions (nvEncodeAPI.h).
// Il refuse tout ce que le vrai refuserait : mauvaise version de structure, identifiant inconnu, texture inadaptée,
// étapes dans le désordre. Il ne compresse rien : il rend des octets reconnaissables.
#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <stdio.h>
#include <string.h>
#include "nvEncodeAPI.h"

static const GUID IID_Dev = {0xdb6f6ddb, 0xac77, 0x4e88, {0x82, 0x53, 0x81, 0x9d, 0xf9, 0xbb, 0xf1, 0x40}};
static const GUID IID_Tex = {0x6f15aaf2, 0xd208, 0x4e89, {0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c}};

static int ouvert, configure, sortie, texture, prete, attend, images, largeur, hauteur;
static char message[256] = "";
static unsigned char octets[64];

#define EXIGER(c) do { if (!(c)) { snprintf(message, sizeof message, "ligne %d : %s", __LINE__, #c); fprintf(stderr, "FAUX NVIDIA | refus, %s\n", message); return NV_ENC_ERR_INVALID_PARAM; } } while (0)
#define VERSION(v, attendu) do { if ((v) != (attendu)) { snprintf(message, sizeof message, "ligne %d : version %08x au lieu de %08x", __LINE__, (unsigned)(v), (unsigned)(attendu)); fprintf(stderr, "FAUX NVIDIA | refus, %s\n", message); return NV_ENC_ERR_INVALID_VERSION; } } while (0)

static int objet(void *p, const GUID *id) {
  IUnknown *o = NULL;
  if (!p || FAILED(IUnknown_QueryInterface((IUnknown *)p, id, (void **)&o))) return 0;
  IUnknown_Release(o);
  return 1;
}

static NVENCSTATUS NVENCAPI Ouvrir(NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS *p, void **enc) {
  VERSION(p->version, NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER);
  VERSION(p->apiVersion, NVENCAPI_VERSION);
  EXIGER(p->deviceType == NV_ENC_DEVICE_TYPE_DIRECTX);
  EXIGER(objet(p->device, &IID_Dev));
  ouvert = 1; images = 0; attend = 0; prete = 0;
  *enc = &ouvert;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Reglage(void *e, GUID codec, GUID preset, NV_ENC_TUNING_INFO t, NV_ENC_PRESET_CONFIG *c) {
  EXIGER(e == &ouvert && ouvert);
  EXIGER(IsEqualGUID(&codec, &NV_ENC_CODEC_H264_GUID));
  EXIGER(IsEqualGUID(&preset, &NV_ENC_PRESET_P3_GUID));
  EXIGER(t == NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY);
  VERSION(c->version, NV_ENC_PRESET_CONFIG_VER);
  VERSION(c->presetCfg.version, NV_ENC_CONFIG_VER);
  c->presetCfg.gopLength = 30; c->presetCfg.frameIntervalP = 3;
  c->presetCfg.rcParams.version = NV_ENC_RC_PARAMS_VER;
  c->presetCfg.encodeCodecConfig.h264Config.idrPeriod = 30;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS verifier(NV_ENC_INITIALIZE_PARAMS *p) {
  VERSION(p->version, NV_ENC_INITIALIZE_PARAMS_VER);
  EXIGER(IsEqualGUID(&p->encodeGUID, &NV_ENC_CODEC_H264_GUID));
  EXIGER(IsEqualGUID(&p->presetGUID, &NV_ENC_PRESET_P3_GUID));
  EXIGER(p->tuningInfo == NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY);
  EXIGER(p->encodeWidth >= 160 && p->encodeWidth <= 4096 && !(p->encodeWidth & 1) && !(p->encodeHeight & 1));
  EXIGER(p->darWidth == p->encodeWidth && p->darHeight == p->encodeHeight);
  EXIGER(p->maxEncodeWidth == p->encodeWidth && p->maxEncodeHeight == p->encodeHeight);
  EXIGER(p->frameRateNum == 60 && p->frameRateDen == 1 && p->enablePTD == 1 && p->enableEncodeAsync == 0);
  EXIGER(p->encodeConfig != NULL && p->privDataSize == 0);
  NV_ENC_CONFIG *c = p->encodeConfig;
  VERSION(c->version, NV_ENC_CONFIG_VER);
  EXIGER(IsEqualGUID(&c->profileGUID, &NV_ENC_H264_PROFILE_HIGH_GUID));
  EXIGER(c->gopLength == NVENC_INFINITE_GOPLENGTH && c->frameIntervalP == 1);
  EXIGER(c->rcParams.rateControlMode == NV_ENC_PARAMS_RC_CBR);
  EXIGER(c->rcParams.averageBitRate >= 1000000 && c->rcParams.averageBitRate <= 100000000);
  EXIGER(c->rcParams.vbvBufferSize >= c->rcParams.averageBitRate / 60);
  EXIGER(c->rcParams.vbvInitialDelay <= c->rcParams.vbvBufferSize);
  EXIGER(c->rcParams.zeroReorderDelay == 1 && c->rcParams.enableLookahead == 0);
  EXIGER(c->encodeCodecConfig.h264Config.idrPeriod == NVENC_INFINITE_GOPLENGTH);
  EXIGER(c->encodeCodecConfig.h264Config.repeatSPSPPS == 1);
  EXIGER(c->encodeCodecConfig.h264Config.chromaFormatIDC == 1);
  EXIGER(c->encodeCodecConfig.h264Config.maxNumRefFrames == 1);
  NV_ENC_CONFIG_H264_VUI_PARAMETERS *v = &c->encodeCodecConfig.h264Config.h264VUIParameters;
  EXIGER(v->videoSignalTypePresentFlag == 1 && v->videoFullRangeFlag == 0 && v->colourDescriptionPresentFlag == 1);
  EXIGER(v->colourMatrix == NV_ENC_VUI_MATRIX_COEFFS_BT709 && v->colourPrimaries == NV_ENC_VUI_COLOR_PRIMARIES_BT709);
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Initialiser(void *e, NV_ENC_INITIALIZE_PARAMS *p) {
  EXIGER(e == &ouvert && ouvert && !configure);
  NVENCSTATUS r = verifier(p);
  if (r) return r;
  configure = 1; largeur = p->encodeWidth; hauteur = p->encodeHeight;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Changer(void *e, NV_ENC_RECONFIGURE_PARAMS *p) {
  EXIGER(e == &ouvert && configure);
  VERSION(p->version, NV_ENC_RECONFIGURE_PARAMS_VER);
  EXIGER(p->resetEncoder == 0 && p->forceIDR == 0);
  EXIGER(p->reInitEncodeParams.encodeWidth == (unsigned)largeur);
  return verifier(&p->reInitEncodeParams);
}
static NVENCSTATUS NVENCAPI Sortie(void *e, NV_ENC_CREATE_BITSTREAM_BUFFER *p) {
  EXIGER(e == &ouvert && configure);
  VERSION(p->version, NV_ENC_CREATE_BITSTREAM_BUFFER_VER);
  sortie++; p->bitstreamBuffer = &sortie;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI RendreSortie(void *e, NV_ENC_OUTPUT_PTR p) { EXIGER(e == &ouvert && p == &sortie && sortie == 1); sortie--; return NV_ENC_SUCCESS; }
static NVENCSTATUS NVENCAPI Declarer(void *e, NV_ENC_REGISTER_RESOURCE *p) {
  EXIGER(e == &ouvert && configure);
  VERSION(p->version, NV_ENC_REGISTER_RESOURCE_VER);
  EXIGER(p->resourceType == NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX && p->subResourceIndex == 0);
  EXIGER(p->width == (unsigned)largeur && p->height == (unsigned)hauteur && p->pitch == 0);
  EXIGER(p->bufferFormat == NV_ENC_BUFFER_FORMAT_NV12 && p->bufferUsage == NV_ENC_INPUT_IMAGE);
  EXIGER(objet(p->resourceToRegister, &IID_Tex));
  D3D11_TEXTURE2D_DESC d; ID3D11Texture2D_GetDesc((ID3D11Texture2D *)p->resourceToRegister, &d);
  EXIGER(d.Format == DXGI_FORMAT_NV12 && d.Usage == D3D11_USAGE_DEFAULT && (d.BindFlags & D3D11_BIND_RENDER_TARGET));
  EXIGER(d.Width == p->width && d.Height == p->height);
  texture++; p->registeredResource = &texture;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Oublier(void *e, NV_ENC_REGISTERED_PTR p) { EXIGER(e == &ouvert && p == &texture && texture == 1 && !prete); texture--; return NV_ENC_SUCCESS; }
static NVENCSTATUS NVENCAPI Prendre(void *e, NV_ENC_MAP_INPUT_RESOURCE *p) {
  EXIGER(e == &ouvert && texture == 1 && !prete);
  VERSION(p->version, NV_ENC_MAP_INPUT_RESOURCE_VER);
  EXIGER(p->registeredResource == &texture);
  prete = 1; p->mappedResource = &prete; p->mappedBufferFmt = NV_ENC_BUFFER_FORMAT_NV12;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Lacher(void *e, NV_ENC_INPUT_PTR p) { EXIGER(e == &ouvert && p == &prete && prete); prete = 0; return NV_ENC_SUCCESS; }
static NVENCSTATUS NVENCAPI Compresser(void *e, NV_ENC_PIC_PARAMS *p) {
  EXIGER(e == &ouvert && prete && !attend);
  VERSION(p->version, NV_ENC_PIC_PARAMS_VER);
  EXIGER(p->inputWidth == (unsigned)largeur && p->inputHeight == (unsigned)hauteur);
  EXIGER(p->inputBuffer == &prete && p->outputBitstream == &sortie && p->bufferFmt == NV_ENC_BUFFER_FORMAT_NV12);
  EXIGER(p->pictureStruct == NV_ENC_PIC_STRUCT_FRAME && p->completionEvent == NULL && p->frameIdx == (unsigned)images);
  EXIGER(p->encodePicFlags == 0 || p->encodePicFlags == (NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS));
  memset(octets, 0, sizeof octets); memcpy(octets, "FAUX", 4);
  octets[4] = p->encodePicFlags ? 1 : 0; octets[5] = (unsigned char)images++;
  attend = 1;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI Lire(void *e, NV_ENC_LOCK_BITSTREAM *p) {
  EXIGER(e == &ouvert && attend == 1);
  VERSION(p->version, NV_ENC_LOCK_BITSTREAM_VER);
  EXIGER(p->outputBitstream == &sortie && p->doNotWait == 0);
  p->bitstreamBufferPtr = octets; p->bitstreamSizeInBytes = 6; attend = 2;
  return NV_ENC_SUCCESS;
}
static NVENCSTATUS NVENCAPI FinLire(void *e, NV_ENC_OUTPUT_PTR p) { EXIGER(e == &ouvert && p == &sortie && attend == 2); attend = 0; return NV_ENC_SUCCESS; }
static NVENCSTATUS NVENCAPI Fermer(void *e) {
  EXIGER(e == &ouvert && ouvert);
  // Tout doit avoir été rendu avant.
  fprintf(stderr, "FAUX NVIDIA | fermé après %d images, reste : %d sortie, %d texture\n", images, sortie, texture);
  EXIGER(!sortie && !texture && !prete);
  ouvert = configure = 0;
  return NV_ENC_SUCCESS;
}
static const char *NVENCAPI Derniere(void *e) { return message; }

__declspec(dllexport) NVENCSTATUS NVENCAPI NvEncodeAPIGetMaxSupportedVersion(uint32_t *v) { *v = (13 << 4) | 0; return NV_ENC_SUCCESS; }
__declspec(dllexport) NVENCSTATUS NVENCAPI NvEncodeAPICreateInstance(NV_ENCODE_API_FUNCTION_LIST *f) {
  VERSION(f->version, NV_ENCODE_API_FUNCTION_LIST_VER);
  f->nvEncOpenEncodeSessionEx = Ouvrir; f->nvEncGetEncodePresetConfigEx = Reglage; f->nvEncInitializeEncoder = Initialiser;
  f->nvEncReconfigureEncoder = Changer; f->nvEncCreateBitstreamBuffer = Sortie; f->nvEncDestroyBitstreamBuffer = RendreSortie;
  f->nvEncRegisterResource = Declarer; f->nvEncUnregisterResource = Oublier; f->nvEncMapInputResource = Prendre;
  f->nvEncUnmapInputResource = Lacher; f->nvEncEncodePicture = Compresser; f->nvEncLockBitstream = Lire;
  f->nvEncUnlockBitstream = FinLire; f->nvEncDestroyEncoder = Fermer; f->nvEncGetLastErrorString = Derniere;
  return NV_ENC_SUCCESS;
}
