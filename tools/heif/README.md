# Optional HEIF component

The workstation finds a regular executable named `nxheif` (or `nxheif.exe`) beside its installed binary and `nxexport`. The Linux package includes this component, dynamically linked to the system [libheif](https://github.com/strukturag/libheif). On Ubuntu the runtime needs [the HEVC encoder](https://packages.ubuntu.com/noble/libheif-plugin-x265) and [the decoder](https://packages.ubuntu.com/noble/libheif-plugin-libde265). The Windows and macOS archives include the source for distributors to build against their own libheif installation and sign with their application.

The fixed process interface uses a private working directory. The encoder takes `encode WIDTH HEIGHT TRANSFER QUALITY`, reads interleaved RGB in little-endian 10-bit samples stored in 16-bit words from `pixels.rgb`, and creates `output.heic`. The decoder takes `decode`, reads the primary image in `input.heic`, and writes `decoded.rgb`. The first line contains width, height, bit depth, primaries and transfer function as decimal integers separated by spaces. The following RGB samples occupy one byte at 8-bit depth or two little-endian bytes at 10 and 12 bits.

The codec runs in a separate process with a timeout. Install updated components from a trusted source. The helper shares the caller's filesystem permissions.
