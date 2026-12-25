// Offline calibration only. Keep a failed decode out of the workstation process.
#include <libraw/libraw.h>
#include <tiffio.h>
#include <fcntl.h>
#include <unistd.h>
#include <cstdint>
#include <iostream>
#include <memory>
#include <stdexcept>

namespace {
void check(int code) {
    if (code != LIBRAW_SUCCESS) throw std::runtime_error(libraw_strerror(code));
}
void require(bool ok) {
    if (!ok) throw std::runtime_error("Unsupported frame or failed TIFF write");
}
void write_tiff(const libraw_processed_image_t& rgb, const char* output) {
    int fd = open(output, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0) throw std::runtime_error("Choose a new output path");
    try {
        TIFF* handle = TIFFFdOpen(fd, output, "w");
        if (!handle) {
            close(fd);
            throw std::runtime_error("Cannot create TIFF");
        }
        std::unique_ptr<TIFF, decltype(&TIFFClose)> file(handle, TIFFClose);
        require(TIFFSetField(handle, TIFFTAG_IMAGEWIDTH, uint32_t(rgb.width)) &&
                TIFFSetField(handle, TIFFTAG_IMAGELENGTH, uint32_t(rgb.height)) &&
                TIFFSetField(handle, TIFFTAG_BITSPERSAMPLE, 16) &&
                TIFFSetField(handle, TIFFTAG_SAMPLESPERPIXEL, 3) &&
                TIFFSetField(handle, TIFFTAG_ROWSPERSTRIP, 16u) &&
                TIFFSetField(handle, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB) &&
                TIFFSetField(handle, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) &&
                TIFFSetField(handle, TIFFTAG_COMPRESSION, COMPRESSION_NONE));
        for (uint32_t row = 0; row < rgb.height; ++row) {
            auto* data = const_cast<unsigned char*>(rgb.data) + row * rgb.width * 6u;
            require(TIFFWriteScanline(handle, data, row) == 1);
        }
        require(TIFFWriteDirectory(handle) && TIFFFlush(handle));
    } catch (...) {
        unlink(output);
        throw;
    }
}
}
int main(int argc, char** argv) try {
    if (argc != 3) throw std::runtime_error("Usage: nxlinear RAW NEW_LINEAR.tif");
    LibRaw camera;
    check(camera.open_file(argv[1]));
    auto& size = camera.imgdata.sizes;
    require(size.raw_width && size.raw_height &&
            uint64_t(size.raw_width) * size.raw_height <= 100000000);
    auto& params = camera.imgdata.params;
    params.no_auto_bright = 1;
    params.use_camera_wb = 1;
    params.output_bps = 16;
    params.output_color = 1;
    params.gamm[0] = params.gamm[1] = 1.0;
    params.user_flip = 0;
    params.user_qual = 3;
    check(camera.unpack());
    check(camera.dcraw_process());
    int status = 0;
    std::unique_ptr<libraw_processed_image_t, decltype(&LibRaw::dcraw_clear_mem)> frame(
        camera.dcraw_make_mem_image(&status), LibRaw::dcraw_clear_mem);
    check(status);
    require(frame && frame->type == LIBRAW_IMAGE_BITMAP && frame->bits == 16 &&
            frame->colors == 3 && frame->height && frame->width &&
            frame->data_size == uint64_t(frame->width) * frame->height * 6 &&
            frame->data_size <= 600000000);
    write_tiff(*frame, argv[2]);
    std::cout << "LibRaw " << LibRaw::version() << " linear RGB16 "
              << frame->width << "x" << frame->height << '\n';
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
