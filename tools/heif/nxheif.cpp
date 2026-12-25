// Small libheif process adapter. All output stays in the caller's private
// staging directory. Only fixed-format pixels cross the codec boundary.
#include <libheif/heif.h>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

namespace {
void check(heif_error error) {
    if (error.code != heif_error_Ok) throw std::runtime_error(error.message);
}
void require(bool ok) {
    if (!ok) throw std::runtime_error("Unsupported HEIF data or codec");
}
template<class T, class D> auto owned(T* ptr, D release) {
    require(ptr != nullptr);
    return std::unique_ptr<T,D>(ptr,release);
}
void bounds(int w,int h) {
    require(w>0 && h>0 && w<=32768 && h<=32768 && int64_t(w)*h<=50000000);
}
void encode(heif_context* ctx, int w, int h, int transfer, int quality) {
    bounds(w,h);
    require((transfer==16 || transfer==18) && quality>=1 && quality<=100);
    heif_encoder* e=nullptr;
    check(heif_context_get_encoder_for_format(ctx,heif_compression_HEVC,&e));
    auto encoder=owned(e,heif_encoder_release);
    check(heif_encoder_set_lossy_quality(e,quality));
    heif_image* p=nullptr;
    check(heif_image_create(w,h,heif_colorspace_RGB,heif_chroma_interleaved_RRGGBB_LE,&p));
    auto image=owned(p,heif_image_release);
    check(heif_image_add_plane(p,heif_channel_interleaved,w,h,10));
    int stride=0;
    auto plane=heif_image_get_plane(p,heif_channel_interleaved,&stride);
    require(plane && stride>=w*6);
    std::ifstream input("pixels.rgb",std::ios::binary);
    for(int y=0; y<h; ++y) {
        require(bool(input.read(reinterpret_cast<char*>(plane+size_t(y)*stride),w*6)));
    }
    require(input.peek()==EOF);
    auto profile=owned(heif_nclx_color_profile_alloc(),heif_nclx_color_profile_free);
    check(heif_nclx_color_profile_set_color_primaries(profile.get(),9));
    check(heif_nclx_color_profile_set_transfer_characteristics(profile.get(),transfer));
    check(heif_nclx_color_profile_set_matrix_coefficients(profile.get(),9));
    profile->full_range_flag=1;
    check(heif_image_set_nclx_color_profile(p,profile.get()));
    auto opts=owned(heif_encoding_options_alloc(),heif_encoding_options_free);
    opts->macOS_compatibility_workaround_no_nclx_profile=0;
    opts->output_nclx_profile=profile.get();
    check(heif_context_encode_image(ctx,p,e,opts.get(),nullptr));
    check(heif_context_write_to_file(ctx,"output.heic"));
}

void decode(heif_context* ctx) {
    check(heif_context_read_from_file(ctx,"input.heic",nullptr));
    heif_image_handle* primary=nullptr;
    check(heif_context_get_primary_image_handle(ctx,&primary));
    auto handle=owned(primary,heif_image_handle_release);
    int w=heif_image_handle_get_width(primary),h=heif_image_handle_get_height(primary);
    bounds(w,h);
    int bits=heif_image_handle_get_luma_bits_per_pixel(primary);
    require(bits==8 || bits==10 || bits==12);
    int primaries=1, transfer=13;
    heif_color_profile_nclx* data=nullptr;
    if (heif_image_handle_get_nclx_color_profile(primary,&data).code==heif_error_Ok) {
        auto profile=owned(data,heif_nclx_color_profile_free);
        primaries=data->color_primaries;
        transfer=data->transfer_characteristics;
    }
    heif_image* p=nullptr;
    check(heif_decode_image(primary,&p,heif_colorspace_RGB,
        bits==8?heif_chroma_interleaved_RGB:heif_chroma_interleaved_RRGGBB_LE,nullptr));
    auto image=owned(p,heif_image_release);
    require(heif_image_get_width(p,heif_channel_interleaved)==w &&
            heif_image_get_height(p,heif_channel_interleaved)==h &&
            heif_image_get_bits_per_pixel_range(p,heif_channel_interleaved)==bits);
    int stride=0, row=w*(bits==8?3:6);
    const auto plane=heif_image_get_plane_readonly(p,heif_channel_interleaved,&stride);
    require(plane && stride>=row);
    std::ofstream file("decoded.rgb",std::ios::binary);
    file<<w<<' '<<h<<' '<<bits<<' '<<primaries<<' '<<transfer<<'\n';
    for(int y=0; y<h; ++y) file.write(reinterpret_cast<const char*>(plane+size_t(y)*stride),row);
    file.close();
    require(bool(file));
}
}

int main(int argc,char** argv) {
    try {
        auto ctx=owned(heif_context_alloc(),heif_context_free);
        if(argc==6 && std::string(argv[1])=="encode"){
            encode(ctx.get(),std::stoi(argv[2]),std::stoi(argv[3]),std::stoi(argv[4]),std::stoi(argv[5]));
        }else if(argc==2 && std::string(argv[1])=="decode"){
            decode(ctx.get());
        }else return 2;
        return 0;
    }catch(const std::exception& error){
        std::cerr<<error.what()<<'\n';
        return 1;
    }
}
