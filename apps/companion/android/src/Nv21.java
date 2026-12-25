package org.znsh.radio;

import java.nio.ByteBuffer;

/** Camera2 YUV_420_888 may have padding and either planar or interleaved chroma. */
final class Nv21 {
    static void plane(ByteBuffer source, int stride, int pixel, int w, int h,
                      byte[] output, int start, int step) {
        int base=source.position();
        for(int y=0;y<h;y++){
            int row=base+stride*y, destination=start+w*y*step;
            if(pixel==1 && step==1){
                source.position(row);
                source.get(output,destination,w);
            }else{
                for(int x=0;x<w;x++) output[destination+x*step]=source.get(row+x*pixel);
            }
        }
    }
}
