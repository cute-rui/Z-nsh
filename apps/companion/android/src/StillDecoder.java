package org.znsh.radio;

import android.content.Context;
import android.graphics.*;
import java.io.*;
import org.json.JSONObject;

/** Called from a native worker. No pixel array or image data crosses JNI. */
final class StillDecoder {
    static String decode(Context context, JSONObject request) {
        File temp=null;
        Bitmap bitmap=null;
        try {
            final int edge=request.getInt("edge");
            File source=new File(request.getString("file"));
            bitmap=ImageDecoder.decodeBitmap(ImageDecoder.createSource(source),(decoder,info,input)->{
                int width=info.getSize().getWidth(), height=info.getSize().getHeight();
                if (width<=0 || height<=0 || (long)width*height>100000000L) throw new IllegalArgumentException();
                long limit=Math.min(32000000L,Runtime.getRuntime().maxMemory()/8);
                if (edge>0 && Math.max(width,height)>edge) {
                    double scale=(double)edge/Math.max(width,height);
                    width=Math.max(1,(int)Math.round(width*scale));
                    height=Math.max(1,(int)Math.round(height*scale));
                    decoder.setTargetSize(width,height);
                }
                if ((long)width*height>limit) throw new IllegalArgumentException();
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                decoder.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB));
            });
            temp=File.createTempFile("znsh-decoded-", ".png", context.getCacheDir());
            try (FileOutputStream output=new FileOutputStream(temp)) {
                if (!bitmap.compress(Bitmap.CompressFormat.PNG,100,output)) throw new IOException();
            }
            return new JSONObject().put("path",temp.getAbsolutePath()).toString();
        } catch (Exception | OutOfMemoryError e) {
            if (temp!=null) temp.delete();
            return "{\"error\":\"This device could not decode this image at the requested size. Try Fit or a JPEG copy.\"}";
        } finally {
            if (bitmap!=null) bitmap.recycle();
        }
    }
}
