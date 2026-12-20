// Explorer supplies a stream in its isolated thumbnail host. Never resolve a
// path, open the library, launch a child process or persist the stream.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <propsys.h>
#include <thumbcache.h>
#include <wincodec.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <new>

using Microsoft::WRL::ComPtr;
constexpr CLSID providerId = {0xb74e9110,0x064b,0x4787,{0x92,0x19,0x5a,0xfe,0x65,0xfc,0x7b,0xa2}};

#ifndef THUMBNAIL_SMOKE
namespace {
std::atomic<long> references{0};
#define TRY_RESULT(expression) do { HRESULT hr_ = (expression); if (FAILED(hr_)) return hr_; } while (0)

HRESULT bitmap(IStream* input, UINT edge, HBITMAP* output) {
    ComPtr<IWICImagingFactory> factory;
    TRY_RESULT(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                IID_PPV_ARGS(&factory)));
    ComPtr<IWICBitmapDecoder> decoder;
    TRY_RESULT(factory->CreateDecoderFromStream(input, nullptr, WICDecodeMetadataCacheOnDemand, &decoder));
    ComPtr<IWICBitmapSource> image;
    if (FAILED(decoder->GetThumbnail(&image)) && FAILED(decoder->GetPreview(&image))) {
        ComPtr<IWICBitmapFrameDecode> frame;
        TRY_RESULT(decoder->GetFrame(0, &frame));
        if (FAILED(frame->GetThumbnail(&image))) image = frame;
    }
    UINT w = 0, h = 0;
    TRY_RESULT(image->GetSize(&w, &h));
    if (!w || !h || w > 65535 || h > 65535 || UINT64(w) * h > 100000000)
        return WINCODEC_ERR_IMAGESIZEOUTOFRANGE;
    UINT longest = std::max(w,h);
    if (longest > edge) {
        w = std::max(1u, (w * edge + longest/2) / longest);
        h = std::max(1u, (h * edge + longest/2) / longest);
        ComPtr<IWICBitmapScaler> scaled;
        TRY_RESULT(factory->CreateBitmapScaler(&scaled));
        TRY_RESULT(scaled->Initialize(image.Get(), w, h, WICBitmapInterpolationModeFant));
        image = scaled;
    }
    ComPtr<IWICFormatConverter> bgra;
    TRY_RESULT(factory->CreateFormatConverter(&bgra));
    TRY_RESULT(bgra->Initialize(image.Get(), GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone, nullptr, 0, WICBitmapPaletteTypeCustom));
    BITMAPINFO info{};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = LONG(w);
    info.bmiHeader.biHeight = -LONG(h);
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    void* pixels = nullptr;
    HBITMAP result = CreateDIBSection(nullptr, &info, DIB_RGB_COLORS, &pixels, nullptr, 0);
    if (!result) return E_OUTOFMEMORY;
    HRESULT status = bgra->CopyPixels(nullptr, w*4, h*w*4, static_cast<BYTE*>(pixels));
    if (FAILED(status)) DeleteObject(result);
    else *output = result;
    return status;
}

class Thumbnail final : public IInitializeWithStream, public IThumbnailProvider {
    std::atomic<ULONG> refs{1};
    ComPtr<IStream> source;
public:
    Thumbnail() { ++references; }
    ~Thumbnail() { --references; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (id == IID_IUnknown || id == __uuidof(IInitializeWithStream))
            *value = static_cast<IInitializeWithStream*>(this);
        else if (id == __uuidof(IThumbnailProvider))
            *value = static_cast<IThumbnailProvider*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        ULONG n = --refs;
        if (!n) delete this;
        return n;
    }
    HRESULT STDMETHODCALLTYPE Initialize(IStream* stream, DWORD) override {
        if (!stream) return E_INVALIDARG;
        if (source) return HRESULT_FROM_WIN32(ERROR_ALREADY_INITIALIZED);
        source = stream;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetThumbnail(UINT cx, HBITMAP* value, WTS_ALPHATYPE* alpha) override {
        if (!value || !alpha) return E_POINTER;
        *value = nullptr;
        *alpha = WTSAT_UNKNOWN;
        if (!source) return CO_E_NOTINITIALIZED;
        if (!cx) return E_INVALIDARG;
        TRY_RESULT(source->Seek({}, STREAM_SEEK_SET, nullptr));
        TRY_RESULT(bitmap(source.Get(), std::min(cx, 1024u), value));
        *alpha = WTSAT_ARGB;
        return S_OK;
    }
};

class Factory final : public IClassFactory {
    std::atomic<ULONG> refs{1};
public:
    Factory() { ++references; }
    ~Factory() { --references; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (id != IID_IUnknown && id != IID_IClassFactory) return E_NOINTERFACE;
        *value = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        ULONG n = --refs;
        if (!n) delete this;
        return n;
    }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID id, void** value) override {
        if (!value) return E_POINTER;
        *value = nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        auto* handler = new(std::nothrow) Thumbnail;
        if (!handler) return E_OUTOFMEMORY;
        HRESULT result = handler->QueryInterface(id, value);
        handler->Release();
        return result;
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override {
        references += lock ? 1 : -1;
        return S_OK;
    }
};
}
extern "C" __declspec(dllexport) HRESULT __stdcall DllGetClassObject(
    REFCLSID clsid, REFIID id, void** result) {
    if (clsid != providerId) return CLASS_E_CLASSNOTAVAILABLE;
    auto* factory = new(std::nothrow) Factory;
    if (!factory) return E_OUTOFMEMORY;
    HRESULT status = factory->QueryInterface(id, result);
    factory->Release();
    return status;
}
extern "C" __declspec(dllexport) HRESULT __stdcall DllCanUnloadNow() {
    return references == 0 ? S_OK : S_FALSE;
}
#else
#include <shlwapi.h>
#include <cstdio>
static int run() {
    // File bytes stay in a read-only memory stream. Exercise real COM activation.
    BYTE bmp[54+8*4*4]{'B','M',182,0,0,0,0,0,0,0,54,0,0,0,40,0,0,0,8,0,0,0,4,0,0,0,1,0,32};
    for (UINT bytes : {3u, UINT(sizeof(bmp))}) {
        ComPtr<IStream> stream;
        stream.Attach(SHCreateMemStream(bmp,bytes));
        ComPtr<IInitializeWithStream> init;
        HRESULT status = CoCreateInstance(providerId, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&init));
        if (FAILED(status)) { std::printf("Activation failed %08lx\n", status); return 1; }
        if (FAILED(init->Initialize(stream.Get(), STGM_READ)) ||
            SUCCEEDED(init->Initialize(stream.Get(), STGM_READ))) return 2;
        ComPtr<IThumbnailProvider> provider;
        if (FAILED(init.As(&provider))) return 3;
        HBITMAP result = nullptr;
        WTS_ALPHATYPE alpha;
        if (SUCCEEDED(provider->GetThumbnail(0,&result,&alpha))) return 4;
        status = provider->GetThumbnail(4,&result,&alpha);
        if (bytes == 3) {
            if (SUCCEEDED(status) || result) return 5;
            continue;
        }
        if (FAILED(status) || !result || alpha != WTSAT_ARGB) return 6;
        BITMAP details{};
        int size = GetObject(result,sizeof(details),&details);
        DeleteObject(result);
        if (!size || details.bmWidth != 4 || details.bmHeight != 2 || details.bmBitsPixel != 32) return 7;
    }
    return 0;
}
int main() {
    if (FAILED(CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED))) return 8;
    int result = run();
    CoUninitialize();
    return result;
}
#endif
