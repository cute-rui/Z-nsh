package org.znsh.radio;

import android.content.Context;
import android.graphics.*;
import android.media.ExifInterface;
import android.os.Build;
import java.io.*;
import org.json.JSONObject;

/** Only file paths and the oriented source dimensions cross JNI. */
final class StillDecoder {
    private static int[] target(int w, int h, int edge, int[] original) {
        if (w<=0 || h<=0 || edge<0 || (long)w*h>100000000L) throw new IllegalArgumentException();
        original[0]=w;
        original[1]=h;
        long budget=edge>0 ? Math.min(12000000L, Runtime.getRuntime().maxMemory()/12)
                : Math.min(32000000L, Runtime.getRuntime().maxMemory()/8);
        if (edge>0) {
            int longest=Math.max(w,h);
            int target=Math.min(edge,longest);
            // Keep the requested long edge exact. A floating-point floor
            // could turn an exact 3072-pixel target into 3071 pixels.
            w=Math.max(1,(int)Math.round((double)w*target/longest));
            h=Math.max(1,(int)Math.round((double)h*target/longest));
            if ((long)w*h>budget) {
                double shrink=Math.sqrt((double)budget/(w*(double)h));
                w=Math.max(1,(int)Math.floor(w*shrink));
                h=Math.max(1,(int)Math.floor(h*shrink));
            }
        }
        if ((long)w*h>budget) throw new IllegalArgumentException();
        return new int[]{w,h};
    }

    // Keep references to ImageDecoder isolated on Android 8.
    private static final class Modern {
        static Bitmap read(File source,int edge,int[] original) throws IOException {
            return ImageDecoder.decodeBitmap(ImageDecoder.createSource(source),(decoder,info,input)->{
                int w=info.getSize().getWidth(),h=info.getSize().getHeight();
                int[] size=target(w,h,edge,original);
                if (size[0]!=w || size[1]!=h) decoder.setTargetSize(size[0],size[1]);
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                decoder.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB));
            });
        }
    }

    static Bitmap sampled(File file,int edge,int[] original) throws IOException {
        BitmapFactory.Options options=new BitmapFactory.Options();
        options.inJustDecodeBounds=true;
        BitmapFactory.decodeFile(file.getPath(),options);
        int w=options.outWidth,h=options.outHeight;
        int[] size=target(w,h,edge,original);
        int orientation=1;
        try {
            orientation=new ExifInterface(file.getPath()).getAttributeInt(ExifInterface.TAG_ORIENTATION,1);
        } catch (IOException ignored) { }
        if (orientation>=5 && orientation<=8) {original[0]=h;original[1]=w;}
        options.inJustDecodeBounds=false;
        options.inSampleSize=1;
        while (w/options.inSampleSize>size[0] || h/options.inSampleSize>size[1]) options.inSampleSize*=2;
        options.inPreferredConfig=Bitmap.Config.ARGB_8888;
        options.inPreferredColorSpace=ColorSpace.get(ColorSpace.Named.SRGB);
        Bitmap raw=BitmapFactory.decodeFile(file.getPath(),options);
        if (raw==null) throw new IOException("Decoder unavailable");
        Matrix m=new Matrix();
        switch(orientation) {
            case 2: m.setScale(-1,1);break;
            case 3: m.setRotate(180);break;
            case 4: m.setScale(1,-1);break;
            case 5: m.setRotate(90);m.postScale(-1,1);break;
            case 6: m.setRotate(90);break;
            case 7: m.setRotate(270);m.postScale(-1,1);break;
            case 8: m.setRotate(270);break;
            default: return raw;
        }
        try { return Bitmap.createBitmap(raw,0,0,raw.getWidth(),raw.getHeight(),m,true); }
        finally { raw.recycle(); }
    }

    private static Bitmap read(File file, int edge, int[] original) throws IOException {
        try {
            Bitmap result = Build.VERSION.SDK_INT >= 28
                ? Modern.read(file, edge, original) : sampled(file, edge, original);
            if (result == null) throw new IOException("No pixels");
            return result;
        } catch (IOException | RuntimeException e) {
            if (!file.getName().toLowerCase(java.util.Locale.ROOT).endsWith(".dng")) throw e;
        }
        try (RandomAccessFile input = new RandomAccessFile(file, "r")) {
            BayerDng source = new BayerDng(input);
            int[] size = target(source.width, source.height, edge, original);
            boolean transpose = source.orientation >= 5;
            if (transpose) {
                original[0] = source.height;
                original[1] = source.width;
            }
            Bitmap bitmap = Bitmap.createBitmap(transpose ? size[1] : size[0],
                transpose ? size[0] : size[1], Bitmap.Config.ARGB_8888);
            try {
                source.render(size[0], size[1], (x, y, w, h, pixels) ->
                    bitmap.setPixels(pixels, 0, w, x, y, w, h));
                return bitmap;
            } catch (IOException | RuntimeException | OutOfMemoryError e) {
                bitmap.recycle();
                throw e;
            }
        }
    }

    static String decode(Context context, JSONObject request) {
        File temp=null;
        Bitmap bitmap=null;
        try {
            int edge=request.getInt("edge");
            File source=new File(request.getString("file"));
            int[] original=new int[2];
            bitmap=read(source,edge,original);
            temp=File.createTempFile("znsh-decoded-", ".png", context.getCacheDir());
            try (FileOutputStream output=new FileOutputStream(temp)) {
                if (!bitmap.compress(Bitmap.CompressFormat.PNG,100,output)) throw new IOException();
            }
            return new JSONObject().put("path",temp.getAbsolutePath()).put("width",original[0])
                .put("height",original[1]).toString();
        } catch (Exception | OutOfMemoryError e) {
            if (temp!=null) temp.delete();
            return "{\"error\":\"This device could not decode this image at the requested size. Try Fit or a JPEG copy.\"}";
        } finally {
            if (bitmap!=null) bitmap.recycle();
        }
    }
}

